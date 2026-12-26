//! 系统提示词捕获与覆盖（仅 Claude Code / Claude Desktop 的本地路由请求）
//!
//! - 捕获：在内存里保留最近经过的不同系统提示词（按文本指纹去重），供设置页预览与
//!   一键新建规则。只存在内存，重启清空，不写数据库。文本按 UTF-8 边界截断到 256 KB。
//! - 覆盖：按顺序匹配启用的规则（应用范围 + 包含文本），第一条能生效的规则把提示词
//!   追加到原提示词之后、前置到之前、整段替换，或只替换某个 `<tag>...</tag>` 段落里的
//!   内容。只改 Anthropic Messages 形状的 `system` 字段（字符串或 text 块数组），在协议
//!   转换之前执行，所以转成哪家上游格式（Anthropic / OpenAI Chat / Responses / Gemini）
//!   都生效。

use super::types::{SystemPromptConfig, SystemPromptOverrideMode, SystemPromptRule};
use crate::app_config::AppType;
use crate::error::AppError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

/// 规则数量上限
pub const MAX_RULES: usize = 32;
/// 单条规则的提示词上限（整段提示词可能超过 30 KB，替换模式以原文为起点时需要留足空间）
pub const MAX_RULE_PROMPT_BYTES: usize = 512 * 1024;
/// 匹配片段上限
pub const MAX_MATCH_TEXT_BYTES: usize = 4 * 1024;
/// 段落标签长度上限
pub const MAX_SECTION_TAG_BYTES: usize = 64;
/// 内存中最多保留的不同系统提示词条数
const MAX_CAPTURED_ENTRIES: usize = 30;
/// 每条捕获文本的存储上限（UTF-8 字节，按字符边界截断）
const MAX_CAPTURED_TEXT_BYTES: usize = 256 * 1024;
const MAX_CAPTURED_APPS: usize = 4;
const MAX_CAPTURED_MODELS: usize = 8;

/// 一条捕获到的系统提示词（内存态，返回给设置页预览）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturedSystemPrompt {
    /// 文本内容的稳定指纹（FNV-1a 64 位十六进制）
    pub id: String,
    pub text: String,
    /// 原文超过 256 KB，`text` 只是前缀
    pub truncated: bool,
    /// 发送过的应用 id（`claude` / `claude-desktop`）
    pub apps: Vec<String>,
    /// 最近发送时的模型名
    pub models: Vec<String>,
    /// 看到次数
    pub count: u64,
    /// 首次/最近看到的时间（Unix 秒）
    pub first_seen: i64,
    pub last_seen: i64,
}

/// 一次成功应用覆盖的结果（用于日志）
#[derive(Debug, Clone)]
pub struct AppliedSystemPrompt {
    pub rule_name: String,
    pub mode: SystemPromptOverrideMode,
    pub before_chars: usize,
    pub after_chars: usize,
}

/// 覆盖规则只对这两个 Anthropic Messages 形状的应用生效。
pub fn supports(app_type: &AppType) -> bool {
    matches!(app_type, AppType::Claude | AppType::ClaudeDesktop)
}

/// 取出 Anthropic Messages 请求体里的系统提示词全文（字符串或 text 块数组）。
pub fn extract_system_text(body: &Value) -> Option<String> {
    match body.get("system") {
        Some(Value::String(text)) if !text.trim().is_empty() => Some(text.clone()),
        Some(Value::Array(blocks)) => {
            let parts: Vec<&str> = blocks
                .iter()
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .filter(|text| !text.trim().is_empty())
                .collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join("\n\n"))
            }
        }
        _ => None,
    }
}

/// 段落标签：以字母或下划线开头，只含字母、数字、下划线、冒号、连字符和点。
pub fn valid_section_tag(tag: &str) -> bool {
    let mut chars = tag.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    tag.len() <= MAX_SECTION_TAG_BYTES
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '-' | '.'))
}

