//! Codex rollout：`response_item` 里的工具调用与输出，加上 `item_completed` 结构化项。
//!
//! 一条命令在日志里有两种写法：
//! - `function_call`（`exec_command`、`shell`）：一次调用一条命令，结构化项的 id 就是 call_id；
//! - `custom_tool_call`（`exec`）：一段脚本，里面跑了什么由 id 为 `exec-…` 的结构化项逐条
//!   记下。没有结构化项的旧日志在一轮结束时改用脚本文本里能认出的调用。

use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use serde_json::Value;

use super::{
    call_key, contains, local_date, mcp_tags, server_name, shell_tags, Kind, ScanState, Tag, Text,
};

/// 行的类型在开头这么多字节内；后面可能是几 MB 的输出，不去看。
const HEAD_BYTES: usize = 512;

static LINE_TYPE: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
    regex::bytes::Regex::new(
        r#""type"\s*:\s*"(session_meta|function_call|custom_tool_call|local_shell_call|function_call_output|custom_tool_call_output|item_completed|task_started|turn_started|task_complete|turn_complete|turn_aborted)""#,
    )
    .unwrap()
});
static CALL_ID: LazyLock<regex::bytes::Regex> =
    LazyLock::new(|| regex::bytes::Regex::new(r#""call_id"\s*:\s*"([^"]+)""#).unwrap());
/// 脚本里的 `exec_command({cmd:"…"})`
static SCRIPT_COMMAND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"exec_command\(\s*\{\s*"?cmd"?\s*:\s*("(?:[^"\\]|\\.)*")"#).unwrap()
});
/// 脚本里的 `tools.mcp__server__tool(`
static SCRIPT_MCP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"tools\.(mcp__[A-Za-z0-9_\-]+)\s*\(").unwrap());

const APP: &str = "codex";

#[derive(Deserialize)]
struct Line<'a> {
    #[serde(default, borrow)]
    timestamp: Text<'a>,
    #[serde(borrow)]
    payload: Payload<'a>,
}

#[derive(Deserialize)]
struct Payload<'a> {
    #[serde(default, borrow)]
    id: Text<'a>,
    #[serde(default, borrow)]
    call_id: Text<'a>,
    #[serde(default, borrow)]
    name: Text<'a>,
    #[serde(default, borrow)]
    namespace: Text<'a>,
    #[serde(default, borrow)]
    arguments: Text<'a>,
    #[serde(default, borrow)]
    input: Text<'a>,
    #[serde(default)]
    action: Option<Action>,
    #[serde(default, borrow)]
    output: Text<'a>,
    #[serde(default, borrow)]
    item: Option<Item<'a>>,
}

/// `local_shell_call.action` 与 `function_call.arguments`
#[derive(Deserialize)]
struct Action {
    #[serde(default, alias = "cmd")]
    command: Value,
}

#[derive(Deserialize)]
struct Item<'a> {
    #[serde(rename = "type", default, borrow)]
    ty: Text<'a>,
    #[serde(default, borrow)]
    id: Text<'a>,
    #[serde(default)]
    command: Value,
    #[serde(default, borrow)]
    source: Text<'a>,
    #[serde(default, borrow)]
    status: Text<'a>,
    #[serde(default)]
    exit_code: Option<i64>,
    #[serde(default, borrow)]
    server: Text<'a>,
    #[serde(default, borrow)]
    kind: Text<'a>,
}

pub(super) fn process_line(line: &[u8], state: &mut ScanState) {
    let head = &line[..line.len().min(HEAD_BYTES)];
    let Some(ty) = LINE_TYPE.captures(head).and_then(|found| found.get(1)) else {
        return;
    };
    let ty = ty.as_bytes();
    if ty.starts_with(b"task_") || ty.starts_with(b"turn_") {
        state.end_turn();
        return;
    }
    let is_output = ty.ends_with(b"_output");
    if is_output {
        if let Some(id) = CALL_ID.captures(head) {
            if !state.is_pending(call_key(&[&id[1]])) {
                return;
            }
        }
    }
    let Ok(Line { timestamp, payload }) = serde_json::from_slice::<Line>(line) else {
        return;
    };
    if ty == b"session_meta" {
        // 分叉出的文件后面还会抄进父会话的 session_meta，只认第一个
        if state.thread.is_none() && !payload.id.as_str().is_empty() {
            state.thread = Some(call_key(&[payload.id.as_str()]));
        }
        return;
    }
    if is_output {
        let id = call_key(&[payload.call_id.as_str()]);
        match exit_code(payload.output.as_str()) {
            Some(code) => state.answer(id, Some(code == 0)),
            // 命令还在运行，或输出里没有退出码：等结构化项
            None => state.mark_answered(id),
        }
        return;
    }
    let Some(date) = local_date(timestamp.as_str()) else {
        return;
    };
    if ty == b"item_completed" {
        if let Some(item) = payload.item {
            on_item(&item, line, date, state);
        }
        return;
    }

    let id = match payload.call_id.as_str() {
        "" => payload.id.as_str(),
        id => id,
    };
    if id.is_empty() {
        return;
    }
    let key = codex_key(id, state);
    let name = payload.name.as_str();
    let tags = match ty {
        b"local_shell_call" => payload
            .action
            .map(|action| shell_tags(&command_text(&action.command)))
            .unwrap_or_default(),
        b"custom_tool_call" => {
            if name == "exec" {
                state.script(key, date, script_tags(payload.input.as_str()));
            }
            return;
        }
        _ => match (payload.namespace.as_str(), name) {
            (namespace, _) if namespace.starts_with("mcp__") => {
                let server = namespace["mcp__".len()..].split("__").next();
                vec![(Kind::Mcp, server_name(server.unwrap_or_default()))]
            }
            (_, "exec_command" | "shell" | "shell_command" | "local_shell" | "container.exec") => {
                serde_json::from_str::<Action>(payload.arguments.as_str())
                    .map(|action| shell_tags(&command_text(&action.command)))
                    .unwrap_or_else(|_| shell_tags(""))
            }
            (_, "spawn_agent") => vec![(Kind::Subagent, String::new())],
            _ => mcp_tags(name),
        },
    };
    if !tags.is_empty() {
        state.call(call_key(&[id]), key, date, tags);
    }
}

