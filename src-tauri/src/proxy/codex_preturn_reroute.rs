//! Codex 换模型时那次「先用上一轮模型压缩」的请求失败后，改发给用户新选的模型。
//!
//! Codex 在上一轮和本轮模型的 `comp_hash` 不同（或换到窗口更小的模型）时，先用**上一轮的
//! 模型**压缩一次，再把这一轮发给新模型（codex-rs `maybe_run_previous_model_inline_compact`）。
//! 上一轮那家不可用（额度用完、限流、已停用、已移出聚合）时压缩失败；provider 表名不是
//! "OpenAI"、或盘上没有登录时，Codex 不会改用当前模型重试，会话记录也不更新，于是每一轮都
//! 卡在旧模型上，只能新建会话（#8911）。
//!
//! 压缩请求里只有旧模型的名字，没有用户新选的那个；但 Codex 在发请求之前已经把新模型写进了
//! 自己的状态库（`threads.model`），请求的元数据里带着会话 id，按它能查出来。所以这里只做
//! 一件事：这次压缩在产出任何内容之前失败时（上游报错、本地拦截，或旧模型在聚合里已经解不
//! 出来），把同一个请求改发给新模型所在的那家。Codex 看到压缩成功，接着把这一轮发给新模型，
//! 记录随之更新，之后不再回头找旧模型。
//!
//! 退出聚合、改用普通路由之后也会卡住：旧会话的上一轮是 `ccs-` 开头的聚合模型，路由模式不认
//! 这个名字，压缩请求在解析模型时就被拒。这种同样改发给新模型，也就是当前路由的那家。直连
//! 不经过这里，管不到。
//!
//! 只动已经失败的请求：正常的请求不克隆、不改写，查不到新模型时原样报错。接入点在
//! `handlers.rs` 的 `reroute_preturn_switch_compaction`。

use axum::http::HeaderMap;
use serde_json::Value;

use super::ProxyError;

/// 请求头和 `client_metadata` 里都有一份的回合元数据（JSON 字符串）。
const TURN_METADATA: &str = "x-codex-turn-metadata";

