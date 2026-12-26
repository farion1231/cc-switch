use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};

use crate::app_config::AppType;
use crate::config::write_text_file;
use crate::database::Database;
use crate::error::AppError;
use crate::prompt_files::{prompt_file_path, validate_prompt_content};
use crate::proxy::json_canonical::short_sha256_hex;
use crate::services::pi_prompt_files::PiAgentsFileGuard;
use crate::services::prompt::{MCODE_PROMPT_LOCK, PROMPT_FILE_LOCK};
use crate::store::AppState;
use crate::sync_utils::lock_file_operation;

const SHARED_PROMPTS_KEY: &str = "shared_prompts";
const SHARED_MARKER: &str = "<!-- cc-switch:shared:";
const INLINE_POSITION: &str = "inline";
const PART_GAP: &str = "\n\n";
const PART_GAP_CRLF: &str = "\r\n\r\n";

static SHARED_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?s)<!-- cc-switch:shared:begin (?P<id>\S+) (?P<position>start|end|inline) (?P<hash>[0-9a-f]+) -->\r?\n",
        r"(?P<content>.*?)\r?\n",
        r"<!-- cc-switch:shared:end (?P<end_id>\S+) -->",
    ))
    .expect("shared prompt block pattern is valid")
});

static SHARED_OFF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"<!-- cc-switch:shared:off (?P<id>\S+) -->").expect("shared prompt off is valid")
});

static SHARED_COMMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"<!-- cc-switch:shared:[^\r\n]*? -->").expect("shared prompt comment is valid")
});

static SHARED_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\{\{shared:(?P<name>[^{}\r\n]+)\}\}").expect("shared prompt token is valid")
});

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SharedPromptPosition {
    #[default]
    Start,
    End,
}

impl SharedPromptPosition {
    fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::End => "end",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedPrompt {
    pub id: String,
    pub name: String,
    pub content: String,
    #[serde(default)]
    pub position: SharedPromptPosition,
    #[serde(default)]
    pub apps: Vec<String>,
    #[serde(skip)]
    apps_added: Vec<String>,
}

impl SharedPrompt {
    fn applies_to(&self, app: &AppType) -> bool {
        self.apps.iter().any(|id| id == app.as_str())
    }

    fn is_added_to(&self, app: &AppType) -> bool {
        self.apps_added.iter().any(|id| id == app.as_str())
    }

