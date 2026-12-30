//! 工具行：主会话里工具痕迹的收录与凭据遮盖（spec「设计 1」「设计 2」，D75、D76、D84）。
//!
//! 一条消息最多产出一条工具行，序号就是消息在转录里的下标（与正文行、回读的
//! `messageIndex` 一致）。工具行由消息里的这几种块各写一段，按出现顺序用换行连接：
//!
//! - `ToolCall`：`[<raw_name>] <title>`，有 `detail` 时后接 ` (<detail>)`；被截断的多行/长参数
//!   或多文件 diff 另补充脱敏后的参数预览或额外文件路径
//! - `ToolResult`，对应的调用是 `ToolKind::Agent`（按 `call_id` 在同一份转录里配对）：
//!   `[agent result] <preview>`，状态不限
//! - 其余 `ToolResult` 里 `status` 为 `Error` 的：`[error] <preview>`；被截断且传入有效来源时
//!   另补充原文尾部若干行，避免编译/测试栈尾的真正报错被头部截断丢掉
//! - `Event`，`kind` 为 `SubAgent` 且有文字：`[agent result] <text>`；`kind` 为 `Error` / `Hook`
//!   且有文字：`[error] <text>`
//!
//! 成功的普通工具结果、思考、图片、其他事件不收；注入消息不产出任何行。每段先经 [`redact`]
//! 遮盖凭据，再连接，整行截到 `MAX_ROW_CHARS`。规则只看 `SessionBlock`，不分来源。

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::content::{ContentReader, ValidatedSource};
use super::model::{ContentRef, EventKind, SessionBlock, SessionMessage, ToolKind, ToolStatus};
use super::search::{truncate_chars, MessageRow, MAX_MESSAGES_PER_SOURCE, MAX_ROW_CHARS};

/// 遮盖后替换原值的文字
const REDACTED: &str = "[REDACTED]";
/// 失败工具结果被截断时，从全文尾部补充收录的最大行数与最大字符数
const ERROR_TAIL_LINES: usize = 16;
const ERROR_TAIL_CHARS: usize = 1200;

/// 一份转录的工具行，按消息下标升序（不读外部全文；单测与无来源场景使用）。
#[cfg(test)]
pub fn tool_rows(messages: &[SessionMessage]) -> Vec<MessageRow> {
    tool_rows_with_source(messages, None)
}

/// 一份转录的工具行，按消息下标升序。`source` 存在时，被截断的 `ToolStatus::Error` 结果会
/// 按其 `ContentRef` 懒读尾部报错行并拼在预览之后一起遮盖收录，补齐编译/测试栈尾召回。
pub fn tool_rows_with_source(
    messages: &[SessionMessage],
    source: Option<&ValidatedSource>,
) -> Vec<MessageRow> {
    let agent_calls: HashSet<&str> = messages
        .iter()
        .flat_map(|message| &message.blocks)
        .filter_map(|block| match block {
            SessionBlock::ToolCall {
                id,
                kind: ToolKind::Agent,
                ..
            } if !id.is_empty() => Some(id.as_str()),
            _ => None,
        })
        .collect();
    let mut reader = source.map(ContentReader::new);
    messages
        .iter()
        .enumerate()
        .take(MAX_MESSAGES_PER_SOURCE)
        .filter_map(|(index, message)| {
            if message.injected {
                return None;
            }
            let mut segments = Vec::new();
            let mut total_chars = 0usize;
            for block in &message.blocks {
                let Some(seg) = segment(block, &agent_calls, reader.as_mut()) else {
                    continue;
                };
                let redacted = redact(&seg).into_owned();
                total_chars = total_chars.saturating_add(redacted.chars().count() + 1);
                segments.push(redacted);
                if total_chars >= MAX_ROW_CHARS {
                    break;
                }
            }
            if segments.is_empty() {
                return None;
            }
            let role = if message.role == "assistant" {
                "assistant"
            } else {
                "tool"
            };
            Some(MessageRow {
                index,
                role,
                text: truncate_chars(&segments.join("\n"), MAX_ROW_CHARS),
            })
        })
        .collect()
}

/// 一个块在工具行里的那一段（遮盖前）；不收的块返回 `None`
fn segment(
    block: &SessionBlock,
    agent_calls: &HashSet<&str>,
    reader: Option<&mut ContentReader>,
) -> Option<String> {
    match block {
        SessionBlock::ToolCall {
            raw_name,
            kind,
            title,
            detail,
            input_preview,
            diff,
            ..
        } => {
            let mut text = labelled(&format!("[{raw_name}]"), title);
            if let Some(detail) = detail.as_deref().map(str::trim) {
                if !detail.is_empty() {
                    text.push_str(" (");
                    text.push_str(detail);
                    text.push(')');
                }
            }
            // 多文件 diff（如 apply_patch）：补充 title 里没有列出的其余改动文件路径
            if let Some(diff) = diff {
                let extra_paths: Vec<&str> = diff
                    .files
                    .iter()
                    .map(|file| file.path.trim())
                    .filter(|path| !path.is_empty() && !title.contains(*path))
                    .collect();
                if !extra_paths.is_empty() {
                    text.push_str(" [");
                    text.push_str(&extra_paths.join(", "));
                    text.push(']');
                }
            }
            // 被截断的多行/长参数，或缺少 detail 的 MCP/Other/Agent 复杂参数：补充 input_preview
            let preview = input_preview.trim();
            if !preview.is_empty()
                && should_append_input_preview(*kind, title, detail.as_deref(), preview)
            {
                text.push('\n');
                text.push_str(preview);
            }
            Some(text)
        }
        SessionBlock::ToolResult {
            call_id,
            status,
            preview,
            truncated,
            full,
            ..
        } => {
            if !call_id.is_empty() && agent_calls.contains(call_id.as_str()) {
                Some(labelled("[agent result]", preview))
            } else if *status == ToolStatus::Error {
                let body = error_head_and_tail(preview, *truncated, full.as_ref(), reader);
                Some(labelled("[error]", &body))
            } else {
                None
            }
        }
        SessionBlock::Event {
            kind: EventKind::SubAgent,
            text: Some(text),
            ..
        } if !text.trim().is_empty() => Some(labelled("[agent result]", text)),
        SessionBlock::Event {
            kind: EventKind::Error | EventKind::Hook,
            text: Some(text),
            ..
        } if !text.trim().is_empty() => Some(labelled("[error]", text)),
        _ => None,
    }
}

