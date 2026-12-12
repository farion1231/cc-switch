//! Mistral Vibe（`~/.vibe/config.toml`）。
//!
//! 和其它累加式应用一样：库里的每一行对应客户端配置里的一个供应商节点，节点和行由
//! [`crate::vibe_config::apply`] 在同一个操作里提交（写文件成功才落库，落库失败回滚文件）。
//! 三种动作分开，别混成一个「切换」：
//!
//! - 添加进配置（`add_to_live`）＝ 只把节点写进去，**不动**默认模型；
//! - 设为默认（`enable`，即「切换」）＝ 改 `active_model`；
//! - 从配置里摘除（`remove`）＝ 只删节点，卡片留在库里。
//!
//! 官方卡是内置的：稳定 id [`OFFICIAL_PROVIDER_ID`]，没有 `provider` 节点、也没有模型表，
//! 请求走 Vibe 自己的原生登录，能改的只有默认模型。自定义供应商的 id 就等于
//! `settingsConfig.provider.name`——Vibe 拿它当节点名，改名等于换一家，所以 `update`
//! 不接受改 id（与 Pi / Oh My Pi 同一条规矩）。
//!
//! 库里不存「谁是默认」，一律现读 live（[`crate::vibe_config::live_state`]）：在没有
//! 用户明确动作之前绝不写用户文件。

use super::{ProviderService, SwitchResult};
use crate::app_config::AppType;
use crate::error::AppError;
use crate::provider::{Provider, ProviderMeta};
use crate::store::AppState;
use crate::vibe_config::{self, Operation};
use indexmap::IndexMap;
use serde_json::{json, Value};

/// 内置官方卡的稳定 id（前端 `VIBE_OFFICIAL_PROVIDER_ID`，writer 的同一份常量）。
pub(crate) const OFFICIAL_PROVIDER_ID: &str = vibe_config::OFFICIAL_PROVIDER_ID;
/// 官方卡的默认模型（前端 `VIBE_OFFICIAL_DEFAULT_MODEL`）。
pub(crate) const OFFICIAL_DEFAULT_MODEL: &str = vibe_config::NATIVE_DEFAULT_MODEL;
const APP: &str = "vibe";

/// 官方卡由后端给出：稳定 id、没有 `provider` 节点、默认模型写 Vibe 自带的那个。
pub(crate) fn official_provider() -> Provider {
    let mut provider = Provider::with_id(
        OFFICIAL_PROVIDER_ID.to_string(),
        "Mistral Vibe".to_string(),
        json!({ "defaultModel": OFFICIAL_DEFAULT_MODEL }),
        Some("https://mistral.ai".to_string()),
    );
    provider.category = Some("official".to_string());
    provider.icon = Some("mistral".to_string());
    provider.sort_index = Some(0);
    provider
}

/// 官方卡的认法：带了 official 分类，或者 id 就是内置的 `mistral`。
///
/// 这里故意不看「配置里有没有 provider 节点」：保存一张缺 `provider` 块的自定义卡时要报错，
/// 不能把它悄悄当成官方卡（前端的显示判断用不到这一条）。
pub(crate) fn is_official(provider: &Provider) -> bool {
    provider.has_official_category() || provider.id == OFFICIAL_PROVIDER_ID
}

fn official_undeletable() -> AppError {
    AppError::localized(
        "vibe.errors.officialUndeletable",
        "这是内置的 Mistral Vibe 官方卡（Vibe 自带的登录），不能删除；可以改它的默认模型，或直接用它",
        "This is the built-in Mistral Vibe official card backed by Vibe's own sign-in and cannot be deleted; edit its default model or just use it",
    )
}

fn missing_provider(id: &str) -> AppError {
    AppError::localized(
        "vibe.errors.providerMissing",
        format!("供应商 {id} 不存在"),
        format!("Provider {id} does not exist"),
    )
}

fn rename_rejected() -> AppError {
    AppError::localized(
        "vibe.errors.rename",
        "Mistral Vibe 的供应商标识就是配置里的节点名，改名等于换一家；请删掉这条重新添加",
        "A Mistral Vibe provider ID is its node name in the config; renaming means a different provider. Delete this card and add it again",
    )
}

fn settings_not_object() -> AppError {
    AppError::localized(
        "provider.vibe.settings.not_object",
        "Mistral Vibe 配置必须是 JSON 对象",
        "Mistral Vibe configuration must be a JSON object",
    )
}

