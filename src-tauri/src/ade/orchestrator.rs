use super::drivers::{run_agent_cli, AgentOutputChunk, AgentRunRequest};
use super::types::{
    now_millis, AdeAvailableApp, AdeMessage, AdeMessageRole, AdeMessageStatus, AdeProcessInfo,
    AdeStreamEvent, AdeTeamMember, AdeThread, AdeWorktreeMeta, ACTIVE_PROVIDER_SENTINEL,
};
use super::worktree;
use super::AdeState;
use crate::app_config::AppType;
use crate::store::AppState;
use regex::Regex;
use serde::Deserialize;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::LazyLock;
use tauri::{AppHandle, Emitter};
use tokio::sync::watch;
use uuid::Uuid;

pub const ADE_STREAM_EVENT: &str = "ade:stream";
const MAX_HISTORY_MESSAGES: usize = 12;
const MAX_HISTORY_BYTES: usize = 24 * 1024;

static TASKS_FENCE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)```(?:ade-tasks|json)\s*\n(.*?)\n```").expect("valid ade-tasks fence regex")
});

static INLINE_MENTION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"@([A-Za-z0-9_.\-]+(?::[A-Za-z0-9_.\-\u4e00-\u9fa5]+)?)")
        .expect("valid inline mention regex")
});

#[derive(Debug, Deserialize)]
struct DelegatedTaskItem {
    member: String,
    task: String,
}

/// Ensures that whenever permanent members exist, exactly one permanent member is designated Lead.
pub fn ensure_single_lead(members: &mut [AdeTeamMember]) {
    let Some(chosen_idx) = members
        .iter()
        .position(|m| !m.is_temp && m.is_lead)
        .or_else(|| members.iter().position(|m| !m.is_temp))
    else {
        for m in members.iter_mut() {
            m.is_lead = false;
        }
        return;
    };
    for (idx, m) in members.iter_mut().enumerate() {
        m.is_lead = idx == chosen_idx;
    }
}

/// Selects the designated Lead member among permanent team members.
pub fn select_designated_lead(permanent_members: &[AdeTeamMember]) -> Option<AdeTeamMember> {
    permanent_members
        .iter()
        .find(|m| !m.is_temp && m.is_lead)
        .or_else(|| permanent_members.iter().find(|m| !m.is_temp))
        .cloned()
}

/// Collects explicitly `@`-mentioned and ad-hoc teammates excluding the designated Lead.
pub fn collect_mentioned_teammates(
    user_text: &str,
    effective_roster: &[AdeTeamMember],
    ad_hoc_members: &[AdeTeamMember],
    lead_id: &str,
) -> Vec<AdeTeamMember> {
    let mut teammates = Vec::new();
    for member in parse_mentions(user_text, effective_roster)
        .into_iter()
        .chain(ad_hoc_members.iter().cloned())
    {
        if member.id == lead_id || teammates.iter().any(|m: &AdeTeamMember| m.id == member.id) {
            continue;
        }
        teammates.push(member);
    }
    teammates
}

/// Finalizes delegated worker assignments from Lead output while guaranteeing that
/// any explicitly `@`-mentioned teammate still runs after Lead even without an `ade-tasks` block.
pub fn finalize_lead_assignments(
    lead_output: &str,
    user_text: &str,
    lead: &AdeTeamMember,
    effective_roster: &[AdeTeamMember],
    mentioned_teammates: &[AdeTeamMember],
) -> Vec<(AdeTeamMember, String)> {
    let mut assignments = parse_lead_assignments(lead_output, effective_roster);
    for teammate in mentioned_teammates {
        if !assignments.iter().any(|(m, _)| m.id == teammate.id) {
            let lead_notes = lead_output.trim();
            let fallback_task = if lead_notes.is_empty() {
                format!(
                    "Original user request:\n{user_text}\n\n\
                    Complete the part addressed to @{}.",
                    teammate.name
                )
            } else {
                format!(
                    "Original user request:\n{user_text}\n\n\
                    Lead ({}) dispatch notes:\n{lead_notes}\n\n\
                    Complete the part addressed to @{}.",
                    lead.name, teammate.name
                )
            };
            assignments.push((teammate.clone(), fallback_task));
        }
    }
    assignments
}

fn emit_event(app: &AppHandle, event: AdeStreamEvent) {
    let _ = app.emit(ADE_STREAM_EVENT, event);
}

fn is_mention_boundary(ch: Option<char>) -> bool {
    ch.is_none_or(|c| {
        c.is_whitespace()
            || matches!(
                c,
                ',' | '.'
                    | '!'
                    | '?'
                    | ':'
                    | ';'
                    | ')'
                    | ']'
                    | '}'
                    | '，'
                    | '。'
                    | '！'
                    | '？'
                    | '：'
                    | '；'
                    | '、'
                    | '）'
            )
            || ('\u{4e00}'..='\u{9fff}').contains(&c)
    })
}

fn find_mention_spans(haystack_lower: &str, token_lower: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    if token_lower.len() <= 1 {
        return spans;
    }
    let mut start = 0;
    while let Some(pos) = haystack_lower[start..].find(token_lower) {
        let abs = start + pos;
        let end = abs + token_lower.len();
        let prev_ok = haystack_lower[..abs]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-');
        let next_ok = is_mention_boundary(haystack_lower[end..].chars().next());
        if prev_ok && next_ok {
            spans.push((abs, end));
        }
        start = end;
    }
    spans
}

fn span_overlaps(span: (usize, usize), occupied: &[(usize, usize)]) -> bool {
    occupied.iter().any(|(s, e)| span.0 < *e && span.1 > *s)
}

/// Finds `@MemberName` or `@appId` mentions in the prompt.
/// Pass 1 matches exact `@<member.name>` (longest first, supporting spaces/parens such as
/// `@Claude Code (DeepSeek)`). Pass 2 only checks `@<member.app_id>` at spans NOT already
/// consumed by a name match, preventing `@Claude Code (DeepSeek)` from firing sibling Claude members.
pub fn parse_mentions(text: &str, members: &[AdeTeamMember]) -> Vec<AdeTeamMember> {
    let lower = text.to_lowercase();
    let mut candidates: Vec<&AdeTeamMember> = members.iter().collect();
    candidates.sort_by_key(|b| std::cmp::Reverse(b.name.len()));

    let mut matched: Vec<AdeTeamMember> = Vec::new();
    let mut occupied: Vec<(usize, usize)> = Vec::new();

    // Pass 1: exact member name matches.
    for member in &candidates {
        let name_token = format!("@{}", member.name.to_lowercase());
        let spans = find_mention_spans(&lower, &name_token);
        let mut hit_any = false;
        for span in spans {
            if !span_overlaps(span, &occupied) {
                occupied.push(span);
                hit_any = true;
            }
        }
        if hit_any && !matched.iter().any(|m| m.id == member.id) {
            matched.push((*member).clone());
        }
    }

    // Pass 2: app_id fallback only on unconsumed spans.
    for member in &candidates {
        let app_token = format!("@{}", member.app_id.to_lowercase());
        let spans = find_mention_spans(&lower, &app_token);
        if spans
            .into_iter()
            .any(|span| !span_overlaps(span, &occupied))
            && !matched.iter().any(|m| m.id == member.id)
        {
            matched.push((*member).clone());
        }
    }

    matched
}