/// 仅当 `input_preview` 能补充 `title`/`detail` 丢掉的关键信息时才追加，避免给简单单行调用加 JSON 噪声
fn should_append_input_preview(
    kind: ToolKind,
    title: &str,
    detail: Option<&str>,
    preview: &str,
) -> bool {
    let title_core = title.trim_end_matches('…').trim();
    if preview == title_core || preview == title.trim() {
        return false;
    }
    if title.ends_with('…') {
        return true;
    }
    matches!(kind, ToolKind::Mcp | ToolKind::Other | ToolKind::Agent)
        && detail.is_none_or(|d| d.trim().is_empty())
        && preview.len() > title_core.len().saturating_add(32)
}

/// 失败工具结果的头尾双端摘录：未截断或无外部来源时原样返回 `preview`；被截断时懒读全文尾部
/// 最多 [`ERROR_TAIL_LINES`] 行 / [`ERROR_TAIL_CHARS`] 字符，避免编译/测试栈尾真正报错被截掉。
fn error_head_and_tail<'a>(
    preview: &'a str,
    truncated: bool,
    full: Option<&ContentRef>,
    reader: Option<&mut ContentReader>,
) -> Cow<'a, str> {
    if !truncated {
        return Cow::Borrowed(preview);
    }
    let (Some(reader), Some(content_ref)) = (reader, full) else {
        return Cow::Borrowed(preview);
    };
    let Ok(full_text) = reader.resolve(content_ref) else {
        return Cow::Borrowed(preview);
    };
    let tail = extract_tail(&full_text, ERROR_TAIL_LINES, ERROR_TAIL_CHARS);
    if tail.is_empty() || preview.contains(tail) {
        return Cow::Borrowed(preview);
    }
    Cow::Owned(format!("{}\n…\n{tail}", preview.trim_end()))
}

/// 取文本尾部最多 `max_lines` 行且不超过 `max_chars` 个字符（UTF-8 安全边界）。
fn extract_tail(text: &str, max_lines: usize, max_chars: usize) -> &str {
    let trimmed = text.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() || max_lines == 0 || max_chars == 0 {
        return "";
    }
    let line_start = trimmed
        .rmatch_indices('\n')
        .nth(max_lines - 1)
        .map_or(0, |(idx, _)| idx + 1);
    let mut start = line_start;
    let slice = &trimmed[start..];
    if let Some((offset, _)) = slice.char_indices().rev().nth(max_chars) {
        // 超过字符上限：取最后 max_chars 个字符
        let next = offset + slice[offset..].chars().next().map_or(0, char::len_utf8);
        start += next;
    }
    trimmed[start..].trim()
}

/// `<label> <body>`；`body` 去掉首尾空白后为空时只有 `label`
fn labelled(label: &str, body: &str) -> String {
    let body = body.trim();
    if body.is_empty() {
        label.to_string()
    } else {
        format!("{label} {body}")
    }
}

// ── 遮盖（spec「设计 2」）─────────────────────────────────────────────────
//
// 只遮值，保留变量名与前后文字。按下面的顺序依次替换：先认整块的（私钥、URL 口令、JWT、
// 已知前缀的令牌），再认要看上下文的（认证头、Cookie、赋值、中文标签、命令行参数）。被前面的
// 规则换成 `[REDACTED]` 的值，后面的规则不会再改动它。遮盖是尽力而为，不是保证。规则一变就要
// 升 `search::INDEX_VERSION`：库里已有的工具行是按旧规则遮的，只有重建才能补上。

/// 私钥：`-----BEGIN … PRIVATE KEY( BLOCK)?-----` 到对应的 `END` 行，没有 `END` 时到这一段结尾；遮中间内容
static PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?s)(?P<begin>-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----)(?P<value>.*?)(?P<end>-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)",
    )
    .expect("private key pattern")
});

/// URL 里的口令：`scheme://user:password@host`；遮 `password`
static URL_PASSWORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<before>\b[A-Za-z][A-Za-z0-9+.\-]*://[^\s:/@]+:)(?P<value>[^\s@/]+)(?P<after>@)",
    )
    .expect("url password pattern")
});

/// URL 里的无冒号单令牌：`https://<token>@host`（token ≥ 16 字符，排除 `git@` 等短用户名）
static URL_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<before>\bhttps?://)(?P<value>[A-Za-z0-9._~\-]{16,})(?P<after>@)")
        .expect("url token pattern")
});

/// JWT：三段以 `.` 相连、首段以 `eyJ` 开头的 base64url 串；遮整个串
static JWT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<value>eyJ[A-Za-z0-9_\-]{7,}\.[A-Za-z0-9_\-]{4,}\.[A-Za-z0-9_\-]*)")
        .expect("jwt pattern")
});

/// 已知前缀的令牌：`sk-`（含 `sk-ant-`、`sk-proj-`）、`sk_live_` / `sk_test_`、`whsec_`、
/// `ghp_` / `gho_` / `ghu_` / `ghs_` / `ghr_`、`github_pat_`、`glpat-`、`xox[abprs]-`、
/// `hf_` / `npm_` / `gsk_` / `sbp_` / `dckr_pat_`、`pypi-` / `pplx-` 后接不少于 16 个令牌字符；
/// `AKIA` / `ASIA` 加 16 位大写字母数字；`AIza` 加 35 位；`AGE-SECRET-KEY-1` 加 30+ 位。
/// 前面必须是开头或非令牌字符（`task-…` 里的 `sk-` 不算）；遮整个令牌
static PREFIXED_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<before>^|[^A-Za-z0-9_\-])(?P<value>(?:sk-|sk_(?:live|test)_|whsec_|gh[pousr]_|github_pat_|glpat-|xox[abprs]-|(?:hf|npm|gsk|sbp|dckr_pat)_|(?:pypi|pplx)-)[A-Za-z0-9_\-]{16,}|(?:AKIA|ASIA)[0-9A-Z]{16}|AIza[0-9A-Za-z_\-]{35}|AGE-SECRET-KEY-1[0-9A-Z]{30,})",
    )
    .expect("prefixed token pattern")
});