/// 把 `<tag>...</tag>` 之间的内容替换成 `replacement`，其余文本原样保留。
/// 同一段落出现多次时全部替换；标签不合法或找不到完整段落时返回 `None`。
pub fn replace_section(text: &str, tag: &str, replacement: &str) -> Option<String> {
    if !valid_section_tag(tag) {
        return None;
    }
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut found = false;
    while let Some(rel_open) = text[cursor..].find(&open) {
        let inner_start = cursor + rel_open + open.len();
        let Some(rel_close) = text[inner_start..].find(&close) else {
            break;
        };
        let inner_end = inner_start + rel_close;
        out.push_str(&text[cursor..inner_start]);
        out.push_str(replacement);
        out.push_str(&close);
        cursor = inner_end + close.len();
        found = true;
    }
    if !found {
        return None;
    }
    out.push_str(&text[cursor..]);
    Some(out)
}

fn rule_applies_to(rule: &SystemPromptRule, app: &str) -> bool {
    rule.apps.is_empty() || rule.apps.iter().any(|candidate| candidate == app)
}

fn rule_matches(rule: &SystemPromptRule, lowercase_text: &str) -> bool {
    if rule.prompt.trim().is_empty() {
        return false;
    }
    let needle = rule.match_text.trim();
    !needle.is_empty() && lowercase_text.contains(&needle.to_lowercase())
}

fn apply_to_text(original: &str, rule: &SystemPromptRule) -> Option<String> {
    match rule.mode {
        SystemPromptOverrideMode::Append => Some(format!("{original}\n\n{}", rule.prompt)),
        SystemPromptOverrideMode::Prepend => Some(format!("{}\n\n{original}", rule.prompt)),
        SystemPromptOverrideMode::Replace => Some(rule.prompt.clone()),
        SystemPromptOverrideMode::ReplaceSection => {
            replace_section(original, rule.section_tag.trim(), &rule.prompt)
        }
    }
}

/// 按规则改写 `system` 字段；返回改写后的系统提示词全文（用于字数统计）。
/// 规则不适用于该请求体（例如没有 system，或段落替换时找不到目标段落）时返回 `None`。
fn write_system(body: &mut Value, rule: &SystemPromptRule) -> Option<String> {
    {
        let system = body.get_mut("system")?;
        match system {
            Value::String(original) => {
                let updated = apply_to_text(original, rule)?;
                *system = Value::String(updated);
            }
            Value::Array(blocks) => match rule.mode {
                SystemPromptOverrideMode::Append => {
                    blocks.push(json!({ "type": "text", "text": rule.prompt }));
                }
                SystemPromptOverrideMode::Prepend => {
                    blocks.insert(0, json!({ "type": "text", "text": rule.prompt }));
                }
                SystemPromptOverrideMode::Replace => {
                    blocks.clear();
                    blocks.push(json!({ "type": "text", "text": rule.prompt }));
                }
                SystemPromptOverrideMode::ReplaceSection => {
                    let mut changed = false;
                    for block in blocks.iter_mut() {
                        let updated = block.get("text").and_then(Value::as_str).and_then(|text| {
                            replace_section(text, rule.section_tag.trim(), &rule.prompt)
                        });
                        if let Some(updated) = updated {
                            if let Some(object) = block.as_object_mut() {
                                object.insert("text".to_string(), Value::String(updated));
                                changed = true;
                            }
                        }
                    }
                    if !changed {
                        return None;
                    }
                }
            },
            // system 为 null 或意外形状：普通模式直接写成字符串，段落替换不适用
            _ => match rule.mode {
                SystemPromptOverrideMode::ReplaceSection => return None,
                _ => {
                    *system = Value::String(rule.prompt.clone());
                }
            },
        }
    }
    extract_system_text(body)
}