/// Resolves inline `@app`, `@display_name`, `@app:provider`, or `@display_name (provider)` tokens
/// when a user invokes or pastes installed CLIs without manually selecting each one.
pub fn resolve_inline_temp_mentions(
    text: &str,
    existing: &[AdeTeamMember],
    available: &[AdeAvailableApp],
) -> Vec<AdeTeamMember> {
    let lower = text.to_lowercase();
    let mut occupied: Vec<(usize, usize)> = Vec::new();
    let mut existing_apps_hit: Vec<String> = Vec::new();

    // Mark spans occupied by already-present permanent/temp members first.
    let mut sorted_existing: Vec<&AdeTeamMember> = existing.iter().collect();
    sorted_existing.sort_by_key(|b| std::cmp::Reverse(b.name.len()));
    for member in &sorted_existing {
        let name_token = format!("@{}", member.name.to_lowercase());
        for span in find_mention_spans(&lower, &name_token) {
            if !span_overlaps(span, &occupied) {
                occupied.push(span);
                existing_apps_hit.push(member.app_id.to_lowercase());
            }
        }
        let app_token = format!("@{}", member.app_id.to_lowercase());
        for span in find_mention_spans(&lower, &app_token) {
            let has_provider_suffix = lower.get(span.1..).is_some_and(|r| r.starts_with(':'));
            if !has_provider_suffix && !span_overlaps(span, &occupied) {
                occupied.push(span);
                existing_apps_hit.push(member.app_id.to_lowercase());
            }
        }
    }

    let mut installed_apps: Vec<&AdeAvailableApp> =
        available.iter().filter(|a| a.installed).collect();
    installed_apps.sort_by_key(|b| std::cmp::Reverse(b.display_name.len()));

    let mut matched: Vec<(usize, AdeTeamMember)> = Vec::new();

    let push_if_new = |pos: usize,
                       app: &AdeAvailableApp,
                       provider_id: String,
                       provider_name: String,
                       provider_icon: Option<String>,
                       explicit_provider: bool,
                       matched: &mut Vec<(usize, AdeTeamMember)>| {
        if !explicit_provider && existing_apps_hit.contains(&app.app_id.to_lowercase()) {
            return;
        }
        let already = matched
            .iter()
            .any(|(_, m)| m.app_id == app.app_id && m.provider_id == provider_id)
            || existing.iter().any(|m| {
                m.app_id == app.app_id && m.provider_id == provider_id && explicit_provider
            });
        if already {
            return;
        }
        let display_name = if provider_id == ACTIVE_PROVIDER_SENTINEL || provider_name.is_empty() {
            app.display_name.clone()
        } else {
            format!("{} ({})", app.display_name, provider_name)
        };
        let seq = matched.len() + 1;
        matched.push((
            pos,
            AdeTeamMember {
                id: format!("temp-{}-{seq}", app.app_id),
                name: display_name,
                app_id: app.app_id.clone(),
                provider_id,
                provider_name,
                provider_icon,
                is_lead: false,
                is_temp: true,
                agent_md: None,
                persona_id: None,
                workspace_dir: None,
            },
        ));
    };

    // Pass A: exact display_name + provider forms (`@Claude Code (DeepSeek)` / `@Claude Code:DeepSeek`).
    for app in &installed_apps {
        let disp_lower = app.display_name.to_lowercase();
        for p in &app.providers {
            if !p.isolated_supported || p.name.trim().is_empty() {
                continue;
            }
            let p_lower = p.name.trim().to_lowercase();
            for token in [
                format!("@{disp_lower} ({p_lower})"),
                format!("@{disp_lower}:{p_lower}"),
            ] {
                for span in find_mention_spans(&lower, &token) {
                    if !span_overlaps(span, &occupied) {
                        occupied.push(span);
                        push_if_new(
                            span.0,
                            app,
                            p.id.clone(),
                            p.name.clone(),
                            p.icon.clone(),
                            true,
                            &mut matched,
                        );
                    }
                }
            }
        }
    }

    // Pass B: bare `@<display_name>` (e.g., `@Antigravity`, `@Claude Code`).
    for app in &installed_apps {
        let token = format!("@{}", app.display_name.to_lowercase());
        for span in find_mention_spans(&lower, &token) {
            let has_provider_suffix = lower.get(span.1..).is_some_and(|r| r.starts_with(':'));
            if !has_provider_suffix && !span_overlaps(span, &occupied) {
                occupied.push(span);
                push_if_new(
                    span.0,
                    app,
                    ACTIVE_PROVIDER_SENTINEL.to_string(),
                    String::new(),
                    None,
                    false,
                    &mut matched,
                );
            }
        }
    }

    // Pass C: compact `@<app_id|cli_tool|display_name>[:<provider>]` tokens.
    for caps in INLINE_MENTION_RE.captures_iter(text) {
        let Some(full_match) = caps.get(0) else {
            continue;
        };
        let span = (full_match.start(), full_match.end());
        if span_overlaps(span, &occupied) {
            continue;
        }
        // Skip email addresses like user@example.com
        if full_match.start() > 0 {
            if let Some(prev) = text
                .get(..full_match.start())
                .and_then(|s| s.chars().next_back())
            {
                if prev.is_alphanumeric() || prev == '_' || prev == '-' {
                    continue;
                }
            }
        }

        let raw_token = caps.get(1).map(|m| m.as_str()).unwrap_or("").trim();
        if raw_token.is_empty() {
            continue;
        }
        let (app_part, provider_part) = match raw_token.split_once(':') {
            Some((a, p)) => (a.trim(), Some(p.trim())),
            None => (raw_token, None),
        };
        let app_lower = app_part.to_lowercase();

        let Some(app) = installed_apps.iter().copied().find(|a| {
            a.app_id.to_lowercase() == app_lower
                || a.cli_tool.to_lowercase() == app_lower
                || a.display_name.to_lowercase() == app_lower
        }) else {
            continue;
        };

        let (provider_id, provider_name, provider_icon, explicit_provider) =
            match provider_part.filter(|p| !p.is_empty()) {
                None => (
                    ACTIVE_PROVIDER_SENTINEL.to_string(),
                    String::new(),
                    None,
                    false,
                ),
                Some(target) => {
                    let target_lower = target.to_lowercase();
                    if let Some(found) = app.providers.iter().find(|p| {
                        p.isolated_supported
                            && (p.id.to_lowercase() == target_lower
                                || p.name.to_lowercase() == target_lower
                                || p.name.to_lowercase().contains(&target_lower))
                    }) {
                        (
                            found.id.clone(),
                            found.name.clone(),
                            found.icon.clone(),
                            true,
                        )
                    } else {
                        continue;
                    }
                }
            };

        occupied.push(span);
        push_if_new(
            span.0,
            app,
            provider_id,
            provider_name,
            provider_icon,
            explicit_provider,
            &mut matched,
        );
    }

    matched.sort_by_key(|(pos, _)| *pos);
    matched.into_iter().map(|(_, m)| m).collect()
}