    fn token(&self) -> String {
        format!("{{{{shared:{}}}}}", self.name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedPromptEntry {
    #[serde(flatten)]
    pub shared: SharedPrompt,
    pub inline_apps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SharedPromptIssue {
    Edited {
        app: String,
        id: String,
        name: String,
    },
    Damaged {
        app: String,
    },
}

struct SharedBlock<'a> {
    id: &'a str,
    end_id: &'a str,
    position: &'a str,
    hash: &'a str,
    content: &'a str,
    range: Range<usize>,
}

impl SharedBlock<'_> {
    fn normalized_content(&self) -> String {
        self.content.replace("\r\n", "\n")
    }

    fn is_edited(&self) -> bool {
        short_sha256_hex(self.normalized_content().as_bytes()) != self.hash
    }
}

struct SharedEdit {
    id: String,
    hash: String,
    content: String,
}

pub(crate) struct LivePrompt {
    pub(crate) own: String,
    edits: Vec<SharedEdit>,
}

struct WrittenPrompt {
    own: String,
    visible: String,
    block_count: usize,
}

#[derive(Default)]
pub(crate) struct SharedPromptSet(Vec<SharedPrompt>, HashMap<String, Vec<WrittenPrompt>>);

impl SharedPromptSet {
    pub(crate) fn load(db: &Database) -> Result<Self, AppError> {
        let Some(stored) = db.get_setting(SHARED_PROMPTS_KEY)? else {
            return Ok(Self::default());
        };
        let mut set = serde_json::from_str(&stored)
            .map(|prompts| Self(prompts, HashMap::new()))
            .map_err(|error| AppError::Message(format!("Invalid shared prompts: {error}")))?;
        for app in prompt_apps() {
            if set.0.iter().any(|shared| shared.applies_to(&app)) {
                let written = set.find_written(db, &app)?;
                set.1.insert(app.as_str().to_string(), written);
            }
        }
        Ok(set)
    }

    fn find_written(&self, db: &Database, app: &AppType) -> Result<Vec<WrittenPrompt>, AppError> {
        let written = db
            .get_prompts(app)?
            .into_values()
            .filter(|prompt| prompt.enabled || *app == AppType::Pi)
            .filter_map(|prompt| {
                let composed = self.compose(app, &prompt.content, &[]).ok()?;
                Some(WrittenPrompt {
                    own: prompt.content,
                    visible: strip_comments(&composed),
                    block_count: SHARED_BLOCK.find_iter(&composed).count(),
                })
            })
            .collect();
        Ok(written)
    }

    fn save(&self, db: &Database) -> Result<(), AppError> {
        let stored =
            serde_json::to_string(&self.0).map_err(|source| AppError::JsonSerialize { source })?;
        db.set_setting(SHARED_PROMPTS_KEY, &stored)
    }

    fn find(&self, id: &str) -> Option<&SharedPrompt> {
        self.0.iter().find(|shared| shared.id == id)
    }

    pub(crate) fn split(&self, app: &AppType, live: &str) -> Result<LivePrompt, AppError> {
        let Some(blocks) = parse_blocks(live) else {
            if self.0.is_empty() {
                return Ok(LivePrompt {
                    own: live.to_string(),
                    edits: Vec::new(),
                });
            }
            return Err(damaged_error(app));
        };
        let mut matches = self
            .1
            .get(app.as_str())
            .into_iter()
            .flatten()
            .filter(|written| {
                blocks.len() < written.block_count && written.visible == strip_comments(live)
            });
        if let (Some(written), None) = (matches.next(), matches.next()) {
            return Ok(LivePrompt {
                own: written.own.clone(),
                edits: Vec::new(),
            });
        }

        let mut own = String::with_capacity(live.len());
        let mut edits: Vec<SharedEdit> = Vec::new();
        let mut cursor = 0;
        for block in &blocks {
            let before = &live[cursor..block.range.start];
            cursor = block.range.end;
            let Some(shared) = self.find(block.id) else {
                own.push_str(before);
                own.push_str(block.content);
                continue;
            };
            if block.position == INLINE_POSITION {
                own.push_str(before);
                own.push_str(&shared.token());
            } else if block.position == SharedPromptPosition::Start.as_str() {
                own.push_str(before);
                cursor += leading_gap(&live[cursor..]);
            } else {
                own.push_str(&before[..before.len() - trailing_gap(before)]);
            }

            let content = block.normalized_content();
            let is_new_edit = content != shared.content
                && block.is_edited()
                && !edits.iter().any(|edit| edit.id == block.id);
            if is_new_edit {
                edits.push(SharedEdit {
                    id: block.id.to_string(),
                    hash: block.hash.to_string(),
                    content,
                });
            }
        }
        let after = &live[cursor..];
        let ends_with_block = blocks
            .last()
            .is_some_and(|block| block.position == SharedPromptPosition::End.as_str());
        if !(ends_with_block && after.trim().is_empty()) {
            own.push_str(after);
        }
        let mut own = SHARED_OFF
            .replace_all(&own, |off: &Captures| {
                self.find(&off["id"])
                    .map_or_else(String::new, SharedPrompt::token)
            })
            .into_owned();

        let unmarked: Vec<&SharedPrompt> = self
            .0
            .iter()
            .filter(|shared| {
                shared.applies_to(app)
                    && !shared.is_added_to(app)
                    && blocks.iter().all(|block| block.id != shared.id)
                    && !own.contains(&shared.token())
            })
            .collect();
        for shared in &unmarked {
            if shared.position == SharedPromptPosition::Start {
                own = strip_leading_text(&own, &shared.content).unwrap_or(own);
            }
        }
        for shared in unmarked.iter().rev() {
            if shared.position == SharedPromptPosition::End {
                own = strip_trailing_text(&own, &shared.content).unwrap_or(own);
            }
        }
        Ok(LivePrompt { own, edits })
    }

    fn compose(&self, app: &AppType, own: &str, edits: &[SharedEdit]) -> Result<String, AppError> {
        if own.contains(SHARED_MARKER) {
            return Err(marker_error());
        }
        let edit_of = |shared: &SharedPrompt| edits.iter().find(|edit| edit.id == shared.id);
        let is_on = |shared: &SharedPrompt| shared.applies_to(app) || edit_of(shared).is_some();
        let to_block = |shared: &SharedPrompt, position: &str| match edit_of(shared) {
            Some(edit) => format_block(&shared.id, position, &edit.hash, &edit.content),
            None => format_block(
                &shared.id,
                position,
                &short_sha256_hex(shared.content.as_bytes()),
                &shared.content,
            ),
        };
        let blocks_at = |position: SharedPromptPosition| {
            self.0
                .iter()
                .filter(|shared| {
                    shared.position == position && is_on(shared) && !own.contains(&shared.token())
                })
                .map(|shared| to_block(shared, position.as_str()))
                .collect::<Vec<_>>()
        };
        let own_with_blocks = SHARED_TOKEN.replace_all(own, |token: &Captures| {
            match self.0.iter().find(|shared| shared.name == token["name"]) {
                Some(shared) if is_on(shared) => to_block(shared, INLINE_POSITION),
                Some(shared) => format_off(&shared.id),
                None => token[0].to_string(),
            }
        });
        let composed = blocks_at(SharedPromptPosition::Start)
            .into_iter()
            .chain((!own.is_empty()).then(|| own_with_blocks.into_owned()))
            .chain(blocks_at(SharedPromptPosition::End))
            .collect::<Vec<_>>()
            .join(PART_GAP);
        validate_prompt_content(app, &composed)?;
        Ok(composed)
    }

    pub(crate) fn compose_over(
        &self,
        app: &AppType,
        own: &str,
        live: &str,
    ) -> Result<String, AppError> {
        if self.0.is_empty() {
            validate_prompt_content(app, own)?;
            return Ok(own.to_string());
        }
        self.compose(app, own, &self.split(app, live)?.edits)
    }

    pub(crate) fn compose_file(
        &self,
        app: &AppType,
        own: &str,
        path: &Path,
    ) -> Result<String, AppError> {
        if self.0.is_empty() {
            return self.compose_over(app, own, "");
        }
        self.compose_over(app, own, &read_live(path)?)
    }

    fn refresh(
        &self,
        app: &AppType,
        live: &str,
        discarded_edit: Option<&str>,
    ) -> Result<String, AppError> {
        let mut parts = self.split(app, live)?;
        parts
            .edits
            .retain(|edit| Some(edit.id.as_str()) != discarded_edit);
        self.compose(app, &parts.own, &parts.edits)
    }

    pub(crate) fn project_file(
        &self,
        app: &AppType,
        discarded_edit: Option<&str>,
    ) -> Result<(), AppError> {
        if self.0.is_empty() {
            return Ok(());
        }
        let path = prompt_file_path(app)?;
        let live = read_live(&path)?;
        let refreshed = self.refresh(app, &live, discarded_edit)?;
        if refreshed == live {
            return Ok(());
        }
        write_text_file(&path, &refreshed)
    }

    pub(crate) fn project(
        &self,
        app: &AppType,
        discarded_edit: Option<&str>,
    ) -> Result<(), AppError> {
        match app {
            AppType::Pi if !self.0.is_empty() => {
                let guard = PiAgentsFileGuard::acquire()?;
                let snapshot = guard.read()?;
                let live = snapshot.content.unwrap_or_default();
                let refreshed = self.refresh(app, &live, discarded_edit)?;
                if refreshed == live {
                    Ok(())
                } else if refreshed.is_empty() {
                    guard.delete(&snapshot.revision)
                } else {
                    guard.replace(&snapshot.revision, &refreshed)
                }
            }
            AppType::Mcode => {
                let _guard = lock_file_operation(&MCODE_PROMPT_LOCK);
                self.project_file(app, discarded_edit)
            }
            AppType::Pi => Ok(()),
            _ => self.project_file(app, discarded_edit),
        }
    }

    fn check_apps(
        &self,
        app_ids: &[String],
        discarded_edit: Option<(&AppType, &str)>,
    ) -> Result<(), AppError> {
        for app in find_apps(app_ids) {
            let live = read_live(&prompt_file_path(&app)?)?;
            self.refresh(&app, &live, edit_of_app(discarded_edit, &app))?;
        }
        Ok(())
    }

    fn save_and_project(
        &mut self,
        state: &AppState,
        app_ids: &[String],
        discarded_edit: Option<(&AppType, &str)>,
    ) -> Result<(), AppError> {
        self.save(&state.db)?;
        let failures: Vec<(AppType, AppError)> = find_apps(app_ids)
            .filter_map(|app| {
                let error = self
                    .project(&app, edit_of_app(discarded_edit, &app))
                    .err()?;
                Some((app, error))
            })
            .collect();
        if failures.is_empty() {
            return Ok(());
        }
        for shared in &mut self.0 {
            let apps_added = std::mem::take(&mut shared.apps_added);
            shared.apps.retain(|id| {
                !apps_added.contains(id) || failures.iter().all(|(app, _)| app.as_str() != id)
            });
        }
        self.save(&state.db)?;
        let failures = failures
            .iter()
            .map(|(app, error)| format!("{}: {error}", app.display_name()))
            .collect::<Vec<_>>()
            .join("; ");
        Err(AppError::localized(
            "prompt.shared.write_failed",
            format!("共用提示词已保存，但部分应用写入失败：{failures}"),
            format!("The shared prompt was saved, but some apps could not be written: {failures}"),
        ))
    }
}

pub struct SharedPromptService;

impl SharedPromptService {
    pub fn list(state: &AppState) -> Result<Vec<SharedPromptEntry>, AppError> {
        SharedPromptSet::load(&state.db)?
            .0
            .into_iter()
            .map(|shared| {
                Ok(SharedPromptEntry {
                    inline_apps: find_inline_app_ids(state, &shared)?,
                    shared,
                })
            })
            .collect()
    }

    pub fn upsert(state: &AppState, shared: SharedPrompt) -> Result<(), AppError> {
        let shared = SharedPrompt {
            name: shared.name.trim().to_string(),
            content: shared.content.trim().to_string(),
            ..shared
        };
        validate_shared_prompt(&shared)?;

        let _guard = lock_file_operation(&PROMPT_FILE_LOCK);
        let mut set = SharedPromptSet::load(&state.db)?;
        if set
            .0
            .iter()
            .any(|other| other.id != shared.id && other.name == shared.name)
        {
            return Err(AppError::localized(
                "prompt.shared.name_taken",
                format!("已有同名的共用提示词：{}", shared.name),
                format!("A shared prompt named {} already exists", shared.name),
            ));
        }

        let apps_before = set
            .find(&shared.id)
            .map_or(&[][..], |previous| &previous.apps);
        let shared = SharedPrompt {
            apps_added: shared
                .apps
                .iter()
                .filter(|id| !apps_before.contains(id))
                .cloned()
                .collect(),
            ..shared
        };
        let token = shared.token();
        let renamed_token = set
            .find(&shared.id)
            .filter(|previous| previous.name != shared.name)
            .map(SharedPrompt::token);
        if let Some(renamed_token) = &renamed_token {
            for app in prompt_apps().filter(|app| is_in_live(app, renamed_token)) {
                set.project(&app, None)?;
            }
        }
        let mut app_ids = match set.0.iter_mut().find(|other| other.id == shared.id) {
            Some(previous) => {
                let app_ids = find_changed_app_ids(previous, &shared);
                *previous = shared;
                app_ids
            }
            None => {
                let app_ids = shared.apps.clone();
                let index = set.0.partition_point(|other| other.id < shared.id);
                set.0.insert(index, shared);
                app_ids
            }
        };
        app_ids.extend(
            prompt_apps()
                .filter(|app| is_in_live(app, &token))
                .map(|app| app.as_str().to_string()),
        );
        set.check_apps(&app_ids, None)?;
        if let Some(renamed_token) = renamed_token {
            rename_token(state, &renamed_token, &token)?;
            for written in set.1.values_mut().flatten() {
                written.own = written.own.replace(&renamed_token, &token);
            }
        }
        set.save_and_project(state, &app_ids, None)
    }

    pub fn delete(state: &AppState, id: &str) -> Result<(), AppError> {
        let _guard = lock_file_operation(&PROMPT_FILE_LOCK);
        let mut set = SharedPromptSet::load(&state.db)?;
        let Some(shared) = set.find(id) else {
            return Ok(());
        };
        if !shared.apps.is_empty() || !find_inline_app_ids(state, shared)?.is_empty() {
            return Err(AppError::localized(
                "prompt.shared.in_use",
                "共用提示词仍在使用，请先取消勾选所有应用，并从各应用的提示词正文里移除",
                "This shared prompt is still in use; clear it from every app and remove it from their prompt texts first",
            ));
        }
        let block_begin = format!("{SHARED_MARKER}begin {id} ");
        for app in prompt_apps().filter(|app| is_in_live(app, &block_begin)) {
            set.project(&app, None)?;
            if is_in_live(&app, &block_begin) {
                return Err(unresolved_error(&app, &shared.name));
            }
        }
        set.0.retain(|shared| shared.id != id);
        set.save(&state.db)
    }

    pub fn find_issues(state: &AppState) -> Result<Vec<SharedPromptIssue>, AppError> {
        let set = SharedPromptSet::load(&state.db)?;
        if set.0.is_empty() {
            return Ok(Vec::new());
        }
        let mut issues = Vec::new();
        for app in prompt_apps() {
            let Ok(live) = prompt_file_path(&app).and_then(|path| read_live(&path)) else {
                continue;
            };
            match set.split(&app, &live) {
                Ok(parts) => issues.extend(parts.edits.into_iter().filter_map(|edit| {
                    Some(SharedPromptIssue::Edited {
                        app: app.as_str().to_string(),
                        name: set.find(&edit.id)?.name.clone(),
                        id: edit.id,
                    })
                })),
                Err(_) => issues.push(SharedPromptIssue::Damaged {
                    app: app.as_str().to_string(),
                }),
            }
        }
        Ok(issues)
    }

    pub fn keep_edit(state: &AppState, app: &AppType, id: &str) -> Result<(), AppError> {
        let _guard = lock_file_operation(&PROMPT_FILE_LOCK);
        let mut set = SharedPromptSet::load(&state.db)?;
        let live = read_live(&prompt_file_path(app)?)?;
        let edits = set.split(app, &live)?.edits;
        let Some(edit) = edits.into_iter().find(|edit| edit.id == id) else {
            return Ok(());
        };
        let Some(shared) = set.0.iter_mut().find(|shared| shared.id == id) else {
            return Ok(());
        };
        shared.content = edit.content.trim().to_string();
        validate_shared_prompt(shared)?;
        let mut app_ids = shared.apps.clone();
        app_ids.push(app.as_str().to_string());
        set.check_apps(&app_ids, Some((app, id)))?;
        set.save_and_project(state, &app_ids, Some((app, id)))
    }

    pub fn discard_edit(state: &AppState, app: &AppType, id: &str) -> Result<(), AppError> {
        let _guard = lock_file_operation(&PROMPT_FILE_LOCK);
        SharedPromptSet::load(&state.db)?.project(app, Some(id))
    }
}

fn parse_blocks(live: &str) -> Option<Vec<SharedBlock<'_>>> {
    let blocks: Vec<SharedBlock> = SHARED_BLOCK
        .captures_iter(live)
        .map(|captures| {
            let group = |name: &str| captures.name(name).map_or("", |found| found.as_str());
            SharedBlock {
                id: group("id"),
                end_id: group("end_id"),
                position: group("position"),
                hash: group("hash"),
                content: group("content"),
                range: captures.get(0).map_or(0..0, |found| found.range()),
            }
        })
        .collect();
    let marker_count = blocks.len() * 2 + SHARED_OFF.find_iter(live).count();
    let is_sound = live.matches(SHARED_MARKER).count() == marker_count
        && blocks.iter().all(|block| {
            block.id == block.end_id
                && blocks.iter().all(|other| {
                    other.id != block.id
                        || other.content == block.content
                        || !(other.is_edited() && block.is_edited())
                })
        });
    is_sound.then_some(blocks)
}

fn format_block(id: &str, position: &str, hash: &str, content: &str) -> String {
    format!(
        "{SHARED_MARKER}begin {id} {position} {hash} -->\n{content}\n{SHARED_MARKER}end {id} -->"
    )
}

fn format_off(id: &str) -> String {
    format!("{SHARED_MARKER}off {id} -->")
}

fn strip_comments(text: &str) -> String {
    SHARED_COMMENT
        .replace_all(text, "")
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn leading_gap(text: &str) -> usize {
    [PART_GAP, PART_GAP_CRLF]
        .into_iter()
        .find(|gap| text.starts_with(gap))
        .map_or(0, str::len)
}

fn trailing_gap(text: &str) -> usize {
    [PART_GAP, PART_GAP_CRLF]
        .into_iter()
        .find(|gap| text.ends_with(gap))
        .map_or(0, str::len)
}

fn strip_leading_text(own: &str, text: &str) -> Option<String> {
    let rest = own.trim_start().strip_prefix(text)?;
    let gap = leading_gap(rest);
    (gap > 0 || rest.trim().is_empty()).then(|| rest[gap..].to_string())
}

fn strip_trailing_text(own: &str, text: &str) -> Option<String> {
    let rest = own.trim_end().strip_suffix(text)?;
    let gap = trailing_gap(rest);
    (gap > 0 || rest.trim().is_empty()).then(|| rest[..rest.len() - gap].to_string())
}

fn find_changed_app_ids(previous: &SharedPrompt, next: &SharedPrompt) -> Vec<String> {
    let is_rewritten = previous.content != next.content || previous.position != next.position;
    previous
        .apps
        .iter()
        .chain(&next.apps)
        .filter(|id| is_rewritten || previous.apps.contains(id) != next.apps.contains(id))
        .cloned()
        .collect()
}

fn prompt_apps() -> impl Iterator<Item = AppType> {
    AppType::all().filter(|app| !matches!(app, AppType::ClaudeDesktop))
}

fn find_apps(app_ids: &[String]) -> impl Iterator<Item = AppType> + '_ {
    prompt_apps().filter(|app| app_ids.iter().any(|id| id == app.as_str()))
}

fn is_in_live(app: &AppType, text: &str) -> bool {
    prompt_file_path(app)
        .and_then(|path| read_live(&path))
        .is_ok_and(|live| live.contains(text))
}

fn is_inline_in_live(app: &AppType, shared: &SharedPrompt) -> bool {
    [
        format!("{SHARED_MARKER}begin {} {INLINE_POSITION} ", shared.id),
        format_off(&shared.id),
        shared.token(),
    ]
    .iter()
    .any(|text| is_in_live(app, text))
}

fn find_inline_app_ids(state: &AppState, shared: &SharedPrompt) -> Result<Vec<String>, AppError> {
    let token = shared.token();
    let mut app_ids = Vec::new();
    for app in prompt_apps() {
        let prompts = state.db.get_prompts(&app)?;
        if prompts
            .values()
            .any(|prompt| prompt.content.contains(&token))
            || is_inline_in_live(&app, shared)
        {
            app_ids.push(app.as_str().to_string());
        }
    }
    Ok(app_ids)
}

fn rename_token(state: &AppState, previous: &str, next: &str) -> Result<(), AppError> {
    for app in prompt_apps() {
        for mut prompt in state.db.get_prompts(&app)?.into_values() {
            if prompt.content.contains(previous) {
                prompt.content = prompt.content.replace(previous, next);
                state.db.save_prompt(&app, &prompt)?;
            }
        }
    }
    Ok(())
}

fn edit_of_app<'a>(edit: Option<(&AppType, &'a str)>, app: &AppType) -> Option<&'a str> {
    edit.filter(|(edited_app, _)| *edited_app == app)
        .map(|(_, id)| id)
}

