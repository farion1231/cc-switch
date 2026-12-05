//! Usage script execution
//!
//! Handles executing and formatting usage query results.

use crate::app_config::AppType;
use crate::error::AppError;
use crate::provider::{UsageData, UsageResult, UsageScript};
use crate::settings;
use crate::store::AppState;
use crate::usage_script;

/// 日志用的错误文本：HTTP 错误只留状态（正文是上游回显、截断过，没法可靠脱敏）；其余
/// 文本里的 URL 只留 origin（请求错误会带上完整地址，凭据可能在路径或查询参数里），
/// 再按已知凭据精确脱敏。
fn usage_error_for_log(
    text: &str,
    api_key: &str,
    access_token: Option<&str>,
    user_id: Option<&str>,
) -> String {
    // 从协议头一直吃到下一个空白：路径和查询里可能有括号、引号，提前截断会把后面的
    // 凭据漏出去。宁可把紧跟的标点一起吞掉，日志只剩 origin。
    static URL_RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)[a-z][a-z0-9+.-]*://\S+").expect("valid regex")
    });
    let text = match text.strip_prefix("HTTP ") {
        Some(rest) => {
            let status = rest.split(" : ").next().unwrap_or(rest);
            return format!("HTTP {status}（响应正文未记录）");
        }
        None => text,
    };
    let without_urls = URL_RE.replace_all(text, |caps: &regex::Captures<'_>| {
        crate::redact_url_origin_for_log(&caps[0])
    });
    let secrets: Vec<String> = [Some(api_key), access_token, user_id]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    crate::redact_known_secrets_strict(&without_urls, &secrets)
}

/// Execute usage script and format result (private helper method)
pub(crate) async fn execute_and_format_usage_result(
    script_code: &str,
    api_key: &str,
    base_url: &str,
    timeout: u64,
    access_token: Option<&str>,
    user_id: Option<&str>,
    template_type: Option<&str>,
) -> Result<UsageResult, AppError> {
    match usage_script::execute_usage_script(
        script_code,
        api_key,
        base_url,
        timeout,
        access_token,
        user_id,
        template_type,
    )
    .await
    {
        Ok(data) => {
            let format_error = |e: serde_json::Error| {
                log::warn!(
                    "[Usage] 用量脚本返回的数据格式错误 ({}): {}",
                    crate::redact_url_origin_for_log(base_url),
                    usage_error_for_log(&e.to_string(), api_key, access_token, user_id)
                );
                AppError::localized(
                    "usage_script.data_format_error",
                    format!("数据格式错误: {e}"),
                    format!("Data format error: {e}"),
                )
            };
            let usage_list: Vec<UsageData> = if data.is_array() {
                serde_json::from_value(data).map_err(format_error)?
            } else {
                let single: UsageData = serde_json::from_value(data).map_err(format_error)?;
                vec![single]
            };

            Ok(UsageResult {
                failure_kind: None,
                success: true,
                data: Some(usage_list),
                error: None,
            })
        }
        Err(err) => {
            // 失败原因前端已经显示，这里留一条日志方便事后排查（#7098）。只记 origin，
            // 错误文本按已知凭据脱敏。
            log::warn!(
                "[Usage] 用量脚本查询失败 ({}): {}",
                crate::redact_url_origin_for_log(base_url),
                usage_error_for_log(&err.to_string(), api_key, access_token, user_id)
            );

            // 瞬时传输失败（send 失败/超时、读体中断）以 Err 传播，让前端 invoke
            // reject → react-query retry 并保留上次成功值；按错误 key 判定而非
            // 文案匹配。其余脚本/配置/HTTP 业务错误折叠成 success:false 展示文案。
            if is_transport_error(&err) {
                return Err(err);
            }

            // 上游 5xx / 429 是瞬时；其余脚本、配置、HTTP 业务错误是确定性的
            let failure_kind = matches!(
                &err,
                AppError::Localized { key, .. } if *key == usage_script::HTTP_UNAVAILABLE_ERROR_KEY
            )
            .then_some(crate::services::quota::QuotaFailureKind::Transient);

            let lang = settings::get_settings()
                .language
                .unwrap_or_else(|| "zh".to_string());

            let msg = match err {
                AppError::Localized { zh, en, .. } => {
                    if lang == "en" || lang == "de" || lang == "tr" || lang == "ko" || lang == "ru"
                    {
                        en
                    } else {
                        zh
                    }
                }
                other => other.to_string(),
            };

            Ok(UsageResult {
                failure_kind,
                success: false,
                data: None,
                error: Some(msg),
            })
        }
    }
}