/// 官方卡：只留默认模型。登录在 Vibe 里，`provider` / `models` / `apiKey` 一律不落。
fn prepare_official(provider: &mut Provider) -> Result<(), AppError> {
    provider.category = Some("official".to_string());
    let object = provider
        .settings_config
        .as_object_mut()
        .ok_or_else(settings_not_object)?;
    let default_model = object
        .get("defaultModel")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .unwrap_or(OFFICIAL_DEFAULT_MODEL)
        .to_string();
    provider.settings_config = json!({ "defaultModel": default_model });
    Ok(())
}

/// 自定义供应商：id 就是 `provider.name`，`models[].provider` 跟着 id 走。
fn prepare_custom(provider: &mut Provider) -> Result<(), AppError> {
    let id = provider.id.clone();
    let object = provider
        .settings_config
        .as_object_mut()
        .ok_or_else(settings_not_object)?;
    if !object.get("provider").is_some_and(Value::is_object) {
        return Err(AppError::localized(
            "vibe.errors.providerBlockMissing",
            "自定义供应商必须有 provider 块（地址、协议、后端）",
            "A custom Mistral Vibe provider needs a provider block (API base, style, backend)",
        ));
    }
    if let Some(block) = object.get_mut("provider").and_then(Value::as_object_mut) {
        block.insert("name".to_string(), json!(id));
    }
    if let Some(models) = object.get_mut("models").and_then(Value::as_array_mut) {
        for model in models {
            if let Some(model) = model.as_object_mut() {
                model.insert("provider".to_string(), json!(id));
            }
        }
    }
    Ok(())
}

/// 保存前整理：按官方 / 自定义各自的形状规整，清掉不支持的元数据，最后交给 writer 校验。
fn prepare(provider: &mut Provider) -> Result<(), AppError> {
    if provider.id.trim().is_empty() {
        return Err(AppError::localized(
            "vibe.errors.providerKeyRequired",
            "供应商标识不能为空",
            "The provider ID must not be empty",
        ));
    }
    if is_official(provider) {
        prepare_official(provider)?;
    } else {
        prepare_custom(provider)?;
    }
    provider.in_failover_queue = false;
    provider.meta = provider.meta.take().map(|meta| ProviderMeta {
        usage_script: meta.usage_script,
        is_partner: meta.is_partner,
        partner_promotion_key: meta.partner_promotion_key,
        ..Default::default()
    });
    vibe_config::validate(&provider.id, &provider.settings_config)?;
    Ok(())
}

/// 官方卡在库里总是有一条（稳定 id），列表里也永远能看到它。
fn ensure_official(state: &AppState) -> Result<(), AppError> {
    if state
        .db
        .get_provider_by_id(OFFICIAL_PROVIDER_ID, &AppType::Vibe)?
        .is_some()
    {
        return Ok(());
    }
    state
        .db
        .save_provider(&AppType::Vibe, &official_provider())?;
    Ok(())
}

pub(super) fn list(state: &AppState) -> Result<IndexMap<String, Provider>, AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app(APP));
    ensure_official(state)?;
    // 读不到 live（文件坏 / 没权限）时照常列出库里的卡片，只是不知道该标哪家「已添加」。
    let live = match vibe_config::read_live_state() {
        Ok(live) => Some(live),
        Err(error) => {
            log::warn!("Failed to read Mistral Vibe live state; showing saved catalog: {error}");
            None
        }
    };
    let mut rows = state.db.get_provider_rows(&AppType::Vibe)?.readable;
    if let Some(live) = live {
        for (id, provider) in rows.iter_mut() {
            // 「已写进配置」的标记跟着 live 走：用户在 Vibe 里改过配置也不会留着旧标记。
            let managed = live.contains(id);
            if ProviderService::provider_live_config_managed(provider) == Some(managed) {
                continue;
            }
            ProviderService::set_provider_live_config_managed(provider, managed);
            if let Err(error) = state.db.save_provider(&AppType::Vibe, provider) {
                log::warn!("Failed to remember Mistral Vibe membership for '{id}': {error}");
            }
        }
    }
    Ok(rows)
}

/// 累加式应用没有「当前供应商」指针，默认那家在 live 里。
pub(super) fn current() -> Result<String, AppError> {
    match vibe_config::read_live_state() {
        Ok(live) => Ok(live.active_provider_id.unwrap_or_default()),
        Err(error) => {
            log::warn!("Failed to read Mistral Vibe live state: {error}");
            Ok(String::new())
        }
    }
}