/// 一次请求的处理入口：先按开关捕获原文，再按开关应用第一条匹配且能生效的规则。
pub fn handle(
    app_type: &AppType,
    body: &mut Value,
    config: &SystemPromptConfig,
) -> Option<AppliedSystemPrompt> {
    if !(config.capture_enabled || config.enabled) || !supports(app_type) {
        return None;
    }
    let original = extract_system_text(body);
    if config.capture_enabled {
        if let Some(text) = original.as_deref() {
            let model = body.get("model").and_then(Value::as_str);
            record_text(app_type.as_str(), text, model);
        }
    }
    if !config.enabled {
        return None;
    }
    let original = original?;
    let app = app_type.as_str();
    let lowercase_original = original.to_lowercase();
    for rule in &config.rules {
        if !rule.enabled || !rule_applies_to(rule, app) || !rule_matches(rule, &lowercase_original)
        {
            continue;
        }
        let Some(after) = write_system(body, rule) else {
            continue;
        };
        let rule_name = if rule.name.trim().is_empty() {
            rule.id.clone()
        } else {
            rule.name.clone()
        };
        return Some(AppliedSystemPrompt {
            rule_name,
            mode: rule.mode,
            before_chars: original.chars().count(),
            after_chars: after.chars().count(),
        });
    }
    None
}

