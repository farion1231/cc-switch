//! 把供应商卡片复制到另一个应用：只读源卡片里存着的字段（不执行命令、不展开引用），
//! 再用深链导入的构造函数生成目标应用的卡片。结果只是新增表单的预填内容，由目标应用的
//! 新增表单编辑后，按普通新增保存。

use crate::app_config::AppType;
use crate::deeplink::{
    build_provider_from_request, namespace_kimi_models, ApiFormat, DeepLinkImportRequest,
};
use crate::error::AppError;
use crate::provider::Provider;
use crate::proxy::{model_mapper::strip_one_m_suffix_for_upstream, providers};
use crate::services::provider::{agy_direct, copilot_direct};
use crate::store::AppState;
use serde::Serialize;
use serde_json::{json, Value};

/// 深链 `apiFormat` 的取值，和 `ApiFormat` 一一对应。
const FORMATS: [(ApiFormat, &str); 4] = [
    (ApiFormat::Anthropic, "anthropic"),
    (ApiFormat::OpenAiChat, "openai_chat"),
    (ApiFormat::OpenAiResponses, "openai_responses"),
    (ApiFormat::GeminiNative, "gemini_native"),
];

/// WorkBuddy、CodeBuddy 存的是完整的 Chat Completions 地址。
const CHAT_PATH: &str = "/chat/completions";

#[derive(Serialize)]
pub(crate) struct Draft {
    provider: Provider,
    /// 目标应用不支持源协议、改用了它的默认协议时才有，前端据此提示用户。
    #[serde(skip_serializing_if = "Option::is_none")]
    fallback: Option<Fallback>,
}

/// 协议回落：取值同 `FORMATS` 里的名字。
#[derive(Debug, Serialize, PartialEq)]
pub(crate) struct Fallback {
    from: &'static str,
    to: &'static str,
}

/// 从源卡片读出的、能搬到别的应用的字段。
#[derive(Debug, Default)]
struct Fields {
    endpoint: String,
    key: String,
    format: Option<ApiFormat>,
    model: String,
    haiku: String,
    sonnet: String,
    opus: String,
}

fn text(node: &Value, paths: &[&str]) -> String {
    paths
        .iter()
        .find_map(|path| {
            node.pointer(path)?
                .as_str()
                .map(str::trim)
                .filter(|v| !v.is_empty())
        })
        .unwrap_or("")
        .to_owned()
}

/// 应用配置里的协议值换回 `ApiFormat`；不认识时为 `None`。
fn format_of(app: &AppType, native: &str) -> Option<ApiFormat> {
    FORMATS
        .iter()
        .map(|(format, _)| *format)
        .find(|format| format.native_value(app) == Some(native))
}

/// `models` 里第一个没停用的模型（数组或以模型为键的表）。
fn first_model(node: &Value) -> String {
    let pick = |key: &str, item: &Value| {
        if item.get("disabled") == Some(&Value::Bool(true)) {
            return None;
        }
        let id = text(item, &["/model", "/id"]);
        let id = if id.is_empty() {
            item.as_str().unwrap_or(key).trim().to_owned()
        } else {
            id
        };
        (!id.is_empty()).then_some(id)
    };
    match node.get("models") {
        Some(Value::Array(list)) => list.iter().find_map(|item| pick("", item)),
        Some(Value::Object(map)) => map.iter().find_map(|(key, item)| pick(key, item)),
        _ => None,
    }
    .unwrap_or_default()
}

fn is_login_card(app: &AppType, card: &Provider) -> bool {
    card.has_official_category()
        || card.uses_managed_account_auth()
        || match app {
            AppType::Codex => providers::is_codex_official_provider(card),
            AppType::Copilot => copilot_direct::is_official(card),
            AppType::Agy => agy_direct::is_official(card),
            AppType::Kimi => crate::kimi_config::is_official_provider(&card.settings_config),
            _ => false,
        }
}