pub(super) fn add(
    state: &AppState,
    mut provider: Provider,
    add_to_live: bool,
) -> Result<bool, AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app(APP));
    prepare(&mut provider)?;
    if state
        .db
        .get_provider_by_id(&provider.id, &AppType::Vibe)?
        .is_some()
    {
        return Err(AppError::localized(
            "vibe.errors.duplicateProvider",
            format!("供应商 {} 已存在", provider.id),
            format!("Provider {} already exists", provider.id),
        ));
    }
    let in_live = provider.id == OFFICIAL_PROVIDER_ID
        || vibe_config::read_live_state()?.contains(&provider.id);
    if in_live && provider.id != OFFICIAL_PROVIDER_ID {
        return Err(AppError::localized(
            "vibe.errors.duplicateInLive",
            format!(
                "Vibe 的配置里已经有 {} 了；先在配置里摘除，或直接用它现成的条目",
                provider.id
            ),
            format!(
                "Mistral Vibe already has a provider named {} in its config; remove it there first",
                provider.id
            ),
        ));
    }
    if !add_to_live || provider.id == OFFICIAL_PROVIDER_ID {
        // 官方卡不需要写文件（Vibe 自带）；只存库时不碰用户配置。
        ProviderService::set_provider_live_config_managed(&mut provider, in_live);
        state.db.save_provider(&AppType::Vibe, &provider)?;
        return Ok(true);
    }
    ProviderService::set_provider_live_config_managed(&mut provider, true);
    let saved = &provider;
    vibe_config::apply(
        &provider.id,
        &provider.settings_config,
        None,
        Operation::Add,
        || {
            state.db.save_provider(&AppType::Vibe, saved)?;
            Ok(())
        },
    )?;
    Ok(true)
}

pub(super) fn update(
    state: &AppState,
    original_id: Option<&str>,
    mut provider: Provider,
) -> Result<bool, AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app(APP));
    let original_id = original_id.unwrap_or(provider.id.as_str()).to_string();
    if original_id != provider.id {
        return Err(rename_rejected());
    }
    let existing = state
        .db
        .get_provider_by_id(&original_id, &AppType::Vibe)?
        .ok_or_else(|| missing_provider(&original_id))?;
    prepare(&mut provider)?;
    // 已经在配置里的：保留并更新那一份；不在里面的：只改库，不碰用户文件。
    let in_live = provider.id == OFFICIAL_PROVIDER_ID
        || vibe_config::read_live_state()?.contains(&provider.id);
    if !in_live {
        ProviderService::set_provider_live_config_managed(&mut provider, false);
        state.db.save_provider(&AppType::Vibe, &provider)?;
        return Ok(true);
    }
    ProviderService::set_provider_live_config_managed(&mut provider, true);
    let saved = &provider;
    vibe_config::apply(
        &provider.id,
        &provider.settings_config,
        Some(&existing.settings_config),
        Operation::Add,
        || {
            state.db.save_provider(&AppType::Vibe, saved)?;
            Ok(())
        },
    )?;
    Ok(true)
}

pub(super) fn delete(state: &AppState, id: &str) -> Result<(), AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app(APP));
    if id == OFFICIAL_PROVIDER_ID {
        return Err(official_undeletable());
    }
    let existing = state.db.get_provider_by_id(id, &AppType::Vibe)?;
    let Some(existing) = existing else {
        state.db.delete_provider(&AppType::Vibe, id)?;
        return Ok(());
    };
    if !vibe_config::read_live_state()?.contains(id) {
        state.db.delete_provider(&AppType::Vibe, id)?;
        return Ok(());
    }
    vibe_config::apply(
        id,
        &existing.settings_config,
        Some(&existing.settings_config),
        Operation::Remove,
        || {
            state.db.delete_provider(&AppType::Vibe, id)?;
            Ok(())
        },
    )
}