fn resolve_member<'a>(identifier: &str, members: &'a [AdeTeamMember]) -> Option<&'a AdeTeamMember> {
    let norm = identifier.trim().trim_start_matches('@').to_lowercase();
    if norm.is_empty() {
        return None;
    }
    if let Some(exact) = members
        .iter()
        .find(|m| m.id.to_lowercase() == norm || m.name.to_lowercase() == norm)
    {
        return Some(exact);
    }
    if let Some(by_app) = members
        .iter()
        .find(|m| !m.is_lead && m.app_id.to_lowercase() == norm)
        .or_else(|| members.iter().find(|m| m.app_id.to_lowercase() == norm))
    {
        return Some(by_app);
    }
    let non_lead_matches: Vec<&AdeTeamMember> = members
        .iter()
        .filter(|m| !m.is_lead && m.name.to_lowercase().contains(&norm))
        .collect();
    if non_lead_matches.len() == 1 {
        return Some(non_lead_matches[0]);
    }
    let all_matches: Vec<&AdeTeamMember> = members
        .iter()
        .filter(|m| m.name.to_lowercase().contains(&norm))
        .collect();
    if all_matches.len() == 1 {
        return Some(all_matches[0]);
    }
    None
}

fn push_or_merge_assignment(
    tasks: &mut Vec<(AdeTeamMember, String)>,
    member: &AdeTeamMember,
    task: String,
) {
    if let Some((_, existing_task)) = tasks.iter_mut().find(|(m, _)| m.id == member.id) {
        existing_task.push('\n');
        existing_task.push_str(&task);
    } else {
        tasks.push((member.clone(), task));
    }
}

/// Extracts delegated tasks from the designated Lead model's output.
/// Uses safe UTF-8 string methods only (no byte-index slicing).
pub fn parse_lead_assignments(
    lead_output: &str,
    members: &[AdeTeamMember],
) -> Vec<(AdeTeamMember, String)> {
    let mut tasks: Vec<(AdeTeamMember, String)> = Vec::new();

    for caps in TASKS_FENCE_RE.captures_iter(lead_output) {
        let json_body = caps.get(1).map(|m| m.as_str()).unwrap_or("").trim();
        if let Ok(items) = serde_json::from_str::<Vec<DelegatedTaskItem>>(json_body) {
            for item in items {
                let task = item.task.trim();
                if task.is_empty() {
                    continue;
                }
                if let Some(member) = resolve_member(&item.member, members) {
                    push_or_merge_assignment(&mut tasks, member, task.to_string());
                }
            }
            if !tasks.is_empty() {
                return tasks;
            }
        }
    }

    // Fallback: match lines like `- @Coder: implement auth` or `@Reviewer：review diff`.
    for raw_line in lead_output.lines() {
        let line = raw_line.trim().trim_start_matches(['-', '*', '•']).trim();
        let Some(rest) = line.strip_prefix('@') else {
            continue;
        };
        let sep = rest.split_once(':').or_else(|| rest.split_once('：'));
        let Some((target, task_raw)) = sep else {
            continue;
        };
        let task = task_raw.trim();
        if task.is_empty() {
            continue;
        }
        if let Some(member) = resolve_member(target, members) {
            push_or_merge_assignment(&mut tasks, member, task.to_string());
        }
    }

    tasks
}

fn persona_summary(agent_md: Option<&str>) -> Option<String> {
    let text = agent_md?.trim();
    if text.is_empty() {
        return None;
    }
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .or_else(|| text.lines().map(str::trim).find(|l| !l.is_empty()))?;
    let cleaned = line.trim_start_matches('#').trim();
    if cleaned.is_empty() {
        return None;
    }
    Some(cleaned.chars().take(120).collect())
}

fn format_history(messages: &[AdeMessage]) -> String {
    let mut selected: Vec<String> = Vec::new();
    let mut total_bytes = 0usize;

    for msg in messages.iter().rev() {
        if selected.len() >= MAX_HISTORY_MESSAGES {
            break;
        }
        let text = msg.content.trim();
        if text.is_empty() {
            continue;
        }
        let speaker = match msg.role {
            AdeMessageRole::User => "User".to_string(),
            AdeMessageRole::System => continue,
            AdeMessageRole::Agent => msg
                .member_name
                .clone()
                .unwrap_or_else(|| msg.app_id.clone().unwrap_or_else(|| "Agent".to_string())),
        };
        let entry = format!("[{speaker}]: {text}");
        if total_bytes + entry.len() > MAX_HISTORY_BYTES && !selected.is_empty() {
            break;
        }
        total_bytes += entry.len();
        selected.push(entry);
    }

    selected.reverse();
    selected.join("\n\n")
}

