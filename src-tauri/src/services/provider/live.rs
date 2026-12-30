//! Live 配置的读取、首次导入和按模式分发的写入。
//!
//! 切换式应用（Claude Code、Codex、Gemini CLI、Grok Build、Antigravity）的客户端文件只经写入引擎写
//! （`*_direct.rs`），这里只负责分发；Claude Desktop 和累加式应用仍在这里写。

use std::sync::Arc;

use serde_json::{json, Value};
use toml_edit::{DocumentMut, Item, TableLike};

use crate::app_config::AppType;
use crate::config::{get_claude_settings_path, read_json_file};
use crate::error::AppError;
use crate::provider::Provider;
use crate::proxy::providers::codex_oauth_auth::{CodexLiveAuthSwitchGuard, CodexOAuthManager};
use crate::services::mcp::McpService;
use crate::store::AppState;

use super::normalize_claude_models_in_value;

pub(crate) fn provider_exists_in_opencode_live_with_hint(
    provider_id: &str,
    integration_hint: Option<&str>,
) -> Result<bool, AppError> {
    if crate::opencode_config::get_providers()?.contains_key(provider_id) {
        return Ok(true);
    }
    if provider_id == crate::opencode_config::OPENCODE_GO_PROVIDER_ID {
        if let Some(hint) = integration_hint {
            return Ok(
                crate::opencode_config::read_opencode_go_credential_with_hint(Some(hint))?
                    .is_some(),
            );
        }
    }
    Ok(false)
}

pub fn get_opencode_live_provider_ids(state: &AppState) -> Result<Vec<String>, AppError> {
    let mut ids: Vec<String> = crate::opencode_config::get_providers()?
        .keys()
        .cloned()
        .collect();
    if !ids
        .iter()
        .any(|id| id == crate::opencode_config::OPENCODE_GO_PROVIDER_ID)
    {
        let existing_go = state.db.get_provider_by_id(
            crate::opencode_config::OPENCODE_GO_PROVIDER_ID,
            &AppType::OpenCode,
        )?;
        let is_live_cred = match existing_go {
            Some(ref p) => match p.active_opencode_credential_integration() {
                Some(hint) => {
                    crate::opencode_config::read_opencode_go_credential_with_hint(Some(hint))?
                        .is_some()
                }
                None => false,
            },
            None => crate::opencode_config::read_opencode_go_credential_with_hint(None)?.is_some(),
        };
        if is_live_cred {
            ids.push(crate::opencode_config::OPENCODE_GO_PROVIDER_ID.to_string());
        }
    }
    Ok(ids)
}

pub(crate) fn provider_exists_in_live_config(
    app_type: &AppType,
    provider_id: &str,
) -> Result<bool, AppError> {
    match app_type {
        AppType::OpenCode => provider_exists_in_opencode_live_with_hint(provider_id, None),
        AppType::OpenClaw => crate::openclaw_config::get_providers()
            .map(|providers| providers.contains_key(provider_id)),
        AppType::Hermes => crate::hermes_config::get_providers()
            .map(|providers| providers.contains_key(provider_id)),
        AppType::Pi => crate::pi_config::pi_provider_exists(provider_id),
        AppType::Dsh => {
            crate::dsh_config::get_providers().map(|providers| providers.contains_key(provider_id))
        }
        AppType::Kimi => {
            crate::kimi_config::get_providers().map(|providers| providers.contains_key(provider_id))
        }
        AppType::Mcode => crate::mcode_config::get_providers()
            .map(|providers| providers.contains_key(provider_id)),
        AppType::Omp => Ok(crate::omp_config::get_providers()?.contains_key(provider_id)),
        AppType::StepCode => crate::stepcode_config::provider_exists(provider_id),
        AppType::Codebuddy => crate::codebuddy_config::provider_key_exists(provider_id),
        AppType::Copilot => crate::copilot_config::provider_key_exists(provider_id),
        AppType::Qoder => crate::qoder_models::providers(crate::qoder_config::current_edition())
            .map(|providers| providers.contains_key(provider_id)),
        AppType::WorkBuddy => crate::workbuddy_config::get_providers()
            .map(|providers| providers.contains_key(provider_id)),
        AppType::ZCode => crate::zcode_config::get_providers()
            .map(|providers| providers.contains_key(provider_id)),
        // 切换式应用的 live 只有当前那一家，没有按标识存的条目。
        AppType::Claude
        | AppType::ClaudeDesktop
        | AppType::Codex
        | AppType::Gemini
        | AppType::GrokBuild
        | AppType::Agy => Ok(false),
    }
}

/// 只从累加式应用的 live 配置里删掉这家供应商的条目，不动 DB。
///
/// Pi、Omp、Kimi、DSH、Copilot、Qoder 的条目和 DB 由各自的服务在同一个操作里提交，调用方在走到
/// 这里之前就分流了；切换式应用没有按标识存的条目。这些应用都报错，不静默跳过。
pub(crate) fn remove_provider_from_live(
    app_type: &AppType,
    provider_id: &str,
) -> Result<(), AppError> {
    match app_type {
        AppType::OpenCode => remove_opencode_provider_from_live(provider_id),
        AppType::OpenClaw => remove_openclaw_provider_from_live(provider_id),
        AppType::Hermes => remove_hermes_provider_from_live(provider_id),
        AppType::Mcode => crate::mcode_config::remove_provider(provider_id),
        AppType::Codebuddy => crate::codebuddy_config::remove_provider(provider_id),
        AppType::WorkBuddy => crate::workbuddy_config::remove_provider(provider_id),
        AppType::ZCode => crate::zcode_config::remove_provider(provider_id),
        AppType::Claude
        | AppType::ClaudeDesktop
        | AppType::Codex
        | AppType::Gemini
        | AppType::GrokBuild
        | AppType::Pi
        | AppType::Kimi
        | AppType::Dsh
        | AppType::Agy
        | AppType::Omp
        | AppType::Qoder
        | AppType::StepCode
        | AppType::Copilot => Err(AppError::Message(format!(
            "App {} does not support remove from live config",
            app_type.as_str()
        ))),
    }
}

fn json_is_subset(target: &Value, source: &Value) -> bool {
    match source {
        Value::Object(source_map) => {
            let Some(target_map) = target.as_object() else {
                return false;
            };
            source_map.iter().all(|(key, source_value)| {
                target_map
                    .get(key)
                    .is_some_and(|target_value| json_is_subset(target_value, source_value))
            })
        }
        Value::Array(source_arr) => {
            let Some(target_arr) = target.as_array() else {
                return false;
            };
            json_array_contains_subset(target_arr, source_arr)
        }
        _ => target == source,
    }
}

fn json_array_contains_subset(target_arr: &[Value], source_arr: &[Value]) -> bool {
    let mut matched = vec![false; target_arr.len()];

    source_arr.iter().all(|source_item| {
        if let Some((index, _)) = target_arr.iter().enumerate().find(|(index, target_item)| {
            !matched[*index] && json_is_subset(target_item, source_item)
        }) {
            matched[index] = true;
            true
        } else {
            false
        }
    })
}

fn json_remove_array_items(target_arr: &mut Vec<Value>, source_arr: &[Value]) {
    for source_item in source_arr {
        if let Some(index) = target_arr
            .iter()
            .position(|target_item| json_is_subset(target_item, source_item))
        {
            target_arr.remove(index);
        }
    }
}

fn json_deep_remove(target: &mut Value, source: &Value) {
    let (Some(target_map), Some(source_map)) = (target.as_object_mut(), source.as_object()) else {
        return;
    };

    for (key, source_value) in source_map {
        let mut remove_key = false;

        if let Some(target_value) = target_map.get_mut(key) {
            if source_value.is_object() && target_value.is_object() {
                json_deep_remove(target_value, source_value);
                remove_key = target_value.as_object().is_some_and(|obj| obj.is_empty());
            } else if let (Some(target_arr), Some(source_arr)) =
                (target_value.as_array_mut(), source_value.as_array())
            {
                json_remove_array_items(target_arr, source_arr);
                remove_key = target_arr.is_empty();
            } else if json_is_subset(target_value, source_value) {
                remove_key = true;
            }
        }

        if remove_key {
            target_map.remove(key);
        }
    }
}

fn toml_value_is_subset(target: &toml_edit::Value, source: &toml_edit::Value) -> bool {
    match (target, source) {
        (toml_edit::Value::String(target), toml_edit::Value::String(source)) => {
            target.value() == source.value()
        }
        (toml_edit::Value::Integer(target), toml_edit::Value::Integer(source)) => {
            target.value() == source.value()
        }
        (toml_edit::Value::Float(target), toml_edit::Value::Float(source)) => {
            target.value() == source.value()
        }
        (toml_edit::Value::Boolean(target), toml_edit::Value::Boolean(source)) => {
            target.value() == source.value()
        }
        (toml_edit::Value::Datetime(target), toml_edit::Value::Datetime(source)) => {
            target.value() == source.value()
        }
        (toml_edit::Value::Array(target), toml_edit::Value::Array(source)) => {
            toml_array_contains_subset(target, source)
        }
        (toml_edit::Value::InlineTable(target), toml_edit::Value::InlineTable(source)) => {
            source.iter().all(|(key, source_item)| {
                target
                    .get(key)
                    .is_some_and(|target_item| toml_value_is_subset(target_item, source_item))
            })
        }
        _ => false,
    }
}

fn toml_array_contains_subset(target: &toml_edit::Array, source: &toml_edit::Array) -> bool {
    let mut matched = vec![false; target.len()];
    let target_items: Vec<&toml_edit::Value> = target.iter().collect();

    source.iter().all(|source_item| {
        if let Some((index, _)) = target_items
            .iter()
            .enumerate()
            .find(|(index, target_item)| {
                !matched[*index] && toml_value_is_subset(target_item, source_item)
            })
        {
            matched[index] = true;
            true
        } else {
            false
        }
    })
}

fn toml_remove_array_items(target: &mut toml_edit::Array, source: &toml_edit::Array) {
    for source_item in source.iter() {
        let index = {
            let target_items: Vec<&toml_edit::Value> = target.iter().collect();
            target_items
                .iter()
                .enumerate()
                .find(|(_, target_item)| toml_value_is_subset(target_item, source_item))
                .map(|(index, _)| index)
        };

        if let Some(index) = index {
            target.remove(index);
        }
    }
}

fn toml_item_is_subset(target: &Item, source: &Item) -> bool {
    if let Some(source_table) = source.as_table_like() {
        let Some(target_table) = target.as_table_like() else {
            return false;
        };
        return source_table.iter().all(|(key, source_item)| {
            target_table
                .get(key)
                .is_some_and(|target_item| toml_item_is_subset(target_item, source_item))
        });
    }

    match (target.as_value(), source.as_value()) {
        (Some(target_value), Some(source_value)) => {
            toml_value_is_subset(target_value, source_value)
        }
        _ => false,
    }
}

fn remove_toml_item(target: &mut Item, source: &Item) {
    if let Some(source_table) = source.as_table_like() {
        if let Some(target_table) = target.as_table_like_mut() {
            remove_toml_table_like(target_table, source_table);
            if target_table.is_empty() {
                *target = Item::None;
            }
            return;
        }
    }

    if let Some(source_value) = source.as_value() {
        let mut remove_item = false;

        if let Some(target_value) = target.as_value_mut() {
            match (target_value, source_value) {
                (toml_edit::Value::Array(target_arr), toml_edit::Value::Array(source_arr)) => {
                    toml_remove_array_items(target_arr, source_arr);
                    remove_item = target_arr.is_empty();
                }
                (target_value, source_value)
                    if toml_value_is_subset(target_value, source_value) =>
                {
                    remove_item = true;
                }
                _ => {}
            }
        }

        if remove_item {
            *target = Item::None;
        }
    }
}

fn remove_toml_table_like(target: &mut dyn TableLike, source: &dyn TableLike) {
    let keys: Vec<String> = source.iter().map(|(key, _)| key.to_string()).collect();

    for key in keys {
        let mut remove_key = false;
        if let (Some(target_item), Some(source_item)) = (target.get_mut(&key), source.get(&key)) {
            remove_toml_item(target_item, source_item);
            remove_key = target_item.is_none()
                || target_item
                    .as_table_like()
                    .is_some_and(|table_like| table_like.is_empty());
        }

        if remove_key {
            target.remove(&key);
        }
    }
}