/// `Bearer` / `Token` / `ApiKey` 认证头（≥ 16 字符）或 `Basic` 认证头（≥ 8 位 base64）；遮其后的值
static AUTH_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i-u)(?P<before>\b(?:(?:bearer|token|apikey)[ \t]+))(?P<value>[A-Za-z0-9._~+/=\-]{16,})|(?i-u)(?P<before_basic>\bbasic[ \t]+)(?P<basic_value>[A-Za-z0-9+/=]{8,})",
    )
    .expect("auth header pattern")
});

/// HTTP `Cookie:` / `Set-Cookie:` 请求头前缀（随后逐项扫描分号分隔的 cookie 值）
static COOKIE_HEADER_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(?:^|[^A-Za-z0-9_\-])(?:set-)?cookie[ \t]*:[ \t]*\\?["']?"#)
        .expect("cookie header prefix pattern")
});

/// 赋值：名字（忽略大小写）含 `key`、`token`、`secret`、`password`、`passwd`、`pwd`、
/// `credential`、`authorization`、`passphrase`、`signature` 之一，后接 `=` 或 `:`（支持普通与
/// 转义 JSON 引号），值不少于 8 个字符；引号包裹的值允许含空格，无引号的值到空白/引号/`&` 为止，
/// 也不以 `:`、`=` 开头（`KeyStore::new`、`key == …` 不是赋值）
static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(?P<before>(?P<name>[a-z0-9_.\-]*(?:key|token|secret|password|passwd|pwd|credential|authorization|passphrase|signature)[a-z0-9_.\-]*)\\?["']?[ \t]*[:=][ \t]*)(?:\\?"(?P<double_quoted>[^"\r\n\\]{8,})\\?"|\\?'(?P<single_quoted>[^'\r\n\\]{8,})\\?'|(?P<value>[^\s"'`&:=\\][^\s"'`&\\]{7,}))"#,
    )
    .expect("assignment pattern")
});

/// 中文写法的赋值（性能 spec「设计 5」，D108）：中文标签（`密码`、`口令`、`密钥`、`秘钥`、`令牌`、
/// `凭据`、`凭证`）后接 `:`、`：`、`=`、`＝` 之一，或 [`ASSIGNMENT`] 认的英文名字后接全角的
/// `：`、`＝`；遮值。值必须是不少于 8 个 ASCII 可见字符（不含引号与反引号）：口令是 ASCII 的，
/// 「密钥：后面是一段中文说明」不该遮。[`ASSIGNMENT`] 的值不限于 ASCII，所以全角分隔符放在这里。
/// 中文标签与分隔符之间可以有一个引号或一到三个 `*`，分隔符与值之间可以有一到三个 `*`
/// （`{"密码": "…"}`、`**密码**：…`、`**密码：** …`），都原样保留。
/// 英文名字从关键词认起即可，它前面的部分本来就原样保留
static CHINESE_ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?P<before>(?:(?:密码|口令|密钥|秘钥|令牌|凭据|凭证)(?:["'”」]|\*{1,3})?[ \t]*[:：=＝][ \t]*\*{0,3}|(?i-u:(?:key|token|secret|password|passwd|pwd|credential|authorization|passphrase|signature)[a-z0-9_.\-]*)["']?[ \t]*[：＝])[ \t]*["'“「]?)(?P<value>[!-~&&[^"'`]]{8,})"#,
    )
    .expect("chinese assignment pattern")
});

/// curl 的用户口令（性能 spec「设计 5」，D117）：同一条 `curl` 命令里（中间不跨换行与 `;`、`|`、`&&`）
/// 的 `-u`、`-U`、`--user` 或 `--proxy-user`，后接可选空白或 `=`（`-uadmin:pw1` 也认）、可选引号、
/// `<用户>:<口令>`，用户可以为空；遮冒号后的口令，不限长度。`-u` 在别的命令里是用户或 uid
/// （`docker run -u 1000:1000`），所以只认 `curl`。整个参数带引号时口令到同一种引号为止
/// （里面可以有空格），否则到空白或引号为止
static CURL_USER_PASSWORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?-u:\bcurl\b)(?:[^\n;|&]|&[^\n;|&])*?[ \t](?:-[uU][ \t]*|(?:--user|--proxy-user)(?:[ \t]+|=))(?:"[^\n":]*:(?P<double_quoted>[^\n"]+)|'[^\n':]*:(?P<single_quoted>[^\n']+)|["']?[^\s"'`:]*["']?:["']?(?P<value>[^\s"'`]+))"#,
    )
    .expect("curl user password pattern")
});

/// 空格分隔的口令参数（性能 spec「设计 5」，D117）：`--password`、`--token`、`--api-key`、
/// `--secret`、`--access-token` 或 `--client-secret` 后接空白、可选引号，值不少于 8 个 ASCII
/// 可见字符（不含引号与反引号），不以 `-`、`<`、`[` 开头（下一个参数、占位符）；遮值。
/// 全是小写字母的值由 [`is_reference_path_or_word`] 排除
static PASSWORD_ARGUMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"--(?:password|token|api-key|secret|access-token|client-secret)[ \t]+["']?(?P<value>[!-~&&[^"'`\-<\[]][!-~&&[^"'`]]{7,})"#,
    )
    .expect("password argument pattern")
});

/// 遮盖一段文字里的凭据（spec「设计 2」的表，加性能 spec「设计 5」的四类）：命中的值换成
/// `[REDACTED]`，其余原样。没有命中或全部被放过时不分配。工具行入库前与回读时都用它。
pub fn redact(text: &str) -> Cow<'_, str> {
    if text.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut out = Cow::Borrowed(text);
    if out.contains("PRIVATE KEY") {
        apply_redaction(&mut out, &PRIVATE_KEY, |_, _| false);
    }
    if out.contains("://") && out.contains('@') {
        apply_redaction(&mut out, &URL_PASSWORD, |_, v| is_reference(v));
        apply_redaction(&mut out, &URL_TOKEN, |_, v| {
            is_reference(v) || v.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
        });
    }
    if out.contains("eyJ") {
        apply_redaction(&mut out, &JWT, |_, _| false);
    }
    apply_redaction(&mut out, &PREFIXED_TOKEN, |_, _| false);
    apply_redaction(&mut out, &AUTH_HEADER, |caps, v| {
        is_reference(v)
            || (caps.name("basic_value").is_some() && v.bytes().all(|b| b.is_ascii_lowercase()))
    });
    if out.contains(':') {
        redact_cookie_headers(&mut out);
    }
    if out.contains(':') || out.contains('=') {
        apply_redaction(&mut out, &ASSIGNMENT, |caps, v| {
            is_reference_or_path(v)
                || caps
                    .name("name")
                    .is_some_and(|name| is_benign_key_name(name.as_str()))
        });
    }
    if !out.is_ascii() {
        apply_redaction(&mut out, &CHINESE_ASSIGNMENT, |_, v| {
            is_reference_or_path(v)
        });
    }
    if out.contains("curl") {
        apply_redaction(&mut out, &CURL_USER_PASSWORD, |_, v| {
            is_reference_or_path(v)
        });
    }
    if out.contains("--") {
        apply_redaction(&mut out, &PASSWORD_ARGUMENT, |_, v| {
            is_reference_path_or_word(v)
        });
    }
    out
}