#[allow(clippy::too_many_arguments)]
fn build_agent_prompt(
    member: &AdeTeamMember,
    all_members: &[AdeTeamMember],
    workspace_dir: Option<&str>,
    history: &[AdeMessage],
    current_task: &str,
    phase: Option<&str>,
    worker_results: Option<&[(String, String)]>,
    mentioned_teammates: &[AdeTeamMember],
) -> String {
    let teammates = all_members
        .iter()
        .map(|m| {
            let provider = if m.provider_name.trim().is_empty() {
                "active"
            } else {
                m.provider_name.as_str()
            };
            let lead_tag = if m.is_lead { ", Lead" } else { "" };
            let ws_suffix = m
                .workspace_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && Some(*s) != workspace_dir)
                .map(|ws| format!(", workspace: {ws}"))
                .unwrap_or_default();
            let persona_suffix = persona_summary(m.agent_md.as_deref())
                .map(|s| format!(", persona: {s}"))
                .unwrap_or_default();
            format!(
                "- {} (id: {}, client: {}, provider: {}{}{}{})",
                m.name, m.id, m.app_id, provider, lead_tag, ws_suffix, persona_suffix
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    let provider_label = if member.provider_name.trim().is_empty() {
        "active"
    } else {
        member.provider_name.as_str()
    };

    let mut sections = Vec::new();
    sections.push(format!(
        "You are **{}** (client: {}, provider: {}) collaborating inside CC Switch ADE Teamwork.",
        member.name, member.app_id, provider_label
    ));
    if let Some(persona_md) = member
        .agent_md
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        sections.push(format!(
            "## Temporary Agent Persona (agent.md — active for this invocation only)\n\n\
            {persona_md}\n\n\
            > Follow this persona strictly for the current run. Do NOT create or overwrite any local `agent.md`, `AGENTS.md`, `CLAUDE.md`, or CLI config files on disk."
        ));
    }
    sections.push(format!("Team members:\n{teammates}"));
    if let Some(ws) = workspace_dir.filter(|s| !s.trim().is_empty()) {
        sections.push(format!("Workspace directory: {ws}"));
    }

    let hist = format_history(history);
    if !hist.is_empty() {
        sections.push(format!("Recent group conversation:\n{hist}"));
    }

    match phase {
        Some("dispatch") => {
            let mention_hint = if mentioned_teammates.is_empty() {
                String::new()
            } else {
                let names = mentioned_teammates
                    .iter()
                    .map(|m| format!("{} (id: {})", m.name, m.id))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "\n\nExplicitly mentioned teammate(s): {names}. \
                    Handle your own part of the request first, and delegate their `@`-targeted subtask(s) to them in your `ade-tasks` block."
                )
            };
            sections.push(format!(
                "User request:\n{current_task}\n\n\
                You are the designated **Lead (主控)** coordinator for this team and are ALWAYS invoked FIRST.\n\
                1. You may inspect/read project files to answer your own portion of the user's request directly, and decide which application(s) in `Team members` should execute subtasks (you may assign tasks to one or more teammates, and include yourself only if you also need to execute a distinct follow-up part).\n\
                2. Briefly explain your allocation plan (and any direct findings for your own part) in the user's language, then output a fenced JSON block:\n\
                ```ade-tasks\n\
                [{{\"member\": \"<exact member name or id>\", \"task\": \"<clear, self-contained task instruction>\"}}]\n\
                ```\n\
                3. If the user's message is a simple question or greeting that requires no teammate execution or file changes, answer it directly and omit the `ade-tasks` block.\n\
                4. When delegating via `ade-tasks`, inspect/read only in this step and do NOT modify files directly so you do not conflict with parallel workers.{mention_hint}"
            ));
        }
        Some("worker") => {
            sections.push(format!(
                "Assigned task from Lead:\n{current_task}\n\n\
                Execute your assigned task thoroughly and report your changes or findings concisely in the user's language."
            ));
        }
        Some("synthesis") => {
            let results_block = worker_results
                .unwrap_or(&[])
                .iter()
                .map(|(name, out)| format!("### {name}\n{out}"))
                .collect::<Vec<_>>()
                .join("\n\n");
            sections.push(format!(
                "Original user request:\n{current_task}\n\n\
                Execution results from assigned applications:\n{results_block}\n\n\
                As the **Lead (主控)**, synthesize the results concisely in the user's language, highlighting what each application completed and any remaining action items."
            ));
        }
        _ => {
            if all_members.len() > 1 {
                sections.push(format!(
                    "Current request:\n{current_task}\n\n\
                    Focus on the part of the request addressed or relevant to you (other `@`-mentioned teammates are invoked separately by ADE). Respond concisely in the user's language."
                ));
            } else {
                sections.push(format!(
                    "Current request:\n{current_task}\n\nRespond concisely in the user's language."
                ));
            }
        }
    }

    sections.join("\n\n---\n\n")
}