fn settings_contain_common_config(app_type: &AppType, settings: &Value, snippet: &str) -> bool {
    let trimmed = snippet.trim();
    if trimmed.is_empty() {
        return false;
    }

    match app_type {
        AppType::Claude => match serde_json::from_str::<Value>(trimmed) {
            Ok(source) if source.is_object() => json_is_subset(settings, &source),
            _ => false,
        },
        AppType::Codex => {
            let config_toml = settings.get("config").and_then(Value::as_str).unwrap_or("");
            if config_toml.trim().is_empty() {
                return false;
            }

            let target_doc = match config_toml.parse::<DocumentMut>() {
                Ok(doc) => doc,
                Err(_) => return false,
            };
            let source_doc = match trimmed.parse::<DocumentMut>() {
                Ok(doc) => doc,
                Err(_) => return false,
            };

            toml_item_is_subset(target_doc.as_item(), source_doc.as_item())
        }
        AppType::Gemini => match serde_json::from_str::<Value>(trimmed) {
            Ok(Value::Object(source_map)) => {
                let Some(target_map) = settings.get("env").and_then(Value::as_object) else {
                    return false;
                };
                source_map.iter().all(|(key, source_value)| {
                    target_map
                        .get(key)
                        .is_some_and(|target_value| json_is_subset(target_value, source_value))
                })
            }
            _ => false,
        },
        AppType::GrokBuild
        | AppType::OpenCode
        | AppType::OpenClaw
        | AppType::Hermes
        | AppType::Pi
        | AppType::Mcode
        | AppType::Kimi
        | AppType::Dsh
        | AppType::Agy
        | AppType::Omp
        | AppType::Copilot
        | AppType::WorkBuddy
        | AppType::Codebuddy
        | AppType::ZCode
        | AppType::Qoder
        | AppType::StepCode
        | AppType::ClaudeDesktop => false,
    }
}

pub(crate) fn provider_uses_common_config(
    app_type: &AppType,
    provider: &Provider,
    snippet: Option<&str>,
) -> bool {
    match provider
        .meta
        .as_ref()
        .and_then(|meta| meta.common_config_enabled)
    {
        Some(explicit) => explicit && snippet.is_some_and(|value| !value.trim().is_empty()),
        None => snippet.is_some_and(|value| {
            settings_contain_common_config(app_type, &provider.settings_config, value)
        }),
    }
}

pub(crate) fn remove_common_config_from_settings(
    app_type: &AppType,
    settings: &Value,
    snippet: &str,
) -> Result<Value, AppError> {
    let trimmed = snippet.trim();
    if trimmed.is_empty() {
        return Ok(settings.clone());
    }

    match app_type {
        AppType::Claude => {
            let source = serde_json::from_str::<Value>(trimmed)
                .map_err(|e| AppError::Message(format!("Invalid Claude common config: {e}")))?;
            let mut result = settings.clone();
            json_deep_remove(&mut result, &source);
            Ok(result)
        }
        AppType::Codex => {
            let mut result = settings.clone();
            let config_toml = settings.get("config").and_then(Value::as_str).unwrap_or("");
            let mut target_doc = if config_toml.trim().is_empty() {
                DocumentMut::new()
            } else {
                config_toml.parse::<DocumentMut>().map_err(|e| {
                    AppError::Message(format!(
                        "Invalid Codex config.toml while removing common config: {e}"
                    ))
                })?
            };
            let source_doc = trimmed.parse::<DocumentMut>().map_err(|e| {
                AppError::Message(format!("Invalid Codex common config snippet: {e}"))
            })?;

            remove_toml_table_like(target_doc.as_table_mut(), source_doc.as_table());
            if let Some(obj) = result.as_object_mut() {
                obj.insert("config".to_string(), Value::String(target_doc.to_string()));
            }
            Ok(result)
        }
        AppType::Gemini => {
            let source = serde_json::from_str::<Value>(trimmed)
                .map_err(|e| AppError::Message(format!("Invalid Gemini common config: {e}")))?;
            let mut result = settings.clone();
            if let Some(env) = result.get_mut("env") {
                json_deep_remove(env, &source);
            }
            Ok(result)
        }
        AppType::GrokBuild
        | AppType::OpenCode
        | AppType::OpenClaw
        | AppType::Hermes
        | AppType::Pi
        | AppType::Mcode
        | AppType::Kimi
        | AppType::Dsh
        | AppType::ClaudeDesktop
        | AppType::Agy
        | AppType::Omp
        | AppType::Copilot
        | AppType::WorkBuddy
        | AppType::Codebuddy
        | AppType::ZCode
        | AppType::Qoder
        | AppType::StepCode => Ok(settings.clone()),
    }
}

/// 把 `provider` 写进 live（live 当前对应的就是它：同步、退出代理写回）。切换式应用只
/// 替换关键字段；通用配置片段冻结在库里只给旧版读，这里不再合并。
pub(crate) fn write_live_for_state(
    state: &AppState,
    app_type: &AppType,
    provider: &Provider,
) -> Result<(), AppError> {
    let db = state.db.as_ref();
    if matches!(app_type, AppType::Claude) {
        // Claude 不再整份写，也不合并片段：只替换关键字段和独有字段。live 当前对应的
        // 就是这个供应商（同步、退出代理写回），它带进来的独有字段按同一行比对。
        super::claude_direct::reapply(db, Some(provider), provider)?;
        return Ok(());
    }
    if matches!(app_type, AppType::Codex) {
        // Codex 同理：只替换关键字段和独有字段，不合并片段、不补回 MCP。
        super::codex_direct::write_direct(
            db,
            &state.codex_oauth_manager,
            crate::mode::state::op::APPLY,
            super::codex_direct::Owner::Provider(provider),
            Some(provider),
            crate::mode::state::PendingTarget::default(),
        )?;
        return Ok(());
    }
    if matches!(app_type, AppType::Gemini) {
        // Gemini、Grok Build 同理：只替换关键字段，不合并片段、不补回 MCP。
        super::gemini_direct::reapply(db, provider)?;
        return Ok(());
    }
    if matches!(app_type, AppType::GrokBuild) {
        super::grok_direct::reapply(state, Some(provider), provider)?;
        return Ok(());
    }
    if matches!(app_type, AppType::Agy) {
        // Antigravity 同理：只替换 config.json 的网关块，不换登录。
        super::agy_direct::reapply(db, Some(provider), provider)?;
        return Ok(());
    }
    if matches!(app_type, AppType::Copilot) {
        // Copilot 自带模型卡只经「添加 / 编辑」写进 providers.json（文件里的条目归 Copilot，
        // 列表从文件读回），全量同步不重写它；官方卡从不写文件。
        return Ok(());
    }

    if matches!(app_type, AppType::OpenCode)
        && matches!(provider.category.as_deref(), Some("omo") | Some("omo-slim"))
    {
        // OMO / OMO Slim 预设不是 opencode.json 里的供应商：OmoService 把正在用的那份写进
        // 它自己的文件（切换、编辑各自处理），全量同步这里没有要写的。
        return Ok(());
    }

    if matches!(app_type, AppType::ClaudeDesktop) {
        crate::claude_desktop_config::apply_provider(db, provider)?;
        log::info!(
            "Claude Desktop 3P profile '{}' written for provider '{}'",
            crate::claude_desktop_config::PROFILE_ID,
            provider.id
        );
        return Ok(());
    }

    if matches!(app_type, AppType::OpenCode) {
        match write_opencode_live_snapshot(provider)? {
            OpenCodeLiveWriteOutcome::Unchanged => {}
            OpenCodeLiveWriteOutcome::Bound(written) => {
                let next_integration = Some(written.integration_id.to_string());
                let next_cred_id = written.credential_id;
                if provider.opencode_credential_integration() != next_integration.as_deref()
                    || provider.opencode_credential_id() != next_cred_id.as_deref()
                    || provider.is_opencode_credential_removed()
                {
                    let mut updated = provider.clone();
                    let meta = updated.meta.get_or_insert_with(Default::default);
                    meta.opencode_credential_integration = next_integration;
                    meta.opencode_credential_id = next_cred_id;
                    meta.opencode_credential_removed = None;
                    if let Err(err) = db.save_provider(app_type, &updated) {
                        log::warn!(
                            "Failed to persist normalized OpenCode credential binding '{}': {err}",
                            written.integration_id
                        );
                    }
                }
            }
            OpenCodeLiveWriteOutcome::UnboundFromCredentialStore => {
                let mut updated = provider.clone();
                detach_opencode_go_credential_meta(&mut updated);
                if let Err(err) = db.save_provider(app_type, &updated) {
                    log::warn!(
                        "Failed to detach OpenCode credential binding for '{}': {err}",
                        provider.id
                    );
                }
            }
        }
        return Ok(());
    }

    write_live_snapshot(app_type, provider)
}

/// 构建写入托管 Codex `auth.json` 的完整可刷新 auth（含 refresh_token + last_refresh）。
///
/// 步骤：
/// 1. **读回**：若 Codex CLI 已自行刷新并轮换 refresh_token，先采纳盘上最新值，避免
///    用陈腐 refresh_token 覆盖 CLI 的有效登录（反复切换场景）。
/// 2. 取有效 token 束（必要时刷新 access_token）。
/// 3. 按原生浏览器登录形状生成完整 auth。
///
/// 不再持有外层锁：manager 内部按账号加锁刷新，网络阻塞不会波及其他账号操作或
/// token 读取。
pub(crate) fn get_codex_managed_oauth_live_auth_value(
    manager: Arc<CodexOAuthManager>,
    account_id: String,
) -> Result<Value, AppError> {
    std::thread::spawn(move || {
        tauri::async_runtime::block_on(async move {
            manager
                .ensure_account_exists(&account_id)
                .await
                .map_err(|error| error.to_string())?;
            let bundle = manager
                .get_valid_token_bundle_for_account(&account_id)
                .await
                .map_err(|err| {
                    format!(
                        "Codex OAuth 账号 {account_id} 认证失败，请重新登录 ChatGPT 账号: {err}"
                    )
                })?;
            let id_token = bundle
                .id_token
                .as_deref()
                .filter(|token| !token.trim().is_empty())
                .ok_or_else(|| {
                    format!(
                        "Codex OAuth 账号 {account_id} 缺少 id_token，请在认证中心重新登录后再保存"
                    )
                })?;

            Ok::<Value, String>(codex_managed_oauth_live_auth(
                &bundle.chatgpt_account_id,
                &bundle.access_token,
                Some(id_token),
                &bundle.refresh_token,
                &bundle.last_refresh,
            ))
        })
    })
    .join()
    .map_err(|_| AppError::Message("Codex OAuth token 获取线程异常退出".to_string()))?
    .map_err(AppError::Message)
}

/// Before replacing an outgoing managed account's live auth, adopt any Codex
/// CLI-rotated refresh generation and return the exact disk refresh token for
/// a compare-before-write check.
pub(crate) fn prepare_codex_managed_oauth_live_auth_switch_away(
    manager: Arc<CodexOAuthManager>,
    account_id: String,
) -> Result<CodexLiveAuthSwitchGuard, AppError> {
    std::thread::spawn(move || {
        tauri::async_runtime::block_on(async move {
            manager
                .prepare_live_auth_for_account_switch_away(&account_id)
                .await
                .map_err(|error| error.to_string())
        })
    })
    .join()
    .map_err(|_| AppError::Message("Codex OAuth live 凭据采纳线程异常退出".to_string()))?
    .map_err(AppError::Message)
}

pub(crate) fn codex_managed_oauth_live_auth(
    chatgpt_account_id: &str,
    access_token: &str,
    id_token: Option<&str>,
    refresh_token: &str,
    last_refresh: &str,
) -> Value {
    // 与原生 Codex 浏览器登录的形状对齐：tokens 字段顺序 id_token、access_token、
    // refresh_token、account_id，并带顶层 last_refresh。**必须**包含 refresh_token，
    // 否则 Codex CLI 在 access_token 过期后无法自刷新（“裸跑 codex” 会静默失效）。
    crate::codex_config::codex_managed_oauth_auth_value(
        chatgpt_account_id,
        access_token,
        id_token,
        refresh_token,
        last_refresh,
    )
}