/// 延迟拷贝替换：仅当存在真正需要遮盖的匹配时才分配 `String`，全被 `keep` 放过时零拷贝。
fn apply_redaction<'a>(
    out: &mut Cow<'a, str>,
    pattern: &Regex,
    keep: impl Fn(&Captures<'_>, &str) -> bool,
) {
    let mut replaced: Option<String> = None;
    let mut last = 0usize;
    let src: &str = out.as_ref();
    for caps in pattern.captures_iter(src) {
        let Some(value) = ["value", "basic_value", "double_quoted", "single_quoted"]
            .iter()
            .find_map(|name| caps.name(name))
        else {
            continue;
        };
        if keep(&caps, value.as_str()) {
            continue;
        }
        let buf = replaced.get_or_insert_with(|| String::with_capacity(src.len()));
        buf.push_str(&src[last..value.start()]);
        buf.push_str(REDACTED);
        last = value.end();
    }
    if let Some(mut buf) = replaced {
        buf.push_str(&src[last..]);
        *out = Cow::Owned(buf);
    }
}

/// 逐项遮盖 `Cookie:` / `Set-Cookie:` 请求头中的所有 cookie 值，跳过短值、变量引用及
/// `Set-Cookie` 的元属性（`Path`、`Domain`、`Expires`、`Max-Age`、`SameSite`）。
fn redact_cookie_headers<'a>(out: &mut Cow<'a, str>) {
    let src: &str = out.as_ref();
    let bytes = src.as_bytes();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut min_next = 0usize;

    for m in COOKIE_HEADER_PREFIX.find_iter(src) {
        if m.start() < min_next {
            continue;
        }
        let mut pos = m.end();
        while pos < bytes.len() {
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }
            if pos >= bytes.len() || matches!(bytes[pos], b'\r' | b'\n' | b'"' | b'\'' | b'`') {
                break;
            }
            let name_start = pos;
            while pos < bytes.len()
                && (bytes[pos].is_ascii_alphanumeric() || matches!(bytes[pos], b'_' | b'.' | b'-'))
            {
                pos += 1;
            }
            if pos == name_start {
                break;
            }
            let name = &src[name_start..pos];
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }
            if pos < bytes.len() && bytes[pos] == b';' {
                pos += 1;
                continue;
            }
            if pos >= bytes.len() || bytes[pos] != b'=' {
                break;
            }
            pos += 1;
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }
            if is_cookie_metadata_attr(name) {
                while pos < bytes.len()
                    && !matches!(bytes[pos], b';' | b'\r' | b'\n' | b'"' | b'\'')
                {
                    pos += 1;
                }
                if pos < bytes.len() && bytes[pos] == b';' {
                    pos += 1;
                    continue;
                }
                break;
            }
            let (inner_start, inner_end) = if pos < bytes.len() && bytes[pos] == b'\\' {
                if pos + 1 < bytes.len() && matches!(bytes[pos + 1], b'"' | b'\'') {
                    let quote = bytes[pos + 1];
                    let vstart = pos + 2;
                    let mut p = vstart;
                    while p < bytes.len() && !matches!(bytes[p], b'\r' | b'\n' | b';') {
                        if bytes[p] == b'\\' && p + 1 < bytes.len() && bytes[p + 1] == quote {
                            break;
                        }
                        p += 1;
                    }
                    let vend = p;
                    if p + 1 < bytes.len() && bytes[p] == b'\\' && bytes[p + 1] == quote {
                        pos = p + 2;
                    } else {
                        pos = p;
                    }
                    (vstart, vend)
                } else {
                    break;
                }
            } else if pos < bytes.len() && matches!(bytes[pos], b'"' | b'\'') {
                let quote = bytes[pos];
                let vstart = pos + 1;
                let mut p = vstart;
                while p < bytes.len() && bytes[p] != quote && !matches!(bytes[p], b'\r' | b'\n') {
                    p += 1;
                }
                let vend = p;
                pos = if p < bytes.len() && bytes[p] == quote {
                    p + 1
                } else {
                    p
                };
                (vstart, vend)
            } else {
                let vstart = pos;
                while pos < bytes.len()
                    && !bytes[pos].is_ascii_whitespace()
                    && !matches!(bytes[pos], b';' | b'"' | b'\'' | b'`' | b'\\')
                {
                    pos += 1;
                }
                (vstart, pos)
            };
            let value = &src[inner_start..inner_end];
            if value.len() >= 8 && !is_reference(value) {
                spans.push((inner_start, inner_end));
            }
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }
            if pos < bytes.len() && bytes[pos] == b';' {
                pos += 1;
                continue;
            }
            break;
        }
        min_next = pos;
    }

    if spans.is_empty() {
        return;
    }
    let mut buf = String::with_capacity(src.len());
    let mut last = 0usize;
    for (start, end) in spans {
        buf.push_str(&src[last..start]);
        buf.push_str(REDACTED);
        last = end;
    }
    buf.push_str(&src[last..]);
    *out = Cow::Owned(buf);
}

fn is_cookie_metadata_attr(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "path" | "domain" | "expires" | "max-age" | "samesite"
    )
}

