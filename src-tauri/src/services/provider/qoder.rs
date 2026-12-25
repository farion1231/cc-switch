//! Qoder CLI 的供应商卡片，和 Kimi Code 一样是累加式：
//!
//! - 自带模型卡存在供应商表里。「添加」把卡片写进所选版本 `settings.json` 的 `providers`，
//!   「移除」只拿掉这一家的条目，卡片留着；「默认」是 `model.name`。打开列表时把文件里
//!   已有、库里没有的供应商导入成卡片。国际版和国内版共用同一批卡片，「已添加」按当前版本的
//!   文件现算，切版本不搬动任何配置。
//! - 官方账号卡由授权中心收录的账号生成（每个号一张，`qoder-official-<账号 ID>`），只绑定账号、
//!   不写文件。Qoder 同时只登录一个号：在用的那张算「已添加」，其他号的「添加」在前端走
//!   授权中心的切号命令。默认模型是 `auto`（官方自动选模）时，在用的官方卡就是「默认」。
//!   另一个版本或别的设备收录的账号卡留在库里、不显示（云同步下删掉会两台设备来回删）。
use super::{NativeImportMode, ProviderService, SwitchResult};
use crate::{
    app_config::AppType,
    error::AppError,
    provider::{AuthBinding, AuthBindingSource, Provider, ProviderMeta},
    qoder_accounts::{self, QoderAccount},
    qoder_config::{self, QoderEdition},
    qoder_models::{self, AUTO_MODEL},
    store::AppState,
};
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::{cell::RefCell, collections::HashSet};

const APP: AppType = AppType::Qoder;
const OFFICIAL_PREFIX: &str = "qoder-official-";
pub(crate) const AUTH_PROVIDER: &str = "qoder_oauth";

fn lock(state: &AppState) -> tokio::sync::OwnedMutexGuard<()> {
    futures::executor::block_on(state.proxy_service.lock_switch_for_app(APP.as_str()))
}

pub(crate) fn official_card_id(account_id: &str) -> String {
    format!("{OFFICIAL_PREFIX}{account_id}")
}

pub(crate) fn is_official(provider: &Provider) -> bool {
    provider.category.as_deref() == Some("official")
}

fn bound_account(provider: &Provider) -> Option<String> {
    provider
        .meta
        .as_ref()
        .and_then(|meta| meta.managed_account_id_for(AUTH_PROVIDER))
}

fn official_name(edition: QoderEdition, account: &QoderAccount) -> String {
    let app = match edition {
        QoderEdition::Global => "Qoder",
        QoderEdition::Cn => "Qoder CN",
    };
    match account.display_name() {
        Some(name) => format!("{app} · {name}"),
        None => app.into(),
    }
}

fn official_website(edition: QoderEdition) -> &'static str {
    match edition {
        QoderEdition::Global => "https://qoder.com",
        QoderEdition::Cn => "https://qoder.com.cn",
    }
}

fn missing(id: &str) -> AppError {
    AppError::Message(format!("供应商 {id} 不存在"))
}

fn official_managed_in_auth_center() -> AppError {
    AppError::localized(
        "qoder.official.managedInAuthCenter",
        "Qoder 官方账号在授权中心添加和删除",
        "Add and delete Qoder official accounts in the Authorization Center",
    )
}

fn official_not_in_settings() -> AppError {
    AppError::localized(
        "qoder.official.notAModel",
        "官方账号卡不写进 Qoder 的模型配置；点卡片上的「添加」会把 Qoder 切到这个账号",
        "Official account cards are not written to Qoder's model settings; click Add on the card to switch Qoder to this account",
    )
}

fn duplicate(id: &str) -> AppError {
    AppError::InvalidInput(format!("qoder provider key '{id}' already exists"))
}