/// Write live configuration snapshot for a provider
pub(crate) fn write_live_snapshot(app_type: &AppType, provider: &Provider) -> Result<(), AppError> {
    match app_type {
        // Qoder 的条目和库由 `services::provider::qoder` 在同一个操作里提交
        AppType::Qoder => {
            return Err(AppError::InvalidInput(
                "Qoder providers are written by the Qoder provider service".into(),
            ));
        }
        AppType::Claude => {
            return Err(AppError::localized(
                "claude.live.requires_engine",
                "Claude Code 配置只能经关键字段写入流程写入",
                "Claude Code configuration must be written through the key-field write flow",
            ));
        }
        AppType::ClaudeDesktop => {
            return Err(AppError::localized(
                "claude_desktop.live.requires_db_context",
                "Claude Desktop 配置写入需要通过供应商切换流程执行",
                "Claude Desktop configuration must be written through the provider switch flow",
            ));
        }
        AppType::Codex => {
            return Err(AppError::localized(
                "codex.live.requires_engine",
                "Codex 配置只能经关键字段写入流程写入",
                "Codex configuration must be written through the key-field write flow",
            ));
        }
        AppType::Gemini => {
            return Err(AppError::localized(
                "gemini.live.requires_engine",
                "Gemini CLI 配置只能经关键字段写入流程写入",
                "Gemini CLI configuration must be written through the key-field write flow",
            ));
        }
        AppType::GrokBuild => {
            return Err(AppError::localized(
                "grokbuild.live.requires_engine",
                "Grok Build 配置只能经关键字段写入流程写入",
                "Grok Build configuration must be written through the key-field write flow",
            ));
        }
        AppType::OpenCode => {
            write_opencode_live_snapshot(provider)?;
        }
        AppType::OpenClaw => {
            // OpenClaw uses additive mode - write provider to config
            use crate::openclaw_config;
            use crate::openclaw_config::OpenClawProviderConfig;

            // Convert settings_config to OpenClawProviderConfig
            let openclaw_config_result =
                serde_json::from_value::<OpenClawProviderConfig>(provider.settings_config.clone());

            match openclaw_config_result {
                Ok(config) => {
                    openclaw_config::set_typed_provider(&provider.id, &config)?;
                    log::info!("OpenClaw provider '{}' written to live config", provider.id);
                }
                Err(e) => {
                    log::warn!(
                        "Failed to parse OpenClaw provider config for '{}': {}",
                        provider.id,
                        e
                    );
                    // Try to write as raw JSON if it looks valid
                    if provider.settings_config.get("baseUrl").is_some()
                        || provider.settings_config.get("api").is_some()
                        || provider.settings_config.get("models").is_some()
                    {
                        openclaw_config::set_provider(
                            &provider.id,
                            provider.settings_config.clone(),
                        )?;
                        log::info!(
                            "OpenClaw provider '{}' written as raw JSON to live config",
                            provider.id
                        );
                    } else {
                        return Err(AppError::Message(format!(
                            "OpenClaw provider '{}' has invalid config structure for live config (must contain 'baseUrl', 'api', or 'models')",
                            provider.id
                        )));
                    }
                }
            }
        }
        AppType::Hermes => {
            crate::hermes_config::set_provider(&provider.id, provider.settings_config.clone())?;
            log::debug!("Hermes provider '{}' written to live config", provider.id);
        }
        AppType::Dsh => {
            crate::dsh_config::set_provider(&provider.id, provider.settings_config.clone())?
        }
        AppType::Kimi => {
            crate::kimi_config::set_provider(&provider.id, provider.settings_config.clone())?
        }
        AppType::Mcode => {
            crate::mcode_config::set_provider(&provider.id, provider.settings_config.clone())?
        }
        AppType::ZCode => {
            use crate::provider::ZCodeProviderConfig;
            match serde_json::from_value::<ZCodeProviderConfig>(provider.settings_config.clone()) {
                Ok(config) => crate::zcode_config::set_typed_provider(&provider.id, &config)?,
                Err(e) => {
                    log::warn!(
                        "Failed to parse ZCode provider config for '{}': {}",
                        provider.id,
                        e
                    );
                    // 结构不完整时按原样写入：ZCode 侧仍是合法的个人规则片段，
                    // 用户可以在原生界面里继续编辑。
                    crate::zcode_config::set_provider(
                        &provider.id,
                        provider.settings_config.clone(),
                    )?;
                }
            }
        }
        AppType::WorkBuddy => {
            // 官方登录卡只绑定账号，没有模型条目：任何写 live 的路径（全量同步等）都跳过它
            if crate::workbuddy_config::is_official_provider(provider) {
                return Ok(());
            }
            crate::workbuddy_config::set_provider(&provider.id, &provider.settings_config)?
        }
        AppType::Codebuddy => {
            // 官方登录卡只绑定账号，不是 models.json 里的模型
            if crate::codebuddy_config::is_official_provider(provider) {
                return Err(AppError::InvalidInput(
                    "CodeBuddy official sign-in cards are not written to models.json".into(),
                ));
            }
            crate::codebuddy_config::set_provider(&provider.id, provider.settings_config.clone())?
        }
        AppType::Pi => {
            return Err(AppError::InvalidInput(
                "Pi providers use the Pi provider service".to_string(),
            ));
        }
        AppType::Agy => {
            return Err(AppError::Config(
                "Antigravity configuration requires the provider switch flow".into(),
            ));
        }
        AppType::Omp => {
            return Err(AppError::InvalidInput(
                "Oh My Pi providers use the Oh My Pi provider service".to_string(),
            ));
        }
        AppType::StepCode => {
            return Err(AppError::InvalidInput(
                "Step Code providers use the Step Code provider service".to_string(),
            ));
        }
        AppType::Copilot => {
            return Err(AppError::Config(
                "GitHub Copilot CLI providers are written through the Copilot provider service"
                    .into(),
            ));
        }
    }
    Ok(())
}

/// Sync all providers to live configuration (for additive mode apps)
///
/// Writes all providers from the database to the live configuration file.
/// Used for OpenCode and other additive mode applications.
fn sync_all_providers_to_live(state: &AppState, app_type: &AppType) -> Result<(), AppError> {
    let providers = state.db.get_all_providers(app_type)?;
    // WorkBuddy 两个版本共用卡片，库里的「已添加」标记不分版本：只刷新当前版本 models.json
    // 里已有的卡，否则只在另一版添加过的卡会连 Key 一起写进当前版本。
    let workbuddy_added = if *app_type == AppType::WorkBuddy {
        Some(crate::workbuddy_config::get_providers()?)
    } else {
        None
    };
    let mut synced_count = 0usize;
    // 一家写失败不拦其余各家（逐家写入是幂等的），但失败要报给调用方，不能当成功。
    let mut failures = Vec::new();

    for provider in providers.values() {
        if provider
            .meta
            .as_ref()
            .and_then(|meta| meta.live_config_managed)
            == Some(false)
        {
            continue;
        }
        if workbuddy_added
            .as_ref()
            .is_some_and(|added| !added.contains_key(&provider.id))
        {
            continue;
        }

        if let Err(e) = write_live_for_state(state, app_type, provider) {
            log::warn!(
                "Failed to sync {:?} provider '{}' to live: {e}",
                app_type,
                provider.id
            );
            failures.push(format!("{}: {e}", provider.id));
            continue;
        }
        synced_count += 1;
    }

    log::info!("Synced {synced_count} {app_type:?} providers to live config");
    if failures.is_empty() {
        Ok(())
    } else {
        Err(AppError::Message(failures.join("; ")))
    }
}