/// 判断参数键名是否可能承载敏感凭据（供结构化工具参数摘要提取前过滤，避免丢掉键名后无法脱敏）。
pub(crate) fn is_sensitive_key_name(name: &str) -> bool {
    if is_benign_key_name(name) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    [
        "key",
        "token",
        "secret",
        "password",
        "passwd",
        "pwd",
        "credential",
        "authorization",
        "passphrase",
        "signature",
        "cookie",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

/// 明显非凭据的代码/配置键名（只在宽泛的 `ASSIGNMENT` 规则下放过，不影响前缀令牌/JWT 等硬规则）
fn is_benign_key_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "primary_key"
            | "foreign_key"
            | "sort_key"
            | "cache_key"
            | "react_key"
            | "key_name"
            | "max_tokens"
            | "token_count"
            | "input_tokens"
            | "output_tokens"
    ) {
        return true;
    }
    // `key`/`token` 被嵌在普通英文单词里（`keyword`、`keyboard`、`tokenizer`、`monkey` 等）
    let contains_sensitive_other = [
        "secret",
        "password",
        "passwd",
        "pwd",
        "credential",
        "authorization",
        "passphrase",
        "signature",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    if !contains_sensitive_other
        && ["keyword", "keyboard", "tokenizer", "monkey", "hotkey"]
            .iter()
            .any(|word| lower.contains(word))
    {
        return true;
    }
    false
}

/// 值是变量引用（`$TOKEN`、`${TOKEN}`、`$(cmd)`）或已经遮过：不遮。
/// 不放过 `$2b$12$...`（bcrypt 哈希）或 `$MyP@ssw0rd!` 等以 `$` 开头的真实口令。
fn is_reference(value: &str) -> bool {
    if value == REDACTED {
        return true;
    }
    let Some(rest) = value.strip_prefix('$') else {
        return false;
    };
    if rest.starts_with('(') {
        return true;
    }
    let trimmed = rest.trim_end_matches('*');
    if let Some(inner) = trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        return is_shell_ident(inner);
    }
    is_shell_ident(trimmed)
}