/// 自带模型卡保存前：校验原生格式，卡片名同步成 Qoder 里显示的 `displayName`。
fn prepare(provider: &mut Provider) -> Result<(), AppError> {
    if provider.id.starts_with(OFFICIAL_PREFIX) {
        return Err(AppError::InvalidInput(
            "Provider IDs starting with 'qoder-official-' are reserved".into(),
        ));
    }
    // 导入的卡片名就是供应商 ID、文件里没写 displayName 时不补，免得只改用量脚本也改动文件
    let name = provider.name.trim();
    if !name.is_empty()
        && provider.settings_config.is_object()
        && (name != provider.id || provider.settings_config.get("displayName").is_some())
    {
        provider.settings_config["displayName"] = json!(name);
    }
    qoder_models::validate_provider(&provider.id, &provider.settings_config)?;
    provider.in_failover_queue = false;
    if provider.category.as_deref() == Some("official") {
        provider.category = Some("custom".into());
    }
    Ok(())
}

fn row_changed(before: Option<&Provider>, after: &Provider) -> bool {
    before
        .is_none_or(|before| serde_json::to_value(before).ok() != serde_json::to_value(after).ok())
}

pub(super) fn list(state: &AppState) -> Result<IndexMap<String, Provider>, AppError> {
    let _guard = lock(state);
    let edition = qoder_config::current_edition();
    let mut saved = match state.db.get_all_providers(&APP) {
        Ok(saved) => saved,
        // 有读不出来的行时不合并：按「库里没有」补存原生条目会盖掉那一行。
        Err(error) => {
            log::warn!("Not merging Qoder providers: {error}");
            return Ok(state.db.get_provider_rows(&APP)?.readable);
        }
    };
    match qoder_models::providers(edition) {
        Ok(native) => sync_custom(state, &mut saved, &native)?,
        // 读不了时保留上次的「已添加」状态：读失败不等于被移除。
        Err(error) => log::warn!("Could not read Qoder settings.json: {error}"),
    }
    let visible = match qoder_accounts::saved_accounts(edition) {
        Ok((accounts, active)) => sync_official(
            state,
            &mut saved,
            edition,
            &accounts,
            active.as_deref(),
            NativeImportMode::Automatic,
        )?,
        Err(error) => {
            log::warn!("Could not read saved Qoder accounts: {error}");
            HashSet::new()
        }
    };
    saved.retain(|id, provider| !is_official(provider) || visible.contains(id));
    Ok(saved)
}

fn sync_custom(
    state: &AppState,
    saved: &mut IndexMap<String, Provider>,
    native: &IndexMap<String, Value>,
) -> Result<(), AppError> {
    for (id, config) in native {
        if !saved.contains_key(id) && !id.starts_with(OFFICIAL_PREFIX) {
            let name = config
                .get("displayName")
                .and_then(Value::as_str)
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(id);
            let mut provider = Provider::with_id(id.clone(), name.into(), config.clone(), None);
            provider.category = Some("custom".into());
            ProviderService::set_provider_live_config_managed(&mut provider, true);
            if state
                .db
                .save_provider_from_automatic_import(&APP, &provider)?
            {
                saved.insert(id.clone(), provider);
            }
        }
    }
    let mut suppressed = HashSet::new();
    for (id, provider) in saved.iter_mut() {
        if is_official(provider) {
            continue;
        }
        let before = provider.clone();
        if let Some(config) = native.get(id) {
            provider.settings_config = config.clone();
            if let Some(name) = config
                .get("displayName")
                .and_then(Value::as_str)
                .filter(|name| !name.trim().is_empty())
            {
                provider.name = name.into();
            }
        }
        ProviderService::set_provider_live_config_managed(provider, native.contains_key(id));
        if row_changed(Some(&before), provider)
            && !state
                .db
                .save_provider_from_automatic_import(&APP, provider)?
        {
            suppressed.insert(id.clone());
        }
    }
    saved.retain(|id, _| !suppressed.contains(id));
    Ok(())
}