/// 认出「换模型触发的回合前压缩」，返回它所属的会话 id。
///
/// 元数据与 codex-rs `analytics` 的取值一致：`request_kind = "compaction"`，
/// `compaction.trigger = "auto"`、`phase = "pre_turn"`，`reason` 是 `comp_hash_changed` 或
/// `model_downshift`（两者都用上一轮的模型）。`/compact`、上下文满了触发的压缩用的是当前模型，
/// 不在此列。请求体里的那份优先，没有才看请求头。
pub(crate) fn switch_compaction_thread(body: &Value, headers: &HeaderMap) -> Option<String> {
    let raw = body
        .get("client_metadata")
        .and_then(|metadata| metadata.get(TURN_METADATA))
        .and_then(Value::as_str)
        .or_else(|| headers.get(TURN_METADATA)?.to_str().ok())?;
    // 每个 Codex 请求都会走到这里：先用子串挡掉绝大多数，再解析。
    if !raw.contains("pre_turn") {
        return None;
    }
    let metadata: Value = serde_json::from_str(raw).ok()?;
    if metadata.get("request_kind").and_then(Value::as_str) != Some("compaction") {
        return None;
    }
    let compaction = metadata.get("compaction")?;
    let field = |name: &str| compaction.get(name).and_then(Value::as_str);
    if field("trigger") != Some("auto")
        || field("phase") != Some("pre_turn")
        || !matches!(
            field("reason"),
            Some("comp_hash_changed" | "model_downshift")
        )
    {
        return None;
    }
    metadata
        .get("thread_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

/// 这个错误说明「上一轮那家现在用不了」，值得换新模型再试一次。
///
/// 请求本身有问题（太大、解析不了）换一家也一样，不试；没列出来的新错误默认不试。
pub(crate) fn worth_rerouting(error: &ProxyError) -> bool {
    matches!(
        error,
        ProxyError::UpstreamError { .. }
            | ProxyError::ForwardFailed(_)
            | ProxyError::Timeout(_)
            | ProxyError::MaxRetriesExceeded
            | ProxyError::AuthError(_)
            | ProxyError::NoAvailableProvider
            | ProxyError::AllProvidersCircuitOpen
            | ProxyError::NoProvidersConfigured
            | ProxyError::ConfigError(_)
            | ProxyError::TransformError(_)
            | ProxyError::CodexQuotaProtection(_)
            | ProxyError::CodexOfficialLoginPaused
    )
}

/// Codex 记下的这个会话当前选的模型（读 Codex 自己的状态库，做磁盘 IO，放到阻塞线程里调）。
pub(crate) fn selected_model(thread_id: &str) -> Option<String> {
    let config_dir = crate::codex_config::get_codex_config_dir();
    let config_text =
        std::fs::read_to_string(crate::codex_config::get_codex_config_path()).unwrap_or_default();
    crate::codex_state_db::thread_model(&config_dir, &config_text, thread_id)
}

/// 去掉 `input` 里的 `additional_tools` 条目，返回是否去掉了。
///
/// 这次请求是按**上一轮模型**那一行的配置构造的。官方原生行开着 Responses Lite，工具声明不在
/// 顶层 `tools`，而是 `input` 里的一个 `additional_tools` 条目，里面是 Code Mode 的 custom
/// 工具 `exec`。新模型那一行没有这个工具，不认 custom 工具的上游会整个请求拒掉（实测 Kimi：
/// `Unsupported custom tool: 'exec'`）。压缩回合只要一段摘要、不调用工具，去掉之后就是第三方
/// 行自己做本地压缩时的样子（顶层 `tools: []`、历史里的调用条目照旧）。
///
/// 只在改发给非官方的那家时调用；发给官方的请求不动。
pub(crate) fn drop_previous_model_tool_carriers(body: &mut Value) -> bool {
    let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return false;
    };
    let before = input.len();
    input.retain(|item| item.get("type").and_then(Value::as_str) != Some("additional_tools"));
    input.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn metadata(reason: &str, phase: &str, trigger: &str) -> String {
        json!({
            "thread_id": "01a2ac31-f80a-7822-86ae-96b8ac45ed6e",
            "request_kind": "compaction",
            "compaction": {
                "trigger": trigger,
                "reason": reason,
                "implementation": "responses",
                "phase": phase,
            },
        })
        .to_string()
    }

    fn body_with(metadata: &str) -> Value {
        json!({ "model": "gpt-6.2-sol", "client_metadata": { TURN_METADATA: metadata } })
    }

    #[test]
    fn recognizes_the_compaction_codex_runs_on_the_previous_model() {
        for reason in ["comp_hash_changed", "model_downshift"] {
            let body = body_with(&metadata(reason, "pre_turn", "auto"));
            assert_eq!(
                switch_compaction_thread(&body, &HeaderMap::new()).as_deref(),
                Some("01a2ac31-f80a-7822-86ae-96b8ac45ed6e"),
                "{reason}"
            );
        }
    }

    #[test]
    fn falls_back_to_the_header_copy() {
        let mut headers = HeaderMap::new();
        headers.insert(
            TURN_METADATA,
            metadata("comp_hash_changed", "pre_turn", "auto")
                .parse()
                .unwrap(),
        );
        let body = json!({ "model": "gpt-6.2-sol" });
        assert!(switch_compaction_thread(&body, &headers).is_some());
    }

    #[test]
    fn ignores_compactions_that_already_use_the_current_model() {
        // /compact、上下文满了、回合中途的压缩都用当前模型，换不换都一样。
        for (reason, phase, trigger) in [
            ("user_requested", "standalone_turn", "manual"),
            ("context_limit", "pre_turn", "auto"),
            ("context_limit", "mid_turn", "auto"),
            ("comp_hash_changed", "mid_turn", "auto"),
            ("comp_hash_changed", "pre_turn", "manual"),
        ] {
            let body = body_with(&metadata(reason, phase, trigger));
            assert_eq!(
                switch_compaction_thread(&body, &HeaderMap::new()),
                None,
                "{reason}/{phase}/{trigger}"
            );
        }
    }

    #[test]
    fn ignores_ordinary_turns_and_broken_metadata() {
        let turn = json!({ "thread_id": "t", "request_kind": "turn" }).to_string();
        let no_thread = json!({
            "request_kind": "compaction",
            "compaction": { "trigger": "auto", "reason": "comp_hash_changed", "phase": "pre_turn" },
        })
        .to_string();
        for raw in [
            turn.as_str(),
            no_thread.as_str(),
            "pre_turn but not json",
            "",
        ] {
            assert_eq!(
                switch_compaction_thread(&body_with(raw), &HeaderMap::new()),
                None,
                "{raw}"
            );
        }
        assert_eq!(
            switch_compaction_thread(&json!({ "model": "gpt-6.2-sol" }), &HeaderMap::new()),
            None
        );
    }

    #[test]
    fn reroutes_when_the_previous_upstream_is_unusable_not_when_the_request_is_bad() {
        for status in [401, 402, 403, 404, 429, 500, 503] {
            assert!(worth_rerouting(&ProxyError::UpstreamError {
                status,
                body: None
            }));
        }
        assert!(worth_rerouting(&ProxyError::Timeout("t".into())));
        assert!(worth_rerouting(&ProxyError::ForwardFailed("f".into())));
        assert!(worth_rerouting(&ProxyError::CodexOfficialLoginPaused));
        assert!(worth_rerouting(&ProxyError::CodexQuotaProtection(
            "q".into()
        )));

        assert!(!worth_rerouting(&ProxyError::InvalidRequest("bad".into())));
        assert!(!worth_rerouting(&ProxyError::RequestBodyTooLarge(1)));
        assert!(!worth_rerouting(&ProxyError::Internal("bug".into())));
    }

    #[test]
    fn drops_only_the_previous_models_tool_carrier() {
        let mut body = json!({
            "model": "k3",
            "tools": [],
            "input": [
                { "type": "additional_tools", "role": "developer", "tools": [{ "type": "custom", "name": "exec" }] },
                { "type": "message", "role": "user", "content": [] },
                { "type": "custom_tool_call", "name": "exec", "call_id": "c1", "input": "x" },
                { "type": "custom_tool_call_output", "call_id": "c1", "output": "y" },
                { "type": "reasoning", "encrypted_content": "opaque" },
            ],
        });
        assert!(drop_previous_model_tool_carriers(&mut body));
        let types: Vec<_> = body["input"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["type"].as_str().unwrap())
            .collect();
        assert_eq!(
            types,
            [
                "message",
                "custom_tool_call",
                "custom_tool_call_output",
                "reasoning"
            ]
        );
        // 第二次没有可去的，请求一个字节都不变。
        let again = body.clone();
        assert!(!drop_previous_model_tool_carriers(&mut body));
        assert_eq!(body, again);
        assert!(!drop_previous_model_tool_carriers(
            &mut json!({ "model": "k3" })
        ));
    }
}