/// 脚本的请求发不出去、响应读到一半断了：传输层失败，按错误 key 认。
fn is_transport_error(err: &AppError) -> bool {
    matches!(
        err,
        AppError::Localized { key, .. }
            if matches!(
                *key,
                "usage_script.request_failed" | "usage_script.read_response_failed"
            )
    )
}

/// 脚本查询以报错告终时归哪一类：只有传输层失败是瞬时；供应商不存在、没配脚本、没启用、
/// 数据格式不对都是配置问题，重试也一样。
pub(crate) fn usage_fetch_error(err: AppError) -> crate::services::quota::QuotaFetchError {
    use crate::services::quota::QuotaFetchError;
    if is_transport_error(&err) {
        QuotaFetchError::transient(err.to_string())
    } else {
        QuotaFetchError::config(err.to_string())
    }
}

/// Resolve `(api_key, base_url)` for the JS-script path: explicit non-empty
/// script values win, otherwise fall back to the provider's stored config via
/// `Provider::resolve_usage_credentials` — the same per-app resolver the
/// native balance/coding-plan path and the frontend `getProviderCredentials`
/// use, so `{{apiKey}}`/`{{baseUrl}}` match what the UI shows for them.
fn resolve_script_credentials(
    app_type: &AppType,
    provider: &crate::provider::Provider,
    api_key: Option<&str>,
    base_url: Option<&str>,
) -> (String, String) {
    let (provider_base_url, provider_api_key) = provider.resolve_usage_credentials(app_type);

    let api_key = api_key
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or(provider_api_key);

    let base_url = base_url
        .map(str::trim)
        .filter(|value| !value.is_empty())
        // Trim like the provider path so `{{baseUrl}}/path` never doubles the slash.
        .map(|value| value.trim_end_matches('/').to_owned())
        .unwrap_or(provider_base_url);

    // Qoder 的 Key 可以写成 `${VAR}` 引用环境变量，脚本里显式填的也按同样规则解析。
    let api_key = if matches!(app_type, AppType::Qoder) {
        crate::qoder_config::resolve_credential(&api_key)
    } else {
        api_key
    };
    (api_key, base_url)
}

fn load_usage_provider(
    state: &AppState,
    app_type: &AppType,
    provider_id: &str,
) -> Result<Option<crate::provider::Provider>, AppError> {
    let mut provider = state
        .db
        .get_provider_rows(app_type)?
        .get(provider_id)?
        .cloned();
    // Qoder 的地址和 Key 以 settings.json 为准：在 Qoder 里改过之后，不等刷新列表也按新的查。
    if matches!(app_type, AppType::Qoder) {
        if let Some(provider) = provider.as_mut() {
            if let Some(native) =
                crate::qoder_models::providers(crate::qoder_config::current_edition())?
                    .shift_remove(provider_id)
            {
                provider.settings_config = native;
            }
        }
    }
    Ok(provider)
}