fn sync_official(
    state: &AppState,
    saved: &mut IndexMap<String, Provider>,
    edition: QoderEdition,
    accounts: &[QoderAccount],
    active: Option<&str>,
    mode: NativeImportMode,
) -> Result<HashSet<String>, AppError> {
    let mut visible = HashSet::new();
    for account in accounts {
        let id = official_card_id(&account.id);
        let existing = saved.get(&id).cloned();
        let mut provider = existing.clone().unwrap_or_else(|| {
            let mut provider = Provider::with_id(
                id.clone(),
                official_name(edition, account),
                json!({}),
                Some(official_website(edition).into()),
            );
            provider.category = Some("official".into());
            provider.icon = Some("qoder".into());
            provider.meta = Some(ProviderMeta {
                auth_binding: Some(AuthBinding {
                    source: AuthBindingSource::ManagedAccount,
                    auth_provider: Some(AUTH_PROVIDER.into()),
                    account_id: Some(account.id.clone()),
                }),
                ..Default::default()
            });
            provider
        });
        // 自动生成的名字跟着账号资料走，用户改过的名字保留
        if provider.name.trim().is_empty() || provider.name.starts_with("Qoder") {
            provider.name = official_name(edition, account);
        }
        if provider
            .notes
            .as_deref()
            .is_none_or(|notes| notes.is_empty())
        {
            provider.notes = account.plan().map(str::to_string);
        }
        ProviderService::set_provider_live_config_managed(
            &mut provider,
            active == Some(account.id.as_str()),
        );
        if row_changed(existing.as_ref(), &provider) && !mode.save(state, &APP, &provider)? {
            saved.shift_remove(&id);
            continue;
        }
        saved.insert(id.clone(), provider);
        visible.insert(id);
    }
    Ok(visible)
}

/// Explicit sign-in, account collection and account selection may restore a deleted card.
pub(crate) fn restore_official_card(
    state: &AppState,
    edition: QoderEdition,
    account_id: &str,
) -> Result<(), AppError> {
    let _guard = lock(state);
    let (accounts, active) = qoder_accounts::saved_accounts(edition).map_err(AppError::Message)?;
    let account = accounts
        .into_iter()
        .find(|account| account.id == account_id)
        .ok_or_else(|| AppError::Config("The saved Qoder account is no longer available".into()))?;
    let mut saved = state.db.get_all_providers(&APP)?;
    sync_official(
        state,
        &mut saved,
        edition,
        &[account],
        active.as_deref(),
        NativeImportMode::Explicit,
    )?;
    Ok(())
}

/// 「默认」那家：`model.name` 是 `auto` 时是在用的官方账号卡，否则是模型所属的自带供应商。
pub(super) fn current() -> Result<String, AppError> {
    let edition = qoder_config::current_edition();
    let model = match qoder_models::current_model(edition) {
        Ok(model) => model,
        Err(error) => {
            log::warn!("读取 Qoder 默认模型失败: {error}");
            return Ok(String::new());
        }
    };
    if model == AUTO_MODEL {
        return Ok(qoder_accounts::saved_accounts(edition)
            .ok()
            .and_then(|(_, active)| active)
            .map(|account| official_card_id(&account))
            .unwrap_or_default());
    }
    Ok(qoder_models::model_owner(&model)
        .unwrap_or_default()
        .to_string())
}

fn ensure_unused(state: &AppState, edition: QoderEdition, id: &str) -> Result<(), AppError> {
    if state.db.get_provider_by_id(id, &APP)?.is_some()
        || qoder_models::providers(edition)?.contains_key(id)
    {
        return Err(duplicate(id));
    }
    Ok(())
}

pub(super) fn add(
    state: &AppState,
    mut provider: Provider,
    add_to_live: bool,
) -> Result<bool, AppError> {
    let _guard = lock(state);
    if is_official(&provider) {
        return Err(official_managed_in_auth_center());
    }
    prepare(&mut provider)?;
    ProviderService::validate_provider_settings(&APP, &provider)?;
    let edition = qoder_config::current_edition();
    ensure_unused(state, edition, &provider.id)?;
    ProviderService::set_provider_live_config_managed(&mut provider, add_to_live);
    let commit = || {
        state.db.save_provider(&APP, &provider)?;
        Ok(true)
    };
    if !add_to_live {
        return commit();
    }
    let (id, config) = (provider.id.clone(), provider.settings_config.clone());
    qoder_models::change_and_commit(
        edition,
        |document| qoder_models::put_provider_in(document, &id, config),
        commit,
    )
}