#[allow(clippy::too_many_arguments)]
async fn execute_single_member(
    app: AppHandle,
    app_state: AppState,
    ade_state: AdeState,
    copilot_auth: Option<crate::commands::CopilotAuthState>,
    thread_id: String,
    round_id: String,
    member: AdeTeamMember,
    all_members: Vec<AdeTeamMember>,
    base_workspace: Option<PathBuf>,
    thread_git_branch: Option<String>,
    use_worktree: bool,
    skip_permissions: bool,
    history: Vec<AdeMessage>,
    task: String,
    phase: Option<&'static str>,
    assigned_task: Option<String>,
    worker_results: Option<Vec<(String, String)>>,
    mentioned_teammates: Vec<AdeTeamMember>,
    round_cancel_rx: watch::Receiver<bool>,
) -> (String, String, bool) {
    let member_base_workspace = member
        .workspace_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or(base_workspace);
    let member_base_ws_str = member_base_workspace
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned());

    let app_type = match AppType::from_str(&member.app_id) {
        Ok(t) => t,
        Err(e) => {
            let msg_id = Uuid::new_v4().to_string();
            let err = format!("未知应用 {}: {e}", member.app_id);
            let msg = AdeMessage {
                id: msg_id.clone(),
                round_id: round_id.clone(),
                role: AdeMessageRole::Agent,
                content: String::new(),
                thinking: None,
                created_at: now_millis(),
                member_id: Some(member.id.clone()),
                member_name: Some(member.name.clone()),
                app_id: Some(member.app_id.clone()),
                provider_id: Some(member.provider_id.clone()),
                provider_name: Some(member.provider_name.clone()),
                provider_icon: member.provider_icon.clone(),
                is_lead: member.is_lead,
                phase: phase.map(str::to_string),
                assigned_task: assigned_task.clone(),
                status: AdeMessageStatus::Error,
                activity: None,
                logs: vec![],
                worktree: None,
                workspace_dir: member_base_ws_str.clone(),
                is_temp: member.is_temp,
                process_id: None,
                pid: None,
                error: Some(err.clone()),
            };
            let _ = ade_state.store.append_message(&thread_id, msg.clone());
            emit_event(
                &app,
                AdeStreamEvent {
                    thread_id,
                    round_id,
                    kind: "message_created".into(),
                    message: Some(msg),
                    message_id: Some(msg_id),
                    process_id: None,
                    pid: None,
                    delta: None,
                    content: None,
                    thinking: None,
                    activity: None,
                    status: Some(AdeMessageStatus::Error),
                    worktree: None,
                    error: Some(err),
                },
            );
            return (member.name, String::new(), false);
        }
    };

    let msg_id = Uuid::new_v4().to_string();
    let process_id = Uuid::new_v4().to_string();
    let mut effective_cwd = member_base_workspace.clone();
    let mut active_wt: Option<(PathBuf, PathBuf, String)> = None;
    let mut init_logs = Vec::new();

    let base_ref = if member
        .workspace_dir
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
    {
        None
    } else {
        thread_git_branch.as_deref()
    };

    if use_worktree {
        if let Some(ws) = &member_base_workspace {
            let info = worktree::inspect_workspace(ws);
            if let Some(root) = info.repo_root {
                if info.has_commits {
                    let root_path = PathBuf::from(root);
                    match worktree::ensure_member_worktree(
                        &root_path, &thread_id, &member.id, base_ref,
                    ) {
                        Ok((wt_path, branch)) => {
                            init_logs.push(format!("Worktree: {branch}"));
                            effective_cwd =
                                Some(worktree::resolve_worktree_cwd(&root_path, ws, &wt_path));
                            active_wt = Some((root_path, wt_path, branch));
                        }
                        Err(err) => {
                            init_logs.push(format!("Worktree fallback: {err}"));
                        }
                    }
                } else if let Some(err) = info.error {
                    init_logs.push(format!("Worktree skipped: {err}"));
                }
            }
        }
    }

    let initial_wt_meta: Option<AdeWorktreeMeta> =
        active_wt.as_ref().and_then(|(root, path, branch)| {
            worktree::collect_worktree_stats(Some(root), base_ref, path, branch)
        });

    let ws_str = effective_cwd
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned());

    let proc_cancel_rx = ade_state
        .register_process(
            AdeProcessInfo {
                process_id: process_id.clone(),
                pid: None,
                thread_id: thread_id.clone(),
                round_id: round_id.clone(),
                message_id: msg_id.clone(),
                member_id: member.id.clone(),
                member_name: member.name.clone(),
                app_id: member.app_id.clone(),
                provider_id: member.provider_id.clone(),
                provider_name: member.provider_name.clone(),
                cwd: ws_str.clone(),
                started_at: now_millis(),
            },
            round_cancel_rx,
        )
        .await;

    let msg = AdeMessage {
        id: msg_id.clone(),
        round_id: round_id.clone(),
        role: AdeMessageRole::Agent,
        content: String::new(),
        thinking: None,
        created_at: now_millis(),
        member_id: Some(member.id.clone()),
        member_name: Some(member.name.clone()),
        app_id: Some(member.app_id.clone()),
        provider_id: Some(member.provider_id.clone()),
        provider_name: Some(member.provider_name.clone()),
        provider_icon: member.provider_icon.clone(),
        is_lead: member.is_lead,
        phase: phase.map(str::to_string),
        assigned_task,
        status: AdeMessageStatus::Streaming,
        activity: Some(format!("Starting {}...", member.name)),
        logs: init_logs,
        worktree: initial_wt_meta.clone(),
        workspace_dir: member_base_ws_str,
        is_temp: member.is_temp,
        process_id: Some(process_id.clone()),
        pid: None,
        error: None,
    };

    let _ = ade_state.store.append_message(&thread_id, msg.clone());
    emit_event(
        &app,
        AdeStreamEvent {
            thread_id: thread_id.clone(),
            round_id: round_id.clone(),
            kind: "message_created".into(),
            message: Some(msg),
            message_id: Some(msg_id.clone()),
            process_id: Some(process_id.clone()),
            pid: None,
            delta: None,
            content: None,
            thinking: None,
            activity: None,
            status: Some(AdeMessageStatus::Streaming),
            worktree: initial_wt_meta,
            error: None,
        },
    );

    let prompt = build_agent_prompt(
        &member,
        &all_members,
        ws_str.as_deref(),
        &history,
        &task,
        phase,
        worker_results.as_deref(),
        &mentioned_teammates,
    );

    let req = AgentRunRequest {
        app_type,
        provider_id: member.provider_id.clone(),
        cwd: effective_cwd,
        prompt,
        skip_permissions,
    };

    let mut accumulated = String::new();
    let mut accumulated_thinking = String::new();
    let app_clone = app.clone();
    let tid_clone = thread_id.clone();
    let rid_clone = round_id.clone();
    let mid_clone = msg_id.clone();
    let ade_clone = ade_state.clone();

    let app_spawn = app.clone();
    let tid_spawn = thread_id.clone();
    let rid_spawn = round_id.clone();
    let mid_spawn = msg_id.clone();
    let pid_spawn = process_id.clone();
    let ade_spawn = ade_state.clone();

    let result = run_agent_cli(
        &app_state,
        copilot_auth.as_ref(),
        req,
        proc_cancel_rx,
        move |os_pid| {
            if let Some(pid) = os_pid {
                let ade_inner = ade_spawn.clone();
                let proc_id = pid_spawn.clone();
                let tid = tid_spawn.clone();
                let mid = mid_spawn.clone();
                let _ = ade_inner.store.update_message(&tid, &mid, |m| {
                    m.pid = Some(pid);
                });
                tauri::async_runtime::spawn(async move {
                    ade_inner.set_process_pid(&proc_id, pid).await;
                });
                emit_event(
                    &app_spawn,
                    AdeStreamEvent {
                        thread_id: tid_spawn,
                        round_id: rid_spawn,
                        kind: "process_started".into(),
                        message: None,
                        message_id: Some(mid_spawn),
                        process_id: Some(pid_spawn),
                        pid: Some(pid),
                        delta: None,
                        content: None,
                        thinking: None,
                        activity: None,
                        status: None,
                        worktree: None,
                        error: None,
                    },
                );
            }
        },
        |chunk| match chunk {
            AgentOutputChunk::Text(delta) => {
                accumulated.push_str(&delta);
                emit_event(
                    &app_clone,
                    AdeStreamEvent {
                        thread_id: tid_clone.clone(),
                        round_id: rid_clone.clone(),
                        kind: "delta".into(),
                        message: None,
                        message_id: Some(mid_clone.clone()),
                        process_id: None,
                        pid: None,
                        delta: Some(delta),
                        content: None,
                        thinking: None,
                        activity: None,
                        status: None,
                        worktree: None,
                        error: None,
                    },
                );
            }
            AgentOutputChunk::Thinking(delta) => {
                accumulated_thinking.push_str(&delta);
                emit_event(
                    &app_clone,
                    AdeStreamEvent {
                        thread_id: tid_clone.clone(),
                        round_id: rid_clone.clone(),
                        kind: "thinking".into(),
                        message: None,
                        message_id: Some(mid_clone.clone()),
                        process_id: None,
                        pid: None,
                        delta: Some(delta),
                        content: None,
                        thinking: None,
                        activity: None,
                        status: None,
                        worktree: None,
                        error: None,
                    },
                );
            }
            AgentOutputChunk::Activity(activity) => {
                emit_event(
                    &app_clone,
                    AdeStreamEvent {
                        thread_id: tid_clone.clone(),
                        round_id: rid_clone.clone(),
                        kind: "activity".into(),
                        message: None,
                        message_id: Some(mid_clone.clone()),
                        process_id: None,
                        pid: None,
                        delta: None,
                        content: None,
                        thinking: None,
                        activity: Some(activity),
                        status: None,
                        worktree: None,
                        error: None,
                    },
                );
            }
            AgentOutputChunk::Log(line) => {
                let _ = ade_clone.store.update_message(&tid_clone, &mid_clone, |m| {
                    if m.logs.len() < 40 {
                        m.logs.push(line.clone());
                    }
                });
                emit_event(
                    &app_clone,
                    AdeStreamEvent {
                        thread_id: tid_clone.clone(),
                        round_id: rid_clone.clone(),
                        kind: "log".into(),
                        message: None,
                        message_id: Some(mid_clone.clone()),
                        process_id: None,
                        pid: None,
                        delta: Some(line),
                        content: None,
                        thinking: None,
                        activity: None,
                        status: None,
                        worktree: None,
                        error: None,
                    },
                );
            }
        },
    )
    .await;

    ade_state.unregister_process(&process_id).await;

    let final_wt_meta = active_wt.as_ref().and_then(|(root, path, branch)| {
        worktree::collect_worktree_stats(Some(root), base_ref, path, branch)
    });

    match result {
        Ok(outcome) => {
            let status = if outcome.cancelled {
                AdeMessageStatus::Cancelled
            } else {
                AdeMessageStatus::Completed
            };
            let content = if outcome.full_text.is_empty() {
                accumulated
            } else {
                outcome.full_text
            };
            let final_thinking = if outcome.thinking.trim().is_empty() {
                accumulated_thinking
            } else {
                outcome.thinking
            };
            let thinking_opt = (!final_thinking.trim().is_empty()).then_some(final_thinking);
            let _ = ade_state.store.update_message(&thread_id, &msg_id, |m| {
                m.content = content.clone();
                m.thinking = thinking_opt.clone();
                m.status = status;
                m.activity = None;
                m.worktree = final_wt_meta.clone();
            });
            emit_event(
                &app,
                AdeStreamEvent {
                    thread_id,
                    round_id,
                    kind: "status".into(),
                    message: None,
                    message_id: Some(msg_id),
                    process_id: Some(process_id),
                    pid: None,
                    delta: None,
                    content: Some(content.clone()),
                    thinking: thinking_opt,
                    activity: None,
                    status: Some(status),
                    worktree: final_wt_meta,
                    error: None,
                },
            );
            (member.name, content, outcome.cancelled)
        }
        Err(err) => {
            let thinking_opt =
                (!accumulated_thinking.trim().is_empty()).then_some(accumulated_thinking);
            let content_opt = (!accumulated.is_empty()).then_some(accumulated.clone());
            let _ = ade_state.store.update_message(&thread_id, &msg_id, |m| {
                if !accumulated.is_empty() {
                    m.content = accumulated.clone();
                }
                if thinking_opt.is_some() {
                    m.thinking = thinking_opt.clone();
                }
                m.status = AdeMessageStatus::Error;
                m.activity = None;
                m.error = Some(err.clone());
                m.worktree = final_wt_meta.clone();
            });
            emit_event(
                &app,
                AdeStreamEvent {
                    thread_id,
                    round_id,
                    kind: "status".into(),
                    message: None,
                    message_id: Some(msg_id),
                    process_id: Some(process_id),
                    pid: None,
                    delta: None,
                    content: content_opt,
                    thinking: thinking_opt,
                    activity: None,
                    status: Some(AdeMessageStatus::Error),
                    worktree: final_wt_meta,
                    error: Some(err),
                },
            );
            (member.name, String::new(), false)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn run_round(
    app: AppHandle,
    app_state: AppState,
    ade_state: AdeState,
    copilot_auth: Option<crate::commands::CopilotAuthState>,
    thread: AdeThread,
    round_id: String,
    user_text: String,
    history_before: Vec<AdeMessage>,
    ad_hoc_members: Vec<AdeTeamMember>,
    cancel_rx: watch::Receiver<bool>,
) {
    let base_workspace = thread
        .workspace_dir
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    let mut permanent_members = thread.members.clone();
    if !permanent_members.is_empty() {
        ensure_single_lead(&mut permanent_members);
    }
    let mut effective_roster = permanent_members.clone();
    for temp in &ad_hoc_members {
        if !effective_roster.iter().any(|m| m.id == temp.id) {
            effective_roster.push(temp.clone());
        }
    }

    let use_worktree = thread.worktree_isolation;
    let skip_permissions = thread.skip_permissions;

    if permanent_members.is_empty() {
        // Branch 1: No permanent team / designated Lead exists; run @-mentioned / temp agents directly in parallel.
        let mentioned = parse_mentions(&user_text, &effective_roster);
        let targets: Vec<AdeTeamMember> = if !mentioned.is_empty() {
            let mut list = mentioned;
            for temp in &ad_hoc_members {
                if !list.iter().any(|m| m.id == temp.id) {
                    list.push(temp.clone());
                }
            }
            list
        } else {
            ad_hoc_members.clone()
        };

        let mut handles = Vec::new();
        for member in targets {
            handles.push(tokio::spawn(execute_single_member(
                app.clone(),
                app_state.clone(),
                ade_state.clone(),
                copilot_auth.clone(),
                thread.id.clone(),
                round_id.clone(),
                member,
                effective_roster.clone(),
                base_workspace.clone(),
                thread.git_branch.clone(),
                use_worktree,
                skip_permissions,
                history_before.clone(),
                user_text.clone(),
                None,
                None,
                None,
                Vec::new(),
                cancel_rx.clone(),
            )));
        }
        for h in handles {
            let _ = h.await;
        }
    } else if effective_roster.len() == 1 {
        // Branch 2: Single designated Lead member with no other teammates.
        let _ = execute_single_member(
            app.clone(),
            app_state.clone(),
            ade_state.clone(),
            copilot_auth.clone(),
            thread.id.clone(),
            round_id.clone(),
            effective_roster[0].clone(),
            effective_roster.clone(),
            base_workspace.clone(),
            thread.git_branch.clone(),
            use_worktree,
            skip_permissions,
            history_before,
            user_text,
            None,
            None,
            None,
            Vec::new(),
            cancel_rx.clone(),
        )
        .await;
    } else {
        // Branch 3: Designated Lead exists with teammates — ALWAYS invoke Lead FIRST.
        let lead = select_designated_lead(&permanent_members)
            .unwrap_or_else(|| effective_roster[0].clone());
        let mentioned_teammates =
            collect_mentioned_teammates(&user_text, &effective_roster, &ad_hoc_members, &lead.id);

        let (_, lead_output, lead_cancelled) = execute_single_member(
            app.clone(),
            app_state.clone(),
            ade_state.clone(),
            copilot_auth.clone(),
            thread.id.clone(),
            round_id.clone(),
            lead.clone(),
            effective_roster.clone(),
            base_workspace.clone(),
            thread.git_branch.clone(),
            false,
            skip_permissions,
            history_before.clone(),
            user_text.clone(),
            Some("dispatch"),
            None,
            None,
            mentioned_teammates.clone(),
            cancel_rx.clone(),
        )
        .await;

        if !lead_cancelled && !*cancel_rx.borrow() {
            let assignments = finalize_lead_assignments(
                &lead_output,
                &user_text,
                &lead,
                &effective_roster,
                &mentioned_teammates,
            );
            if !assignments.is_empty() {
                let mut handles = Vec::new();
                for (worker, subtask) in assignments {
                    handles.push(tokio::spawn(execute_single_member(
                        app.clone(),
                        app_state.clone(),
                        ade_state.clone(),
                        copilot_auth.clone(),
                        thread.id.clone(),
                        round_id.clone(),
                        worker,
                        effective_roster.clone(),
                        base_workspace.clone(),
                        thread.git_branch.clone(),
                        use_worktree,
                        skip_permissions,
                        history_before.clone(),
                        subtask.clone(),
                        Some("worker"),
                        Some(subtask),
                        None,
                        Vec::new(),
                        cancel_rx.clone(),
                    )));
                }
                let mut worker_results = Vec::new();
                let mut any_cancelled = false;
                for h in handles {
                    if let Ok((name, out, cancelled)) = h.await {
                        if cancelled {
                            any_cancelled = true;
                        }
                        if !out.trim().is_empty() {
                            worker_results.push((name, out));
                        }
                    }
                }
                if !any_cancelled && !*cancel_rx.borrow() && !worker_results.is_empty() {
                    let _ = execute_single_member(
                        app.clone(),
                        app_state.clone(),
                        ade_state.clone(),
                        copilot_auth.clone(),
                        thread.id.clone(),
                        round_id.clone(),
                        lead,
                        effective_roster.clone(),
                        base_workspace.clone(),
                        thread.git_branch.clone(),
                        false,
                        skip_permissions,
                        history_before,
                        user_text,
                        Some("synthesis"),
                        None,
                        Some(worker_results),
                        Vec::new(),
                        cancel_rx.clone(),
                    )
                    .await;
                }
            }
        }
    }

    ade_state.finish_run(&thread.id).await;
    emit_event(
        &app,
        AdeStreamEvent {
            thread_id: thread.id,
            round_id,
            kind: "round_done".into(),
            message: None,
            message_id: None,
            process_id: None,
            pid: None,
            delta: None,
            content: None,
            thinking: None,
            activity: None,
            status: None,
            worktree: None,
            error: None,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ade::types::AdeProviderOption;

    fn sample_members() -> Vec<AdeTeamMember> {
        vec![
            AdeTeamMember {
                id: "lead-1".into(),
                name: "Claude Code (DeepSeek)".into(),
                app_id: "claude".into(),
                provider_id: "deepseek".into(),
                provider_name: "DeepSeek".into(),
                provider_icon: None,
                is_lead: true,
                is_temp: false,
                agent_md: None,
                persona_id: None,
                workspace_dir: None,
            },
            AdeTeamMember {
                id: "rev-claude".into(),
                name: "Claude Code (Anthropic)".into(),
                app_id: "claude".into(),
                provider_id: "anthropic".into(),
                provider_name: "Anthropic".into(),
                provider_icon: None,
                is_lead: false,
                is_temp: false,
                agent_md: None,
                persona_id: None,
                workspace_dir: None,
            },
            AdeTeamMember {
                id: "coder-1".into(),
                name: "Codex".into(),
                app_id: "codex".into(),
                provider_id: "__active__".into(),
                provider_name: "Active".into(),
                provider_icon: None,
                is_lead: false,
                is_temp: false,
                agent_md: None,
                persona_id: None,
                workspace_dir: None,
            },
            AdeTeamMember {
                id: "rev-1".into(),
                name: "Grok".into(),
                app_id: "grokbuild".into(),
                provider_id: "__active__".into(),
                provider_name: "Active".into(),
                provider_icon: None,
                is_lead: false,
                is_temp: false,
                agent_md: None,
                persona_id: None,
                workspace_dir: None,
            },
        ]
    }

    #[test]
    fn parse_mentions_disambiguates_same_client_different_providers() {
        let members = sample_members();
        let exact = parse_mentions("请 @Claude Code (DeepSeek) 来分析架构", &members);
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].id, "lead-1");

        // Bare @claude matches both Claude instances so they run in parallel processes.
        let both = parse_mentions("@claude check this diff", &members);
        assert_eq!(both.len(), 2);
        assert!(both.iter().any(|m| m.id == "lead-1"));
        assert!(both.iter().any(|m| m.id == "rev-claude"));

        let none = parse_mentions("No mentions here, email test@example.com", &members);
        assert!(none.is_empty());
    }

    #[test]
    fn resolve_inline_temp_mentions_handles_app_and_provider_syntax() {
        let available = vec![
            AdeAvailableApp {
                app_id: "claude".into(),
                display_name: "Claude Code".into(),
                cli_tool: "claude".into(),
                installed: true,
                active_mode: "direct".into(),
                active_provider_id: Some("anthropic".into()),
                providers: vec![
                    AdeProviderOption {
                        id: "__active__".into(),
                        name: "".into(),
                        category: None,
                        icon: None,
                        is_current: true,
                        isolated_supported: true,
                        unavailable_reason: None,
                    },
                    AdeProviderOption {
                        id: "deepseek".into(),
                        name: "DeepSeek".into(),
                        category: None,
                        icon: None,
                        is_current: false,
                        isolated_supported: true,
                        unavailable_reason: None,
                    },
                ],
            },
            AdeAvailableApp {
                app_id: "codex".into(),
                display_name: "Codex".into(),
                cli_tool: "codex".into(),
                installed: true,
                active_mode: "direct".into(),
                active_provider_id: None,
                providers: vec![AdeProviderOption {
                    id: "__active__".into(),
                    name: "".into(),
                    category: None,
                    icon: None,
                    is_current: true,
                    isolated_supported: true,
                    unavailable_reason: None,
                }],
            },
        ];

        let resolved = resolve_inline_temp_mentions(
            "@claude:DeepSeek and @codex review this",
            &[],
            &available,
        );
        assert_eq!(resolved.len(), 2);
        assert!(resolved[0].is_temp);
        assert_eq!(resolved[0].app_id, "claude");
        assert_eq!(resolved[0].provider_id, "deepseek");
        assert_eq!(resolved[1].app_id, "codex");
        assert_eq!(resolved[1].provider_id, "__active__");
    }

    #[test]
    fn resolve_inline_temp_mentions_handles_display_names_and_pasted_order() {
        let available = vec![
            AdeAvailableApp {
                app_id: "agy".into(),
                display_name: "Antigravity".into(),
                cli_tool: "agy".into(),
                installed: true,
                active_mode: "direct".into(),
                active_provider_id: None,
                providers: vec![AdeProviderOption {
                    id: "__active__".into(),
                    name: "".into(),
                    category: None,
                    icon: None,
                    is_current: true,
                    isolated_supported: true,
                    unavailable_reason: None,
                }],
            },
            AdeAvailableApp {
                app_id: "claude".into(),
                display_name: "Claude Code".into(),
                cli_tool: "claude".into(),
                installed: true,
                active_mode: "direct".into(),
                active_provider_id: None,
                providers: vec![
                    AdeProviderOption {
                        id: "__active__".into(),
                        name: "".into(),
                        category: None,
                        icon: None,
                        is_current: true,
                        isolated_supported: true,
                        unavailable_reason: None,
                    },
                    AdeProviderOption {
                        id: "deepseek".into(),
                        name: "DeepSeek".into(),
                        category: None,
                        icon: None,
                        is_current: false,
                        isolated_supported: true,
                        unavailable_reason: None,
                    },
                ],
            },
            AdeAvailableApp {
                app_id: "codex".into(),
                display_name: "Codex".into(),
                cli_tool: "codex".into(),
                installed: true,
                active_mode: "direct".into(),
                active_provider_id: None,
                providers: vec![AdeProviderOption {
                    id: "__active__".into(),
                    name: "".into(),
                    category: None,
                    icon: None,
                    is_current: true,
                    isolated_supported: true,
                    unavailable_reason: None,
                }],
            },
        ];

        let pasted = "@Antigravity 帮我查看当前项目的md文档，并 @Codex 回复pingping";
        let resolved = resolve_inline_temp_mentions(pasted, &[], &available);
        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].app_id, "agy");
        assert_eq!(resolved[0].name, "Antigravity");
        assert_eq!(resolved[1].app_id, "codex");
        assert_eq!(resolved[1].name, "Codex");

        let with_provider =
            resolve_inline_temp_mentions("请 @Claude Code (DeepSeek) 分析", &[], &available);
        assert_eq!(with_provider.len(), 1);
        assert_eq!(with_provider[0].app_id, "claude");
        assert_eq!(with_provider[0].provider_id, "deepseek");

        let bare_display = resolve_inline_temp_mentions("让 @Claude Code 检查", &[], &available);
        assert_eq!(bare_display.len(), 1);
        assert_eq!(bare_display[0].app_id, "claude");
        assert_eq!(bare_display[0].provider_id, "__active__");
    }

    #[test]
    fn ensure_single_lead_maintains_unique_lead() {
        let mut members = sample_members();
        members[0].is_lead = false;
        members[1].is_lead = false;
        ensure_single_lead(&mut members);
        assert!(members[0].is_lead);
        assert_eq!(members.iter().filter(|m| m.is_lead).count(), 1);

        members[0].is_lead = true;
        members[2].is_lead = true;
        ensure_single_lead(&mut members);
        assert!(members[0].is_lead);
        assert!(!members[2].is_lead);
    }

    #[test]
    fn parse_lead_assignments_parses_json_and_safe_fallback_lines() {
        let members = sample_members();
        let json_output = r#"Allocation plan:
```ade-tasks
[
  {"member": "Codex", "task": "Implement the parser"},
  {"member": "Grok", "task": "Review edge cases"}
]
```"#;
        let tasks = parse_lead_assignments(json_output, &members);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].0.id, "coder-1");
        assert_eq!(tasks[0].1, "Implement the parser");
        assert_eq!(tasks[1].0.id, "rev-1");
        assert_eq!(tasks[1].1, "Review edge cases");

        let fallback_output = "Plan:\n- @Codex: add tests\n- @Grok：check security\n";
        let fb_tasks = parse_lead_assignments(fallback_output, &members);
        assert_eq!(fb_tasks.len(), 2);
        assert_eq!(fb_tasks[0].0.id, "coder-1");
        assert_eq!(fb_tasks[0].1, "add tests");
        assert_eq!(fb_tasks[1].0.id, "rev-1");
        assert_eq!(fb_tasks[1].1, "check security");
    }

    #[test]
    fn build_agent_prompt_injects_temporary_agent_md_persona() {
        let mut members = sample_members();
        let plain = build_agent_prompt(
            &members[0],
            &members,
            None,
            &[],
            "Check code",
            None,
            None,
            &[],
        );
        assert!(!plain.contains("Temporary Agent Persona"));

        members[0].agent_md = Some("   \n  ".into());
        let blank = build_agent_prompt(
            &members[0],
            &members,
            None,
            &[],
            "Check code",
            None,
            None,
            &[],
        );
        assert!(!blank.contains("Temporary Agent Persona"));

        members[0].agent_md = Some("# Architect\nPrefer minimal diffs.".into());
        let with_persona = build_agent_prompt(
            &members[0],
            &members,
            None,
            &[],
            "Check code",
            Some("dispatch"),
            None,
            &[],
        );
        assert!(with_persona.contains("Temporary Agent Persona (agent.md"));
        assert!(with_persona.contains("# Architect\nPrefer minimal diffs."));
        assert!(with_persona.contains("Do NOT create or overwrite any local"));
        assert!(with_persona.contains("ade-tasks"));
    }

    #[test]
    fn designated_lead_always_runs_first_and_dispatches_mentioned_teammate() {
        let members = vec![
            AdeTeamMember {
                id: "codex-1".into(),
                name: "Codex".into(),
                app_id: "codex".into(),
                provider_id: "__active__".into(),
                provider_name: "Active".into(),
                provider_icon: None,
                is_lead: false,
                is_temp: false,
                agent_md: None,
                persona_id: None,
                workspace_dir: None,
            },
            AdeTeamMember {
                id: "agy-1".into(),
                name: "Antigravity".into(),
                app_id: "agy".into(),
                provider_id: "__active__".into(),
                provider_name: "Active".into(),
                provider_icon: None,
                is_lead: true,
                is_temp: false,
                agent_md: None,
                persona_id: None,
                workspace_dir: None,
            },
        ];

        // Even though Codex is at index 0, Antigravity (is_lead: true) MUST be chosen as Lead.
        let lead = select_designated_lead(&members).expect("lead must exist");
        assert_eq!(lead.id, "agy-1");
        assert_eq!(lead.app_id, "agy");

        let user_prompt = "帮我查看当前项目的md文档，并 @Codex 回复pingping";
        let mentioned = collect_mentioned_teammates(user_prompt, &members, &[], &lead.id);
        assert_eq!(mentioned.len(), 1);
        assert_eq!(mentioned[0].id, "codex-1");

        // Lead dispatch prompt must explicitly mention Codex and state Lead runs first.
        let dispatch_prompt = build_agent_prompt(
            &lead,
            &members,
            None,
            &[],
            user_prompt,
            Some("dispatch"),
            None,
            &mentioned,
        );
        assert!(dispatch_prompt.contains("ALWAYS invoked FIRST"));
        assert!(dispatch_prompt.contains("Explicitly mentioned teammate(s): Codex (id: codex-1)"));

        // Case 1: Lead emits an ade-tasks JSON block assigning Codex.
        let with_block = r#"I inspected README.md and CONTRIBUTING.md.
```ade-tasks
[{"member": "Codex", "task": "Reply pingping"}]
```"#;
        let parsed =
            finalize_lead_assignments(with_block, user_prompt, &lead, &members, &mentioned);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].0.id, "codex-1");
        assert_eq!(parsed[0].1, "Reply pingping");

        // Case 2: Lead only outputs plain Markdown without ade-tasks — Codex still runs second!
        let plain_md = "Found README.md and CONTRIBUTING.md in the repository root.";
        let fallback =
            finalize_lead_assignments(plain_md, user_prompt, &lead, &members, &mentioned);
        assert_eq!(fallback.len(), 1);
        assert_eq!(fallback[0].0.id, "codex-1");
        assert!(fallback[0].1.contains("Original user request:"));
        assert!(fallback[0].1.contains("Found README.md"));
        assert!(fallback[0].1.contains("@Codex"));
    }
}