/// Query provider usage (using saved script configuration)
pub async fn query_usage(
    state: &AppState,
    app_type: AppType,
    provider_id: &str,
) -> Result<UsageResult, AppError> {
    let (script_code, timeout, api_key, base_url, access_token, user_id, template_type) = {
        let provider = load_usage_provider(state, &app_type, provider_id)?;
        let provider = provider.as_ref().ok_or_else(|| {
            AppError::localized(
                "provider.not_found",
                format!("供应商不存在: {provider_id}"),
                format!("Provider not found: {provider_id}"),
            )
        })?;

        let usage_script = provider
            .meta
            .as_ref()
            .and_then(|m| m.usage_script.as_ref())
            .ok_or_else(|| {
                AppError::localized(
                    "provider.usage.script.missing",
                    "未配置用量查询脚本",
                    "Usage script is not configured",
                )
            })?;
        if !usage_script.enabled {
            return Err(AppError::localized(
                "provider.usage.disabled",
                "用量查询未启用",
                "Usage query is disabled",
            ));
        }

        // Get credentials: prioritize UsageScript values, fallback to provider config
        let (api_key, base_url) = resolve_script_credentials(
            &app_type,
            provider,
            usage_script.api_key.as_deref(),
            usage_script.base_url.as_deref(),
        );

        (
            usage_script.code.clone(),
            usage_script.timeout.unwrap_or(10),
            api_key,
            base_url,
            usage_script.access_token.clone(),
            usage_script.user_id.clone(),
            usage_script.template_type.clone(),
        )
    };

    execute_and_format_usage_result(
        &script_code,
        &api_key,
        &base_url,
        timeout,
        access_token.as_deref(),
        user_id.as_deref(),
        template_type.as_deref(),
    )
    .await
}

/// Test usage script (using temporary script content, not saved)
#[allow(clippy::too_many_arguments)]
pub async fn test_usage_script(
    state: &AppState,
    app_type: AppType,
    provider_id: &str,
    script_code: &str,
    timeout: u64,
    api_key: Option<&str>,
    base_url: Option<&str>,
    access_token: Option<&str>,
    user_id: Option<&str>,
    template_type: Option<&str>,
) -> Result<UsageResult, AppError> {
    let provider = load_usage_provider(state, &app_type, provider_id)?;
    let provider = provider.as_ref().ok_or_else(|| {
        AppError::localized(
            "provider.not_found",
            format!("供应商不存在: {provider_id}"),
            format!("Provider not found: {provider_id}"),
        )
    })?;

    // Resolve like the real query so testing matches what a saved script does:
    // explicit values win, empty ones fall back to the provider config.
    let (api_key, base_url) = resolve_script_credentials(&app_type, provider, api_key, base_url);

    execute_and_format_usage_result(
        script_code,
        &api_key,
        &base_url,
        timeout,
        access_token,
        user_id,
        template_type,
    )
    .await
}