pub(super) fn update(
    state: &AppState,
    original_id: Option<&str>,
    mut provider: Provider,
) -> Result<bool, AppError> {
    let _guard = lock(state);
    let id = original_id.unwrap_or(&provider.id).to_string();
    let existing = state
        .db
        .get_provider_by_id(&id, &APP)?
        .ok_or_else(|| missing(&id))?;
    if provider.id != id {
        return Err(AppError::InvalidInput(
            "Qoder provider keys cannot be changed".into(),
        ));
    }
    if is_official(&existing) {
        // 官方卡的名字、备注、图标可以改；绑定的账号和「不写文件」不能改
        provider.category = existing.category.clone();
        provider.settings_config = json!({});
        let meta = provider.meta.get_or_insert_with(Default::default);
        let existing_meta = existing.meta.clone().unwrap_or_default();
        meta.auth_binding = existing_meta.auth_binding;
        meta.live_config_managed = existing_meta.live_config_managed;
        state.db.save_provider(&APP, &provider)?;
        return Ok(true);
    }
    prepare(&mut provider)?;
    ProviderService::validate_provider_settings(&APP, &provider)?;
    let edition = qoder_config::current_edition();
    let native = qoder_models::providers(edition)?;
    let live = native.contains_key(&id);
    ProviderService::set_provider_live_config_managed(&mut provider, live);
    // 只改了名字以外的卡片信息（如用量脚本）时不碰文件
    if !live || native.get(&id) == Some(&provider.settings_config) {
        state.db.save_provider(&APP, &provider)?;
        return Ok(true);
    }
    let config = provider.settings_config.clone();
    qoder_models::change_and_commit(
        edition,
        |document| qoder_models::put_provider_in(document, &id, config),
        || {
            state.db.save_provider(&APP, &provider)?;
            Ok(true)
        },
    )
}

pub(super) fn delete(state: &AppState, id: &str) -> Result<(), AppError> {
    let _guard = lock(state);
    let existing = state
        .db
        .get_provider_by_id(id, &APP)?
        .ok_or_else(|| missing(id))?;
    if is_official(&existing) {
        return Err(official_managed_in_auth_center());
    }
    let edition = qoder_config::current_edition();
    if !qoder_models::providers(edition)?.contains_key(id) {
        return state.db.delete_provider(&APP, id);
    }
    qoder_models::change_and_commit(
        edition,
        |document| qoder_models::remove_provider_in(document, id),
        || state.db.delete_provider(&APP, id),
    )
}

/// 「添加」：写进所选版本的 settings.json，不改默认模型；文件里已有这一家时原样保留（同 Kimi）。
pub(super) fn add_to_live(state: &AppState, id: &str) -> Result<(), AppError> {
    let _guard = lock(state);
    let mut provider = state
        .db
        .get_provider_by_id(id, &APP)?
        .ok_or_else(|| missing(id))?;
    if is_official(&provider) {
        return Err(official_not_in_settings());
    }
    let edition = qoder_config::current_edition();
    ProviderService::set_provider_live_config_managed(&mut provider, true);
    if let Some(native) = qoder_models::providers(edition)?.get(id) {
        provider.settings_config = native.clone();
        return state.db.save_provider(&APP, &provider);
    }
    qoder_models::validate_provider(id, &provider.settings_config)?;
    let config = provider.settings_config.clone();
    qoder_models::change_and_commit(
        edition,
        |document| qoder_models::put_provider_in(document, id, config),
        || state.db.save_provider(&APP, &provider),
    )
}