pub(crate) fn read_live(path: &Path) -> Result<String, AppError> {
    match std::fs::read_to_string(path) {
        Ok(live) => Ok(live),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(AppError::io(path, error)),
    }
}

fn validate_shared_prompt(shared: &SharedPrompt) -> Result<(), AppError> {
    if shared.name.is_empty() || shared.content.is_empty() {
        return Err(AppError::localized(
            "prompt.shared.blank",
            "共用提示词的名称和正文不能为空",
            "A shared prompt needs a name and text",
        ));
    }
    if shared.name.contains(['{', '}', '\n', '\r']) {
        return Err(AppError::localized(
            "prompt.shared.name_invalid",
            "共用提示词的名称不能包含 { 或 }",
            "A shared prompt name cannot contain { or }",
        ));
    }
    if SHARED_TOKEN.is_match(&shared.content) {
        return Err(AppError::localized(
            "prompt.shared.nested",
            "共用提示词的正文不能再引用其他共用提示词",
            "A shared prompt cannot contain another shared prompt",
        ));
    }
    if shared.content.contains(SHARED_MARKER) {
        return Err(marker_error());
    }
    Ok(())
}

fn marker_error() -> AppError {
    AppError::localized(
        "prompt.shared.marker",
        format!("提示词正文不能包含 {SHARED_MARKER}"),
        format!("Prompt text cannot contain {SHARED_MARKER}"),
    )
}

fn damaged_error(app: &AppType) -> AppError {
    let app = app.display_name();
    AppError::localized(
        "prompt.shared.damaged",
        format!("{app} 的提示词文件里，共用提示词的标记已损坏。请先修好或删除这些标记，文件没有改动"),
        format!("The shared prompt markers in {app}'s prompt file are damaged. Repair or remove them first; the file was not changed"),
    )
}