fn is_shell_ident(s: &str) -> bool {
    let mut bytes = s.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// 在 [`is_reference`] 之外，值是路径（Unix `/a/b`、`~/…`、`./…`、`../…` 或 Windows `C:\…`、`\\…`）
/// 时也不遮，例如 `PWD=/Users/me/project`、`PWD=C:\Users\me`、`KEY_FILE=~/.ssh/id_ed25519`。
/// 单个 `/` 开头且没有第二个 `/` 的串（例如 base64 密钥 `/Ab3dE9fG0hI1jK2l`）不视为路径。
fn is_reference_or_path(value: &str) -> bool {
    if is_reference(value) {
        return true;
    }
    if ["~/", "./", "../", "\\\\"]
        .iter()
        .any(|prefix| value.starts_with(prefix))
    {
        return true;
    }
    if let Some(rest) = value.strip_prefix('/') {
        return rest.contains('/');
    }
    let bytes = value.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

/// 在 [`is_reference_or_path`] 之外，值全是小写字母时也不遮，例如说明文字 `--token required`
fn is_reference_path_or_word(value: &str) -> bool {
    is_reference_or_path(value) || value.bytes().all(|byte| byte.is_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_manager::content;
    use crate::session_manager::search::message_rows;

    fn call(
        id: &str,
        raw_name: &str,
        kind: ToolKind,
        title: &str,
        detail: Option<&str>,
    ) -> SessionBlock {
        SessionBlock::ToolCall {
            id: id.into(),
            raw_name: raw_name.into(),
            kind,
            title: title.into(),
            detail: detail.map(Into::into),
            server: None,
            input_preview: String::new(),
            input_total_len: 0,
            input_full: None,
            diff: None,
            by_user: false,
        }
    }

    fn result(call_id: &str, status: ToolStatus, preview: &str) -> SessionBlock {
        SessionBlock::ToolResult {
            call_id: call_id.into(),
            status,
            preview: preview.into(),
            total_len: preview.chars().count() as u32,
            line_count: preview.lines().count() as u32,
            truncated: false,
            full: None,
            exit_code: None,
            duration_ms: None,
            images: Vec::new(),
            saved_path: None,
        }
    }

    fn message(role: &str, blocks: Vec<SessionBlock>) -> SessionMessage {
        SessionMessage::from_blocks(role, None, blocks)
    }

    fn row(index: usize, role: &'static str, text: &str) -> MessageRow {
        MessageRow {
            index,
            role,
            text: text.to_string(),
        }
    }

    #[test]
    fn tool_rows_cover_calls_failed_results_and_agent_reports() {
        let mut injected = message(
            "assistant",
            vec![call(
                "call-injected",
                "Bash",
                ToolKind::Shell,
                "rm -rf /tmp/x",
                None,
            )],
        );
        injected.injected = true;
        let messages = vec![
            message("user", vec![SessionBlock::text("跑一下测试")]),
            // 两个调用产出一条两行的工具行；正文不进工具行
            message(
                "assistant",
                vec![
                    SessionBlock::text("好的"),
                    call(
                        "call-bash",
                        "Bash",
                        ToolKind::Shell,
                        "cargo test",
                        Some("跑测试"),
                    ),
                    call(
                        "call-read",
                        "Read",
                        ToolKind::Read,
                        "/src/main.rs",
                        Some("  "),
                    ),
                ],
            ),
            // 结果在 user 消息里：失败的产出 [error]，成功的普通结果不收；role 为 tool
            message(
                "user",
                vec![
                    result(
                        "call-bash",
                        ToolStatus::Error,
                        "error[E0425]: cannot find value\n  --> src/main.rs:3\n",
                    ),
                    result("call-read", ToolStatus::Success, "fn main() {}"),
                ],
            ),
            // 子代理调用：标题照常收录
            message(
                "assistant",
                vec![call(
                    "call-agent",
                    "Agent",
                    ToolKind::Agent,
                    "调查搜索接口",
                    Some("Explore"),
                )],
            ),
            // 思考块不收
            message(
                "assistant",
                vec![SessionBlock::Thinking {
                    text: "内部思考".into(),
                    summary: None,
                    redacted: false,
                    duration_ms: None,
                    full: None,
                }],
            ),
            // Agent 类调用的结果在另一条消息里：按 call_id 配对，状态不限
            message(
                "tool",
                vec![result(
                    "call-agent",
                    ToolStatus::Success,
                    "子代理报告：找到了单独搜索接口",
                )],
            ),
            // 注入消息不产出
            injected,
            // Codex 的子代理事件；没有文字的与其他事件不收
            message(
                "assistant",
                vec![
                    SessionBlock::event(
                        EventKind::SubAgent,
                        Some("codex 子代理说完了".into()),
                        None,
                    ),
                    SessionBlock::event(EventKind::SubAgent, Some("   ".into()), None),
                    SessionBlock::event(EventKind::SubAgent, None, None),
                    SessionBlock::event(EventKind::Info, Some("普通事件".into()), None),
                ],
            ),
            // 没有配对信息的成功结果、中断的结果都不收
            message(
                "tool",
                vec![
                    result("", ToolStatus::Success, "unpaired output"),
                    result("call-x", ToolStatus::Interrupted, "interrupted"),
                ],
            ),
        ];

        assert_eq!(
            tool_rows(&messages),
            vec![
                row(
                    1,
                    "assistant",
                    "[Bash] cargo test (跑测试)\n[Read] /src/main.rs"
                ),
                row(
                    2,
                    "tool",
                    "[error] error[E0425]: cannot find value\n  --> src/main.rs:3"
                ),
                row(3, "assistant", "[Agent] 调查搜索接口 (Explore)"),
                row(5, "tool", "[agent result] 子代理报告：找到了单独搜索接口"),
                row(7, "assistant", "[agent result] codex 子代理说完了"),
            ]
        );
    }

    #[test]
    fn tool_rows_keep_the_message_index() {
        let mut injected = message("user", vec![SessionBlock::text("AGENTS.md")]);
        injected.injected = true;
        let messages = vec![
            message("user", vec![SessionBlock::text("看一下目录")]),
            injected,
            message(
                "assistant",
                vec![
                    SessionBlock::text("我先列一下"),
                    call("c1", "Bash", ToolKind::Shell, "ls -la", None),
                ],
            ),
            message(
                "assistant",
                vec![call("c2", "Glob", ToolKind::Search, "**/*.rs", None)],
            ),
        ];
        let text = message_rows(&messages);
        let tool = tool_rows(&messages);
        assert_eq!(text.iter().map(|row| row.index).collect::<Vec<_>>(), [0, 2]);
        assert_eq!(tool.iter().map(|row| row.index).collect::<Vec<_>>(), [2, 3]);
        // 同一条消息的正文行与工具行序号相同，都是消息在转录里的下标
        assert_eq!(text[1].index, tool[0].index);
        assert_eq!(tool[0].text, "[Bash] ls -la");

        // 整行截到 MAX_ROW_CHARS
        let long_title = "字".repeat(1000);
        let many = vec![message(
            "assistant",
            (0..30)
                .map(|i| call(&format!("c{i}"), "Bash", ToolKind::Shell, &long_title, None))
                .collect(),
        )];
        let rows = tool_rows(&many);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text.chars().count(), MAX_ROW_CHARS);
    }

    #[test]
    fn redaction_masks_tokens_assignments_headers_urls_and_private_keys() {
        // 编造假凭证并用 concat! 拆开，避开密钥扫描误报
        for (input, expected) in [
            // 已知前缀令牌（OpenAI/Anthropic/GitHub/GitLab/Slack/AWS AKIA+ASIA/GCP/Stripe/HF）
            (
                concat!(
                    "export OPENAI_API_KEY=sk",
                    "-proj-abcdefghijklmnop1234 && run"
                ),
                "export OPENAI_API_KEY=[REDACTED] && run",
            ),
            (
                concat!(
                    "ANTHROPIC_API_KEY sk",
                    "-ant-api03-ABCDEFGHIJKLMNOPQRSTUV is set"
                ),
                "ANTHROPIC_API_KEY [REDACTED] is set",
            ),
            (
                concat!(
                    "git clone https://gh",
                    "p_ABCDEFGHIJKLMNOPQRSTuvwx0123@github.com/o/r.git"
                ),
                "git clone https://[REDACTED]@github.com/o/r.git",
            ),
            (
                concat!(
                    "GH github",
                    "_pat_11ABCDEFG0123456789_abcdef gl",
                    "pat-ABCDEFGHIJKLMNOPQRST"
                ),
                "GH [REDACTED] [REDACTED]",
            ),
            (
                concat!(
                    "xo",
                    "xb-123456789012-abcdefghijkl AK",
                    "IAIOSFODNN7EXAMPLE AS",
                    "IAIOSFODNN7EXAMPLE AI",
                    "zaSyA1234567890abcdefghijklmnopqrstuv"
                ),
                "[REDACTED] [REDACTED] [REDACTED] [REDACTED]",
            ),
            (
                concat!(
                    "stripe sk_li",
                    "ve_ABCDEFGHIJKLMNOPQRSTuvwx hf_",
                    "ABCDEFGHIJKLMNOPQRSTuvwx"
                ),
                "stripe [REDACTED] [REDACTED]",
            ),
            // JWT、Bearer/Basic/Cookie 认证头、URL 凭证
            (
                concat!(
                    "echo ey",
                    "JhbGciOiJIUzI1NiJ9.ey",
                    "JzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U | jq"
                ),
                "echo [REDACTED] | jq",
            ),
            (
                concat!(
                    r#"curl -H "Authorization: Bearer abcdef"#,
                    r#"0123456789abcdef" https://api.example.com/v1"#
                ),
                r#"curl -H "Authorization: Bearer [REDACTED]" https://api.example.com/v1"#,
            ),
            (
                "Authorization: basic YWRtaW46MTIz",
                "Authorization: basic [REDACTED]",
            ),
            (
                "Cookie: session_id=FakeSessionCookie987654; Path=/",
                "Cookie: session_id=[REDACTED]; Path=/",
            ),
            (
                r#"curl -H "Cookie: theme=dark; sessionid=ExampleSession123; csrftoken=\"QuotedSecret456\"" https://api.example.com"#,
                r#"curl -H "Cookie: theme=dark; sessionid=[REDACTED]; csrftoken=\"[REDACTED]\"" https://api.example.com"#,
            ),
            (
                "Set-Cookie: sid=ExampleSession123; Expires=Wed, 21 Oct 2015 07:28:00 GMT; Path=/app/settings; HttpOnly; auth_cookie=SecondSecret9876",
                "Set-Cookie: sid=[REDACTED]; Expires=Wed, 21 Oct 2015 07:28:00 GMT; Path=/app/settings; HttpOnly; auth_cookie=[REDACTED]",
            ),
            (
                "psql postgres://admin:supersecret@db.internal:5432/app",
                "psql postgres://admin:[REDACTED]@db.internal:5432/app",
            ),
            (
                "git clone https://FakeToken1234567890@github.com/org/repo.git",
                "git clone https://[REDACTED]@github.com/org/repo.git",
            ),
            // 常规/JSON/转义 JSON/带空格引号/斜杠与 $ 开头密钥赋值
            (
                r#"DB_PASSWORD="my secret pass word" ./run.sh"#,
                r#"DB_PASSWORD="[REDACTED]" ./run.sh"#,
            ),
            (
                r#"{"client_secret": "s3cr3tValue!", "region": "us-east-1"}"#,
                r#"{"client_secret": "[REDACTED]", "region": "us-east-1"}"#,
            ),
            (
                r#"{\"api_key\": \"FakeSecretValue123\"}"#,
                r#"{\"api_key\": \"[REDACTED]\"}"#,
            ),
            (
                concat!(
                    "curl 'https://x.test/api?access_token=abcdefgh",
                    "12345678&page=2'"
                ),
                "curl 'https://x.test/api?access_token=[REDACTED]&page=2'",
            ),
            (
                concat!("X-Api-Key: 01234567", "89abcdef"),
                "X-Api-Key: [REDACTED]",
            ),
            (
                "AWS_SECRET_ACCESS_KEY=/Ab3dE9fG0hI1jK2lM3nO4pQ",
                "AWS_SECRET_ACCESS_KEY=[REDACTED]",
            ),
            (
                "PASSWORD=$2b$12$FakeBcryptHashValue12345",
                "PASSWORD=[REDACTED]",
            ),
            ("PASSWORD=$SuperSecret99!", "PASSWORD=[REDACTED]"),
            // 私钥块（完整 RSA、截断 OpenSSH、PGP）
            (
                concat!(
                    "-----BEGIN RSA PRIV",
                    "ATE KEY-----\nMIIEowIBAAKCAQEA1234\nabcd\n-----END RSA PRIV",
                    "ATE KEY-----\nafter"
                ),
                concat!(
                    "-----BEGIN RSA PRIV",
                    "ATE KEY-----[REDACTED]-----END RSA PRIV",
                    "ATE KEY-----\nafter"
                ),
            ),
            (
                concat!(
                    "cat id\n-----BEGIN OPENSSH PRIV",
                    "ATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA"
                ),
                concat!("cat id\n-----BEGIN OPENSSH PRIV", "ATE KEY-----[REDACTED]"),
            ),
            (
                concat!(
                    "-----BEGIN PGP PRIV",
                    "ATE KEY BLOCK-----\nabcd1234\n-----END PGP PRIV",
                    "ATE KEY BLOCK-----"
                ),
                concat!(
                    "-----BEGIN PGP PRIV",
                    "ATE KEY BLOCK-----[REDACTED]-----END PGP PRIV",
                    "ATE KEY BLOCK-----"
                ),
            ),
        ] {
            assert_eq!(redact(input), expected, "{input:?}");
        }

        // 不误伤：短值、Unix/Windows 路径、环境变量引用、普通代码/非敏感字段名、纯用户名 URL
        for plain in [
            "key=value",
            "password: short",
            "PWD=/Users/me/project cargo build",
            r"PWD=C:\Users\me\project",
            r"KEY_FILE=D:\certs\dev.pem",
            "KEY_FILE=~/.ssh/id_ed25519",
            "export API_KEY=$OTHER_API_KEY",
            "curl -H \"Authorization: Bearer $TOKEN\" https://api.example.com",
            "primary_key=user_accounts",
            "cache_key=session_index_v7",
            "keyword: session_search_cli",
            "tokenizer=cl100k_base",
            "basic settings and examples",
            "https://developer-account@example.com/repo",
            "git push origin task-1234567890abcdefghij",
            "",
        ] {
            assert_eq!(redact(plain), plain, "false positive on {plain:?}");
        }

        // 工具行里每段都先遮盖
        let messages = vec![message(
            "assistant",
            vec![call(
                "c",
                "Bash",
                ToolKind::Shell,
                concat!("export OPENAI_API_KEY=sk", "-abcdefghijklmnopqrstuvwx"),
                None,
            )],
        )];
        assert_eq!(
            tool_rows(&messages)[0].text,
            "[Bash] export OPENAI_API_KEY=[REDACTED]"
        );
    }

    #[test]
    fn redaction_masks_chinese_labels_fullwidth_and_markdown_wrappers() {
        // 覆盖全部 7 个中文标签、4 种分隔符、两侧引号/星号及加粗包裹分隔符
        let secret = "Fake-Pa55!w0rd";
        for (label, sep, open, close) in [
            ("密码", ":", "", ""),
            ("口令", "：", "\"", "\""),
            ("密钥", "=", "'", "'"),
            ("秘钥", "＝", "“", "”"),
            ("令牌", " ： ", "「", "」"),
            ("凭据", "\t=\t", "*", "*"),
            ("凭证", "：", "**", "**"),
            ("密码", "：", "***", "***"),
        ] {
            let text = |v: &str| format!("登录 {open}{label}{close}{sep}{v}，重试");
            assert_eq!(redact(&text(secret)), text(REDACTED));
        }
        for (input, expected) in [
            (
                "- **密码：** Fake-Pa55!w0rd，重试",
                "- **密码：** [REDACTED]，重试",
            ),
            ("**密码：** \"hunter2hunter2\"", "**密码：** \"[REDACTED]\""),
            (
                r#"{"用户": "admin", "密码": "hunter2hunter2", "端口": 22}"#,
                r#"{"用户": "admin", "密码": "[REDACTED]", "端口": 22}"#,
            ),
            ("「密码」：「hunter2hunter2」", "「密码」：「[REDACTED]」"),
            ("password：hunter2hunter2 重试", "password：[REDACTED] 重试"),
            ("X-Api-Key：“0123456789abcdef”", "X-Api-Key：“[REDACTED]”"),
            ("密码：abcd1234。完", "密码：[REDACTED]。完"),
            (
                "旧密码：hunter2hunter2，新密码：hunter3hunter3",
                "旧密码：[REDACTED]，新密码：[REDACTED]",
            ),
            ("密码：[REDACTED]", "密码：[REDACTED]"),
        ] {
            assert_eq!(redact(input), expected, "{input:?}");
        }

        for plain in [
            "密钥：后面是一段中文说明，不是口令",
            "密码：abc1234",
            "**密码**：abc1234",
            "密码：$DB_PASSWORD",
            "密码：**$DB_PASSWORD**",
            "密钥：/Users/me/.ssh/id_ed25519",
            "**密钥**：~/.ssh/id_ed25519",
            "密码是 hunter2hunter2",
            "****密码****：hunter2hunter2",
            "**password**：hunter2hunter2",
        ] {
            assert_eq!(redact(plain), plain, "false positive on {plain:?}");
        }
    }

    #[test]
    fn redaction_masks_command_line_passwords() {
        for (input, output) in [
            (
                concat!("curl -", "u admin:pw1 http://127.0.0.1:8080/api"),
                "curl -u admin:[REDACTED] http://127.0.0.1:8080/api",
            ),
            (
                concat!("curl -", "uadmin:pw1 http://127.0.0.1/api"),
                "curl -uadmin:[REDACTED] http://127.0.0.1/api",
            ),
            (
                concat!("curl -s --us", "er \"admin:my pass's word\" http://h"),
                "curl -s --user \"admin:[REDACTED]\" http://h",
            ),
            (
                "/usr/bin/curl 'http://h/?a=1&b=2' --user=':my pw' -o out",
                "/usr/bin/curl 'http://h/?a=1&b=2' --user=':[REDACTED]' -o out",
            ),
            (
                "curl -u \"$USER\":'pw1' http://h && docker run -u 1000:1000 x",
                "curl -u \"$USER\":'[REDACTED]' http://h && docker run -u 1000:1000 x",
            ),
            (
                "tool --token 'Fake-Pa55!w0rd' --password  \"hunter2hunter2\" run",
                "tool --token '[REDACTED]' --password  \"[REDACTED]\" run",
            ),
            (
                "tool login --password abcd1234 --verbose",
                "tool login --password [REDACTED] --verbose",
            ),
        ] {
            assert_eq!(redact(input), output, "{input:?}");
        }

        for plain in [
            "docker run -u 1000:1000 alpine",
            "curl http://h | docker run -u 1000:1000 alpine",
            "libcurl -u 1000:1000",
            "curl -u admin http://127.0.0.1:8080",
            "curl -u : --negotiate http://h",
            "curl --user-agent foo:bar http://h",
            "curl -u \"$USER:$PASS\" http://h",
            "curl -u admin:./pass.txt http://h",
            "tool --token $TOKEN_VALUE",
            "tool --token <TOKEN>",
            "docker login --password-stdin registry.example.com",
            "tool --password abc1234",
            "--password --verbose",
        ] {
            assert_eq!(redact(plain), plain, "false positive on {plain:?}");
        }
    }

    #[test]
    fn tool_rows_enrich_truncated_calls_diffs_events_and_error_tails() {
        use crate::session_manager::model::{DiffFile, DiffOp, DiffSummary};
        use tempfile::tempdir;

        let dir = tempdir().unwrap();
        let session_file = dir.path().join("s1.jsonl");
        let sidecar = dir.path().join("s1/tool-results/err.txt");
        std::fs::create_dir_all(sidecar.parent().unwrap()).unwrap();
        std::fs::write(&session_file, "{}\n").unwrap();
        let full_err: String = (1..=30)
            .map(|i| {
                if i == 29 {
                    "FAILED tests::tail_panic_marker".to_string()
                } else {
                    format!("progress line {i}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&sidecar, &full_err).unwrap();

        let source = ValidatedSource {
            provider_id: "claude".into(),
            raw: session_file.to_string_lossy().into_owned(),
            location: content::SourceLocation::Path {
                path: session_file.canonicalize().unwrap(),
                root: dir.path().canonicalize().unwrap(),
            },
        };
        let messages = vec![
            message(
                "assistant",
                vec![SessionBlock::ToolCall {
                    id: "c1".into(),
                    raw_name: "Bash".into(),
                    kind: ToolKind::Shell,
                    title: "cd /repo &&…".into(),
                    detail: None,
                    server: None,
                    input_preview: "cd /repo &&\ncargo test --lib tail_marker".into(),
                    input_total_len: 40,
                    input_full: None,
                    diff: Some(DiffSummary {
                        files: vec![
                            DiffFile {
                                path: "src/a.rs".into(),
                                op: DiffOp::Update,
                                added: 1,
                                removed: 0,
                            },
                            DiffFile {
                                path: "src/b.rs".into(),
                                op: DiffOp::Update,
                                added: 2,
                                removed: 1,
                            },
                        ],
                        added: 3,
                        removed: 1,
                        full: None,
                    }),
                    by_user: false,
                }],
            ),
            message(
                "user",
                vec![SessionBlock::ToolResult {
                    call_id: "c1".into(),
                    status: ToolStatus::Error,
                    preview: "progress line 1\nprogress line 2".into(),
                    total_len: full_err.chars().count() as u32,
                    line_count: 30,
                    truncated: true,
                    full: Some(ContentRef::Sidecar {
                        rel_path: "tool-results/err.txt".into(),
                    }),
                    exit_code: Some(101),
                    duration_ms: None,
                    images: Vec::new(),
                    saved_path: None,
                }],
            ),
            message(
                "system",
                vec![SessionBlock::Event {
                    kind: EventKind::Error,
                    text: Some("hook exited with code 2".into()),
                    url: None,
                    full: None,
                }],
            ),
        ];

        let rows = tool_rows_with_source(&messages, Some(&source));
        assert_eq!(rows.len(), 3);
        assert!(rows[0].text.contains("src/a.rs, src/b.rs"));
        assert!(rows[0].text.contains("tail_marker"));
        assert!(rows[1].text.contains("progress line 1"));
        assert!(rows[1].text.contains("FAILED tests::tail_panic_marker"));
        assert_eq!(rows[2].text, "[error] hook exited with code 2");
    }
}