fn read(app: &AppType, card: &Provider) -> Result<Fields, AppError> {
    use AppType::*;
    let mut node = &card.settings_config;
    if *app == OpenCode && !matches!(card.category.as_deref(), Some("omo" | "omo-slim")) {
        node = crate::opencode_config::provider_fragment(
            &card.id,
            &card.settings_config,
            card.opencode_config_format(),
        )?
        .0;
    }
    let converted = (*app == Copilot)
        .then(|| crate::copilot_config::convert_legacy_settings(node))
        .flatten();
    let node = converted.as_ref().unwrap_or(node);
    let f = |paths: &[&str]| text(node, paths);
    let mut out = Fields::default();
    let native = match app {
        Claude | ClaudeDesktop => {
            out.endpoint = f(&["/env/ANTHROPIC_BASE_URL"]);
            out.key = f(&["/env/ANTHROPIC_AUTH_TOKEN", "/env/ANTHROPIC_API_KEY"]);
            out.model = f(&["/env/ANTHROPIC_MODEL"]);
            out.haiku = f(&["/env/ANTHROPIC_DEFAULT_HAIKU_MODEL"]);
            out.sonnet = f(&["/env/ANTHROPIC_DEFAULT_SONNET_MODEL"]);
            out.opus = f(&["/env/ANTHROPIC_DEFAULT_OPUS_MODEL"]);
            providers::get_claude_api_format(card).to_owned()
        }
        Codex | GrokBuild => {
            let config = f(&["/config"]);
            let doc = config.parse::<toml::Value>().ok();
            let table = doc.as_ref().and_then(|doc| {
                if *app == GrokBuild {
                    doc.get("model")?
                        .get(doc.get("models")?.get("default")?.as_str()?)
                } else {
                    doc.get("model_providers")?
                        .get(doc.get("model_provider")?.as_str()?)
                }
            });
            let field = |key| {
                table
                    .and_then(|v| v.get(key))
                    .and_then(toml::Value::as_str)
                    .unwrap_or("")
                    .to_owned()
            };
            if *app == Codex {
                out.endpoint =
                    crate::codex_config::extract_codex_base_url(&config).unwrap_or_default();
                out.key =
                    crate::codex_config::extract_codex_api_key(node.get("auth"), Some(&config))
                        .unwrap_or_default();
            } else {
                out.endpoint = field("base_url");
                out.key = field("api_key");
            }
            out.model = providers::codex_provider_upstream_model(card).unwrap_or_default();
            out.format = Some(
                if providers::should_convert_codex_responses_to_anthropic(card, "/responses") {
                    ApiFormat::Anthropic
                } else if providers::should_convert_codex_responses_to_chat(card, "/responses") {
                    ApiFormat::OpenAiChat
                } else {
                    ApiFormat::OpenAiResponses
                },
            );
            String::new()
        }
        Gemini => {
            out.endpoint = f(&["/env/GOOGLE_GEMINI_BASE_URL", "/env/GEMINI_BASE_URL"]);
            out.key = f(&["/env/GEMINI_API_KEY", "/env/GOOGLE_API_KEY"]);
            out.model = f(&["/config/model/name", "/env/GEMINI_MODEL"]);
            out.format = Some(ApiFormat::GeminiNative);
            String::new()
        }
        Agy => {
            out.endpoint = f(&["/env/GOOGLE_GEMINI_BASE_URL"]);
            out.key = f(&["/env/GEMINI_API_KEY"]);
            out.model = f(&["/gateway/defaultModel", "/config/model/name"]);
            if out.model.is_empty() {
                out.model = node
                    .pointer("/gateway/models/0")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
            }
            out.format = Some(if f(&["/gateway/wireProtocol"]) == "openai" {
                ApiFormat::OpenAiChat
            } else {
                ApiFormat::GeminiNative
            });
            String::new()
        }
        OpenCode => {
            out.endpoint = f(&["/options/baseURL", "/baseURL"]);
            out.key = f(&["/options/apiKey", "/apiKey"]);
            f(&["/npm"])
        }
        ZCode => {
            out.endpoint = f(&["/options/baseURL"]);
            out.key = f(&["/options/apiKey"]);
            f(&["/kind"])
        }
        Mcode | Dsh => {
            out.endpoint = f(&["/options/baseURL"]);
            out.key = f(&["/options/apiKey"]);
            f(&["/api"])
        }
        Qoder => {
            // 结构同深链的 `build_qoder_settings`；没有 `model` 时由下面的 `first_model` 从 `models` 里取
            out.endpoint = f(&["/baseUrl"]);
            out.key = f(&["/apiKey"]);
            out.model = f(&["/model"]);
            f(&["/protocol"])
        }
        Hermes => {
            out.endpoint = f(&["/base_url"]);
            out.key = f(&["/api_key"]);
            f(&["/api_mode"])
        }
        OpenClaw | Pi | Omp => {
            out.endpoint = f(&["/baseUrl"]);
            out.key = f(&["/apiKey"]);
            f(&["/api"])
        }
        Kimi => {
            out.endpoint = f(&["/provider/base_url"]);
            out.key = f(&["/provider/api_key"]);
            f(&["/provider/type"])
        }
        Copilot => {
            out.endpoint = f(&["/provider/baseUrl", "/env/COPILOT_PROVIDER_BASE_URL"]);
            out.key = f(&[
                "/provider/bearerToken",
                "/provider/apiKey",
                "/env/COPILOT_PROVIDER_BEARER_TOKEN",
                "/env/COPILOT_PROVIDER_API_KEY",
            ]);
            out.model = f(&["/env/COPILOT_MODEL"]);
            if f(&["/provider/type", "/env/COPILOT_PROVIDER_TYPE"]) == "anthropic" {
                "anthropic".into()
            } else {
                match f(&["/provider/wireApi", "/env/COPILOT_PROVIDER_WIRE_API"]).as_str() {
                    "" => "completions".into(),
                    wire => wire.to_owned(),
                }
            }
        }
        WorkBuddy | Codebuddy => {
            let url = f(&["/url"]);
            out.endpoint = url.strip_suffix(CHAT_PATH).unwrap_or(&url).to_owned();
            out.key = f(&["/apiKey"]);
            if *app == Codebuddy {
                out.model = card.id.clone();
            }
            out.format = Some(ApiFormat::OpenAiChat);
            String::new()
        }
    };
    if out.format.is_none() {
        out.format = format_of(app, &native);
    }
    if out.model.is_empty() {
        out.model = first_model(node);
    }
    for model in [
        &mut out.model,
        &mut out.haiku,
        &mut out.sonnet,
        &mut out.opus,
    ] {
        *model = strip_one_m_suffix_for_upstream(model).trim().to_owned();
    }
    Ok(out)
}