/// Validate UsageScript configuration (boundary checks)
pub(crate) fn validate_usage_script(script: &UsageScript) -> Result<(), AppError> {
    // Validate auto query interval (0-1440 minutes, max 24 hours)
    if let Some(interval) = script.auto_query_interval {
        if interval > 1440 {
            return Err(AppError::localized(
                "usage_script.interval_too_large",
                format!("自动查询间隔不能超过 1440 分钟（24小时），当前值: {interval}"),
                format!(
                    "Auto query interval cannot exceed 1440 minutes (24 hours), current: {interval}"
                ),
            ));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::resolve_script_credentials;
    use super::usage_fetch_error;
    use crate::error::AppError;
    use crate::services::quota::QuotaFailureKind;

    /// 脚本查询以报错告终时的类别：只有请求发不出去、响应读不完是瞬时，按错误 key 认；
    /// 文案里带不带「network」「timeout」都不算数。
    #[test]
    fn script_query_errors_are_transient_only_for_transport_failures() {
        let localized =
            |key: &'static str| AppError::localized(key, "网络 超时", "network timeout");
        let cases = [
            (
                localized("usage_script.request_failed"),
                QuotaFailureKind::Transient,
            ),
            (
                localized("usage_script.read_response_failed"),
                QuotaFailureKind::Transient,
            ),
            (
                localized("provider.not_found"),
                QuotaFailureKind::ConfigError,
            ),
            (
                localized("provider.usage.script.missing"),
                QuotaFailureKind::ConfigError,
            ),
            (
                localized("provider.usage.disabled"),
                QuotaFailureKind::ConfigError,
            ),
            (
                localized("usage_script.data_format_error"),
                QuotaFailureKind::ConfigError,
            ),
            (
                AppError::Message("Network error: timed out".to_string()),
                QuotaFailureKind::ConfigError,
            ),
        ];
        for (error, expected) in cases {
            let label = format!("{error:?}");
            assert_eq!(usage_fetch_error(error).kind, expected, "{label}");
        }
    }

    use crate::app_config::AppType;
    use crate::provider::Provider;
    use serde_json::json;

    fn provider_with_settings(settings_config: serde_json::Value) -> Provider {
        Provider::with_id(
            "provider-1".to_string(),
            "Provider".to_string(),
            settings_config,
            None,
        )
    }

    #[test]
    fn script_values_override_provider_credentials() {
        let provider = provider_with_settings(json!({
            "env": {
                "ANTHROPIC_AUTH_TOKEN": "provider-key",
                "ANTHROPIC_BASE_URL": "https://provider.example.com/"
            }
        }));

        let (api_key, base_url) = resolve_script_credentials(
            &AppType::Claude,
            &provider,
            Some(" script-key "),
            Some(" https://script.example.com/ "),
        );
        assert_eq!(api_key, "script-key");
        assert_eq!(base_url, "https://script.example.com");
    }

    #[test]
    fn empty_script_values_fall_back_to_provider_credentials() {
        let provider = provider_with_settings(json!({
            "env": {
                "ANTHROPIC_AUTH_TOKEN": "provider-key",
                "ANTHROPIC_BASE_URL": "https://provider.example.com/"
            }
        }));

        let (api_key, base_url) =
            resolve_script_credentials(&AppType::Claude, &provider, Some(""), None);
        assert_eq!(api_key, "provider-key");
        assert_eq!(base_url, "https://provider.example.com");
    }

    #[test]
    fn codex_fallback_reads_auth_and_config_toml() {
        let provider = provider_with_settings(json!({
            "auth": {
                "OPENAI_API_KEY": "openai-key"
            },
            "config": r#"model_provider = "azure"

[model_providers.azure]
base_url = "https://azure.example.com/v1/"

[model_providers.other]
base_url = "https://other.example.com/v1"
"#
        }));

        let (api_key, base_url) =
            resolve_script_credentials(&AppType::Codex, &provider, None, None);
        assert_eq!(api_key, "openai-key");
        assert_eq!(base_url, "https://azure.example.com/v1");
    }
}

#[cfg(test)]
mod usage_log_tests {
    use super::usage_error_for_log;

    #[test]
    fn usage_error_log_drops_url_path_query_and_known_secrets() {
        let text = "error sending request for url (https://relay.example/sk-path-secret/v1/usage?token=q-secret): connection refused; key sk-live-123";
        let logged = usage_error_for_log(text, "sk-live-123", None, None);
        assert!(!logged.contains("sk-path-secret"), "{logged}");
        assert!(!logged.contains("q-secret"), "{logged}");
        assert!(!logged.contains("sk-live-123"), "{logged}");
        assert!(logged.contains("https://relay.example"), "{logged}");
        assert!(logged.contains("connection refused"), "{logged}");

        let with_parens = "error sending request for url (https://relay.example/v1/usage?label=(default)&token=q-secret)";
        let logged = usage_error_for_log(with_parens, "unrelated-key", None, None);
        assert!(!logged.contains("q-secret"), "{logged}");
        assert!(logged.contains("https://relay.example"), "{logged}");

        let cjk = "请求https://relay.example/path-secret/usage?token=query-secret失败";
        let logged = usage_error_for_log(cjk, "unrelated-key", None, None);
        assert!(!logged.contains("path-secret"), "{logged}");
        assert!(!logged.contains("query-secret"), "{logged}");

        let http = "HTTP 401 Unauthorized : {\"error\":\"bad key sk-live-1234567890abc";
        let logged = usage_error_for_log(http, "sk-live-1234567890abcdef", None, None);
        assert_eq!(logged, "HTTP 401 Unauthorized（响应正文未记录）");
    }
}