/// 「添加」：只把节点写进配置，不改默认模型。
pub(super) fn add_to_live(state: &AppState, id: &str) -> Result<(), AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app(APP));
    let mut provider = state
        .db
        .get_provider_by_id(id, &AppType::Vibe)?
        .ok_or_else(|| missing_provider(id))?;
    prepare(&mut provider)?;
    // 官方卡由 Vibe 自带（登录 + 内置模型别名），没有要写的节点。
    if provider.id == OFFICIAL_PROVIDER_ID {
        ProviderService::set_provider_live_config_managed(&mut provider, true);
        state.db.save_provider(&AppType::Vibe, &provider)?;
        return Ok(());
    }
    // 已经在配置里就是它本来的样子：不改写（同 Kimi / Oh My Pi）。
    if vibe_config::read_live_state()?.contains(id) {
        return Ok(());
    }
    ProviderService::set_provider_live_config_managed(&mut provider, true);
    let saved = &provider;
    vibe_config::apply(id, &provider.settings_config, None, Operation::Add, || {
        state.db.save_provider(&AppType::Vibe, saved)?;
        Ok(())
    })
}

/// 「切换」：改默认模型（`active_model`），不动别的供应商。
pub(super) fn enable(state: &AppState, id: &str) -> Result<SwitchResult, AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app(APP));
    let mut provider = state
        .db
        .get_provider_by_id(id, &AppType::Vibe)?
        .ok_or_else(|| missing_provider(id))?;
    prepare(&mut provider)?;
    ProviderService::set_provider_live_config_managed(&mut provider, true);
    let saved = &provider;
    vibe_config::apply(
        id,
        &provider.settings_config,
        Some(&provider.settings_config),
        Operation::SetDefault,
        || {
            state.db.save_provider(&AppType::Vibe, saved)?;
            Ok(())
        },
    )?;
    Ok(SwitchResult::default())
}

/// 只从配置里摘掉这家，卡片留在库里。
pub(super) fn remove(state: &AppState, id: &str) -> Result<(), AppError> {
    let _guard = futures::executor::block_on(state.proxy_service.lock_switch_for_app(APP));
    let mut provider = state
        .db
        .get_provider_by_id(id, &AppType::Vibe)?
        .ok_or_else(|| missing_provider(id))?;
    // 官方卡没有可摘的节点：它一直算在 Vibe 里。
    if provider.id == OFFICIAL_PROVIDER_ID {
        ProviderService::set_provider_live_config_managed(&mut provider, true);
        state.db.save_provider(&AppType::Vibe, &provider)?;
        return Ok(());
    }
    if !vibe_config::read_live_state()?.contains(id) {
        ProviderService::set_provider_live_config_managed(&mut provider, false);
        state.db.save_provider(&AppType::Vibe, &provider)?;
        return Ok(());
    }
    ProviderService::set_provider_live_config_managed(&mut provider, false);
    let saved = &provider;
    vibe_config::apply(
        id,
        &provider.settings_config,
        Some(&provider.settings_config),
        Operation::Remove,
        || {
            state.db.save_provider(&AppType::Vibe, saved)?;
            Ok(())
        },
    )
}