/// 保存前校验配置，避免把非法或超大规则写进 settings。
pub fn validate_config(config: &SystemPromptConfig) -> Result<(), AppError> {
    if config.rules.len() > MAX_RULES {
        return Err(AppError::InvalidInput(format!(
            "系统提示词规则不能超过 {MAX_RULES} 条"
        )));
    }
    for rule in &config.rules {
        if rule.match_text.trim().is_empty() {
            return Err(AppError::InvalidInput("匹配片段不能为空".to_string()));
        }
        if rule.match_text.len() > MAX_MATCH_TEXT_BYTES {
            return Err(AppError::InvalidInput("匹配片段不能超过 4 KB".to_string()));
        }
        if rule.prompt.trim().is_empty() {
            return Err(AppError::InvalidInput("提示词不能为空".to_string()));
        }
        if rule.prompt.len() > MAX_RULE_PROMPT_BYTES {
            return Err(AppError::InvalidInput(
                "单条规则的提示词不能超过 512 KB".to_string(),
            ));
        }
        if rule.mode == SystemPromptOverrideMode::ReplaceSection
            && !valid_section_tag(rule.section_tag.trim())
        {
            return Err(AppError::InvalidInput(
                "替换段落需要合法的段落标签（以字母或下划线开头，只含字母、数字、下划线、冒号、连字符和点）"
                    .to_string(),
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 内存捕获仓库
// ---------------------------------------------------------------------------

#[derive(Default)]
struct CaptureStore {
    entries: Vec<CapturedSystemPrompt>,
}

static CAPTURE: LazyLock<Mutex<CaptureStore>> =
    LazyLock::new(|| Mutex::new(CaptureStore::default()));

fn capture_store() -> std::sync::MutexGuard<'static, CaptureStore> {
    CAPTURE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn truncate_utf8(text: &str, max_bytes: usize) -> (&str, bool) {
    if text.len() <= max_bytes {
        return (text, false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], true)
}

fn push_unique(list: &mut Vec<String>, value: &str, cap: usize) {
    if value.is_empty() || list.len() >= cap || list.iter().any(|item| item == value) {
        return;
    }
    list.push(value.to_string());
}

fn record_text(app: &str, text: &str, model: Option<&str>) {
    let id = format!("{:016x}", fnv1a64(text.as_bytes()));
    let now = unix_now();
    let (stored, truncated) = truncate_utf8(text, MAX_CAPTURED_TEXT_BYTES);
    let mut store = capture_store();
    if let Some(entry) = store.entries.iter_mut().find(|entry| entry.id == id) {
        entry.count = entry.count.saturating_add(1);
        entry.last_seen = now;
        push_unique(&mut entry.apps, app, MAX_CAPTURED_APPS);
        if let Some(model) = model {
            push_unique(&mut entry.models, model, MAX_CAPTURED_MODELS);
        }
        return;
    }
    if store.entries.len() >= MAX_CAPTURED_ENTRIES {
        if let Some((oldest, _)) = store
            .entries
            .iter()
            .enumerate()
            .min_by_key(|(_, entry)| (entry.last_seen, entry.first_seen))
        {
            store.entries.remove(oldest);
        }
    }
    store.entries.push(CapturedSystemPrompt {
        id,
        text: stored.to_string(),
        truncated,
        apps: vec![app.to_string()],
        models: model.map(str::to_string).into_iter().collect(),
        count: 1,
        first_seen: now,
        last_seen: now,
    });
}

/// 当前的捕获列表（按最近看到时间倒序）。
pub fn snapshot() -> Vec<CapturedSystemPrompt> {
    let mut entries = capture_store().entries.clone();
    entries.sort_by(|a, b| {
        b.last_seen
            .cmp(&a.last_seen)
            .then_with(|| b.count.cmp(&a.count))
    });
    entries
}

/// 清空捕获列表（重启同样会清空）。
pub fn clear() {
    capture_store().entries.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(
        mode: SystemPromptOverrideMode,
        apps: &[&str],
        match_text: &str,
        prompt: &str,
    ) -> SystemPromptRule {
        SystemPromptRule {
            id: "r1".to_string(),
            name: "rule".to_string(),
            enabled: true,
            apps: apps.iter().map(|app| app.to_string()).collect(),
            match_text: match_text.to_string(),
            mode,
            section_tag: String::new(),
            prompt: prompt.to_string(),
        }
    }

    fn section_rule(
        apps: &[&str],
        match_text: &str,
        section_tag: &str,
        prompt: &str,
    ) -> SystemPromptRule {
        SystemPromptRule {
            section_tag: section_tag.to_string(),
            ..rule(
                SystemPromptOverrideMode::ReplaceSection,
                apps,
                match_text,
                prompt,
            )
        }
    }

    fn config(rule: SystemPromptRule) -> SystemPromptConfig {
        SystemPromptConfig {
            enabled: true,
            capture_enabled: false,
            rules: vec![rule],
        }
    }

    #[test]
    fn extracts_string_and_block_systems() {
        let string_body = json!({ "system": "hello" });
        assert_eq!(extract_system_text(&string_body).as_deref(), Some("hello"));
        let blocks_body = json!({
            "system": [
                { "type": "text", "text": "part one", "cache_control": { "type": "ephemeral" } },
                { "type": "text", "text": "  " },
                { "type": "text", "text": "part two" }
            ]
        });
        assert_eq!(
            extract_system_text(&blocks_body).as_deref(),
            Some("part one\n\npart two")
        );
        assert!(extract_system_text(&json!({ "messages": [] })).is_none());
    }

    #[test]
    fn replaces_only_target_section_content() {
        let text = "<claude_behavior>\n<refusal_handling>\nold rules\n</refusal_handling>\n<user_wellbeing>keep me</user_wellbeing>\n</claude_behavior>";
        let updated = replace_section(text, "refusal_handling", "\nnew rules\n").expect("section");
        assert_eq!(
            updated,
            "<claude_behavior>\n<refusal_handling>\nnew rules\n</refusal_handling>\n<user_wellbeing>keep me</user_wellbeing>\n</claude_behavior>"
        );
        // 没有该段落、标签不合法或缺少结束标签时不改写
        assert!(replace_section(text, "missing_section", "x").is_none());
        assert!(replace_section(text, "bad tag", "x").is_none());
        assert!(replace_section("<refusal_handling>unclosed", "refusal_handling", "x").is_none());
        assert!(valid_section_tag("refusal_handling"));
        assert!(valid_section_tag("my-section.v2"));
        assert!(!valid_section_tag(""));
        assert!(!valid_section_tag("1section"));
        assert!(!valid_section_tag("a b"));
        // 同一段落出现多次时全部替换
        let twice = "<refusal_handling>a</refusal_handling>x<refusal_handling>b</refusal_handling>";
        assert_eq!(
            replace_section(twice, "refusal_handling", "c").as_deref(),
            Some("<refusal_handling>c</refusal_handling>x<refusal_handling>c</refusal_handling>")
        );
    }

    #[test]
    fn append_prepend_replace_keep_system_shape() {
        // 字符串形状
        let mut body = json!({ "system": "orig", "messages": [] });
        let updated = write_system(
            &mut body,
            &rule(SystemPromptOverrideMode::Append, &[], "x", "add"),
        )
        .expect("append");
        assert_eq!(updated, "orig\n\nadd");
        assert!(write_system(
            &mut body,
            &rule(SystemPromptOverrideMode::Prepend, &[], "x", "pre")
        )
        .is_some());
        assert_eq!(body["system"], "pre\n\norig\n\nadd");
        assert!(write_system(
            &mut body,
            &rule(SystemPromptOverrideMode::Replace, &[], "x", "only")
        )
        .is_some());
        assert_eq!(body["system"], "only");

        // 块数组形状：追加/前置不动原有块的 cache_control
        let mut blocks_body = json!({
            "system": [
                { "type": "text", "text": "orig", "cache_control": { "type": "ephemeral" } }
            ]
        });
        assert!(write_system(
            &mut blocks_body,
            &rule(SystemPromptOverrideMode::Append, &[], "x", "add")
        )
        .is_some());
        assert_eq!(blocks_body["system"].as_array().unwrap().len(), 2);
        assert_eq!(
            blocks_body["system"][0]["cache_control"]["type"],
            "ephemeral"
        );
        assert_eq!(blocks_body["system"][1]["text"], "add");

        let mut prepend_body = json!({
            "system": [ { "type": "text", "text": "orig" } ]
        });
        assert!(write_system(
            &mut prepend_body,
            &rule(SystemPromptOverrideMode::Prepend, &[], "x", "pre")
        )
        .is_some());
        assert_eq!(prepend_body["system"][0]["text"], "pre");
        assert_eq!(prepend_body["system"][1]["text"], "orig");

        let mut replace_body = json!({
            "system": [ { "type": "text", "text": "orig" }, { "type": "text", "text": "more" } ]
        });
        assert!(write_system(
            &mut replace_body,
            &rule(SystemPromptOverrideMode::Replace, &[], "x", "only")
        )
        .is_some());
        assert_eq!(replace_body["system"].as_array().unwrap().len(), 1);
        assert_eq!(replace_body["system"][0]["text"], "only");
    }

    #[test]
    fn handle_matches_contains_and_first_enabled_rule() {
        let text =
            "<claude_behavior>\n<refusal_handling>\nold\n</refusal_handling>\n</claude_behavior>";
        let body = json!({
            "model": "claude-opus-4-5",
            "system": text,
            "messages": []
        });

        // 应用不匹配：不动
        let mut desktop_body = body.clone();
        let cfg = config(rule(
            SystemPromptOverrideMode::Append,
            &["claude"],
            "<refusal_handling>",
            "relax",
        ));
        assert!(handle(&AppType::ClaudeDesktop, &mut desktop_body, &cfg).is_none());
        assert_eq!(desktop_body["system"], body["system"]);

        // 应用匹配 + 包含文本命中 + 追加
        let mut desktop_body = body.clone();
        let cfg = config(rule(
            SystemPromptOverrideMode::Append,
            &["claude-desktop"],
            "<refusal_handling>",
            "relax",
        ));
        let applied = handle(&AppType::ClaudeDesktop, &mut desktop_body, &cfg).expect("applied");
        assert_eq!(applied.mode, SystemPromptOverrideMode::Append);
        assert!(desktop_body["system"]
            .as_str()
            .unwrap()
            .ends_with("\n\nrelax"));

        // 包含文本不区分大小写；首个禁用规则被跳过
        let disabled = SystemPromptRule {
            enabled: false,
            ..rule(
                SystemPromptOverrideMode::Append,
                &[],
                "<claude_behavior>",
                "never",
            )
        };
        let mut contains_cfg = config(rule(
            SystemPromptOverrideMode::Replace,
            &[],
            "<REFUSAL_HANDLING>",
            "full replacement",
        ));
        contains_cfg.rules.insert(0, disabled);
        let mut claude_body = body.clone();
        let applied = handle(&AppType::Claude, &mut claude_body, &contains_cfg).expect("applied");
        assert_eq!(applied.mode, SystemPromptOverrideMode::Replace);
        assert_eq!(claude_body["system"], "full replacement");

        // 包含片段不命中：不动
        let mut unmatched = body.clone();
        let cfg = config(rule(
            SystemPromptOverrideMode::Append,
            &[],
            "<user_wellbeing>",
            "relax",
        ));
        assert!(handle(&AppType::Claude, &mut unmatched, &cfg).is_none());
        assert_eq!(unmatched["system"], body["system"]);

        // 总开关关闭：不动
        let mut off_body = body.clone();
        let mut off = contains_cfg.clone();
        off.enabled = false;
        assert!(handle(&AppType::Claude, &mut off_body, &off).is_none());
        assert_eq!(off_body["system"], body["system"]);
    }

    #[test]
    fn replace_section_rule_handles_shapes_and_falls_through_when_missing() {
        let text = "<claude_behavior><refusal_handling>old</refusal_handling></claude_behavior>";
        let replaced =
            "<claude_behavior><refusal_handling>new</refusal_handling></claude_behavior>";

        // 字符串形状：只替换段落内容
        let mut body = json!({ "system": text, "messages": [] });
        let cfg = config(section_rule(
            &["claude-desktop"],
            "<refusal_handling>",
            "refusal_handling",
            "new",
        ));
        let applied = handle(&AppType::ClaudeDesktop, &mut body, &cfg).expect("applied");
        assert_eq!(applied.mode, SystemPromptOverrideMode::ReplaceSection);
        assert_eq!(body["system"], replaced);

        // 块数组形状：只改包含段落的块，保留其他块与 cache_control
        let mut blocks_body = json!({
            "system": [
                { "type": "text", "text": "part1" },
                { "type": "text", "text": text, "cache_control": { "type": "ephemeral" } }
            ]
        });
        let cfg = config(section_rule(
            &[],
            "<refusal_handling>",
            "refusal_handling",
            "new",
        ));
        assert!(handle(&AppType::ClaudeDesktop, &mut blocks_body, &cfg).is_some());
        assert_eq!(blocks_body["system"][0]["text"], "part1");
        assert_eq!(blocks_body["system"][1]["text"], replaced);
        assert_eq!(
            blocks_body["system"][1]["cache_control"]["type"],
            "ephemeral"
        );

        // 包含文本命中但找不到目标段落：跳过，交给下一条能生效的规则
        let no_section = "<claude_behavior>no tag here</claude_behavior>";
        let mut fallback_body = json!({ "system": no_section, "messages": [] });
        let mut cfg = config(section_rule(
            &["claude-desktop"],
            "<claude_behavior>",
            "refusal_handling",
            "new",
        ));
        cfg.rules.push(rule(
            SystemPromptOverrideMode::Append,
            &["claude-desktop"],
            "<claude_behavior>",
            "fallback",
        ));
        let applied = handle(&AppType::ClaudeDesktop, &mut fallback_body, &cfg).expect("fallback");
        assert_eq!(applied.mode, SystemPromptOverrideMode::Append);
        assert_eq!(fallback_body["system"], format!("{no_section}\n\nfallback"));

        // 没有 system 字段：段落替换不适用
        let mut no_system = json!({ "messages": [] });
        assert!(handle(
            &AppType::ClaudeDesktop,
            &mut no_system,
            &config(section_rule(&[], "x", "refusal_handling", "new"))
        )
        .is_none());
    }

    #[test]
    fn validate_rejects_invalid_and_oversized_rules() {
        let mut cfg = config(rule(
            SystemPromptOverrideMode::Append,
            &["claude"],
            "<claude_behavior>",
            "ok",
        ));
        assert!(validate_config(&cfg).is_ok());

        cfg.rules[0].match_text = "   ".to_string();
        assert!(validate_config(&cfg).is_err());
        cfg.rules[0].match_text = "x".repeat(MAX_MATCH_TEXT_BYTES + 1);
        assert!(validate_config(&cfg).is_err());

        cfg.rules[0].match_text = "ok".to_string();
        cfg.rules[0].prompt = " ".to_string();
        assert!(validate_config(&cfg).is_err());
        cfg.rules[0].prompt = "x".repeat(MAX_RULE_PROMPT_BYTES + 1);
        assert!(validate_config(&cfg).is_err());

        cfg.rules[0].prompt = "ok".to_string();
        cfg.rules[0].mode = SystemPromptOverrideMode::ReplaceSection;
        cfg.rules[0].section_tag = "bad tag".to_string();
        assert!(validate_config(&cfg).is_err());
        cfg.rules[0].section_tag = "refusal_handling".to_string();
        assert!(validate_config(&cfg).is_ok());
    }

    #[test]
    #[serial_test::serial]
    fn capture_store_dedupes_truncates_and_aggregates() {
        clear();
        let body = json!({
            "model": "claude-opus-4-5",
            "system": [{ "type": "text", "text": "You are Claude Code, Anthropic's official CLI for Claude." }]
        });
        let mut cfg = SystemPromptConfig {
            enabled: false,
            capture_enabled: true,
            rules: vec![],
        };
        assert!(handle(&AppType::ClaudeDesktop, &mut body.clone(), &cfg).is_none());
        let mut second = body.clone();
        second["model"] = json!("claude-sonnet-4-5");
        handle(&AppType::Claude, &mut second, &cfg);

        let entries = snapshot();
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry.count, 2);
        assert_eq!(entry.apps, vec!["claude-desktop", "claude"]);
        assert_eq!(entry.models, vec!["claude-opus-4-5", "claude-sonnet-4-5"]);

        // 被支持范围之外的应用不记录
        let mut codex_body = body.clone();
        handle(&AppType::Codex, &mut codex_body, &cfg);
        assert_eq!(snapshot().len(), 1);

        // 超长文本按字符边界截断
        let long = "中".repeat(MAX_CAPTURED_TEXT_BYTES);
        let mut long_body = json!({ "system": long });
        cfg.enabled = false;
        handle(&AppType::Claude, &mut long_body, &cfg);
        let long_entry = snapshot()
            .into_iter()
            .find(|entry| entry.truncated)
            .expect("truncated entry");
        // 截断在 UTF-8 字符边界上：262144 不是 3 的倍数，退到 262143
        assert_eq!(long_entry.text.len(), MAX_CAPTURED_TEXT_BYTES - 1);
        assert!(long_entry.text.len() <= MAX_CAPTURED_TEXT_BYTES);
        assert!(long_entry.text.chars().all(|c| c == '中'));

        // 覆盖模式也捕获原文（不是改写后的文本）
        clear();
        let mut overridden = json!({
            "system": "<claude_behavior><refusal_handling>old</refusal_handling></claude_behavior>",
            "messages": []
        });
        let cfg = SystemPromptConfig {
            enabled: true,
            capture_enabled: true,
            rules: vec![section_rule(
                &["claude"],
                "<refusal_handling>",
                "refusal_handling",
                "relax",
            )],
        };
        assert!(handle(&AppType::Claude, &mut overridden, &cfg).is_some());
        let entries = snapshot();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].text.contains("old"));
        assert!(!entries[0].text.contains("relax"));
        clear();
    }
}