/// 目标应用能不能用这个协议。CodeBuddy 不走深链，只认 Chat Completions。
fn supports(to: &AppType, format: ApiFormat) -> bool {
    if *to == AppType::Codebuddy {
        format == ApiFormat::OpenAiChat
    } else {
        format.native_value(to).is_some()
    }
}

fn format_name(format: ApiFormat) -> &'static str {
    FORMATS
        .iter()
        .find(|(f, _)| *f == format)
        .map(|(_, name)| *name)
        .unwrap_or_default()
}

/// 源协议目标应用不支持时，回落到目标应用的默认协议；源协议认不出来时不算回落。
fn fallback_of(to: &AppType, format: Option<ApiFormat>) -> Option<Fallback> {
    let from = format.filter(|format| !supports(to, *format))?;
    Some(Fallback {
        from: format_name(from),
        to: format_name(ApiFormat::default_for(to)),
    })
}

fn build(to: &AppType, card: &Provider, fields: Fields) -> Result<Provider, AppError> {
    let mut endpoint = fields.endpoint;
    if matches!(to, AppType::WorkBuddy | AppType::Codebuddy)
        && !endpoint.is_empty()
        && !endpoint.ends_with(CHAT_PATH)
    {
        endpoint = format!("{}{CHAT_PATH}", endpoint.trim_end_matches('/'));
    }
    let mut row = if *to == AppType::Codebuddy {
        // 深链不导入 CodeBuddy；卡片 id 就是发给上游的模型名。
        Provider::with_id(
            fields.model,
            card.name.clone(),
            json!({
                "vendor": card.name,
                "url": endpoint,
                "apiKey": fields.key,
                "supportsToolCall": true,
            }),
            None,
        )
    } else {
        let some = |value: String| (!value.is_empty()).then_some(value);
        // 目标应用不支持源协议时不写 apiFormat，构造函数用目标应用的默认协议（见 `fallback_of`）。
        let api_format = fields
            .format
            .filter(|format| supports(to, *format))
            .map(|format| format_name(format).to_owned());
        let request = DeepLinkImportRequest {
            resource: "provider".into(),
            app: Some(to.as_str().into()),
            name: Some(card.name.clone()),
            endpoint: some(endpoint),
            api_key: some(fields.key),
            model: some(fields.model),
            haiku_model: some(fields.haiku),
            sonnet_model: some(fields.sonnet),
            opus_model: some(fields.opus),
            api_format,
            ..Default::default()
        };
        let mut row = build_provider_from_request(to, &request)?;
        row.id = format!("copy-{}", uuid::Uuid::new_v4().simple());
        if *to == AppType::Kimi {
            namespace_kimi_models(&mut row.settings_config, &row.id);
        }
        row
    };
    row.website_url = card.website_url.clone();
    row.notes = card.notes.clone();
    row.icon = card.icon.clone();
    row.icon_color = card.icon_color.clone();
    Ok(row)
}