/// 给 `get_vibe_live_state` 用：writer 现读的 live 状态（三个键总是齐全）。
pub(crate) fn live_state() -> Result<Value, AppError> {
    vibe_config::live_state()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use crate::test_support::TempUserHome;
    use std::sync::Arc;

    fn state() -> AppState {
        AppState::new(Arc::new(Database::memory().unwrap()))
    }

    fn custom(id: &str, alias: &str) -> Provider {
        Provider::with_id(
            id.to_string(),
            format!("Test {id}"),
            json!({
                "provider": {
                    "name": id,
                    "api_base": "https://example.com/v1",
                    "api_style": "openai",
                    "backend": "generic",
                },
                "models": [{
                    "name": "mistralai/mistral-medium-3.5",
                    "alias": alias,
                    "provider": id,
                }],
                "defaultModel": alias,
            }),
            None,
        )
    }

    fn managed(state: &AppState, id: &str) -> Option<bool> {
        let row = state
            .db
            .get_provider_by_id(id, &AppType::Vibe)
            .unwrap()
            .expect("provider row");
        ProviderService::provider_live_config_managed(&row)
    }

    fn live_provider_ids() -> Vec<String> {
        vibe_config::live_state().unwrap()["providerIds"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|id| id.as_str().map(str::to_string))
            .collect()
    }

    #[test]
    #[serial_test::serial]
    fn list_gives_the_built_in_official_card_without_writing_user_files() {
        let _home = TempUserHome::new();
        let state = state();

        let providers = list(&state).unwrap();
        assert_eq!(providers.len(), 1);
        let official = &providers[OFFICIAL_PROVIDER_ID];
        assert_eq!(official.category.as_deref(), Some("official"));
        assert_eq!(
            official.settings_config,
            json!({ "defaultModel": OFFICIAL_DEFAULT_MODEL })
        );
        assert!(is_official(official));
        // 官方卡由 Vibe 自带：列表里给出它就够，不建任何用户文件
        assert!(!vibe_config::config_dir().exists());
        // 再列一次也不会多一条
        assert_eq!(list(&state).unwrap().len(), 1);
    }

    #[test]
    #[serial_test::serial]
    fn adding_without_live_only_stores_the_row() {
        let _home = TempUserHome::new();
        let state = state();

        assert!(add(&state, custom("openrouter", "test-medium"), false).unwrap());
        assert_eq!(managed(&state, "openrouter"), Some(false));
        assert!(state
            .db
            .get_provider_by_id("openrouter", &AppType::Vibe)
            .unwrap()
            .is_some());
        assert!(!vibe_config::config_dir().exists());

        delete(&state, "openrouter").unwrap();
        assert!(state
            .db
            .get_provider_by_id("openrouter", &AppType::Vibe)
            .unwrap()
            .is_none());
        assert!(!vibe_config::config_dir().exists());
    }

    #[test]
    #[serial_test::serial]
    fn custom_provider_id_becomes_its_node_name() {
        let _home = TempUserHome::new();
        let state = state();
        let mut provider = custom("openrouter", "test-medium");
        provider.settings_config["provider"]["name"] = json!("something-else");
        provider.settings_config["models"][0]["provider"] = json!("something-else");

        add(&state, provider, false).unwrap();
        let row = state
            .db
            .get_provider_by_id("openrouter", &AppType::Vibe)
            .unwrap()
            .expect("row");
        assert_eq!(row.settings_config["provider"]["name"], json!("openrouter"));
        assert_eq!(
            row.settings_config["models"][0]["provider"],
            json!("openrouter")
        );
    }

    #[test]
    #[serial_test::serial]
    fn official_card_cannot_be_deleted_and_renames_are_refused() {
        let _home = TempUserHome::new();
        let state = state();
        list(&state).unwrap();

        assert!(delete(&state, OFFICIAL_PROVIDER_ID).is_err());

        add(&state, custom("openrouter", "test-medium"), false).unwrap();
        let mut renamed = custom("other-id", "test-medium");
        assert!(update(&state, Some("openrouter"), renamed.clone()).is_err());
        // 同一 id 的编辑照常可以
        renamed.id = "openrouter".to_string();
        renamed.settings_config["provider"]["name"] = json!("openrouter");
        assert!(update(&state, Some("openrouter"), renamed).unwrap());
    }

    #[test]
    #[serial_test::serial]
    fn add_and_remove_toggle_the_node_while_the_card_stays() {
        let _home = TempUserHome::new();
        let state = state();
        list(&state).unwrap();

        add(&state, custom("openrouter", "test-medium"), false).unwrap();
        add_to_live(&state, "openrouter").unwrap();
        assert!(live_provider_ids().contains(&"openrouter".to_string()));
        assert_eq!(managed(&state, "openrouter"), Some(true));

        remove(&state, "openrouter").unwrap();
        assert!(!live_provider_ids().contains(&"openrouter".to_string()));
        assert_eq!(managed(&state, "openrouter"), Some(false));
        // 卡片留在列表里
        assert!(state
            .db
            .get_provider_by_id("openrouter", &AppType::Vibe)
            .unwrap()
            .is_some());
        // 官方卡没法从配置里摘掉（Vibe 自带）
        remove(&state, OFFICIAL_PROVIDER_ID).unwrap();
        assert!(live_provider_ids().contains(&OFFICIAL_PROVIDER_ID.to_string()));
    }

    #[test]
    #[serial_test::serial]
    fn switch_sets_the_default_model_and_adding_does_not() {
        let _home = TempUserHome::new();
        let state = state();

        add(&state, custom("openrouter", "test-medium"), true).unwrap();
        // 「添加」只写节点：默认模型还是 Vibe 自己的
        assert_eq!(vibe_config::live_state().unwrap()["activeModel"], json!(""));
        assert_eq!(current().unwrap(), "");

        enable(&state, "openrouter").unwrap();
        let live = vibe_config::live_state().unwrap();
        assert_eq!(live["activeModel"], json!("test-medium"));
        assert_eq!(live["activeProviderId"], json!("openrouter"));
        assert_eq!(current().unwrap(), "openrouter");
    }
}