/// 把累加式应用的全部供应商同步到 live，再重投影它的 MCP。
pub(crate) fn sync_additive_app_to_live(
    state: &AppState,
    app_type: &AppType,
) -> Result<(), AppError> {
    let providers = sync_all_providers_to_live(state, app_type);

    // 本函数语义是"把这个应用同步到 live"，MCP 重投影也只针对该应用；
    // 全量 sync_all_enabled 会把无关应用的 live 损坏牵连进来。投影失败
    // 上抛（不降级）：这里没有已变更的 DB 状态需要保护，调用方重试即可。
    // 某家供应商写失败也照常重投影 MCP，两边的失败一起上抛。
    let mcp = McpService::sync_enabled_for_app(state, app_type);

    match (providers, mcp) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(providers), Err(mcp)) => Err(AppError::Message(format!("{providers}; mcp: {mcp}"))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiveSyncOutcome {
    /// 按直连投影写了 live。
    WroteLive,
    /// 应用在代理模式：live 是代理契约，没有按直连写。
    ProxyMode { client_config_changed: bool },
}

impl LiveSyncOutcome {
    pub(crate) fn client_config_changed(self) -> bool {
        matches!(
            self,
            Self::WroteLive
                | Self::ProxyMode {
                    client_config_changed: true
                }
        )
    }
}

/// 把 `provider` 同步到 live，按应用的模式处理：
/// - 直连模式：按直连投影写 live；
/// - 代理模式：live 是代理契约。`provider` 是代理路由的那家、或在 Stack 名单里时按新契约
///   重写（契约没变就不动）；其余供应商（包括直连指针那家）只在退出代理时写回，这里不碰
///   live。
///
/// `prev` 是 live 现在对应的那一版供应商行（编辑前的行），Claude 按它删上一版带进来的
/// 独有字段；`None` 表示 live 对应的就是 `provider` 自己。调用方持有这个应用的代理切换锁
/// （`controller::lock_settled_blocking`），并且在拿锁之后才读谁是当前供应商：不拿锁的
/// 话，读完模式到写完 live 之间进入代理，直连的关键字段会盖掉刚写的代理契约。
pub(crate) fn sync_live_for_provider_respecting_mode(
    state: &AppState,
    app_type: &AppType,
    provider: &Provider,
    prev: Option<&Provider>,
) -> Result<LiveSyncOutcome, AppError> {
    if crate::mode::current::is_proxy(app_type) {
        let client_config_changed = futures::executor::block_on(
            crate::mode::controller::resync_saved_row_locked(state, app_type, provider),
        )
        .map_err(AppError::Message)?;
        return Ok(LiveSyncOutcome::ProxyMode {
            client_config_changed,
        });
    }
    if matches!(app_type, AppType::Claude) {
        super::claude_direct::reapply(state.db.as_ref(), prev.or(Some(provider)), provider)?;
    } else if matches!(app_type, AppType::GrokBuild) {
        // 编辑前的行用来推断旧版写的表（还没有写入记录时），改了表名也能删掉旧表。
        super::grok_direct::reapply(state, prev.or(Some(provider)), provider)?;
    } else {
        write_live_for_state(state, app_type, provider)?;
    }
    Ok(LiveSyncOutcome::WroteLive)
}

/// 把正在用的那家（代理模式下是代理路由）同步到 live；没有正在用的那家时返回 `None`。
/// 返回时已经放开切换锁。
pub(crate) fn sync_current_provider_for_app_respecting_mode(
    state: &AppState,
    app_type: &AppType,
) -> Result<Option<LiveSyncOutcome>, AppError> {
    if !crate::scope::app_enabled(app_type) {
        return Ok(None);
    }
    let _switch_guard = crate::mode::controller::lock_settled_blocking(state, app_type)?;
    let current_id = match crate::mode::current::provider_for(
        &state.db,
        app_type,
        crate::mode::current::Purpose::InUse,
    )? {
        Some(id) => id,
        None => return Ok(None),
    };

    let providers = state.db.get_provider_rows(app_type)?;
    let Some(provider) = providers.get(&current_id)? else {
        return Ok(None);
    };

    sync_live_for_provider_respecting_mode(state, app_type, provider, None).map(Some)
}

/// Populate newly encountered DSH profiles with managed providers and enabled MCP servers.
/// The native writer records completion locally so later native deletions remain intentional.
///
/// An unreadable MCP row of another application is ignored. An unreadable DSH provider, or an
/// unreadable MCP row enabled for DSH, defers seeding without writing the receipt: seeding is
/// one-time, so skipping the row would leave it out of the new profile for good, and dropping its
/// id would hide a managed node the profile may already carry. It only fails while some profile
/// is actually waiting, so it can't break every later sync.
pub(crate) fn initialize_dsh_profiles(state: &AppState) -> Result<(), AppError> {
    if !crate::scope::app_enabled(&AppType::Dsh) {
        return Ok(());
    }
    let provider_rows = state.db.get_provider_rows(&AppType::Dsh)?;
    let server_rows = state.db.get_mcp_server_rows()?;
    let dsh_server_ids = state.db.mcp_server_ids_enabled_for(&AppType::Dsh)?;
    let blocking = provider_rows.unreadable.iter().chain(
        server_rows
            .unreadable
            .iter()
            .filter(|entry| dsh_server_ids.contains(&entry.id)),
    );
    if let Some(entry) = blocking.into_iter().next() {
        if crate::dsh_config::has_uninitialized_profiles()? {
            return Err(AppError::Database(entry.error.clone()));
        }
        return Ok(());
    }

    let providers = provider_rows
        .readable
        .into_iter()
        .filter(|(_, provider)| {
            provider
                .meta
                .as_ref()
                .and_then(|meta| meta.live_config_managed)
                == Some(true)
        })
        .map(|(id, provider)| (id, provider.settings_config))
        .collect();
    let servers = server_rows
        .readable
        .into_iter()
        .filter(|(_, server)| server.apps.dsh)
        .map(|(id, server)| (id, server.server))
        .collect();
    crate::dsh_config::initialize_profiles(&providers, &servers)
}

/// Sync current provider to live configuration
///
/// 使用有效的当前供应商 ID（验证过存在性）。
/// 优先从本地 settings 读取，验证后 fallback 到数据库的 is_current 字段。
/// 这确保了配置导入后无效 ID 会自动 fallback 到数据库。
///
/// For additive mode apps (OpenCode), all providers are synced instead of just the current one.
pub fn sync_current_to_live(state: &AppState) -> Result<(), AppError> {
    let mut failures = Vec::new();
    if let Err(error) = initialize_dsh_profiles(state) {
        failures.push(format!("provider/dsh: {error}"));
    }

    // Sync providers based on mode
    for app_type in crate::scope::enabled_apps() {
        if matches!(
            app_type,
            AppType::Pi
                | AppType::Mcode
                | AppType::Kimi
                | AppType::Dsh
                | AppType::Omp
                | AppType::Codebuddy
                | AppType::Copilot
                | AppType::Qoder
                | AppType::StepCode
        ) {
            continue;
        }
        let result = if app_type.spec().additive {
            // Additive mode: sync ALL providers
            sync_all_providers_to_live(state, &app_type)
        } else {
            // Switch mode: sync only current provider. During proxy takeover,
            // update the restore backup instead of rewriting the taken-over
            // live file.
            sync_current_provider_for_app_respecting_mode(state, &app_type).map(|_| ())
        };

        if let Err(error) = result {
            log::warn!("同步 Provider 到 {app_type:?} 失败: {error}");
            failures.push(format!("provider/{}: {error}", app_type.as_str()));
        }
    }

    // MCP sync is already best-effort per application. Preserve its aggregate
    // error while continuing with Skills.
    if let Err(error) = McpService::sync_all_enabled(state) {
        failures.push(format!("mcp: {error}"));
    }

    // Skill sync
    for app_type in crate::scope::enabled_apps() {
        if let Err(e) = crate::services::skill::SkillService::sync_to_app(&state.db, &app_type) {
            log::warn!("同步 Skill 到 {app_type:?} 失败: {e}");
            failures.push(format!("skill/{}: {e}", app_type.as_str()));
        }
    }

    if failures.is_empty() {
        Ok(())
    } else {
        Err(AppError::Message(format!(
            "部分 live 配置同步失败: {}",
            failures.join("; ")
        )))
    }
}

/// Read current live settings for an app type
pub fn read_live_settings(app_type: AppType) -> Result<Value, AppError> {
    match app_type {
        AppType::Codex => {
            let mut result = crate::codex_config::read_codex_live_settings()?;
            // `modelCatalog` is a cc-switch private field that lives only in
            // the DB SSOT plus the `cc-switch-model-catalog.json` projection
            // file — it is never inlined into `auth.json` or `config.toml`.
            // Reverse-parse the projection so the edit form for the active
            // Codex provider doesn't see an empty mapping table.
            if let Ok(Some(model_catalog)) =
                crate::codex_config::read_codex_model_catalog_simplified_from_live()
            {
                if let Some(obj) = result.as_object_mut() {
                    obj.insert("modelCatalog".to_string(), model_catalog);
                }
            }
            Ok(result)
        }
        AppType::Claude => {
            let path = get_claude_settings_path();
            if !path.exists() {
                return Err(AppError::localized(
                    "claude.live.missing",
                    "Claude Code 配置文件不存在",
                    "Claude settings file is missing",
                ));
            }
            read_json_file(&path)
        }
        AppType::ClaudeDesktop => Err(AppError::localized(
            "claude_desktop.live.read_unsupported",
            "Claude Desktop 3P 配置不支持作为通用 live 配置导入，请使用“从 Claude 导入兼容供应商”。",
            "Claude Desktop 3P configuration cannot be imported as a generic live config. Use 'Import compatible providers from Claude' instead.",
        )),
        AppType::Gemini => {
            use crate::gemini_config::{
                env_to_json, get_gemini_env_path, get_gemini_settings_path, read_gemini_env,
            };

            // Read .env file (environment variables)
            let env_path = get_gemini_env_path();
            if !env_path.exists() {
                return Err(AppError::localized(
                    "gemini.env.missing",
                    "Gemini .env 文件不存在",
                    "Gemini .env file not found",
                ));
            }

            let env_map = read_gemini_env()?;
            let env_json = env_to_json(&env_map);
            let env_obj = env_json.get("env").cloned().unwrap_or_else(|| json!({}));

            // Read settings.json file (MCP config etc.)
            let settings_path = get_gemini_settings_path();
            let config_obj = if settings_path.exists() {
                read_json_file(&settings_path)?
            } else {
                json!({})
            };

            // Return complete structure: { "env": {...}, "config": {...} }
            Ok(json!({
                "env": env_obj,
                "config": config_obj
            }))
        }
        AppType::OpenCode => {
            use crate::opencode_config::{get_opencode_config_path, read_opencode_config_from_path};

            let config_path = get_opencode_config_path()?;
            if !config_path.try_exists().map_err(|e| AppError::io(&config_path, e))? {
                return Err(AppError::localized(
                    "opencode.config.missing",
                    "OpenCode 配置文件不存在",
                    "OpenCode configuration file not found",
                ));
            }

            let config = read_opencode_config_from_path(&config_path)?;
            Ok(config)
        }
        AppType::GrokBuild => crate::grok_config::read_grok_live_settings(),
        AppType::OpenClaw => {
            use crate::openclaw_config::{get_openclaw_config_path, read_openclaw_config};

            let config_path = get_openclaw_config_path();
            if !config_path.exists() {
                return Err(AppError::localized(
                    "openclaw.config.missing",
                    "OpenClaw 配置文件不存在",
                    "OpenClaw configuration file not found",
                ));
            }

            let config = read_openclaw_config()?;
            Ok(config)
        }
        AppType::Hermes => {
            let config_path = crate::hermes_config::get_hermes_config_path();
            if !config_path.exists() {
                return Err(AppError::localized(
                    "hermes.config.missing",
                    "Hermes 配置文件不存在",
                    "Hermes configuration file not found",
                ));
            }
            let yaml_config = crate::hermes_config::read_hermes_config()?;
            let config = crate::hermes_config::yaml_to_json(&yaml_config)?;
            Ok(config)
        }
        AppType::Mcode => Ok(json!(crate::mcode_config::get_providers()?)),
        AppType::ZCode => Ok(json!(crate::zcode_config::get_providers()?)),
        AppType::Qoder => Ok(json!(crate::qoder_models::providers(
            crate::qoder_config::current_edition()
        )?)),
        AppType::Kimi => Ok(json!(crate::kimi_config::get_providers()?)),
        AppType::Dsh => Ok(json!(crate::dsh_config::get_providers()?)),
        AppType::WorkBuddy => Ok(json!(crate::workbuddy_config::get_providers()?)),
        AppType::Codebuddy => Ok(json!(crate::codebuddy_config::get_providers()?)),
        AppType::Pi => Err(AppError::InvalidInput(
            "Pi providers are read from Pi's native models file".to_string(),
        )),
        AppType::Agy => crate::agy_config::read_live_settings(),
        AppType::Omp => Err(AppError::InvalidInput(
            "Oh My Pi providers are read from Oh My Pi's native models file".to_string(),
        )),
        AppType::StepCode => Err(AppError::InvalidInput(
            "Step Code providers are read from Step Code's native models file".to_string(),
        )),
        AppType::Copilot => crate::copilot_config::read_live_settings(),
    }
}

/// Import default configuration from live files
///
/// Returns `Ok(true)` if a provider was actually imported,
/// `Ok(false)` if skipped (providers already exist for this app).
pub fn import_default_config(state: &AppState, app_type: AppType) -> Result<bool, AppError> {
    // Additive mode apps (OpenCode, OpenClaw) should use their dedicated
    // import_xxx_providers_from_live functions, not this generic default config import.
    // Copilot 例外：自带模型卡是累加式，官方登录卡仍从 settings.json 导入。
    if !imports_default_config(&app_type) {
        return Ok(false);
    }

    // 允许 "只有官方 seed 预设" 的情况下继续导入 live：
    // - 启动编排顺序是先 import 后 seed，新用户启动时 providers 为空，导入照常
    // - 老用户已有非 seed provider，跳过导入（正确）
    // - 用户手动点 ProviderEmptyState 的导入按钮时，与官方 seed 共存而不被阻塞
    if state.db.has_non_official_seed_provider(&app_type)? {
        return Ok(false);
    }

    // 拒绝把"代理模式下的 Live"导入为供应商：代理模式下 Live 里只有
    // PROXY_MANAGED 占位符和本地代理地址，不是用户的真实配置。一旦导入，
    // 它会成为直连指针（SSOT），退出代理时会把占位符当真实配置写回 Live。
    // 典型触发场景：代理模式下切换 app_config_dir 并重启，新数据库首启导入。
    if state.proxy_service.live_has_proxy_placeholder(&app_type) {
        return Err(AppError::localized(
            "provider.import.live_taken_over",
            "Live 配置当前处于代理接管状态（包含占位符），不能导入为供应商。请先关闭代理接管或恢复 Live 配置后重试。",
            "The live config is currently taken over by the proxy (contains placeholders) and cannot be imported as a provider. Disable proxy takeover or restore the live config first.",
        ));
    }

    let settings_config = match app_type {
        AppType::Codex => crate::codex_config::read_codex_live_settings()?,
        AppType::GrokBuild => {
            let mut settings = crate::grok_config::read_grok_live_settings()?;
            let config = settings
                .get("config")
                .and_then(Value::as_str)
                .unwrap_or_default();
            // 官方登录态（无自定义模型表）在这里必须报错：本函数也被启动
            // 自动导入调用，而全项目惯例是"启动自动导入只产出 default，
            // 从不产出官方条目"——否则删掉的官方条目每次重启都会复活。
            // 官方态的成功导入（补官方条目并激活）只挂在手动导入的命令层
            // （`import_default_config_internal`）。
            crate::grok_config::validate_config_toml(config)?;
            crate::grok_config::strip_grok_mcp_servers_from_settings(&mut settings)?;
            settings
        }
        AppType::Claude => {
            let settings_path = get_claude_settings_path();
            if !settings_path.exists() {
                return Err(AppError::localized(
                    "claude.live.missing",
                    "Claude Code 配置文件不存在",
                    "Claude settings file is missing",
                ));
            }
            let mut v = read_json_file::<Value>(&settings_path)?;
            let _ = normalize_claude_models_in_value(&mut v);
            v
        }
        AppType::ClaudeDesktop => {
            return Err(AppError::localized(
                "claude_desktop.import_unsupported",
                "Claude Desktop 3P 配置不能通过通用导入读取，请使用“从 Claude 导入兼容供应商”。",
                "Claude Desktop 3P config cannot be imported through the generic import flow. Use 'Import compatible providers from Claude' instead.",
            ));
        }
        AppType::Gemini => {
            use crate::gemini_config::{
                env_to_json, get_gemini_env_path, get_gemini_settings_path, read_gemini_env,
            };

            // Read .env file (environment variables)
            let env_path = get_gemini_env_path();
            if !env_path.exists() {
                return Err(AppError::localized(
                    "gemini.live.missing",
                    "Gemini 配置文件不存在",
                    "Gemini configuration file is missing",
                ));
            }

            let env_map = read_gemini_env()?;
            let env_json = env_to_json(&env_map);
            let env_obj = env_json.get("env").cloned().unwrap_or_else(|| json!({}));

            // Read settings.json file (MCP config etc.)
            let settings_path = get_gemini_settings_path();
            let config_obj = if settings_path.exists() {
                read_json_file(&settings_path)?
            } else {
                json!({})
            };

            // Return complete structure: { "env": {...}, "config": {...} }
            json!({
                "env": env_obj,
                "config": config_obj
            })
        }
        AppType::Agy => {
            // 只装了桌面版、从没跑过 agy CLI 时没有 settings.json：没什么可导入，不报错。
            let live = match crate::agy_config::read_live_settings() {
                Err(AppError::Localized {
                    key: "agy.config.missing",
                    ..
                }) => return Ok(false),
                other => other?,
            };
            // agy 首次启动就会写出空的 settings.json；没有 Key、端点、模型的配置
            // 不是用户的供应商，不导入。
            if !crate::agy_config::has_managed_content(&live) {
                return Ok(false);
            }
            live
        }
        AppType::Copilot => {
            // 刚装好、还没在 Copilot 里选过模型时没有 settings.json：同样没什么可导入，不报错。
            if !crate::copilot_config::settings_path().exists() {
                return Ok(false);
            }
            let live = crate::copilot_config::read_live_settings()?;
            // Copilot 首次启动写出的 settings.json 没有模型，不是用户的供应商，不导入。
            if !crate::copilot_config::has_managed_content(&live) {
                return Ok(false);
            }
            live
        }
        // OpenCode, OpenClaw and Hermes use additive mode and are handled by early return above
        // (Copilot is additive too, but its official login card is imported above).
        AppType::OpenCode
        | AppType::OpenClaw
        | AppType::Hermes
        | AppType::Pi
        | AppType::Mcode
        | AppType::Kimi
        | AppType::Dsh
        | AppType::Omp
        | AppType::WorkBuddy
        | AppType::Codebuddy
        | AppType::ZCode
        | AppType::Qoder
        | AppType::StepCode => {
            unreachable!("additive mode apps and Qoder are handled by early return")
        }
    };

    let mut provider = Provider::with_id(
        "default".to_string(),
        "default".to_string(),
        settings_config,
        None,
    );
    provider.category = Some(
        if matches!(app_type, AppType::Codex) {
            let config_text = provider
                .settings_config
                .get("config")
                .and_then(Value::as_str);
            let has_provider_key = crate::codex_config::extract_codex_api_key(
                provider.settings_config.get("auth"),
                config_text,
            )
            .is_some();
            let has_login_material = provider
                .settings_config
                .get("auth")
                .is_some_and(crate::codex_config::codex_auth_has_login_material);

            if has_login_material && !has_provider_key {
                "official"
            } else {
                "custom"
            }
        } else if matches!(app_type, AppType::Agy) {
            // config.json 里有网关（带 Key）的导入成第三方卡，否则是 agy 自己的登录。
            if crate::agy_config::has_gateway_key(&provider.settings_config) {
                "custom"
            } else {
                "official"
            }
        } else if matches!(app_type, AppType::Copilot) {
            // 从 live 导入的一定是 Copilot 自己的登录。
            "official"
        } else {
            "custom"
        }
        .to_string(),
    );

    if matches!(app_type, AppType::Copilot) {
        // 导入的是 Copilot 自己的登录：和预设里的官方卡用同一套名称和图标。
        provider.name = "GitHub Copilot".to_string();
        provider.icon = Some("githubcopilot".to_string());
        provider.website_url = Some("https://github.com/features/copilot/cli".to_string());
    }

    state.db.save_provider(&app_type, &provider)?;
    // Copilot 是累加式，没有直连指针：「默认」看 Copilot 自己的 settings.json。
    if !app_type.spec().additive {
        state.db.set_current_provider(&app_type, &provider.id)?;
        crate::settings::set_current_provider(&app_type, Some(provider.id.as_str()))?;
    }

    // 初次导入已有配置时随手补出官方入口，对齐其它应用"首启动 = 导入 default
    // + 播种官方条目"的观感。grokbuild 种子晚于 `official_providers_seeded`
    // flag 引入，存量库的主播种不会再跑，只能挂在导入动作上补。
    // 只在导入成功时执行；live 完全不可导入（文件缺失/语法错误/残缺配置）
    // 不会到达这里。失败只 warn。
    if matches!(app_type, AppType::GrokBuild) {
        if let Err(e) = state.db.ensure_official_seed_by_id(
            crate::database::GROKBUILD_OFFICIAL_PROVIDER_ID,
            AppType::GrokBuild,
        ) {
            log::warn!("Failed to ensure grokbuild-official seed after import: {e}");
        }
    }

    Ok(true) // 真正导入了
}

/// 这个应用是否从 live 导入 `default` 供应商：切换式应用都导入；累加式应用里只有 Copilot
/// （它的官方登录卡是启动式，从 settings.json 的模型导入，自带模型卡才是累加式）。
pub(crate) fn imports_default_config(app_type: &AppType) -> bool {
    !app_type.spec().additive || matches!(app_type, AppType::Copilot)
}

/// Decide whether startup should auto-import the current live config as `default`.
///
/// This is intentionally stricter than the manual import path:
/// if the app already has any provider row at all (including official seeds),
/// startup must skip auto-import to avoid recreating `default` on each launch.
pub fn should_import_default_config_on_startup(
    state: &AppState,
    app_type: &AppType,
) -> Result<bool, AppError> {
    if !imports_default_config(app_type) {
        return Ok(false);
    }

    Ok(!state.db.has_any_provider_for_app(app_type)?)
}

/// 应用刚启用时要不要从 live 导入 `default`：还没有当前供应商就导。
///
/// 比启动时宽：没选的应用在首启时也会播种官方卡，「已经有供应商」不代表导入过。已经有当前
/// 供应商的（停用前就在用，包括用官方卡的）不导，免得多出一张卡、还把当前那家换掉。用户自己
/// 加过供应商的由 [`import_default_config`] 跳过。
pub(crate) fn should_import_default_config_on_enable(
    state: &AppState,
    app_type: &AppType,
) -> Result<bool, AppError> {
    use crate::mode::current::{provider_for, Purpose};

    Ok(imports_default_config(app_type)
        && provider_for(&state.db, app_type, Purpose::Direct)?.is_none())
}

/// Remove an OpenCode provider from the live configuration
///
/// This is specific to OpenCode's additive mode - removing a provider
/// from the opencode.json file (and credential store for credential-backed Go).
fn opencode_fragment_has_explicit_api_key(settings_config: &Value) -> bool {
    ["/options/apiKey", "/settings/apiKey"]
        .into_iter()
        .any(|pointer| {
            settings_config
                .pointer(pointer)
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
        })
}

fn extract_opencode_provider_api_key(provider: &Provider) -> Option<String> {
    ["/options/apiKey", "/settings/apiKey"]
        .into_iter()
        .find_map(|pointer| {
            provider
                .settings_config
                .pointer(pointer)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
}

fn remove_opencode_provider_from_live(provider_id: &str) -> Result<(), AppError> {
    remove_opencode_provider_from_live_for_provider(provider_id, None)
}

pub(crate) fn remove_opencode_provider_from_live_for_provider(
    provider_id: &str,
    provider: Option<&Provider>,
) -> Result<(), AppError> {
    use crate::opencode_config;

    if opencode_config::get_opencode_dir().exists() {
        let config_path = opencode_config::get_opencode_config_path()?;
        if config_path
            .try_exists()
            .map_err(|e| AppError::io(&config_path, e))?
        {
            opencode_config::remove_provider(provider_id)?;
            log::info!("OpenCode provider '{provider_id}' removed from live config");
        }
    } else {
        log::debug!(
            "OpenCode config directory doesn't exist, skipping file removal of '{provider_id}'"
        );
    }

    if provider_id == opencode_config::OPENCODE_GO_PROVIDER_ID {
        let should_remove_cred = match provider {
            Some(p) => p.active_opencode_credential_integration().is_some(),
            None => opencode_config::read_opencode_go_credential_with_hint(None)?.is_some(),
        };
        if should_remove_cred {
            let (integration_hint, cred_id_hint, api_key_hint) = match provider {
                Some(p) => (
                    p.opencode_credential_integration(),
                    p.opencode_credential_id(),
                    extract_opencode_provider_api_key(p),
                ),
                None => (None, None, None),
            };
            if opencode_config::remove_opencode_go_credential(
                integration_hint,
                cred_id_hint,
                api_key_hint.as_deref(),
            )? {
                log::info!("OpenCode Go credential removed from native credential store");
            }
        }
    }

    Ok(())
}

fn default_opencode_go_usage_script() -> crate::provider::UsageScript {
    crate::provider::UsageScript {
        enabled: true,
        language: "javascript".to_string(),
        code: String::new(),
        timeout: None,
        api_key: None,
        base_url: None,
        access_token: None,
        user_id: None,
        template_type: Some("token_plan".to_string()),
        auto_query_interval: Some(5),
        coding_plan_provider: Some("opencode_go".to_string()),
        access_key_id: None,
        secret_access_key: None,
        team_organization_id: None,
        team_project_id: None,
    }
}

fn extract_and_strip_opencode_api_key(
    fragment: &Value,
    format: crate::provider::OpenCodeConfigFormat,
) -> (Option<String>, Value) {
    use crate::provider::OpenCodeConfigFormat;

    let pointers = match format {
        OpenCodeConfigFormat::V2 => ["/settings/apiKey", "/options/apiKey"],
        OpenCodeConfigFormat::V1 => ["/options/apiKey", "/settings/apiKey"],
    };
    let api_key = pointers.into_iter().find_map(|pointer| {
        fragment
            .pointer(pointer)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    });

    let mut stripped = fragment.clone();
    if let Some(root) = stripped.as_object_mut() {
        for section in ["options", "settings"] {
            let remove_section =
                if let Some(child) = root.get_mut(section).and_then(Value::as_object_mut) {
                    child.remove("apiKey");
                    child.is_empty()
                } else {
                    false
                };
            if remove_section {
                root.remove(section);
            }
        }
    }
    (api_key, stripped)
}

enum OpenCodeLiveWriteOutcome {
    Unchanged,
    Bound(crate::opencode_config::OpenCodeGoCredential),
    UnboundFromCredentialStore,
}

pub(crate) fn detach_opencode_go_credential_meta(provider: &mut Provider) {
    if let Some(meta) = provider.meta.as_mut() {
        meta.opencode_credential_integration = None;
        meta.opencode_credential_id = None;
        meta.opencode_credential_removed = None;
        if meta.partner_promotion_key.as_deref() == Some("opencode_go") {
            meta.partner_promotion_key = None;
        }
        if meta
            .usage_script
            .as_ref()
            .and_then(|u| u.coding_plan_provider.as_deref())
            == Some("opencode_go")
        {
            meta.usage_script = None;
        }
    }
}

fn write_opencode_live_snapshot(provider: &Provider) -> Result<OpenCodeLiveWriteOutcome, AppError> {
    use crate::opencode_config;
    use crate::provider::{OpenCodeConfigFormat, OpenCodeProviderConfig};
    use serde::Deserialize;

    // Native declarations may rely on a built-in definition without a package:
    // a stored override must stay re-addable after removal from live. The UI
    // still requires a definition for a new or renamed ID, as it does for V1.
    let (config_to_write, format) = opencode_config::provider_fragment(
        &provider.id,
        &provider.settings_config,
        provider.opencode_config_format(),
    )?;

    let integration_hint = provider.opencode_credential_integration();
    let was_cred_bound_go =
        provider.id == opencode_config::OPENCODE_GO_PROVIDER_ID && integration_hint.is_some();
    let is_official_go = is_official_or_default_opencode_go_config(config_to_write);
    if was_cred_bound_go && is_official_go {
        if !config_to_write.is_object() {
            return Err(AppError::localized(
                "provider.opencode.settings.not_object",
                "OpenCode 配置必须是 JSON 对象",
                "OpenCode configuration must be a JSON object",
            ));
        }
        match format {
            OpenCodeConfigFormat::V2 => {
                opencode_config::validate_native_provider(&provider.id, config_to_write)?;
            }
            OpenCodeConfigFormat::V1 => {
                OpenCodeProviderConfig::deserialize(config_to_write).map_err(|e| {
                    AppError::Message(format!(
                        "OpenCode provider '{}' has invalid config structure for live config: {e}",
                        provider.id
                    ))
                })?;
            }
        }
        let (api_key, config_for_file) =
            extract_and_strip_opencode_api_key(config_to_write, format);
        let written_cred = opencode_config::set_opencode_go_credential(
            integration_hint,
            provider.opencode_credential_id(),
            api_key.as_deref().unwrap_or(""),
        )?;
        let has_file_fields = config_for_file
            .as_object()
            .is_some_and(|obj| !obj.is_empty());
        if has_file_fields {
            opencode_config::set_provider_with_format(&provider.id, config_for_file, format)?;
        } else {
            let config_path = opencode_config::get_opencode_config_path()?;
            if config_path
                .try_exists()
                .map_err(|e| AppError::io(&config_path, e))?
                && opencode_config::get_providers()?.contains_key(&provider.id)
            {
                opencode_config::remove_provider(&provider.id)?;
            }
        }
        return Ok(OpenCodeLiveWriteOutcome::Bound(written_cred));
    }

    if format == OpenCodeConfigFormat::V2 {
        if was_cred_bound_go {
            opencode_config::validate_native_provider(&provider.id, config_to_write)?;
        }
        opencode_config::set_provider_with_format(&provider.id, config_to_write.clone(), format)?;
        return Ok(if was_cred_bound_go {
            OpenCodeLiveWriteOutcome::UnboundFromCredentialStore
        } else {
            OpenCodeLiveWriteOutcome::Unchanged
        });
    }

    // A new ID cannot inherit an existing provider's built-in definition.
    // Check at the write boundary as well as in the UI, including old copies.
    let has_npm = config_to_write
        .get("npm")
        .and_then(Value::as_str)
        .is_some_and(|npm| !npm.trim().is_empty());
    let has_models = config_to_write
        .get("models")
        .and_then(Value::as_object)
        .is_some_and(|models| !models.is_empty());
    if (!has_npm || !has_models)
        && !was_cred_bound_go
        && !opencode_config::get_providers()?.contains_key(&provider.id)
    {
        return Err(AppError::localized(
            "provider.opencode.custom_definition_required",
            "新的 OpenCode 供应商标识需要填写 npm 包和至少一个模型；只有配置中已有的同名供应商可以沿用默认定义",
            "A new OpenCode provider ID requires an npm package and at least one model; only an existing ID in the live config may inherit defaults",
        ));
    }

    if was_cred_bound_go {
        if !config_to_write.is_object() {
            return Err(AppError::localized(
                "provider.opencode.settings.not_object",
                "OpenCode 配置必须是 JSON 对象",
                "OpenCode configuration must be a JSON object",
            ));
        }
        OpenCodeProviderConfig::deserialize(config_to_write).map_err(|e| {
            AppError::Message(format!(
                "OpenCode provider '{}' has invalid config structure for live config: {e}",
                provider.id
            ))
        })?;
        opencode_config::set_provider_with_format(&provider.id, config_to_write.clone(), format)?;
        return Ok(OpenCodeLiveWriteOutcome::UnboundFromCredentialStore);
    }

    // Validate with the existing type, but persist the original fragment:
    // the type does not describe every OpenCode provider/model field.
    let opencode_config_result = OpenCodeProviderConfig::deserialize(config_to_write);

    match opencode_config_result {
        Ok(_) => {
            opencode_config::set_provider_with_format(
                &provider.id,
                config_to_write.clone(),
                format,
            )?;
            log::info!("OpenCode provider '{}' written to live config", provider.id);
        }
        Err(e) => {
            log::warn!(
                "Failed to parse OpenCode provider config for '{}': {}",
                provider.id,
                e
            );
            // Only write if config looks like a valid provider fragment
            if config_to_write.get("npm").is_some() || config_to_write.get("options").is_some() {
                opencode_config::set_provider_with_format(
                    &provider.id,
                    config_to_write.clone(),
                    format,
                )?;
                log::info!(
                    "OpenCode provider '{}' written as raw JSON to live config",
                    provider.id
                );
            } else {
                return Err(AppError::Message(format!(
                    "OpenCode provider '{}' has invalid config structure for live config (must contain 'npm' or 'options')",
                    provider.id
                )));
            }
        }
    }
    Ok(OpenCodeLiveWriteOutcome::Unchanged)
}

pub(crate) fn is_official_or_default_opencode_go_config(settings_config: &Value) -> bool {
    let base_url = ["/options/baseURL", "/settings/baseURL"]
        .into_iter()
        .find_map(|pointer| {
            settings_config
                .pointer(pointer)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
    match base_url {
        None => true,
        Some(url) => crate::services::coding_plan::detect_provider_id(url) == Some("opencode_go"),
    }
}

fn overlay_opencode_credential_api_key(
    settings_config: &mut Value,
    format: crate::provider::OpenCodeConfigFormat,
    api_key: &str,
) {
    let section = match format {
        crate::provider::OpenCodeConfigFormat::V2 => "settings",
        crate::provider::OpenCodeConfigFormat::V1 => "options",
    };
    if let Some(root) = settings_config.as_object_mut() {
        let entry = root.entry(section.to_string()).or_insert_with(|| json!({}));
        if let Some(child) = entry.as_object_mut() {
            child.insert("apiKey".to_string(), Value::String(api_key.to_string()));
        }
    }
}

/// Narrow credential-only sync used by `ProviderService::list(AppType::OpenCode)`:
/// reconciles native OpenCode Go credential-store entries without touching user-customized
/// provider names or unrelated OpenCode providers.
pub(crate) fn sync_opencode_go_credential_locked(state: &AppState) -> Result<usize, AppError> {
    use crate::opencode_config::{self, OPENCODE_GO_PROVIDER_ID};

    let providers = opencode_config::get_providers_with_format()?;
    let existing_go = state
        .db
        .get_provider_by_id(OPENCODE_GO_PROVIDER_ID, &AppType::OpenCode)?;
    let go_hint = existing_go
        .as_ref()
        .and_then(Provider::active_opencode_credential_integration)
        .map(str::to_owned);
    let go_cred = opencode_config::read_opencode_go_credential_with_hint(go_hint.as_deref())?;

    if let Some((file_config, format)) = providers.get(OPENCODE_GO_PROVIDER_ID) {
        if opencode_fragment_has_explicit_api_key(file_config)
            || !is_official_or_default_opencode_go_config(file_config)
        {
            return Ok(0);
        }
        let Some(existing) = existing_go else {
            return Ok(0);
        };
        let mut settings_config = file_config.clone();
        let (next_integration, next_cred_id) = match go_cred {
            Some(ref cred) => {
                overlay_opencode_credential_api_key(&mut settings_config, *format, &cred.api_key);
                (
                    Some(cred.integration_id.to_string()),
                    cred.credential_id.clone(),
                )
            }
            None => (None, None),
        };
        let existing_meta = existing.meta.as_ref();
        let need_usage_script = next_integration.is_some()
            && existing_meta
                .and_then(|m| m.usage_script.as_ref())
                .is_none();
        let live_managed_changed = next_integration.is_some()
            && existing_meta.and_then(|m| m.live_config_managed) != Some(true);
        let removed_flag_changed =
            next_integration.is_some() && existing.is_opencode_credential_removed();
        let binding_changed = existing.opencode_credential_integration()
            != next_integration.as_deref()
            || existing.opencode_credential_id() != next_cred_id.as_deref();
        if existing.settings_config != settings_config
            || need_usage_script
            || live_managed_changed
            || removed_flag_changed
            || binding_changed
        {
            let mut provider = existing;
            provider.settings_config = settings_config;
            let meta = provider.meta.get_or_insert_with(Default::default);
            meta.opencode_credential_integration = next_integration.clone();
            meta.opencode_credential_id = next_cred_id;
            if next_integration.is_some() {
                meta.opencode_credential_removed = None;
                meta.live_config_managed = Some(true);
                if meta.usage_script.is_none() {
                    meta.usage_script = Some(default_opencode_go_usage_script());
                }
                if meta.partner_promotion_key.is_none() {
                    meta.partner_promotion_key = Some("opencode_go".to_string());
                }
            }
            state.db.save_provider(&AppType::OpenCode, &provider)?;
            return Ok(1);
        }
        return Ok(0);
    }

    if let Some(cred) = go_cred {
        if let Some(existing) = existing_go {
            if existing.active_opencode_credential_integration().is_none()
                || !is_official_or_default_opencode_go_config(&existing.settings_config)
            {
                return Ok(0);
            }
            let format = existing
                .opencode_config_format()
                .unwrap_or(crate::provider::OpenCodeConfigFormat::V1);
            let mut settings_config = existing.settings_config.clone();
            overlay_opencode_credential_api_key(&mut settings_config, format, &cred.api_key);
            let meta = existing.meta.as_ref();
            let need_usage_script = meta.and_then(|m| m.usage_script.as_ref()).is_none();
            let need_live_managed = meta.and_then(|m| m.live_config_managed) != Some(true);
            let need_binding = existing.opencode_credential_integration()
                != Some(cred.integration_id)
                || existing.opencode_credential_id() != cred.credential_id.as_deref();
            if existing.settings_config != settings_config
                || need_usage_script
                || need_live_managed
                || need_binding
            {
                let mut provider = existing;
                provider.settings_config = settings_config;
                let meta = provider.meta.get_or_insert_with(Default::default);
                meta.live_config_managed = Some(true);
                meta.opencode_credential_integration = Some(cred.integration_id.to_string());
                meta.opencode_credential_id = cred.credential_id;
                if meta.usage_script.is_none() {
                    meta.usage_script = Some(default_opencode_go_usage_script());
                }
                if meta.partner_promotion_key.is_none() {
                    meta.partner_promotion_key = Some("opencode_go".to_string());
                }
                state.db.save_provider(&AppType::OpenCode, &provider)?;
                return Ok(1);
            }
            return Ok(0);
        }
        let settings_config = json!({ "options": { "apiKey": cred.api_key } });
        let mut provider = Provider::with_id(
            OPENCODE_GO_PROVIDER_ID.to_string(),
            "OpenCode Go".to_string(),
            settings_config,
            Some("https://opencode.ai/go".to_string()),
        );
        provider.category = Some("third_party".to_string());
        provider.icon = Some("opencode".to_string());
        provider.icon_color = Some("#211E1E".to_string());
        provider.meta = Some(crate::provider::ProviderMeta {
            live_config_managed: Some(true),
            opencode_credential_integration: Some(cred.integration_id.to_string()),
            opencode_credential_id: cred.credential_id,
            partner_promotion_key: Some("opencode_go".to_string()),
            usage_script: Some(default_opencode_go_usage_script()),
            ..Default::default()
        });
        state.db.save_provider(&AppType::OpenCode, &provider)?;
        return Ok(1);
    }

    if let Some(mut existing) = existing_go {
        if existing.opencode_credential_integration().is_some()
            && existing.meta.as_ref().and_then(|m| m.live_config_managed) == Some(true)
        {
            existing
                .meta
                .get_or_insert_with(Default::default)
                .live_config_managed = Some(false);
            state.db.save_provider(&AppType::OpenCode, &existing)?;
        }
    }
    Ok(0)
}

/// Import all providers from OpenCode live config (and native credential store for Go) to database.
pub fn import_opencode_providers_from_live(state: &AppState) -> Result<usize, AppError> {
    let _guard = super::lock_native_provider_operations(state, &AppType::OpenCode);
    import_opencode_providers_from_live_locked(state)
}

pub(crate) fn import_opencode_providers_from_live_locked(
    state: &AppState,
) -> Result<usize, AppError> {
    use crate::opencode_config::{self, OPENCODE_GO_PROVIDER_ID};
    use crate::provider::{OpenCodeConfigFormat, OpenCodeProviderConfig};
    use serde::Deserialize;

    let providers = opencode_config::get_providers_with_format()?;
    let existing_ids = state.db.get_provider_ids(&AppType::OpenCode)?;
    let existing_go = if existing_ids.contains(OPENCODE_GO_PROVIDER_ID) {
        state
            .db
            .get_provider_by_id(OPENCODE_GO_PROVIDER_ID, &AppType::OpenCode)
            .ok()
            .flatten()
    } else {
        None
    };
    let go_hint = existing_go
        .as_ref()
        .and_then(Provider::active_opencode_credential_integration)
        .map(str::to_owned);
    let go_cred = opencode_config::read_opencode_go_credential_with_hint(go_hint.as_deref())?;

    let mut imported = 0;
    let mut updated = 0;
    let has_go_in_config = providers.contains_key(OPENCODE_GO_PROVIDER_ID);

    for (id, (mut settings_config, format)) in providers {
        // Keep validation and display-name extraction separate from persistence.
        // Serializing this partial type would discard fields such as api, env,
        // and models.<id>.limit.input before they ever reach the database.
        let name = match format {
            OpenCodeConfigFormat::V1 => {
                match OpenCodeProviderConfig::deserialize(&settings_config) {
                    Ok(config) => config.name,
                    Err(e) => {
                        log::warn!("Failed to parse provider '{id}': {e}");
                        continue;
                    }
                }
            }
            OpenCodeConfigFormat::V2 => settings_config
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_owned),
        };
        let native_format =
            (format == OpenCodeConfigFormat::V2).then_some(OpenCodeConfigFormat::V2);
        let is_go = id == OPENCODE_GO_PROVIDER_ID;
        let is_official_go = is_go && is_official_or_default_opencode_go_config(&settings_config);
        let has_explicit_file_key =
            is_official_go && opencode_fragment_has_explicit_api_key(&settings_config);
        let (cred_integration, cred_id) = if is_official_go && !has_explicit_file_key {
            match go_cred.as_ref() {
                Some(cred) => {
                    overlay_opencode_credential_api_key(
                        &mut settings_config,
                        format,
                        &cred.api_key,
                    );
                    (Some(cred.integration_id), cred.credential_id.clone())
                }
                None => (None, None),
            }
        } else {
            (None, None)
        };

        if existing_ids.contains(&id) {
            match state.db.get_provider_by_id(&id, &AppType::OpenCode) {
                Ok(Some(existing)) => {
                    let display_name = if existing.name.trim().is_empty() || existing.name == id {
                        name.clone().unwrap_or_else(|| existing.name.clone())
                    } else {
                        existing.name.clone()
                    };
                    let existing_meta = existing.meta.as_ref();
                    let next_cred_integration = if is_go {
                        cred_integration.map(str::to_owned)
                    } else {
                        existing
                            .opencode_credential_integration()
                            .map(str::to_owned)
                    };
                    let next_cred_id = if is_go {
                        cred_id.clone()
                    } else {
                        existing.opencode_credential_id().map(str::to_owned)
                    };
                    let need_usage_script = is_official_go
                        && cred_integration.is_some()
                        && existing_meta
                            .and_then(|m| m.usage_script.as_ref())
                            .is_none();
                    let need_clear_official_meta = is_go
                        && !is_official_go
                        && (existing_meta.and_then(|m| m.partner_promotion_key.as_deref())
                            == Some("opencode_go")
                            || existing_meta
                                .and_then(|m| m.usage_script.as_ref())
                                .and_then(|u| u.coding_plan_provider.as_deref())
                                == Some("opencode_go")
                            || existing.is_opencode_credential_removed());
                    let live_managed_changed = cred_integration.is_some()
                        && existing_meta.and_then(|m| m.live_config_managed) != Some(true);
                    let removed_flag_changed = is_go && existing.is_opencode_credential_removed();
                    let cred_binding_changed = is_go
                        && (existing.opencode_credential_integration() != cred_integration
                            || existing.opencode_credential_id() != cred_id.as_deref());
                    if existing.settings_config != settings_config
                        || existing.name != display_name
                        || existing.opencode_config_format() != native_format
                        || need_usage_script
                        || need_clear_official_meta
                        || live_managed_changed
                        || removed_flag_changed
                        || cred_binding_changed
                    {
                        let mut provider = existing;
                        provider.name = display_name;
                        provider.settings_config = settings_config;
                        let meta = provider.meta.get_or_insert_with(Default::default);
                        meta.opencode_config_format = native_format;
                        if is_go {
                            meta.opencode_credential_integration = next_cred_integration;
                            meta.opencode_credential_id = next_cred_id;
                            meta.opencode_credential_removed = None;
                            if !is_official_go {
                                if meta.partner_promotion_key.as_deref() == Some("opencode_go") {
                                    meta.partner_promotion_key = None;
                                }
                                if meta
                                    .usage_script
                                    .as_ref()
                                    .and_then(|u| u.coding_plan_provider.as_deref())
                                    == Some("opencode_go")
                                {
                                    meta.usage_script = None;
                                }
                            }
                        }
                        if cred_integration.is_some() {
                            meta.live_config_managed = Some(true);
                            if meta.usage_script.is_none() {
                                meta.usage_script = Some(default_opencode_go_usage_script());
                            }
                            if meta.partner_promotion_key.is_none() {
                                meta.partner_promotion_key = Some("opencode_go".to_string());
                            }
                        }
                        if let Err(e) = state.db.save_provider(&AppType::OpenCode, &provider) {
                            log::warn!(
                                "Failed to update OpenCode provider '{id}' from live config: {e}"
                            );
                        } else {
                            updated += 1;
                            log::info!("Updated OpenCode provider '{id}' from live config");
                        }
                    }
                }
                Ok(None) => {
                    log::warn!("OpenCode provider '{id}' disappeared while importing live config")
                }
                Err(e) => log::warn!("Failed to look up OpenCode provider '{id}': {e}"),
            }
            continue;
        }

        // Create provider
        let display_name = name.unwrap_or_else(|| {
            if is_official_go {
                "OpenCode Go".to_string()
            } else {
                id.clone()
            }
        });
        let website_url = is_official_go.then(|| "https://opencode.ai/go".to_string());
        let mut provider =
            Provider::with_id(id.clone(), display_name, settings_config, website_url);
        if is_official_go {
            provider.category = Some("third_party".to_string());
            provider.icon = Some("opencode".to_string());
            provider.icon_color = Some("#211E1E".to_string());
        }
        provider.meta = Some(crate::provider::ProviderMeta {
            live_config_managed: Some(true),
            opencode_config_format: native_format,
            opencode_credential_integration: cred_integration.map(str::to_owned),
            opencode_credential_id: cred_id,
            partner_promotion_key: is_official_go.then(|| "opencode_go".to_string()),
            usage_script: is_official_go.then(default_opencode_go_usage_script),
            ..Default::default()
        });

        // Save to database
        if let Err(e) = state.db.save_provider(&AppType::OpenCode, &provider) {
            log::warn!("Failed to import OpenCode provider '{id}': {e}");
            continue;
        }

        imported += 1;
        log::info!("Imported OpenCode provider '{id}' from live config");
    }

    if !has_go_in_config {
        if let Some(cred) = go_cred {
            if existing_ids.contains(OPENCODE_GO_PROVIDER_ID) {
                if let Some(existing) = existing_go {
                    if existing.active_opencode_credential_integration().is_some()
                        && is_official_or_default_opencode_go_config(&existing.settings_config)
                    {
                        let format = existing
                            .opencode_config_format()
                            .unwrap_or(OpenCodeConfigFormat::V1);
                        let mut settings_config = existing.settings_config.clone();
                        overlay_opencode_credential_api_key(
                            &mut settings_config,
                            format,
                            &cred.api_key,
                        );
                        let meta = existing.meta.as_ref();
                        let need_usage_script =
                            meta.and_then(|m| m.usage_script.as_ref()).is_none();
                        let need_live_managed =
                            meta.and_then(|m| m.live_config_managed) != Some(true);
                        let need_binding = existing.opencode_credential_integration()
                            != Some(cred.integration_id)
                            || existing.opencode_credential_id() != cred.credential_id.as_deref();
                        if existing.settings_config != settings_config
                            || need_usage_script
                            || need_live_managed
                            || need_binding
                        {
                            let mut provider = existing;
                            provider.settings_config = settings_config;
                            let meta = provider.meta.get_or_insert_with(Default::default);
                            meta.live_config_managed = Some(true);
                            meta.opencode_credential_integration =
                                Some(cred.integration_id.to_string());
                            meta.opencode_credential_id = cred.credential_id;
                            if meta.usage_script.is_none() {
                                meta.usage_script = Some(default_opencode_go_usage_script());
                            }
                            if meta.partner_promotion_key.is_none() {
                                meta.partner_promotion_key = Some("opencode_go".to_string());
                            }
                            if let Err(e) = state.db.save_provider(&AppType::OpenCode, &provider) {
                                log::warn!(
                                    "Failed to update credential-backed OpenCode Go provider: {e}"
                                );
                            } else {
                                updated += 1;
                                log::info!("Updated credential-backed OpenCode Go provider");
                            }
                        }
                    }
                }
            } else {
                let settings_config = json!({ "options": { "apiKey": cred.api_key } });
                let mut provider = Provider::with_id(
                    OPENCODE_GO_PROVIDER_ID.to_string(),
                    "OpenCode Go".to_string(),
                    settings_config,
                    Some("https://opencode.ai/go".to_string()),
                );
                provider.category = Some("third_party".to_string());
                provider.icon = Some("opencode".to_string());
                provider.icon_color = Some("#211E1E".to_string());
                provider.meta = Some(crate::provider::ProviderMeta {
                    live_config_managed: Some(true),
                    opencode_credential_integration: Some(cred.integration_id.to_string()),
                    opencode_credential_id: cred.credential_id,
                    partner_promotion_key: Some("opencode_go".to_string()),
                    usage_script: Some(default_opencode_go_usage_script()),
                    ..Default::default()
                });
                if let Err(e) = state.db.save_provider(&AppType::OpenCode, &provider) {
                    log::warn!("Failed to import credential-backed OpenCode Go provider: {e}");
                } else {
                    imported += 1;
                    log::info!("Imported credential-backed OpenCode Go provider");
                }
            }
        } else if let Some(mut existing) = existing_go {
            if existing.opencode_credential_integration().is_some()
                && existing.meta.as_ref().and_then(|m| m.live_config_managed) == Some(true)
            {
                existing
                    .meta
                    .get_or_insert_with(Default::default)
                    .live_config_managed = Some(false);
                if let Err(e) = state.db.save_provider(&AppType::OpenCode, &existing) {
                    log::warn!("Failed to mark logged-out OpenCode Go provider as unmanaged: {e}");
                } else {
                    log::info!("Marked externally logged-out OpenCode Go provider as unmanaged");
                }
            }
        }
    }

    Ok(imported + updated)
}

/// 从 ZCode 的个人规则文件导入供应商到数据库。
///
/// 用户在 ZCode 里自己建的规则（内置 / 账号连接、从模板新建的、新建空白的）归 ZCode 管，
/// 导入时跳过（见 [`crate::zcode_config::is_zcode_user_owned_rule`]）：CC Switch 表达不全
/// 它们的模板和端点，导入后一回写就会丢字段。
pub fn import_zcode_providers_from_live(state: &AppState) -> Result<usize, AppError> {
    let providers = crate::zcode_config::get_providers()?;
    if providers.is_empty() {
        return Ok(0);
    }

    let mut imported = 0;
    let mut updated = 0;
    let existing_ids = state.db.get_provider_ids(&AppType::ZCode)?;
    let zcode_owned = crate::zcode_config::zcode_user_owned_provider_ids()?;

    for (id, settings_config) in providers {
        if zcode_owned.contains(&id) {
            continue;
        }

        if existing_ids.contains(&id) {
            match state.db.get_provider_by_id(&id, &AppType::ZCode) {
                Ok(Some(existing)) => {
                    // 字段级合并：只覆盖 ZCode 原生配置里真正存在的字段，
                    // 保留用户在 CC Switch 里改过的其余内容（如 notes、category）。
                    let merged = merge_zcode_settings(&existing.settings_config, &settings_config);
                    let name = zcode_renamed_in_live(&existing.settings_config, &settings_config)
                        .unwrap_or(&existing.name)
                        .to_owned();
                    if existing.settings_config != merged || existing.name != name {
                        let mut provider = existing;
                        provider.name = name;
                        provider.settings_config = merged;
                        if let Err(e) = state.db.save_provider(&AppType::ZCode, &provider) {
                            log::warn!(
                                "Failed to update ZCode provider '{id}' from live config: {e}"
                            );
                        } else {
                            updated += 1;
                            log::info!("Updated ZCode provider '{id}' from live config");
                        }
                    }
                }
                Ok(None) => {
                    log::warn!("ZCode provider '{id}' disappeared while importing live config")
                }
                Err(e) => log::warn!("Failed to look up ZCode provider '{id}': {e}"),
            }
            continue;
        }

        let name = zcode_display_name(&settings_config)
            .unwrap_or(&id)
            .to_owned();
        let mut provider = Provider::with_id(id.clone(), name, settings_config, None);
        provider.meta = Some(crate::provider::ProviderMeta {
            live_config_managed: Some(true),
            ..Default::default()
        });

        if let Err(e) = state.db.save_provider(&AppType::ZCode, &provider) {
            log::warn!("Failed to import ZCode provider '{id}': {e}");
            continue;
        }

        imported += 1;
        log::info!("Imported ZCode provider '{id}' from live config");
    }

    Ok(imported + updated)
}

/// ZCode 里显示的名称（规则的 `providerName`）。可以不填，和 CC Switch 的卡片名是两回事。
fn zcode_display_name(settings: &Value) -> Option<&str> {
    settings
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

/// 用户在 ZCode 里改过的新名称。没填，或者还是上次写进去的那个，都返回 None：
/// 这时卡片名归 CC Switch，不能拿标识或旧名称盖掉。
fn zcode_renamed_in_live<'a>(current: &Value, live: &'a Value) -> Option<&'a str> {
    zcode_display_name(live).filter(|name| zcode_display_name(current) != Some(*name))
}

/// 把 live 里的字段合并进已有配置：live 有的一律以 live 为准，
/// live 没有的保留数据库里的原值。顶层做浅合并即可——ZCode 的
/// 一条规则就是一层已知字段加一层 `extra`。
fn merge_zcode_settings(current: &Value, live: &Value) -> Value {
    let (Some(current_obj), Some(live_obj)) = (current.as_object(), live.as_object()) else {
        return live.clone();
    };
    let mut merged = current_obj.clone();
    for (key, value) in live_obj {
        let merged_value = match (key.as_str(), current_obj.get(key)) {
            // options：live 只还原得出 baseURL / apiKey，其余键（请求头、超时等）留 DB 的
            ("options", Some(Value::Object(db_options))) => match value.as_object() {
                Some(live_options) => {
                    let mut options = db_options.clone();
                    for (k, v) in live_options {
                        options.insert(k.clone(), v.clone());
                    }
                    Value::Object(options)
                }
                None => value.clone(),
            },
            // models：哪些模型、什么顺序以 live 为准；同 id 的模型逐键合并，live 带的键
            // （上下文 / 输出上限 `limit`，读回时总会带上）以 live 为准，名称等 live 表达不了的留 DB 的
            ("models", Some(Value::Object(db_models))) => match value.as_object() {
                Some(live_models) => Value::Object(
                    live_models
                        .iter()
                        .map(|(id, live_model)| {
                            let model = match (db_models.get(id), live_model) {
                                (Some(Value::Object(db_model)), Value::Object(lm)) => {
                                    let mut m = db_model.clone();
                                    for (k, v) in lm {
                                        m.insert(k.clone(), v.clone());
                                    }
                                    Value::Object(m)
                                }
                                (Some(db_model), _) => db_model.clone(),
                                (None, _) => live_model.clone(),
                            };
                            (id.clone(), model)
                        })
                        .collect(),
                ),
                None => value.clone(),
            },
            _ => value.clone(),
        };
        merged.insert(key.clone(), merged_value);
    }
    Value::Object(merged)
}

/// Import all providers from OpenClaw live config to database
///
/// This imports existing providers from ~/.openclaw/openclaw.json
/// into the CC Switch database. Each provider found will be added to the
/// database with is_current set to false.
pub fn import_openclaw_providers_from_live(state: &AppState) -> Result<usize, AppError> {
    use crate::openclaw_config;

    let providers = openclaw_config::get_typed_providers()?;
    if providers.is_empty() {
        return Ok(0);
    }

    let mut imported = 0;
    let mut updated = 0;
    let existing_ids = state.db.get_provider_ids(&AppType::OpenClaw)?;

    for (id, config) in providers {
        // Validate: skip entries with empty id or no models
        if id.trim().is_empty() {
            log::warn!("Skipping OpenClaw provider with empty id");
            continue;
        }
        if config.models.is_empty() {
            log::warn!("Skipping OpenClaw provider '{id}': no models defined");
            continue;
        }

        // Convert to Value for settings_config
        let settings_config = match serde_json::to_value(&config) {
            Ok(v) => v,
            Err(e) => {
                log::warn!("Failed to serialize OpenClaw provider '{id}': {e}");
                continue;
            }
        };

        if existing_ids.contains(&id) {
            match state.db.get_provider_by_id(&id, &AppType::OpenClaw) {
                Ok(Some(existing)) => {
                    if existing.settings_config != settings_config {
                        let mut provider = existing;
                        provider.settings_config = settings_config;
                        if let Err(e) = state.db.save_provider(&AppType::OpenClaw, &provider) {
                            log::warn!(
                                "Failed to update OpenClaw provider '{id}' from live config: {e}"
                            );
                        } else {
                            updated += 1;
                            log::info!("Updated OpenClaw provider '{id}' from live config");
                        }
                    }
                }
                Ok(None) => {
                    log::warn!("OpenClaw provider '{id}' disappeared while importing live config")
                }
                Err(e) => log::warn!("Failed to look up OpenClaw provider '{id}': {e}"),
            }
            continue;
        }

        // Determine display name: use first model name if available, otherwise use id
        let display_name = config
            .models
            .first()
            .and_then(|m| m.name.clone())
            .unwrap_or_else(|| id.clone());

        // Create provider
        let mut provider = Provider::with_id(id.clone(), display_name, settings_config, None);
        provider.meta = Some(crate::provider::ProviderMeta {
            live_config_managed: Some(true),
            ..Default::default()
        });

        // Save to database
        if let Err(e) = state.db.save_provider(&AppType::OpenClaw, &provider) {
            log::warn!("Failed to import OpenClaw provider '{id}': {e}");
            continue;
        }

        imported += 1;
        log::info!("Imported OpenClaw provider '{id}' from live config");
    }

    Ok(imported + updated)
}

/// Import all providers from Hermes live config to database
///
/// This imports existing providers from ~/.hermes/config.yaml
/// into the CC Switch database. Each provider found will be added to the
/// database with is_current set to false.
pub fn import_hermes_providers_from_live(state: &AppState) -> Result<usize, AppError> {
    use crate::hermes_config;

    let providers = hermes_config::get_providers()?;
    if providers.is_empty() {
        return Ok(0);
    }

    let mut imported = 0;
    let mut updated = 0;
    let existing_ids = state.db.get_provider_ids(&AppType::Hermes)?;

    for (name, config) in providers {
        // Validate: skip entries with empty name
        if name.trim().is_empty() {
            log::warn!("Skipping Hermes provider with empty name");
            continue;
        }

        if existing_ids.contains(&name) {
            match state.db.get_provider_by_id(&name, &AppType::Hermes) {
                Ok(Some(existing)) => {
                    if existing.settings_config != config {
                        let mut provider = existing;
                        provider.settings_config = config;
                        if let Err(e) = state.db.save_provider(&AppType::Hermes, &provider) {
                            log::warn!(
                                "Failed to update Hermes provider '{name}' from live config: {e}"
                            );
                        } else {
                            updated += 1;
                            log::info!("Updated Hermes provider '{name}' from live config");
                        }
                    }
                }
                Ok(None) => {
                    log::warn!("Hermes provider '{name}' disappeared while importing live config")
                }
                Err(e) => log::warn!("Failed to look up Hermes provider '{name}': {e}"),
            }
            continue;
        }

        // Create provider
        let mut provider = Provider::with_id(name.clone(), name.clone(), config, None);
        provider.meta = Some(crate::provider::ProviderMeta {
            live_config_managed: Some(true),
            ..Default::default()
        });

        // Save to database
        if let Err(e) = state.db.save_provider(&AppType::Hermes, &provider) {
            log::warn!("Failed to import Hermes provider '{name}': {e}");
            continue;
        }

        imported += 1;
        log::info!("Imported Hermes provider '{name}' from live config");
    }

    Ok(imported + updated)
}

/// Remove a Hermes provider from live config
///
/// This removes a specific provider from ~/.hermes/config.yaml
/// without affecting other providers in the file.
fn remove_hermes_provider_from_live(provider_id: &str) -> Result<(), AppError> {
    use crate::hermes_config;

    // Check if Hermes config directory exists
    if !hermes_config::get_hermes_dir().exists() {
        log::debug!("Hermes config directory doesn't exist, skipping removal of '{provider_id}'");
        return Ok(());
    }

    hermes_config::remove_provider(provider_id)?;
    log::info!("Hermes provider '{provider_id}' removed from live config");

    Ok(())
}

/// Remove an OpenClaw provider from live config
///
/// This removes a specific provider from ~/.openclaw/openclaw.json
/// without affecting other providers in the file.
fn remove_openclaw_provider_from_live(provider_id: &str) -> Result<(), AppError> {
    use crate::openclaw_config;

    // Check if OpenClaw config directory exists
    if !openclaw_config::get_openclaw_dir().exists() {
        log::debug!("OpenClaw config directory doesn't exist, skipping removal of '{provider_id}'");
        return Ok(());
    }

    openclaw_config::remove_provider(provider_id)?;
    log::info!("OpenClaw provider '{provider_id}' removed from live config");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn zcode_import_merge_keeps_what_live_cannot_express() {
        let db = json!({
            "kind": "anthropic",
            "options": {"baseURL": "https://old", "apiKey": "old", "timeout": 30},
            "models": {
                "glm-5.2": {"name": "GLM 5.2", "limit": {"context": 200000}},
                "dropped": {"name": "Dropped"}
            },
            "notes": "mine"
        });
        let live = json!({
            "kind": "anthropic",
            "options": {"baseURL": "https://new", "apiKey": "new"},
            "models": {"glm-5.2": {}, "glm-5.2-air": {}}
        });
        let merged = merge_zcode_settings(&db, &live);
        assert_eq!(merged["options"]["baseURL"], json!("https://new"));
        assert_eq!(merged["options"]["timeout"], json!(30));
        assert_eq!(merged["models"]["glm-5.2"]["name"], json!("GLM 5.2"));
        assert_eq!(
            merged["models"]["glm-5.2"]["limit"]["context"],
            json!(200000)
        );
        assert!(merged["models"].get("dropped").is_none());
        assert_eq!(merged["models"]["glm-5.2-air"], json!({}));
        assert_eq!(merged["notes"], json!("mine"));
        // 再合并一次结果不变：启动导入不会每次都重存
        assert_eq!(merge_zcode_settings(&merged, &live), merged);
    }

    #[test]
    fn zcode_import_merge_takes_limits_from_live() {
        let db = json!({
            "models": {
                "a": {"name": "A", "limit": {"context": 200000, "output": 8000}},
                "b": {"limit": {"context": 1000}}
            }
        });
        // ZCode 里改过 a 的上限、删了 b 的上限：读回器给每个模型都带 limit
        let live = json!({
            "models": {"a": {"limit": {"context": 60000}}, "b": {"limit": {}}}
        });
        let merged = merge_zcode_settings(&db, &live);
        assert_eq!(
            merged["models"]["a"],
            json!({"name": "A", "limit": {"context": 60000}})
        );
        assert_eq!(merged["models"]["b"], json!({"limit": {}}));
    }

    #[test]
    fn claude_common_config_remove_strips_what_old_versions_merged() {
        let settings = json!({
            "env": {
                "ANTHROPIC_API_KEY": "sk-test"
            }
        });
        let snippet = r#"{
  "includeCoAuthoredBy": false,
  "env": {
    "CLAUDE_CODE_USE_BEDROCK": "1"
  }
}"#;

        // 旧版切换时把片段深合并进行里的样子。
        let applied = json!({
            "env": {
                "ANTHROPIC_API_KEY": "sk-test",
                "CLAUDE_CODE_USE_BEDROCK": "1"
            },
            "includeCoAuthoredBy": false
        });

        let stripped =
            remove_common_config_from_settings(&AppType::Claude, &applied, snippet).unwrap();
        assert_eq!(stripped, settings);
    }

    #[test]
    fn codex_common_config_remove_strips_what_old_versions_merged() {
        let settings = json!({
            "auth": {
                "OPENAI_API_KEY": "sk-test"
            },
            "config": "model_provider = \"openai\"\n[general]\nmodel = \"gpt-5\"\n"
        });
        let snippet = "[shared]\nreasoning = \"medium\"\n";

        // 旧版切换时把片段合并进行里的样子。
        let applied = json!({
            "auth": {
                "OPENAI_API_KEY": "sk-test"
            },
            "config": "model_provider = \"openai\"\n[general]\nmodel = \"gpt-5\"\n\n[shared]\nreasoning = \"medium\"\n"
        });

        let stripped =
            remove_common_config_from_settings(&AppType::Codex, &applied, snippet).unwrap();
        assert_eq!(stripped, settings);
    }

    #[test]
    fn codex_managed_oauth_live_auth_matches_codex_cli_shape() {
        assert_eq!(
            codex_managed_oauth_live_auth(
                "acct-managed",
                "access-token",
                Some("id-token"),
                "refresh-token",
                "2026-01-02T03:04:05.000000000Z",
            ),
            json!({
                "auth_mode": "chatgpt",
                "OPENAI_API_KEY": null,
                "tokens": {
                    "id_token": "id-token",
                    "access_token": "access-token",
                    "refresh_token": "refresh-token",
                    "account_id": "acct-managed"
                },
                "last_refresh": "2026-01-02T03:04:05.000000000Z"
            }),
            "managed live auth must carry refresh_token + last_refresh so the Codex CLI can self-refresh"
        );
    }

    #[test]
    fn codex_managed_oauth_live_auth_without_id_token_omits_it() {
        assert_eq!(
            codex_managed_oauth_live_auth(
                "acct-managed",
                "access-token",
                None,
                "refresh-token",
                "2026-01-02T03:04:05.000000000Z",
            ),
            json!({
                "auth_mode": "chatgpt",
                "OPENAI_API_KEY": null,
                "tokens": {
                    "access_token": "access-token",
                    "refresh_token": "refresh-token",
                    "account_id": "acct-managed"
                },
                "last_refresh": "2026-01-02T03:04:05.000000000Z"
            }),
            "without a stored id_token the field is omitted rather than written as null"
        );
    }

    #[test]
    fn explicit_common_config_flag_overrides_legacy_subset_detection() {
        let mut provider = Provider::with_id(
            "claude-test".to_string(),
            "Claude Test".to_string(),
            json!({
                "includeCoAuthoredBy": false
            }),
            None,
        );
        provider.meta = Some(crate::provider::ProviderMeta {
            common_config_enabled: Some(false),
            ..Default::default()
        });

        assert!(
            !provider_uses_common_config(
                &AppType::Claude,
                &provider,
                Some(r#"{ "includeCoAuthoredBy": false }"#),
            ),
            "explicit false should win over legacy subset detection"
        );
    }

    #[test]
    fn claude_common_config_array_subset_detection_and_strip_preserve_extra_items() {
        let settings = json!({
            "allowedTools": ["tool1", "tool2"]
        });
        let snippet = r#"{
  "allowedTools": ["tool1"]
}"#;

        assert!(
            settings_contain_common_config(&AppType::Claude, &settings, snippet),
            "array subset should be detected for legacy providers"
        );

        let stripped =
            remove_common_config_from_settings(&AppType::Claude, &settings, snippet).unwrap();
        assert_eq!(
            stripped,
            json!({
                "allowedTools": ["tool2"]
            })
        );
    }

    #[test]
    fn codex_common_config_array_subset_detection_and_strip_preserve_extra_items() {
        let settings = json!({
            "auth": {},
            "config": "allowed_tools = [\"tool1\", \"tool2\"]\n"
        });
        let snippet = "allowed_tools = [\"tool1\"]\n";

        assert!(
            settings_contain_common_config(&AppType::Codex, &settings, snippet),
            "TOML array subset should be detected for legacy providers"
        );

        let stripped =
            remove_common_config_from_settings(&AppType::Codex, &settings, snippet).unwrap();
        assert_eq!(stripped["auth"], json!({}));
        let stripped_config = stripped["config"].as_str().unwrap_or_default();
        let parsed = stripped_config
            .parse::<DocumentMut>()
            .expect("stripped codex config should remain valid TOML");
        let allowed_tools = parsed["allowed_tools"]
            .as_array()
            .expect("allowed_tools should remain an array");
        let values: Vec<&str> = allowed_tools
            .iter()
            .map(|value| value.as_str().expect("tool id should be string"))
            .collect();
        assert_eq!(values, vec!["tool2"]);
    }
}