fn draft(from: &AppType, to: &AppType, card: &Provider) -> Result<Draft, AppError> {
    if is_login_card(from, card) {
        return Err(AppError::InvalidInput(
            "官方登录卡不能复制到其他应用".into(),
        ));
    }
    let fields = read(from, card)?;
    let fallback = fallback_of(to, fields.format);
    Ok(Draft {
        provider: build(to, card, fields)?,
        fallback,
    })
}

pub(crate) fn prepare(
    state: &AppState,
    from: AppType,
    source_id: &str,
    to: AppType,
) -> Result<Draft, AppError> {
    let card = state
        .db
        .get_provider_by_id(source_id, &from)?
        .ok_or_else(|| AppError::InvalidInput("源供应商已不存在".into()))?;
    draft(&from, &to, &card)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft_for(from: &AppType, to: &AppType, card: &Provider) -> Result<Provider, AppError> {
        draft(from, to, card).map(|draft| draft.provider)
    }

    fn claude() -> Provider {
        Provider::with_id(
            "source".into(),
            "Gateway".into(),
            json!({"env": {
                "ANTHROPIC_AUTH_TOKEN": "sample-key",
                "ANTHROPIC_BASE_URL": "https://gateway.example/v1",
                "ANTHROPIC_MODEL": "main",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL": "small",
            }}),
            None,
        )
    }

    #[test]
    fn every_app_copies_to_every_other_app() {
        for app in AppType::all() {
            let source = draft_for(&AppType::Claude, &app, &claude())
                .unwrap_or_else(|e| panic!("Claude → {app:?}: {e}"));
            for dest in AppType::all().filter(|d| d != &app) {
                let draft = draft_for(&app, &dest, &source)
                    .unwrap_or_else(|e| panic!("{app:?} → {dest:?}: {e}"));
                assert_eq!(draft.name, "Gateway", "{app:?} → {dest:?}");
                assert!(draft.created_at.is_none());
            }
        }
    }

    /// 添加页「从已有供应商」里选当前应用的卡：源和目标是同一个应用
    #[test]
    fn every_app_copies_within_itself() {
        for app in AppType::all() {
            let source = draft_for(&AppType::Claude, &app, &claude())
                .unwrap_or_else(|e| panic!("Claude → {app:?}: {e}"));
            let draft = super::draft(&app, &app, &source)
                .unwrap_or_else(|e| panic!("{app:?} → {app:?}: {e}"));
            assert_eq!(draft.provider.name, "Gateway", "{app:?}");
            assert!(draft.fallback.is_none(), "{app:?}");
            let fields = read(&app, &draft.provider).unwrap();
            assert_eq!(fields.endpoint, "https://gateway.example/v1", "{app:?}");
            assert_eq!(fields.key, "sample-key", "{app:?}");
        }
    }
    #[test]
    fn keeps_endpoint_key_and_model() {
        let draft = draft_for(&AppType::Claude, &AppType::OpenCode, &claude()).unwrap();
        let fields = read(&AppType::OpenCode, &draft).unwrap();
        assert_eq!(fields.endpoint, "https://gateway.example/v1");
        assert_eq!(fields.key, "sample-key");
        assert_eq!(fields.model, "main");
        assert_eq!(fields.format, Some(ApiFormat::Anthropic));
    }

    #[test]
    fn qoder_keeps_endpoint_key_model_and_protocol() {
        let draft = draft_for(&AppType::Claude, &AppType::Qoder, &claude()).unwrap();
        let fields = read(&AppType::Qoder, &draft).unwrap();
        assert_eq!(fields.endpoint, "https://gateway.example/v1");
        assert_eq!(fields.key, "sample-key");
        assert_eq!(fields.model, "main");
        assert_eq!(fields.format, Some(ApiFormat::Anthropic));
    }
    #[test]
    fn unsupported_protocol_falls_back_to_the_target_default() {
        let draft = draft(&AppType::Claude, &AppType::WorkBuddy, &claude()).unwrap();
        assert_eq!(
            draft.fallback,
            Some(Fallback {
                from: "anthropic",
                to: "openai_chat"
            })
        );
        assert_eq!(
            draft.provider.settings_config["url"],
            "https://gateway.example/v1/chat/completions"
        );
        assert_eq!(draft.provider.settings_config["apiKey"], "sample-key");
        let same = draft_for(&AppType::Claude, &AppType::OpenCode, &claude()).unwrap();
        assert!(super::draft(&AppType::OpenCode, &AppType::Claude, &same)
            .unwrap()
            .fallback
            .is_none());
    }

    #[test]
    fn codebuddy_card_id_is_the_model() {
        let draft = draft_for(&AppType::Claude, &AppType::Codebuddy, &claude()).unwrap();
        assert_eq!(draft.id, "main");
        assert_eq!(
            draft.settings_config["url"],
            "https://gateway.example/v1/chat/completions"
        );
        let back = read(&AppType::Codebuddy, &draft).unwrap();
        assert_eq!(back.endpoint, "https://gateway.example/v1");
    }

    #[test]
    fn login_cards_are_not_copied() {
        let mut card = claude();
        card.category = Some("official".into());
        assert!(draft_for(&AppType::Claude, &AppType::Codex, &card).is_err());

        for provider_type in ["codex_oauth", "xai_oauth", "github_copilot"] {
            let mut managed = claude();
            managed.category = Some("third_party".into());
            managed.meta = Some(crate::provider::ProviderMeta {
                provider_type: Some(provider_type.into()),
                ..Default::default()
            });
            assert!(
                draft_for(&AppType::Claude, &AppType::OpenCode, &managed).is_err(),
                "managed card `{provider_type}` should not be copied across apps"
            );
        }

        let mut legacy_copilot = Provider::with_id(
            "legacy-copilot".into(),
            "GitHub Copilot".into(),
            json!({"env": {"ANTHROPIC_BASE_URL": "https://api.githubcopilot.com"}}),
            None,
        );
        legacy_copilot.category = Some("third_party".into());
        assert!(draft_for(&AppType::Claude, &AppType::OpenCode, &legacy_copilot).is_err());

        let mut legacy_codex = Provider::with_id(
            "legacy-codex".into(),
            "ChatGPT Codex".into(),
            json!({"env": {"ANTHROPIC_BASE_URL": "https://chatgpt.com/backend-api/codex"}}),
            None,
        );
        legacy_codex.category = Some("third_party".into());
        assert!(draft_for(&AppType::Claude, &AppType::OpenCode, &legacy_codex).is_err());
    }

    #[test]
    fn prepare_reads_the_source_and_saves_nothing() {
        let state = AppState::new(std::sync::Arc::new(
            crate::database::Database::memory().unwrap(),
        ));
        state.db.save_provider(&AppType::Claude, &claude()).unwrap();
        let draft = prepare(&state, AppType::Claude, "source", AppType::Codex).unwrap();
        assert_eq!(draft.provider.name, "Gateway");
        assert!(state
            .db
            .get_provider_by_id(&draft.provider.id, &AppType::Codex)
            .unwrap()
            .is_none());
        assert!(prepare(&state, AppType::Claude, "missing", AppType::Codex).is_err());
    }
}