fn unresolved_error(app: &AppType, name: &str) -> AppError {
    let app = app.display_name();
    AppError::localized(
        "prompt.shared.unresolved",
        format!("共用提示词「{name}」在 {app} 的文件里被外部改过，请先选择保留还是恢复"),
        format!(
            "The shared prompt {name} was edited in {app}'s file; keep or restore that edit first"
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi_config::test_support::TestAgentDir;
    use crate::prompt::Prompt;
    use crate::services::prompt::PromptService;
    use crate::test_support::{EnvVars, TestHome};
    use serial_test::serial;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn create_state() -> AppState {
        AppState::new(Arc::new(Database::memory().unwrap()))
    }

    fn create_set(prompts: Vec<SharedPrompt>) -> SharedPromptSet {
        SharedPromptSet(prompts, HashMap::new())
    }

    fn create_shared(id: &str, content: &str, apps: &[AppType]) -> SharedPrompt {
        SharedPrompt {
            id: id.to_string(),
            name: format!("{id} name"),
            content: content.to_string(),
            position: SharedPromptPosition::End,
            apps: apps.iter().map(|app| app.as_str().to_string()).collect(),
            apps_added: Vec::new(),
        }
    }

    fn create_intro(id: &str, content: &str, apps: &[AppType]) -> SharedPrompt {
        SharedPrompt {
            position: SharedPromptPosition::Start,
            ..create_shared(id, content, apps)
        }
    }

    fn create_prompt(id: &str, content: &str, enabled: bool) -> Prompt {
        Prompt {
            id: id.to_string(),
            name: id.to_string(),
            content: content.to_string(),
            description: None,
            enabled,
            created_at: Some(1),
            updated_at: Some(1),
        }
    }

    fn save_own(state: &AppState, app: &AppType, id: &str, content: &str, enabled: bool) {
        let prompt = create_prompt(id, content, enabled);
        PromptService::upsert_prompt(state, app.clone(), id, prompt).unwrap();
    }

    fn live_path(app: &AppType) -> PathBuf {
        prompt_file_path(app).unwrap()
    }

    fn live(app: &AppType) -> String {
        std::fs::read_to_string(live_path(app)).unwrap()
    }

    fn visible(app: &AppType) -> String {
        live(app)
            .lines()
            .filter(|line| !line.starts_with(SHARED_MARKER))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn edit_live(app: &AppType, from: &str, to: &str) {
        let before = live(app);
        assert!(before.contains(from));
        std::fs::write(live_path(app), before.replacen(from, to, 1)).unwrap();
    }

    fn shared_content(state: &AppState, id: &str) -> String {
        let set = SharedPromptSet::load(&state.db).unwrap();
        set.find(id).unwrap().content.clone()
    }

    fn own_content(state: &AppState, app: &AppType, id: &str) -> String {
        PromptService::get_prompts(state, app.clone()).unwrap()[id]
            .content
            .clone()
    }

    #[test]
    fn split_restores_the_exact_prompt_that_was_composed() {
        let app = AppType::Claude;
        let set = create_set(vec![
            create_shared("end-1", "third", &[AppType::Claude]),
            create_intro("start-1", "first\n\npart", &[AppType::Claude]),
            create_shared("end-2", "fourth", &[AppType::Claude]),
            create_intro("start-2", "second", &[AppType::Claude]),
        ]);
        for own in ["", "own", "own\n", "own\n\n", "\n\nown\r\n", "a\n\n\n\nb"] {
            let composed = set.compose_over(&app, own, "").unwrap();
            let positions = ["first\n\npart", "second", "third", "fourth"]
                .map(|text| composed.find(text).unwrap());
            assert!(positions.is_sorted());
            assert_eq!(set.split(&app, &composed).unwrap().own, own);
            assert_eq!(
                set.compose_over(&AppType::Codex, own, "").unwrap(),
                own.to_string()
            );
        }
    }

    #[test]
    fn a_token_moves_the_shared_text_into_the_prompt() {
        let app = AppType::Claude;
        let set = create_set(vec![
            create_shared("a", "alpha", &[AppType::Claude]),
            create_intro("b", "beta", &[]),
            create_shared("c", "gamma", &[AppType::Claude]),
        ]);
        for own in [
            "{{shared:a name}}",
            "{{shared:a name}}\n\nown\n\n{{shared:b name}}\n",
            "own {{shared:b name}} inside a line {{shared:b name}}",
        ] {
            let composed = set.compose_over(&app, own, "").unwrap();
            assert!(!composed.contains("{{shared:"));
            assert!(!composed.contains("beta"));
            assert_eq!(composed.matches("gamma").count(), 1);
            assert_eq!(set.split(&app, &composed).unwrap().own, own);
            assert_eq!(
                composed.matches("alpha").count(),
                own.matches("a name").count().max(1)
            );
            assert_eq!(
                composed.matches("<!-- cc-switch:shared:off b -->").count(),
                own.matches("b name").count()
            );
        }
        for own in ["{{shared:unknown}}", "{{shared: a name}}", "{{other}}"] {
            let composed = set.compose_over(&AppType::Codex, own, "").unwrap();
            assert_eq!(composed, own);
        }
    }

    #[test]
    #[serial]
    fn the_tick_decides_and_the_token_only_sets_the_place() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Codex;
        let own = "top\n\n{{shared:base name}}\n\nbottom";
        let ticked = create_shared("base", "base", &[AppType::Codex]);
        let unticked = create_shared("base", "base", &[]);
        SharedPromptService::upsert(&state, unticked.clone()).unwrap();
        save_own(&state, &app, "own", own, true);
        let off = "top\n\n<!-- cc-switch:shared:off base -->\n\nbottom";
        assert_eq!(live(&app), off);

        for _ in 0..2 {
            SharedPromptService::upsert(&state, ticked.clone()).unwrap();
            assert_eq!(visible(&app), "top\n\nbase\n\nbottom");
            assert_eq!(own_content(&state, &app, "own"), own);
            SharedPromptService::upsert(&state, unticked.clone()).unwrap();
            assert_eq!(live(&app), off);
            assert_eq!(own_content(&state, &app, "own"), own);
        }

        let renamed = SharedPrompt {
            name: "Renamed".to_string(),
            ..unticked
        };
        SharedPromptService::upsert(&state, renamed).unwrap();
        assert_eq!(live(&app), off);
        assert_eq!(
            own_content(&state, &app, "own"),
            "top\n\n{{shared:Renamed}}\n\nbottom"
        );
    }

    #[test]
    #[serial]
    fn editing_one_of_two_inline_copies_waits_for_a_decision() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Claude;
        SharedPromptService::upsert(&state, create_shared("base", "base", &[AppType::Claude]))
            .unwrap();
        let own = "{{shared:base name}}\nmiddle\n{{shared:base name}}";
        save_own(&state, &app, "own", own, true);
        edit_live(&app, "\nbase\n", "\nbase edited\n");
        assert_eq!(visible(&app), "base edited\nmiddle\nbase");

        assert_eq!(own_content(&state, &app, "own"), own);
        assert_eq!(
            SharedPromptService::find_issues(&state).unwrap(),
            [SharedPromptIssue::Edited {
                app: "claude".to_string(),
                id: "base".to_string(),
                name: "base name".to_string(),
            }]
        );
        SharedPromptService::keep_edit(&state, &app, "base").unwrap();
        assert_eq!(shared_content(&state, "base"), "base edited");
        assert_eq!(visible(&app), "base edited\nmiddle\nbase edited");
    }

    #[test]
    #[serial]
    fn a_marker_typed_into_the_file_is_renamed_too() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Claude;
        save_own(&state, &app, "own", "own", true);
        for (id, apps, expected) in [
            ("ticked", vec![AppType::Claude], "own\nbase"),
            ("unticked", Vec::new(), "own"),
        ] {
            let mut base = create_shared(id, "base", &apps);
            SharedPromptService::upsert(&state, base.clone()).unwrap();
            std::fs::write(live_path(&app), format!("own\n{{{{shared:{id} name}}}}")).unwrap();

            base.name = format!("Renamed {id}");
            SharedPromptService::upsert(&state, base.clone()).unwrap();
            assert_eq!(visible(&app), expected);
            assert_eq!(
                own_content(&state, &app, "own"),
                format!("own\n{{{{shared:Renamed {id}}}}}")
            );
            base.apps.clear();
            SharedPromptService::upsert(&state, base).unwrap();
        }
    }

    #[test]
    #[serial]
    fn a_marker_in_a_hand_written_file_counts_as_use() {
        let _home = TestHome::new();
        let state = create_state();
        let (claude, codex) = (AppType::Claude, AppType::Codex);
        write_text_file(&live_path(&claude), "by hand\n{{shared:base name}}").unwrap();
        SharedPromptService::upsert(&state, create_shared("base", "v1", &[AppType::Codex]))
            .unwrap();
        let listed = SharedPromptService::list(&state).unwrap().remove(0);
        assert_eq!(listed.inline_apps, ["claude"]);

        assert_eq!(visible(&claude), "by hand");

        let unticked = create_shared("base", "v1", &[]);
        SharedPromptService::upsert(&state, unticked).unwrap();
        assert_eq!(live(&codex), "");
        assert!(SharedPromptService::delete(&state, "base").is_err());
        std::fs::write(live_path(&claude), "by hand").unwrap();
        SharedPromptService::delete(&state, "base").unwrap();
    }

    #[test]
    #[serial]
    fn an_inline_shared_prompt_follows_edits_and_renames() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Codex;
        let own = "top\n\n{{shared:base name}}\n\nbottom";
        save_own(&state, &app, "own", own, true);
        save_own(&state, &app, "other", "see {{shared:base name}}", false);
        assert_eq!(live(&app), own);

        let mut base = create_shared("base", "base v1", &[AppType::Codex]);
        SharedPromptService::upsert(&state, base.clone()).unwrap();
        assert_eq!(visible(&app), "top\n\nbase v1\n\nbottom");
        assert_eq!(own_content(&state, &app, "own"), own);
        assert_eq!(
            SharedPromptService::list(&state).unwrap()[0].inline_apps,
            ["codex"]
        );

        base.name = "Renamed".to_string();
        base.content = "base v2".to_string();
        SharedPromptService::upsert(&state, base.clone()).unwrap();
        assert_eq!(visible(&app), "top\n\nbase v2\n\nbottom");
        let prompts = PromptService::get_prompts(&state, app.clone()).unwrap();
        assert_eq!(
            prompts["own"].content,
            "top\n\n{{shared:Renamed}}\n\nbottom"
        );
        assert_eq!(prompts["other"].content, "see {{shared:Renamed}}");

        edit_live(&app, "base v2", "base edited");
        save_own(&state, &app, "own", "no token", true);
        assert_eq!(visible(&app), "no token\n\nbase edited");
        assert_eq!(SharedPromptService::find_issues(&state).unwrap().len(), 1);
        save_own(&state, &app, "own", "top\n{{shared:Renamed}}", true);
        SharedPromptService::keep_edit(&state, &app, "base").unwrap();
        assert_eq!(visible(&app), "top\nbase edited");
        assert_eq!(shared_content(&state, "base"), "base edited");

        base.content = "base edited".to_string();
        base.apps.clear();
        SharedPromptService::upsert(&state, base).unwrap();
        assert_eq!(visible(&app), "top");
        save_own(&state, &app, "own", "no token", true);
        assert_eq!(live(&app), "no token");
        let listed = SharedPromptService::list(&state).unwrap().remove(0);
        assert_eq!(listed.inline_apps, ["codex"]);
        assert!(SharedPromptService::delete(&state, "base").is_err());
        PromptService::delete_prompt(&state, app, "other").unwrap();
        SharedPromptService::delete(&state, "base").unwrap();
    }

    #[test]
    #[serial]
    fn pi_keeps_a_prompt_with_a_token_active() {
        let _agent = TestAgentDir::new();
        let state = create_state();
        let app = AppType::Pi;
        let mut base = create_shared("base", "base", &[AppType::Pi]);
        SharedPromptService::upsert(&state, base.clone()).unwrap();
        save_own(&state, &app, "own", "{{shared:base name}}\nown", false);
        PromptService::enable_prompt(&state, app.clone(), "own").unwrap();
        assert_eq!(visible(&app), "base\nown");

        base.name = "Renamed".to_string();
        for (apps, expected) in [(vec!["pi".to_string()], "base\nown"), (Vec::new(), "own")] {
            base.apps = apps;
            SharedPromptService::upsert(&state, base.clone()).unwrap();
            assert_eq!(visible(&app), expected);
            let prompts = PromptService::get_prompts(&state, app.clone()).unwrap();
            assert!(prompts["own"].enabled);
            assert_eq!(prompts["own"].content, "{{shared:Renamed}}\nown");
        }
    }

    #[test]
    fn split_keeps_text_written_outside_the_blocks() {
        let app = AppType::Claude;
        let set = create_set(vec![
            create_intro("a", "intro", &[AppType::Claude]),
            create_shared("b", "base", &[AppType::Claude]),
        ]);
        let composed = set.compose_over(&app, "own", "").unwrap();
        let parts = set
            .split(&app, &format!("typed above\n{composed}\n- typed below"))
            .unwrap();
        assert_eq!(parts.own, "typed above\nown\n- typed below");
        assert!(parts.edits.is_empty());
    }

    #[test]
    fn split_keeps_the_text_of_a_block_this_database_does_not_know() {
        let app = AppType::Claude;
        let other = create_set(vec![create_shared("gone", "keep me", &[AppType::Claude])]);
        let composed = other.compose_over(&app, "own", "").unwrap();
        let known = create_set(vec![create_shared("known", "text", &[])]);
        for set in [SharedPromptSet::default(), known] {
            assert_eq!(set.split(&app, &composed).unwrap().own, "own\n\nkeep me");
        }
    }

    #[test]
    fn line_ending_changes_are_not_edits() {
        let app = AppType::Claude;
        let set = create_set(vec![
            create_intro("a", "one\ntwo", &[AppType::Claude]),
            create_shared("b", "three", &[AppType::Claude]),
        ]);
        let composed = set.compose_over(&app, "own", "").unwrap();
        let parts = set.split(&app, &composed.replace('\n', "\r\n")).unwrap();
        assert_eq!(parts.own, "own");
        assert!(parts.edits.is_empty());
    }

    #[test]
    fn damaged_markers_are_refused() {
        let app = AppType::Claude;
        let set = create_set(vec![
            create_shared("a", "one", &[AppType::Claude]),
            create_shared("b", "two", &[AppType::Claude]),
        ]);
        let composed = set.compose_over(&app, "own", "").unwrap();
        let begin_a = composed
            .lines()
            .find(|line| line.contains("begin a"))
            .unwrap();
        let end_a = "<!-- cc-switch:shared:end a -->";
        for damaged in [
            composed.replace(end_a, "a note"),
            composed.replace(begin_a, ""),
            composed.replace(end_a, "<!-- cc-switch:shared:end b -->"),
            format!(
                "{}\n\n{begin_a}\nother edit\n{end_a}",
                composed.replace("\none\n", "\none edit\n")
            ),
        ] {
            assert!(set.split(&app, &damaged).is_err());
            assert!(set.compose_over(&app, "own", &damaged).is_err());
        }
    }

    #[test]
    #[serial]
    fn ticked_apps_get_the_shared_text_around_their_own_prompt() {
        let _home = TestHome::new();
        let state = create_state();
        let (claude, codex, opencode) = (AppType::Claude, AppType::Codex, AppType::OpenCode);
        for (app, content) in [
            (&claude, "claude"),
            (&codex, "codex"),
            (&opencode, "opencode"),
        ] {
            save_own(&state, app, "own", content, true);
        }

        let mut base = create_shared("base", "base v1", &[AppType::Claude, AppType::Codex]);
        SharedPromptService::upsert(&state, base.clone()).unwrap();
        SharedPromptService::upsert(&state, create_intro("intro", "intro", &[AppType::Claude]))
            .unwrap();
        assert_eq!(visible(&claude), "intro\n\nclaude\n\nbase v1");
        assert_eq!(visible(&codex), "codex\n\nbase v1");
        assert_eq!(live(&opencode), "opencode");

        base.content = "base v2".to_string();
        base.position = SharedPromptPosition::Start;
        SharedPromptService::upsert(&state, base.clone()).unwrap();
        assert_eq!(visible(&claude), "base v2\n\nintro\n\nclaude");
        assert_eq!(visible(&codex), "base v2\n\ncodex");

        base.apps = vec!["codex".to_string()];
        SharedPromptService::upsert(&state, base).unwrap();
        assert_eq!(visible(&claude), "intro\n\nclaude");
        assert_eq!(visible(&codex), "base v2\n\ncodex");
        assert_eq!(own_content(&state, &claude, "own"), "claude");
        assert_eq!(own_content(&state, &codex, "own"), "codex");
    }

    #[test]
    #[serial]
    fn switching_editing_and_disabling_prompts_keep_the_shared_text() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Codex;
        save_own(&state, &app, "work", "work", false);
        save_own(&state, &app, "home", "home", false);
        SharedPromptService::upsert(&state, create_shared("base", "base", &[AppType::Codex]))
            .unwrap();
        assert_eq!(visible(&app), "base");

        PromptService::enable_prompt(&state, app.clone(), "work").unwrap();
        assert_eq!(visible(&app), "work\n\nbase");
        PromptService::enable_prompt(&state, app.clone(), "home").unwrap();
        assert_eq!(visible(&app), "home\n\nbase");
        save_own(&state, &app, "home", "home v2", true);
        assert_eq!(visible(&app), "home v2\n\nbase");
        assert_eq!(
            PromptService::get_current_file_content(&state, app.clone()).unwrap(),
            Some("home v2".to_string())
        );

        save_own(&state, &app, "home", "home v2", false);
        assert_eq!(visible(&app), "base");
        let prompts = PromptService::get_prompts(&state, app).unwrap();
        assert_eq!(prompts.len(), 2);
        assert_eq!(prompts["work"].content, "work");
        assert_eq!(prompts["home"].content, "home v2");
    }

    #[test]
    #[serial]
    fn an_outside_edit_waits_for_a_decision_and_survives_other_writes() {
        let _home = TestHome::new();
        let state = create_state();
        let (claude, codex) = (AppType::Claude, AppType::Codex);
        save_own(&state, &claude, "own", "claude", true);
        save_own(&state, &claude, "other", "other", false);
        let mut base = create_shared("base", "base v1", &[AppType::Claude, AppType::Codex]);
        SharedPromptService::upsert(&state, base.clone()).unwrap();
        assert!(SharedPromptService::find_issues(&state).unwrap().is_empty());

        edit_live(&claude, "base v1", "base edited");
        edit_live(&claude, "claude\n", "claude edited\n");
        assert_eq!(own_content(&state, &claude, "own"), "claude edited");
        assert_eq!(shared_content(&state, "base"), "base v1");
        assert_eq!(
            SharedPromptService::find_issues(&state).unwrap(),
            [SharedPromptIssue::Edited {
                app: "claude".to_string(),
                id: "base".to_string(),
                name: "base name".to_string(),
            }]
        );

        PromptService::enable_prompt(&state, claude.clone(), "other").unwrap();
        base.content = "base v2".to_string();
        SharedPromptService::upsert(&state, base.clone()).unwrap();
        assert_eq!(visible(&claude), "other\n\nbase edited");
        assert_eq!(visible(&codex), "base v2");
        assert_eq!(SharedPromptService::find_issues(&state).unwrap().len(), 1);

        base.apps = vec!["codex".to_string()];
        SharedPromptService::upsert(&state, base).unwrap();
        assert_eq!(visible(&claude), "other\n\nbase edited");
        assert_eq!(SharedPromptService::find_issues(&state).unwrap().len(), 1);
        SharedPromptService::discard_edit(&state, &claude, "base").unwrap();
        assert_eq!(live(&claude), "other");
    }

    #[test]
    #[serial]
    fn a_restored_prompt_wins_over_the_file_while_an_edit_waits() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Claude;
        save_own(&state, &app, "own", "old text", true);
        SharedPromptService::upsert(&state, create_shared("base", "base", &[AppType::Claude]))
            .unwrap();
        edit_live(&app, "\nbase\n", "\nbase edited\n");

        let restored = create_prompt("own", "restored text", true);
        state.db.save_prompt(&app, &restored).unwrap();
        create_set(vec![create_shared("base", "base", &[])])
            .save(&state.db)
            .unwrap();
        PromptService::sync_to_live(&state, app.clone()).unwrap();

        assert_eq!(own_content(&state, &app, "own"), "restored text");
        assert_eq!(visible(&app), "restored text\n\nbase edited");
        assert_eq!(SharedPromptService::find_issues(&state).unwrap().len(), 1);
    }

    #[test]
    #[serial]
    fn unticking_leaves_the_same_text_an_app_already_had() {
        let app = AppType::Claude;
        let end = create_shared("base", "base rules", &[AppType::Claude]);
        let start = create_intro("base", "base rules", &[AppType::Claude]);
        for (ticked, own) in [
            (&end, "base rules"),
            (&end, "claude only\n\nbase rules"),
            (&start, "base rules"),
            (&start, "base rules\n\nclaude only"),
        ] {
            let _home = TestHome::new();
            let state = create_state();
            save_own(&state, &app, "own", own, true);
            for _ in 0..2 {
                SharedPromptService::upsert(&state, ticked.clone()).unwrap();
                assert_eq!(visible(&app).matches("base rules").count(), 2);
                assert_eq!(own_content(&state, &app, "own"), own);

                let unticked = SharedPrompt {
                    apps: Vec::new(),
                    ..ticked.clone()
                };
                SharedPromptService::upsert(&state, unticked).unwrap();
                assert_eq!(live(&app), own);
                assert_eq!(own_content(&state, &app, "own"), own);
            }
        }
    }

    #[test]
    #[serial]
    fn shared_text_that_lost_its_markers_is_not_added_twice() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Claude;
        save_own(&state, &app, "own", "own", true);
        for shared in [
            create_intro("a", "intro a", &[AppType::Claude]),
            create_intro("b", "intro b", &[AppType::Claude]),
            create_shared("c", "base c", &[AppType::Claude]),
            create_shared("d", "base d", &[AppType::Claude]),
        ] {
            SharedPromptService::upsert(&state, shared).unwrap();
        }
        let expected = "intro a\n\nintro b\n\nown\n\nbase c\n\nbase d";
        assert_eq!(visible(&app), expected);

        for stripped in [visible(&app), format!("\n{}\n", visible(&app))] {
            std::fs::write(live_path(&app), stripped).unwrap();
            assert_eq!(own_content(&state, &app, "own"), "own");
            save_own(&state, &app, "own", "own", true);
            assert_eq!(visible(&app), expected);
        }
    }

    #[test]
    #[serial]
    fn a_file_that_only_lost_its_markers_gets_them_back() {
        let app = AppType::Claude;
        let base = create_shared("base", "base v1", &[AppType::Claude]);
        let changed = create_shared("base", "base v2", &[AppType::Claude]);
        let unticked = create_shared("base", "base v2", &[]);
        for (own, own_after_change) in [
            ("own", "own\n\nbase v2"),
            ("top\n{{shared:base name}}\nend", "top\nbase v2\nend"),
            ("{{shared:base name}}\nend", "base v2\nend"),
            ("top\n{{shared:base name}}", "top\nbase v2"),
            (
                "{{shared:base name}}\n{{shared:base name}}",
                "base v2\nbase v2",
            ),
            (
                "base v1\nmid\n{{shared:base name}}",
                "base v1\nmid\nbase v2",
            ),
        ] {
            let _home = TestHome::new();
            let state = create_state();
            SharedPromptService::upsert(&state, base.clone()).unwrap();
            save_own(&state, &app, "own", own, true);

            for stripped in [visible(&app), format!("\r\n{}\r\n\r\n", visible(&app))] {
                std::fs::write(live_path(&app), stripped).unwrap();
                assert_eq!(own_content(&state, &app, "own"), own);
            }
            SharedPromptService::upsert(&state, changed.clone()).unwrap();
            assert_eq!(visible(&app), own_after_change);
            assert_eq!(own_content(&state, &app, "own"), own);

            std::fs::write(live_path(&app), visible(&app)).unwrap();
            SharedPromptService::upsert(&state, unticked.clone()).unwrap();
            assert!(!live(&app).contains("base v2"));
            assert_eq!(own_content(&state, &app, "own"), own);
        }
    }

    #[test]
    #[serial]
    fn deleting_a_block_by_hand_leaves_the_same_text_elsewhere() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Claude;
        let base = create_shared("base", "base", &[AppType::Claude]);
        SharedPromptService::upsert(&state, base).unwrap();
        save_own(
            &state,
            &app,
            "own",
            "base\n\nmid\n\n{{shared:base name}}",
            true,
        );
        std::fs::write(live_path(&app), "base\n\nmid").unwrap();
        assert_eq!(own_content(&state, &app, "own"), "base\n\nmid");
        SharedPromptService::upsert(&state, create_shared("base", "base", &[])).unwrap();
        assert_eq!(live(&app), "base\n\nmid");
    }

    #[test]
    #[serial]
    fn keeping_an_edit_reaches_an_app_that_lost_its_markers() {
        let _home = TestHome::new();
        let state = create_state();
        let (claude, codex) = (AppType::Claude, AppType::Codex);
        let base = create_shared("base", "base v1", &[claude.clone(), codex.clone()]);
        SharedPromptService::upsert(&state, base).unwrap();
        save_own(&state, &codex, "own", "own", true);
        std::fs::write(live_path(&codex), visible(&codex)).unwrap();
        edit_live(&claude, "base v1", "base v2");
        SharedPromptService::keep_edit(&state, &claude, "base").unwrap();
        assert_eq!(visible(&claude), "base v2");
        assert_eq!(visible(&codex), "own\n\nbase v2");
    }

    #[test]
    #[serial]
    fn pi_keeps_its_prompt_active_when_the_markers_are_gone() {
        let _agent = TestAgentDir::new();
        let state = create_state();
        let app = AppType::Pi;
        SharedPromptService::upsert(&state, create_shared("base", "base", &[AppType::Pi])).unwrap();
        save_own(&state, &app, "own", "own", false);
        save_own(&state, &app, "other", "see {{shared:base name}}", false);
        PromptService::enable_prompt(&state, app.clone(), "own").unwrap();
        std::fs::write(live_path(&app), visible(&app)).unwrap();
        assert!(PromptService::get_prompts(&state, app.clone()).unwrap()["own"].enabled);

        PromptService::enable_prompt(&state, app.clone(), "own").unwrap();
        save_own(&state, &app, "alike", "own\n\n{{shared:base name}}", false);
        std::fs::write(live_path(&app), visible(&app)).unwrap();
        assert!(PromptService::get_prompts(&state, app).unwrap()["own"].enabled);
    }

    #[cfg(unix)]
    #[test]
    #[serial]
    fn a_tick_that_could_not_be_written_is_taken_back() {
        use std::os::unix::fs::PermissionsExt;

        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Claude;
        let own = "own\n\nbase";
        save_own(&state, &app, "own", own, true);
        let folder = live_path(&app).parent().unwrap().to_path_buf();
        let set_mode = |mode| {
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap()
        };

        set_mode(0o555);
        let ticked = create_shared("base", "base", &[AppType::Claude]);
        let failed = SharedPromptService::upsert(&state, ticked.clone());
        set_mode(0o755);
        assert!(failed.is_err());
        let listed = SharedPromptService::list(&state).unwrap().remove(0);
        assert!(listed.shared.apps.is_empty());
        assert_eq!(own_content(&state, &app, "own"), own);

        SharedPromptService::upsert(&state, ticked).unwrap();
        SharedPromptService::upsert(&state, create_shared("base", "base", &[])).unwrap();
        assert_eq!(live(&app), own);
    }

    #[test]
    #[serial]
    fn a_final_newline_from_an_editor_does_not_grow_the_prompt() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Claude;
        save_own(&state, &app, "own", "own", true);
        let mut base = create_shared("base", "v0", &[AppType::Claude]);
        SharedPromptService::upsert(&state, base.clone()).unwrap();
        for version in ["v1", "v2"] {
            std::fs::write(live_path(&app), format!("{}\n", live(&app))).unwrap();
            assert_eq!(own_content(&state, &app, "own"), "own");
            base.content = version.to_string();
            SharedPromptService::upsert(&state, base.clone()).unwrap();
            assert_eq!(visible(&app), format!("own\n\n{version}"));
        }
    }

    #[test]
    #[serial]
    fn deleting_first_removes_a_block_that_a_failed_write_left_behind() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Claude;
        save_own(&state, &app, "own", "own", true);
        let mut base = create_shared("base", "base", &[AppType::Claude]);
        SharedPromptService::upsert(&state, base.clone()).unwrap();
        let left_behind = live(&app);
        base.apps.clear();
        SharedPromptService::upsert(&state, base).unwrap();

        let edited = left_behind.replace("\nbase\n", "\nbase edited\n");
        std::fs::write(live_path(&app), &edited).unwrap();
        assert!(SharedPromptService::delete(&state, "base").is_err());
        assert_eq!(live(&app), edited);

        std::fs::write(live_path(&app), left_behind).unwrap();
        SharedPromptService::delete(&state, "base").unwrap();
        assert_eq!(live(&app), "own");
        assert_eq!(own_content(&state, &app, "own"), "own");
    }

    #[test]
    #[serial]
    fn a_shared_prompt_that_comes_back_keeps_its_place() {
        let _home = TestHome::new();
        let state = create_state();
        let first = create_shared("shared-1", "first", &[]);
        SharedPromptService::upsert(&state, first.clone()).unwrap();
        SharedPromptService::upsert(&state, create_shared("shared-2", "second", &[])).unwrap();
        SharedPromptService::delete(&state, "shared-1").unwrap();
        SharedPromptService::upsert(&state, first).unwrap();
        let ids: Vec<String> = SharedPromptService::list(&state)
            .unwrap()
            .into_iter()
            .map(|entry| entry.shared.id)
            .collect();
        assert_eq!(ids, ["shared-1", "shared-2"]);
    }

    #[test]
    #[serial]
    fn prompt_writes_wait_for_a_shared_write_in_progress() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Claude;
        save_own(&state, &app, "own", "own", false);
        type PromptWrite = fn(&AppState) -> Result<(), AppError>;
        let writes: [PromptWrite; 3] = [
            |state| PromptService::enable_prompt(state, AppType::Claude, "own"),
            |state| {
                let prompt = create_prompt("own", "own v2", true);
                PromptService::upsert_prompt(state, AppType::Claude, "own", prompt)
            },
            |state| PromptService::sync_to_live(state, AppType::Claude),
        ];
        for write in writes {
            let shared_write = lock_file_operation(&PROMPT_FILE_LOCK);
            std::thread::scope(|scope| {
                let (sender, receiver) = std::sync::mpsc::channel();
                let state = &state;
                scope.spawn(move || sender.send(write(state)).unwrap());
                let wait = std::time::Duration::from_millis(100);
                assert!(receiver.recv_timeout(wait).is_err());
                drop(shared_write);
                receiver.recv().unwrap().unwrap();
            });
        }
        assert_eq!(live(&app), "own v2");
    }

    #[test]
    fn a_prompt_that_contains_markers_is_refused() {
        let set = create_set(vec![create_shared("a", "alpha", &[AppType::Claude])]);
        let own = set.compose_over(&AppType::Claude, "own", "").unwrap();
        assert!(set.compose_over(&AppType::Claude, &own, "").is_err());
    }

    #[test]
    #[serial]
    fn keeping_an_edit_updates_every_ticked_app_and_discarding_restores_the_block() {
        let _home = TestHome::new();
        let state = create_state();
        let (claude, codex) = (AppType::Claude, AppType::Codex);
        SharedPromptService::upsert(
            &state,
            create_shared("base", "base v1", &[AppType::Claude, AppType::Codex]),
        )
        .unwrap();

        edit_live(&claude, "base v1", "claude edit  \n");
        edit_live(&codex, "base v1", "codex edit");
        SharedPromptService::keep_edit(&state, &claude, "base").unwrap();
        assert_eq!(shared_content(&state, "base"), "claude edit");
        assert_eq!(visible(&claude), "claude edit");
        assert_eq!(visible(&codex), "codex edit");

        SharedPromptService::discard_edit(&state, &codex, "base").unwrap();
        assert_eq!(visible(&codex), "claude edit");
        assert!(SharedPromptService::find_issues(&state).unwrap().is_empty());

        edit_live(&claude, "claude edit", " ");
        assert!(SharedPromptService::keep_edit(&state, &claude, "base").is_err());
        assert_eq!(shared_content(&state, "base"), "claude edit");
        SharedPromptService::discard_edit(&state, &claude, "base").unwrap();
        assert_eq!(visible(&claude), "claude edit");
    }

    #[test]
    #[serial]
    fn different_edits_in_several_files_are_decided_one_by_one() {
        let _home = TestHome::new();
        let state = create_state();
        let apps = [
            AppType::Claude,
            AppType::Codex,
            AppType::OpenCode,
            AppType::Gemini,
        ];
        let edit = |app: &AppType| format!("{} edit", app.as_str());
        let mut base = create_shared("base", "base", &apps);
        SharedPromptService::upsert(&state, base.clone()).unwrap();
        let edit_every_file = |from: &str| {
            for app in &apps {
                edit_live(app, &format!("\n{from}\n"), &format!("\n{}\n", edit(app)));
            }
        };

        edit_every_file("base");
        for (index, app) in apps.iter().enumerate() {
            assert_eq!(
                SharedPromptService::find_issues(&state).unwrap().len(),
                apps.len() - index
            );
            SharedPromptService::keep_edit(&state, app, "base").unwrap();
            for (other_index, other) in apps.iter().enumerate() {
                let expected = edit(if other_index > index { other } else { app });
                assert_eq!(visible(other), expected);
            }
        }
        assert!(SharedPromptService::find_issues(&state).unwrap().is_empty());
        assert_eq!(shared_content(&state, "base"), edit(&apps[3]));

        edit_live(&apps[3], "gemini edit", "base");
        SharedPromptService::keep_edit(&state, &apps[3], "base").unwrap();
        edit_every_file("base");
        base.content = "merged by hand".to_string();
        SharedPromptService::upsert(&state, base).unwrap();
        for app in &apps {
            assert_eq!(visible(app), edit(app));
            SharedPromptService::discard_edit(&state, app, "base").unwrap();
            assert_eq!(visible(app), "merged by hand");
        }
    }

    #[test]
    #[serial]
    fn a_stale_block_is_refreshed_instead_of_reported() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Claude;
        save_own(&state, &app, "own", "own", true);
        let mut base = create_shared("base", "old", &[AppType::Claude]);
        SharedPromptService::upsert(&state, base.clone()).unwrap();
        let stale = live(&app);
        base.content = "new".to_string();
        SharedPromptService::upsert(&state, base).unwrap();
        std::fs::write(live_path(&app), stale).unwrap();

        assert!(SharedPromptService::find_issues(&state).unwrap().is_empty());
        save_own(&state, &app, "own", "own v2", true);
        assert_eq!(visible(&app), "own v2\n\nnew");
    }

    #[test]
    #[serial]
    fn a_damaged_file_is_never_rewritten() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Claude;
        save_own(&state, &app, "own", "own", true);
        save_own(&state, &app, "other", "other", false);
        let mut base = create_shared("base", "base", &[AppType::Claude]);
        SharedPromptService::upsert(&state, base.clone()).unwrap();
        edit_live(&app, "<!-- cc-switch:shared:end base -->", "a note of mine");
        let damaged = live(&app);

        assert_eq!(own_content(&state, &app, "own"), "own");
        assert_eq!(
            SharedPromptService::find_issues(&state).unwrap(),
            [SharedPromptIssue::Damaged {
                app: "claude".to_string()
            }]
        );
        base.content = "base v2".to_string();
        assert!(SharedPromptService::upsert(&state, base).is_err());
        assert!(PromptService::enable_prompt(&state, app.clone(), "other").is_err());
        for enabled in [true, false] {
            assert!(PromptService::upsert_prompt(
                &state,
                app.clone(),
                "own",
                create_prompt("own", "changed", enabled),
            )
            .is_err());
        }
        assert!(PromptService::import_from_file(&state, app.clone()).is_err());
        assert!(PromptService::sync_to_live(&state, app.clone()).is_err());

        assert_eq!(live(&app), damaged);
        assert_eq!(shared_content(&state, "base"), "base");
        let prompts = state.db.get_prompts(&app).unwrap();
        assert_eq!(prompts.len(), 2);
        assert_eq!(prompts["own"].content, "own");
        assert!(prompts["own"].enabled);
        assert!(!prompts["other"].enabled);
        assert_eq!(
            PromptService::get_current_file_content(&state, app).unwrap(),
            Some(damaged)
        );
    }

    #[test]
    #[serial]
    fn a_damaged_file_does_not_block_other_apps_from_being_ticked() {
        let _home = TestHome::new();
        let state = create_state();
        let mut base = create_shared("base", "base", &[AppType::Claude]);
        SharedPromptService::upsert(&state, base.clone()).unwrap();
        edit_live(&AppType::Claude, "<!-- cc-switch:shared:end base -->", "");
        base.apps.push("codex".to_string());
        SharedPromptService::upsert(&state, base).unwrap();
        assert_eq!(visible(&AppType::Codex), "base");
    }

    #[test]
    #[serial]
    fn unmanaged_text_survives_ticking_and_clearing_an_app() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Gemini;
        write_text_file(&live_path(&app), "written by hand\n").unwrap();
        let mut base = create_shared("base", "base", &[AppType::Gemini]);
        SharedPromptService::upsert(&state, base.clone()).unwrap();
        assert!(live(&app).starts_with("written by hand\n\n\n<!--"));

        base.apps.clear();
        SharedPromptService::upsert(&state, base).unwrap();
        assert_eq!(live(&app), "written by hand\n");
    }

    #[test]
    #[serial]
    fn enabling_a_prompt_backs_up_only_the_text_outside_the_blocks() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Gemini;
        save_own(&state, &app, "own", "own", false);
        write_text_file(&live_path(&app), "written by hand").unwrap();
        SharedPromptService::upsert(&state, create_shared("base", "base", &[AppType::Gemini]))
            .unwrap();

        PromptService::enable_prompt(&state, app.clone(), "own").unwrap();
        assert_eq!(visible(&app), "own\n\nbase");
        let prompts = state.db.get_prompts(&app).unwrap();
        let backup = prompts.values().find(|prompt| prompt.id != "own").unwrap();
        assert_eq!(prompts.len(), 2);
        assert_eq!(backup.content, "written by hand");
    }

    #[test]
    #[serial]
    fn first_launch_import_ignores_a_file_that_only_has_shared_text() {
        let _home = TestHome::new();
        let state = create_state();
        let app = AppType::Claude;
        SharedPromptService::upsert(&state, create_shared("base", "base", &[AppType::Claude]))
            .unwrap();
        let imported = PromptService::import_from_file_on_first_launch(&state, app.clone());
        assert_eq!(imported.unwrap(), 0);
        assert!(state.db.get_prompts(&app).unwrap().is_empty());
    }

    #[test]
    #[serial]
    fn a_restored_database_rewrites_the_shared_text() {
        let _agent = TestAgentDir::new();
        let _home = TestHome::new();
        let state = create_state();
        let own = create_prompt("own", "claude", true);
        state.db.save_prompt(&AppType::Claude, &own).unwrap();
        write_text_file(&live_path(&AppType::Codex), "local codex").unwrap();
        let apps = [AppType::Claude, AppType::Codex, AppType::Pi];
        create_set(vec![create_shared("base", "restored", &apps)])
            .save(&state.db)
            .unwrap();

        PromptService::sync_all_to_live(&state).unwrap();

        assert_eq!(visible(&AppType::Claude), "claude\n\nrestored");
        assert_eq!(visible(&AppType::Codex), "local codex\n\nrestored");
        assert_eq!(visible(&AppType::Pi), "restored");
    }

    #[test]
    #[serial]
    fn pi_keeps_its_active_prompt_and_deletes_an_emptied_file() {
        let _agent = TestAgentDir::new();
        let state = create_state();
        let app = AppType::Pi;
        let is_enabled = || PromptService::get_prompts(&state, AppType::Pi).unwrap()["own"].enabled;
        save_own(&state, &app, "own", "pi rules\n", false);
        let mut base = create_shared("base", "base", &[AppType::Pi]);
        SharedPromptService::upsert(&state, base.clone()).unwrap();
        assert!(!is_enabled());

        PromptService::enable_prompt(&state, app.clone(), "own").unwrap();
        assert!(live(&app).starts_with("pi rules\n\n\n<!--"));
        assert!(is_enabled());
        assert_eq!(state.db.get_prompts(&app).unwrap().len(), 1);
        save_own(&state, &app, "own", "pi rules v2\n", true);
        assert!(live(&app).starts_with("pi rules v2\n\n\n<!--"));
        assert!(is_enabled());

        save_own(&state, &app, "own", "pi rules v2\n", false);
        assert_eq!(visible(&app), "base");
        base.apps.clear();
        SharedPromptService::upsert(&state, base).unwrap();
        assert!(!live_path(&app).exists());
    }

    #[test]
    #[serial]
    fn mcode_counts_the_shared_text_against_its_limit() {
        let _home = TestHome::new();
        let _env = EnvVars::new()
            .remove("MINIMAX_DATA_DIR")
            .remove("MAVIS_DATA_DIR");
        let state = create_state();
        let app = AppType::Mcode;
        save_own(&state, &app, "own", &"a".repeat(20 * 1024), true);
        let before = live(&app);

        let oversized = create_shared("base", &"b".repeat(20 * 1024), &[AppType::Mcode]);
        assert!(SharedPromptService::upsert(&state, oversized).is_err());
        assert_eq!(live(&app), before);
        assert!(SharedPromptService::list(&state).unwrap().is_empty());

        let fitting = create_shared("base", &"b".repeat(8 * 1024), &[AppType::Mcode]);
        SharedPromptService::upsert(&state, fitting).unwrap();
        let too_long = create_prompt("own", &"a".repeat(26 * 1024), true);
        assert!(PromptService::upsert_prompt(&state, app.clone(), "own", too_long).is_err());
        save_own(&state, &app, "next", "next", false);
        PromptService::enable_prompt(&state, app.clone(), "next").unwrap();
        assert!(visible(&app).starts_with("next\n\nbbb"));
        assert_eq!(own_content(&state, &app, "own"), "a".repeat(20 * 1024));
        PromptService::delete_prompt(&state, app.clone(), "own").unwrap();
    }

    #[test]
    #[serial]
    fn invalid_or_used_shared_prompts_are_rejected() {
        let _home = TestHome::new();
        let state = create_state();
        let mut base = create_shared("base", "text", &[AppType::Claude]);
        SharedPromptService::upsert(&state, base.clone()).unwrap();

        let same_name = SharedPrompt {
            name: format!(" {} ", base.name),
            ..create_shared("other", "text", &[])
        };
        assert!(SharedPromptService::upsert(&state, same_name).is_err());
        for content in [
            "  ",
            "<!-- cc-switch:shared:end base -->",
            "{{shared:base name}}",
        ] {
            let invalid = create_shared("other", content, &[]);
            assert!(SharedPromptService::upsert(&state, invalid).is_err());
        }
        for name in ["", "a}b", "a\nb"] {
            let invalid = SharedPrompt {
                name: name.to_string(),
                ..create_shared("other", "text", &[])
            };
            assert!(SharedPromptService::upsert(&state, invalid).is_err());
        }

        assert!(SharedPromptService::delete(&state, "base").is_err());
        base.apps.clear();
        SharedPromptService::upsert(&state, base).unwrap();
        SharedPromptService::delete(&state, "base").unwrap();
        assert!(SharedPromptService::list(&state).unwrap().is_empty());
    }
}