/// 结构化项：调用已经记过的只补成败，脚本里跑的在这里才第一次出现。
fn on_item(item: &Item<'_>, line: &[u8], date: chrono::NaiveDate, state: &mut ScanState) {
    let id = item.id.as_str();
    if id.is_empty() {
        return;
    }
    let tags = match item.ty.as_str() {
        "CommandExecution" => {
            state.structured = true;
            let source = item.source.as_str();
            // 用户自己敲的命令、往已有进程里输入，都不是 Agent 新跑的命令
            if source.contains("user") || source.contains("interaction") {
                return;
            }
            shell_tags(&command_text(&item.command))
        }
        "McpToolCall" => {
            state.structured = true;
            vec![(Kind::Mcp, server_name(item.server.as_str()))]
        }
        "SubAgentActivity" if item.kind.as_str() == "started" => {
            vec![(Kind::Subagent, String::new())]
        }
        _ => return,
    };
    let outcome = match (item.status.as_str(), item.exit_code) {
        (_, Some(code)) => Some(code == 0),
        ("completed", None) => Some(!contains(line, b"\"isError\":true")),
        ("failed" | "declined", None) => Some(false),
        _ => None,
    };
    let key = codex_key(id, state);
    let id = call_key(&[id]);
    if !state.is_pending(id) {
        state.call(id, key, date, tags);
    }
    state.answer(id, outcome);
}

/// 分叉会话会抄进父会话的调用，call_id 不变，所以跨文件用它去重。
/// 有些供应商的 call_id 只是会话内的序号（`exec_command:0`），那就再加上会话。
fn codex_key(id: &str, state: &ScanState) -> i64 {
    let sequence = id
        .rsplit([':', '_', '-'])
        .next()
        .is_some_and(|tail| tail.len() <= 6 && tail.bytes().all(|b| b.is_ascii_digit()));
    match state.thread.filter(|_| sequence) {
        Some(thread) => call_key(&[APP, &thread.to_string(), id]),
        None => call_key(&[APP, id]),
    }
}

fn script_tags(script: &str) -> Vec<Tag> {
    let commands = SCRIPT_COMMAND.captures_iter(script).flat_map(|found| {
        shell_tags(&serde_json::from_str::<String>(&found[1]).unwrap_or_default())
    });
    let mcp = SCRIPT_MCP
        .captures_iter(script)
        .flat_map(|found| mcp_tags(&found[1]));
    commands.chain(mcp).collect()
}

/// `[zsh, -lc, script]` 取 script，其余形状拼成一行。
fn command_text(command: &Value) -> String {
    match command {
        Value::String(text) => text.clone(),
        Value::Array(parts) => {
            let parts: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
            match parts.as_slice() {
                [_, "-lc" | "-c", script] => (*script).to_string(),
                _ => parts.join(" "),
            }
        }
        _ => String::new(),
    }
}

/// 输出开头几行里的退出码，或旧版 `{"output":…,"metadata":{"exit_code":0}}`。
fn exit_code(output: &str) -> Option<i64> {
    #[derive(Deserialize)]
    struct Legacy {
        metadata: LegacyMetadata,
    }
    #[derive(Deserialize)]
    struct LegacyMetadata {
        exit_code: i64,
    }
    if output.starts_with("{\"output\"") {
        let legacy: Legacy = serde_json::from_str(output).ok()?;
        return Some(legacy.metadata.exit_code);
    }
    output
        .lines()
        .take(8)
        .take_while(|line| *line != "Output:")
        .find_map(|line| {
            line.strip_prefix("Process exited with code ")
                .or_else(|| line.strip_prefix("Exit code: "))
        })
        .and_then(|code| code.trim().parse().ok())
}
