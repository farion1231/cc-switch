//! OpenCode gateway compatibility and Command Code session ids.

use super::*;
use crate::proxy::{
    model_mapper::ModelMapping, providers::get_claude_api_format,
    thinking_optimizer::thinking_cannot_be_disabled,
};

/// Whether the upstream belongs to the OpenCode gateway (`opencode.ai`).
///
/// That gateway (<https://opencode.ai/docs/go/>) expects clients to identify
/// themselves with a `User-Agent` and to carry a **stable per-conversation**
/// session id in `x-opencode-session`; a request without the session header is
/// rejected with `400 MissingSessionID`. Claude Code and Codex already send
/// headers the gateway recognises, Claude Desktop does not - the proxy fills
/// the gap (see the injection site in `forward`).
pub(super) fn is_opencode_upstream(upstream_host: Option<&str>) -> bool {
    host_is_in_domain(upstream_host, "opencode.ai")
}

// Ordinary XML requests can also stop at </block>. Check the classifier's two verdicts
// in the system prompt, never in user messages.
fn has_block_verdicts(system: &Value) -> bool {
    let contains = |verdict: &str| match system {
        Value::String(text) => text.contains(verdict),
        Value::Array(blocks) => blocks.iter().any(|block| {
            block["text"]
                .as_str()
                .is_some_and(|text| text.contains(verdict))
        }),
        _ => false,
    };
    contains("<block>yes</block>") && contains("<block>no</block>")
}

/// Claude Code can omit `thinking` on Auto Mode's Stage-1 classifier (64 + 2048 tokens).
/// OpenCode may then spend the budget or hit `</block>` before emitting a verdict.
pub(super) fn should_disable_classifier_thinking(
    attempt: &Attempt<'_>,
    body: &Value,
    keep_resolved_model: bool,
) -> bool {
    let stage_one = matches!(attempt.app_type, AppType::Claude)
        && matches!(body.get("stream"), None | Some(Value::Bool(false)))
        && body["thinking"].is_null()
        && body["output_config"]["effort"].is_null()
        && body["reasoning_effort"].is_null()
        && body["max_tokens"] == 2112
        && body["stop_sequences"]
            .as_array()
            .is_some_and(|stops| stops.as_slice() == ["</block>"])
        && body
            .get("tools")
            .is_none_or(|tools| tools.as_array().is_some_and(Vec::is_empty));
    if !stage_one
        || !is_claude_messages_path(split_endpoint_and_query(attempt.endpoint).0)
        || get_claude_api_format(attempt.provider) != "anthropic"
    {
        return false;
    }

    let Ok(base_url) = attempt.adapter.extract_base_url(attempt.provider) else {
        return false;
    };
    if !base_url
        .parse::<http::Uri>()
        .is_ok_and(|uri| is_opencode_upstream(uri.host()))
        || is_managed_copilot_request(attempt.app_type, attempt.provider, &base_url)
        || !has_block_verdicts(&body["system"])
    {
        return false;
    }

    // Local body overrides are applied after both route mapping and Stack resolution.
    if let Some(model) = attempt
        .provider
        .meta
        .as_ref()
        .and_then(|meta| meta.local_proxy_request_overrides.as_ref())
        .and_then(|overrides| overrides.body.as_ref())
        .and_then(|patch| patch.get("model"))
    {
        return model
            .as_str()
            .is_some_and(|model| !thinking_cannot_be_disabled(model));
    }

    // Stack requests already carry the upstream model. Other routes map it later in forward_once.
    let Some(model) = body["model"].as_str() else {
        return false;
    };
    let mapped = (!keep_resolved_model)
        .then(|| ModelMapping::from_provider(attempt.provider).map_model(model));
    !thinking_cannot_be_disabled(mapped.as_deref().unwrap_or(model))
}

/// Whether the upstream is Command Code's Provider API (`commandcode.ai`).
///
/// Since 2026-12-23 it answers GOAT / Pro / Max plan requests that carry no
/// session id with `400 session_id_required`
/// (<https://commandcode.ai/docs/provider>).
pub(super) fn is_command_code_upstream(upstream_host: Option<&str>) -> bool {
    host_is_in_domain(upstream_host, "commandcode.ai")
}

