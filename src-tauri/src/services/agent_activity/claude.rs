//! Claude Code 会话日志：`assistant` 行里的 `tool_use` 与 `user` 行里的 `tool_result`。

use std::sync::LazyLock;

use regex::bytes::Regex;
use serde::de::{self, Deserializer, IgnoredAny, SeqAccess, Visitor};
use serde::Deserialize;

use super::{
    call_key, contains, local_date, mcp_tags, shell_tags, skill_tags, Kind, ScanState, Tag, Text,
};

static TOOL_USE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""tool_use""#).unwrap());
static RESULT_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""tool_use_id"\s*:\s*"([^"]+)""#).unwrap());

const APP: &str = "claude";

#[derive(Deserialize)]
struct Line<'a> {
    #[serde(rename = "type", default, borrow)]
    ty: Text<'a>,
    #[serde(default, borrow)]
    timestamp: Text<'a>,
    #[serde(default, borrow)]
    message: Option<Message<'a>>,
}

#[derive(Deserialize)]
struct Message<'a> {
    #[serde(default, borrow)]
    id: Text<'a>,
    #[serde(default, borrow)]
    content: Items<'a>,
}

/// `message.content`：内容块数组；纯文本消息当作没有内容块。
#[derive(Default)]
struct Items<'a>(Vec<Item<'a>>);

#[derive(Deserialize)]
struct Item<'a> {
    #[serde(rename = "type", default, borrow)]
    ty: Text<'a>,
    #[serde(default, borrow)]
    id: Text<'a>,
    #[serde(default, borrow)]
    name: Text<'a>,
    #[serde(default, borrow)]
    input: Input<'a>,
    #[serde(default, borrow)]
    tool_use_id: Text<'a>,
    #[serde(default)]
    is_error: Option<bool>,
    #[serde(default, borrow)]
    content: Text<'a>,
}

#[derive(Default, Deserialize)]
struct Input<'a> {
    #[serde(default, borrow)]
    command: Text<'a>,
    #[serde(default, borrow)]
    skill: Text<'a>,
}

impl<'de: 'a, 'a> Deserialize<'de> for Items<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ItemsVisitor;
        impl<'de> Visitor<'de> for ItemsVisitor {
            type Value = Items<'de>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("message content")
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(Items::default())
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(Items::default())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Items(items))
            }
            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Items::default())
            }
        }
        deserializer.deserialize_any(ItemsVisitor)
    }
}

pub(super) fn process_line(line: &[u8], state: &mut ScanState) {
    // `api-request-blob` 等行会原样带上整段对话，只有这两类行才是真正的调用和结果
    if line.starts_with(b"{\"type\":\"")
        && !line.starts_with(b"{\"type\":\"assistant\"")
        && !line.starts_with(b"{\"type\":\"user\"")
    {
        return;
    }
    // 大多数结果行属于读文件、搜索等不统计的工具，内容又长，对不上等着的调用就不解析
    let relevant = TOOL_USE.is_match(line)
        || RESULT_ID
            .captures_iter(line)
            .any(|ids| state.is_pending(call_key(&[&ids[1]])));
    if !relevant {
        return;
    }
    let Ok(Line {
        ty,
        timestamp,
        message: Some(message),
    }) = serde_json::from_slice::<Line>(line)
    else {
        return;
    };
    match ty.as_str() {
        "assistant" => {
            let Some(date) = local_date(timestamp.as_str()) else {
                return;
            };
            for item in message.content.0 {
                let id = item.id.as_str();
                if item.ty.as_str() != "tool_use" || id.is_empty() {
                    continue;
                }
                let tags = tags_for(&item);
                if !tags.is_empty() {
                    // 续聊和分叉会把旧消息连同 message.id 抄进新文件；有些供应商的调用 id
                    // 只在一个会话里唯一（如 `Bash:0`），所以两者一起算
                    let key = call_key(&[APP, message.id.as_str(), id]);
                    state.call(call_key(&[id]), key, date, tags);
                }
            }
        }
        "user" => {
            for item in message.content.0 {
                if item.ty.as_str() == "tool_result" {
                    let id = call_key(&[item.tool_use_id.as_str()]);
                    state.answer(id, outcome_of(&item, line));
                }
            }
        }
        _ => {}
    }
}

fn tags_for(item: &Item<'_>) -> Vec<Tag> {
    match item.name.as_str() {
        "Bash" | "PowerShell" => shell_tags(item.input.command.as_str()),
        "Agent" | "Task" => vec![(Kind::Subagent, String::new())],
        // 早期版本把 Skill 名放在 `command` 里
        "Skill" => match item.input.skill.as_str() {
            "" => skill_tags(item.input.command.as_str()),
            skill => skill_tags(skill),
        },
        name => mcp_tags(name),
    }
}

/// 转到后台的命令和子代理，这时还不知道成败；被用户中断的也不算失败。
fn outcome_of(item: &Item<'_>, line: &[u8]) -> Option<bool> {
    if item.is_error == Some(true) {
        return Some(false);
    }
    let unknown = item
        .content
        .as_str()
        .starts_with("Command running in background")
        || contains(line, b"\"backgroundTaskId\":\"")
        || contains(line, b"\"status\":\"async_launched\"")
        || contains(line, b"\"interrupted\":true");
    (!unknown).then_some(true)
}