/// 「移除」：从 settings.json 拿掉这一家，卡片留着（带上文件里最新的配置）；默认那家拒绝。
pub(super) fn remove(state: &AppState, id: &str) -> Result<(), AppError> {
    let _guard = lock(state);
    let mut provider = state
        .db
        .get_provider_by_id(id, &APP)?
        .ok_or_else(|| missing(id))?;
    if is_official(&provider) {
        return Err(official_not_in_settings());
    }
    let removed = RefCell::new(None);
    qoder_models::change_and_commit(
        qoder_config::current_edition(),
        |document| {
            *removed.borrow_mut() = document
                .get("providers")
                .and_then(|providers| providers.get(id))
                .cloned();
            qoder_models::remove_provider_in(document, id)
        },
        || {
            if let Some(config) = removed.borrow_mut().take() {
                provider.settings_config = config;
            }
            ProviderService::set_provider_live_config_managed(&mut provider, false);
            state.db.save_provider(&APP, &provider)
        },
    )
}

/// 「设为默认」：自带模型卡改 `model.name` 为这一家的某个模型（不在文件里时先写进去），
/// 官方账号卡改回 `auto`（只限 Qoder 正在登录的那个号）。
pub(crate) fn set_default(state: &AppState, id: &str, model: Option<&str>) -> Result<(), AppError> {
    let _guard = lock(state);
    let mut provider = state
        .db
        .get_provider_by_id(id, &APP)?
        .ok_or_else(|| missing(id))?;
    let edition = qoder_config::current_edition();
    if is_official(&provider) {
        let active = qoder_accounts::saved_accounts(edition)
            .map_err(AppError::Message)?
            .1;
        if active.is_none() || active != bound_account(&provider) {
            return Err(AppError::localized(
                "qoder.official.notSignedIn",
                "Qoder 现在登录的不是这个账号，先点这张卡的「添加」切过去",
                "Qoder is not signed in to this account. Click Add on this card to switch to it first",
            ));
        }
        return qoder_models::set_model(edition, AUTO_MODEL);
    }
    let native = qoder_models::providers(edition)?;
    let config = native
        .get(id)
        .cloned()
        .unwrap_or_else(|| provider.settings_config.clone());
    let model = match model {
        Some(model) => model.to_string(),
        None => qoder_models::default_model(&config)
            .ok_or_else(|| AppError::InvalidInput("Add a Qoder model first".into()))?
            .to_string(),
    };
    let in_file = native.contains_key(id);
    if !in_file {
        qoder_models::validate_provider(id, &config)?;
    }
    provider.settings_config = config.clone();
    ProviderService::set_provider_live_config_managed(&mut provider, true);
    qoder_models::change_and_commit(
        edition,
        |document| {
            if !in_file {
                qoder_models::put_provider_in(document, id, config)?;
            }
            qoder_models::set_model_in(document, &format!("{id}/{model}"))
        },
        || state.db.save_provider(&APP, &provider),
    )
}

/// 通用「切换」（托盘、深链接等）：自带模型卡设为默认，用它的默认模型。
pub(super) fn switch(state: &AppState, id: &str) -> Result<SwitchResult, AppError> {
    {
        let _guard = lock(state);
        let provider = state
            .db
            .get_provider_by_id(id, &APP)?
            .ok_or_else(|| missing(id))?;
        if is_official(&provider) {
            return Err(official_not_in_settings());
        }
    }
    set_default(state, id, None)?;
    Ok(SwitchResult::default())
}

/// 托盘直接读库：去掉另一个版本（或别的设备）收录的账号卡，和列表同一口径。
pub(crate) fn without_hidden_accounts(
    mut rows: IndexMap<String, Provider>,
) -> IndexMap<String, Provider> {
    let visible: HashSet<String> = qoder_accounts::saved_accounts(qoder_config::current_edition())
        .map(|(accounts, _)| {
            accounts
                .iter()
                .map(|account| official_card_id(&account.id))
                .collect()
        })
        .unwrap_or_default();
    rows.retain(|id, provider| !is_official(provider) || visible.contains(id));
    rows
}

/// 授权中心删号时连同它的官方卡一起删。
pub(crate) fn forget_official_card(state: &AppState, account_id: &str) {
    let _guard = lock(state);
    if let Err(error) = state
        .db
        .delete_provider(&APP, &official_card_id(account_id))
    {
        log::warn!("删除 Qoder 账号卡片失败: {error}");
    }
}