/// Whether `authority` (with or without a port) is `domain` or a subdomain of it.
fn host_is_in_domain(authority: Option<&str>, domain: &str) -> bool {
    authority
        .map(|host| {
            let host = host.rsplit_once(':').map_or(host, |(h, _)| h);
            host.trim_matches(['[', ']']).to_ascii_lowercase()
        })
        .is_some_and(|host| {
            host.strip_suffix(domain)
                .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('.'))
        })
}

/// Derive a session id that stays **stable within one conversation**: a digest
/// of the system prompt plus the first user message.
///
/// The gateway uses the session id for upstream routing and prompt caching, so
/// it must not change between the turns of a conversation. Claude Desktop hands
/// CC Switch a fresh id on every request, which defeats that; hashing the
/// conversation prefix keeps the id stable while still separating conversations.
pub(super) fn conversation_fingerprint(body: &Value) -> Option<String> {
    let mut hasher = Sha256::new();
    let mut fed = false;
    if let Some(system) = body.get("system") {
        hasher.update(without_cache_control(system).to_string().as_bytes());
        fed = true;
    }
    if let Some(first_user) = body
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|messages| {
            messages
                .iter()
                .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))
        })
    {
        hasher.update(without_cache_control(first_user).to_string().as_bytes());
        fed = true;
    }
    if !fed {
        return None;
    }
    let digest = format!("{:x}", hasher.finalize());
    Some(format!("ccsw-{}", &digest[..32]))
}

/// A stable session header the client already sends and the gateway recognises
/// natively (Claude Code, Codex). Checked before deriving an id of our own.
pub(super) fn native_session_header(headers: &http::HeaderMap) -> Option<&str> {
    first_non_blank_header(
        headers,
        &[
            "x-claude-code-session-id",
            "session-id",
            "session_id",
            "x-session-id",
        ],
    )
}

fn first_non_blank_header<'a>(headers: &'a http::HeaderMap, names: &[&str]) -> Option<&'a str> {
    names.iter().find_map(|name| {
        headers
            .get(*name)?
            .to_str()
            .ok()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    })
}

/// Every header Command Code reads a session id from
/// (<https://commandcode.ai/docs/provider#headers-accepted>).
pub(super) const COMMAND_CODE_SESSION_HEADERS: &[&str] = &[
    "commandcode-session-id",
    "x-claude-code-session-id",
    "session-id",
    "session_id",
    "x-session-affinity",
    "x-deepseek-harness-session-id",
    "agent-session-id",
    "x-session-id",
];

/// Add `commandcode-session-id` when the finished outbound headers carry no
/// session id Command Code recognises. Claude Code and Codex send their own, so
/// their requests stay untouched. What still needs one is Claude Desktop's
/// availability probe, and Codex converted to Anthropic, whose session headers
/// are stripped on the way out.
pub(super) fn fill_command_code_session(outbound: &mut http::HeaderMap, session: Option<String>) {
    if first_non_blank_header(outbound, COMMAND_CODE_SESSION_HEADERS).is_some() {
        return;
    }
    if let Some(value) = session.and_then(|id| http::HeaderValue::from_str(&id).ok()) {
        outbound.insert("commandcode-session-id", value);
    }
}

/// Pick the session id to send, most stable identity first: a native
/// session header the client already sends, the client-provided session id, the
/// conversation fingerprint, then the generated id.
pub(super) fn pick_gateway_session<'a>(
    native: Option<&'a str>,
    client_provided: Option<&'a str>,
    fingerprint: Option<&'a str>,
    generated: &'a str,
) -> Option<String> {
    [native, client_provided, fingerprint, Some(generated)]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|value| !value.is_empty())
        .map(str::to_string)
}

/// Clone `value` without any `cache_control` key, at any depth.
///
/// Clients move that marker between messages as the conversation grows (Claude
/// Code puts it on the first user message, then on the last one), so hashing it
/// would change the session id once, mid-conversation.
pub(super) fn without_cache_control(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, _)| key.as_str() != "cache_control")
                .map(|(key, value)| (key.clone(), without_cache_control(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_cache_control).collect()),
        other => other.clone(),
    }
}
