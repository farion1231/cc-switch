//! 回读只能使用当前查询签发的命中。脚本不能指定文件、会话或消息序号。

use serde::Serialize;
use std::rc::Rc;

use super::super::{
    children, content, load_validated,
    search::{
        self, first_match_char_offset, message_anchor, visible_message, IndexError, SearchScope,
    },
    tool_rows::tool_rows_with_source,
};
use super::output::CliError;

const PAGE_CHARS: usize = 4096;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Source {
    pub provider_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip)]
    pub path: String,
    #[serde(skip)]
    pub query: Rc<str>,
}

pub(super) struct Excerpt {
    pub source: Rc<Source>,
    pub index: usize,
    pub anchor: String,
    pub scope: SearchScope,
    pub agent: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Window<'a> {
    session: &'a Source,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<&'a str>,
    anchor_message_index: usize,
    messages: Vec<Message>,
    pub truncated: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Message {
    message_index: usize,
    role: &'static str,
    #[serde(rename = "in")]
    scope: SearchScope,
    #[serde(skip_serializing_if = "Option::is_none")]
    ts: Option<i64>,
    text: String,
    offset: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_offset: Option<usize>,
}

impl Excerpt {
    pub fn read(
        &self,
        radius: usize,
        offset: Option<usize>,
        paths: &children::TranscriptPaths,
    ) -> Result<Window<'_>, CliError> {
        if radius > 3 {
            return Err(CliError::usage("read radius must be between 0 and 3"));
        }
        if !search::enabled() {
            return Err(IndexError::Disabled.into());
        }
        let source = &self.source;
        let path = match &self.agent {
            None => source.path.clone(),
            Some(agent) => paths
                .resolve(&source.provider_id, &source.path, agent)
                .ok_or_else(CliError::not_found)?
                .to_string_lossy()
                .into_owned(),
        };
        let validated = content::validate_source(&source.provider_id, &path)
            .map_err(|_| CliError::not_found())?;
        let (transcript, _) = load_validated(&validated).map_err(|_| CliError::not_found())?;
        let messages = &transcript.messages;
        let tools = if self.scope == SearchScope::Tool {
            tool_rows_with_source(messages, Some(&validated))
        } else {
            Vec::new()
        };
        // 通常只看命中本身和选中的邻居。仅当文件发生移位时才遍历整份转录。
        let row = |i: usize| {
            let text = visible_message(messages.get(i)?);
            let tool = tools
                .binary_search_by_key(&i, |r| r.index)
                .ok()
                .map(|pos| &tools[pos]);
            (text.is_some() || tool.is_some()).then_some((i, text, tool))
        };
        let anchored = |i| {
            let item = row(i)?;
            let (role, text) = match self.scope {
                SearchScope::Tool => {
                    let tool = item.2?;
                    (tool.role, &tool.text)
                }
                _ => {
                    let (role, text) = item.1.as_ref()?;
                    (*role, text)
                }
            };
            (message_anchor(self.scope, role, self.agent.as_deref(), text) == self.anchor)
                .then_some(item)
        };
        let center = match anchored(self.index) {
            Some(item) => item,
            None => {
                let mut candidates = (0..messages.len()).filter_map(anchored);
                let item = candidates.next().ok_or_else(CliError::not_found)?;
                if candidates.next().is_some() {
                    return Err(CliError::not_found());
                }
                item
            }
        };
        let anchor_message_index = center.0;
        let mut rows: Vec<_> = (0..anchor_message_index)
            .rev()
            .filter_map(row)
            .take(radius)
            .collect();
        rows.reverse();
        rows.push(center);
        rows.extend(
            ((anchor_message_index + 1)..messages.len())
                .filter_map(row)
                .take(radius),
        );
        let mut window = Window {
            session: source,
            agent: self.agent.as_deref(),
            anchor_message_index,
            messages: Vec::new(),
            truncated: false,
        };
        for (index, text, tool) in rows {
            let mut push = |role, scope, text: &str| {
                let is_anchor = index == anchor_message_index && scope == self.scope;
                let start = if is_anchor {
                    offset.unwrap_or_else(|| {
                        if text.chars().nth(PAGE_CHARS).is_some() {
                            first_match_char_offset(text, &source.query)
                                .unwrap_or(0)
                                .saturating_sub(PAGE_CHARS / 4)
                        } else {
                            0
                        }
                    })
                } else {
                    0
                };
                let mut chars = text.chars().skip(start);
                let text = chars.by_ref().take(PAGE_CHARS).collect();
                let next_offset = chars.next().map(|_| start + PAGE_CHARS);
                window.truncated |= start > 0 || next_offset.is_some();
                window.messages.push(Message {
                    message_index: index,
                    role,
                    scope,
                    ts: messages[index].ts,
                    text,
                    offset: start,
                    next_offset,
                });
            };
            if let Some((role, text)) = text {
                push(
                    role,
                    if self.agent.is_some() {
                        SearchScope::Agent
                    } else {
                        SearchScope::Text
                    },
                    &text,
                );
            }
            if let Some(tool) = tool {
                push(tool.role, SearchScope::Tool, &tool.text);
            }
        }
        Ok(window)
    }
}
