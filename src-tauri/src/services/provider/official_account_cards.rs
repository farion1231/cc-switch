//! Syncs one provider card per saved official login account on each app's provider page.
//!
//! Supported apps:
//! - Claude Code (`claude_official`)
//! - Codex (`codex_oauth`)
//! - Grok Build (`xai_oauth`)
//! - Antigravity (`agy_oauth`)
//! - GitHub Copilot CLI (`github_copilot`)
//! - WorkBuddy (`workbuddy_account`)
//! - CodeBuddy (`codebuddy_oauth`)
//!
//! Kimi (`kimi_oauth`) already maintains one card per saved account in its native config, and
//! DeepSeek Harness (`dsh_account`) has a single native account rendered directly via `DshAccountCard`.

use std::collections::HashSet;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::app_config::AppType;
use crate::database::{official_seed_for_app, Database, OFFICIAL_ACCOUNT_CARD_INFIX};
use crate::error::AppError;
use crate::provider::{AuthBinding, AuthBindingSource, Provider, ProviderMeta, UsageScript};
use crate::store::AppState;

use super::{agy_direct, claude_official, codex_direct, copilot_direct, grok_direct};

pub(crate) const AUTH_PROVIDER_CLAUDE_OFFICIAL: &str = "claude_official";
pub(crate) const AUTH_PROVIDER_CODEX_OAUTH: &str = "codex_oauth";
pub(crate) const AUTH_PROVIDER_XAI_OAUTH: &str = "xai_oauth";
pub(crate) const AUTH_PROVIDER_AGY_OAUTH: &str = "agy_oauth";
pub(crate) const AUTH_PROVIDER_GITHUB_COPILOT: &str = "github_copilot";
pub(crate) const AUTH_PROVIDER_WORKBUDDY_ACCOUNT: &str = "workbuddy_account";
pub(crate) const AUTH_PROVIDER_CODEBUDDY_OAUTH: &str = "codebuddy_oauth";

/// Canonical mapping between supported app types and their Auth Center official providers.
pub(crate) const OFFICIAL_CARD_APPS: &[(AppType, &str)] = &[
    (AppType::Claude, AUTH_PROVIDER_CLAUDE_OFFICIAL),
    (AppType::Codex, AUTH_PROVIDER_CODEX_OAUTH),
    (AppType::GrokBuild, AUTH_PROVIDER_XAI_OAUTH),
    (AppType::Agy, AUTH_PROVIDER_AGY_OAUTH),
    (AppType::Copilot, AUTH_PROVIDER_GITHUB_COPILOT),
    (AppType::WorkBuddy, AUTH_PROVIDER_WORKBUDDY_ACCOUNT),
    (AppType::Codebuddy, AUTH_PROVIDER_CODEBUDDY_OAUTH),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OfficialAccountEntry {
    pub id: String,
    pub login: String,
}

/// Maps an app type to the Auth Center provider whose saved accounts appear as cards on its page.
pub(crate) fn auth_provider_for_app(app_type: &AppType) -> Option<&'static str> {
    OFFICIAL_CARD_APPS
        .iter()
        .find(|(app, _)| app == app_type)
        .map(|(_, provider)| *provider)
}

/// Inverse of [`auth_provider_for_app`].
pub(crate) fn app_for_auth_provider(auth_provider: &str) -> Option<AppType> {
    OFFICIAL_CARD_APPS
        .iter()
        .find(|(_, provider)| *provider == auth_provider)
        .map(|(app, _)| app.clone())
}

/// Deterministic provider card ID for an auto-created official account card.
pub(crate) fn official_account_card_id(app_type: &AppType, account_id: &str) -> String {
    let digest = Sha256::digest(account_id.trim().as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("{}{OFFICIAL_ACCOUNT_CARD_INFIX}{hex}", app_type.as_str())
}

/// Whether `id` follows the deterministic prefix of an auto-created official account card.
#[cfg(test)]
pub(crate) fn is_official_account_card_id(id: &str) -> bool {
    crate::database::is_official_account_card_id(id)
}

pub(crate) fn is_official_for_app(app_type: &AppType, provider: &Provider) -> bool {
    match app_type {
        AppType::Claude => claude_official::is_official(provider),
        AppType::Codex => codex_direct::is_official(provider),
        AppType::GrokBuild => grok_direct::is_official(provider),
        AppType::Agy => agy_direct::is_official(provider),
        AppType::Copilot => copilot_direct::is_official(provider),
        AppType::WorkBuddy => crate::workbuddy_config::is_official_provider(provider),
        AppType::Codebuddy => crate::codebuddy_config::is_official_provider(provider),
        _ => false,
    }
}

/// Returns the trimmed managed account ID if `provider` is an official card bound to `app_type`'s
/// official Auth Center provider.
pub(crate) fn bound_official_account_id(app_type: &AppType, provider: &Provider) -> Option<String> {
    let auth_provider = auth_provider_for_app(app_type)?;
    if !is_official_for_app(app_type, provider) {
        return None;
    }
    provider
        .meta
        .as_ref()?
        .managed_account_id_for(auth_provider)
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
}

/// Ensures an existing bound official card cannot have its Auth Center account binding reassigned
/// or removed. Pre-upgrade unbound official cards may bind an account once.
pub(crate) fn ensure_official_binding_unchanged(
    app_type: &AppType,
    existing: Option<&Provider>,
    incoming: &Provider,
) -> Result<(), AppError> {
    if auth_provider_for_app(app_type).is_none() {
        return Ok(());
    }
    let Some(existing) = existing else {
        return Ok(());
    };
    if !is_official_for_app(app_type, existing) {
        return Ok(());
    }
    let existing_bound = bound_official_account_id(app_type, existing);
    let incoming_bound = bound_official_account_id(app_type, incoming);
    if existing_bound.is_some() && existing_bound != incoming_bound {
        return Err(AppError::localized(
            "provider.official.bindingImmutable",
            "官方登录卡片不支持切换账号，请在授权中心管理账号",
            "To switch accounts, select another official account card or manage accounts in the Authorization Center",
        ));
    }
    Ok(())
}

fn seed_card_defaults(
    seed_app: &AppType,
    suffix: &str,
) -> (
    String,
    Value,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let seed = official_seed_for_app(seed_app).expect("missing official seed for app");
    let settings_config: Value =
        serde_json::from_str(seed.settings_config_json).expect("valid official seed JSON");
    (
        format!("{}{suffix}", seed.name),
        settings_config,
        Some(seed.website_url.to_string()),
        Some(seed.icon.to_string()),
        Some(seed.icon_color.to_string()),
    )
}

fn build_official_card(
    app_type: &AppType,
    card_id: String,
    account: Option<&OfficialAccountEntry>,
    sort_index: usize,
    created_at: i64,
) -> Provider {
    let display_login = account
        .map(|account| {
            let login = account.login.trim();
            if login.is_empty() {
                account.id.trim()
            } else {
                login
            }
        })
        .unwrap_or_default();
    let suffix = account
        .map(|_| format!(" ({display_login})"))
        .unwrap_or_default();

    let (name, settings_config, website_url, icon, icon_color, common_config_enabled, usage_script) =
        match app_type {
            AppType::Claude | AppType::Codex => {
                let (name, settings_config, website_url, icon, icon_color) =
                    seed_card_defaults(app_type, &suffix);
                (
                    name,
                    settings_config,
                    website_url,
                    icon,
                    icon_color,
                    Some(true),
                    None,
                )
            }
            AppType::GrokBuild => {
                let (name, settings_config, website_url, icon, icon_color) =
                    seed_card_defaults(app_type, &suffix);
                (
                    name,
                    settings_config,
                    website_url,
                    icon,
                    icon_color,
                    None,
                    None,
                )
            }
            AppType::Agy => {
                let (_, settings_config, website_url, icon, icon_color) =
                    seed_card_defaults(&AppType::Gemini, &suffix);
                (
                    format!("Antigravity{suffix}"),
                    settings_config,
                    website_url,
                    icon,
                    icon_color,
                    None,
                    Some(UsageScript {
                        enabled: true,
                        language: "javascript".to_string(),
                        code: String::new(),
                        timeout: None,
                        api_key: None,
                        base_url: None,
                        access_token: None,
                        user_id: None,
                        template_type: Some("official_subscription".to_string()),
                        auto_query_interval: None,
                        coding_plan_provider: None,
                        access_key_id: None,
                        secret_access_key: None,
                        team_organization_id: None,
                        team_project_id: None,
                    }),
                )
            }
            AppType::Copilot => (
                format!("GitHub Copilot{suffix}"),
                json!({ "env": {} }),
                Some("https://github.com/features/copilot/cli".to_string()),
                Some("githubcopilot".to_string()),
                Some("currentColor".to_string()),
                None,
                None,
            ),
            AppType::WorkBuddy => (
                display_login.to_string(),
                Value::Object(Default::default()),
                None,
                Some("workbuddy".to_string()),
                None,
                None,
                None,
            ),
            AppType::Codebuddy => (
                display_login.to_string(),
                Value::Object(Default::default()),
                Some("https://www.codebuddy.ai".to_string()),
                Some("codebuddy".to_string()),
                None,
                None,
                None,
            ),
            _ => unreachable!("unsupported app_type in build_official_card"),
        };

    let live_config_managed = if app_type.spec().additive {
        Some(false)
    } else {
        None
    };

    let mut provider = Provider::with_id(card_id, name, settings_config, website_url);
    provider.category = Some("official".to_string());
    provider.icon = icon;
    provider.icon_color = icon_color;
    provider.sort_index = Some(sort_index);
    provider.created_at = Some(created_at);
    provider.meta = Some(ProviderMeta {
        common_config_enabled,
        usage_script,
        live_config_managed,
        auth_binding: account.map(|account| AuthBinding {
            source: AuthBindingSource::ManagedAccount,
            auth_provider: auth_provider_for_app(app_type).map(str::to_owned),
            account_id: Some(account.id.trim().to_string()),
        }),
        ..Default::default()
    });
    provider
}

/// Adds missing cards without rewriting existing metadata, bindings, or endpoint rows.
/// Cards for unavailable local accounts stay in the database and cloud sync.
/// Callers hold the per-app switch lock from account discovery through creation.
pub(crate) fn sync_app_cards(
    db: &Database,
    app_type: &AppType,
    accounts: &[OfficialAccountEntry],
) -> Result<usize, AppError> {
    sync_app_cards_with_mode(db, app_type, accounts, false)
}

pub(crate) fn sync_app_cards_automatically(
    db: &Database,
    app_type: &AppType,
    accounts: &[OfficialAccountEntry],
) -> Result<usize, AppError> {
    sync_app_cards_with_mode(db, app_type, accounts, true)
}

fn sync_app_cards_with_mode(
    db: &Database,
    app_type: &AppType,
    accounts: &[OfficialAccountEntry],
    automatic: bool,
) -> Result<usize, AppError> {
    if accounts.is_empty() {
        return Ok(0);
    }
    if auth_provider_for_app(app_type).is_none() {
        return Ok(0);
    }

    let rows = db.get_provider_rows(app_type)?;
    let mut covered_accounts: HashSet<String> = rows
        .readable
        .values()
        .filter_map(|provider| bound_official_account_id(app_type, provider))
        .collect();
    let mut taken_ids: HashSet<String> = rows.readable.keys().cloned().collect();
    for entry in rows.unreadable {
        taken_ids.insert(entry.id);
    }

    let mut next_sort = db.next_sort_index_for_app(app_type)?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut created = 0usize;

    for account in accounts {
        let account_id = account.id.trim();
        if account_id.is_empty() || covered_accounts.contains(account_id) {
            continue;
        }
        let card_id = official_account_card_id(app_type, account_id);
        if taken_ids.contains(&card_id) {
            continue;
        }
        let provider =
            build_official_card(app_type, card_id.clone(), Some(account), next_sort, now_ms);
        if automatic {
            if !db.save_provider_from_automatic_import(app_type, &provider)? {
                continue;
            }
        } else {
            db.save_provider(app_type, &provider)?;
        }
        covered_accounts.insert(account_id.to_string());
        taken_ids.insert(card_id);
        next_sort += 1;
        created += 1;
    }

    Ok(created)
}

/// The app's unbound official card (native login), created from the seed when none exists.
pub(crate) fn native_login_card(
    db: &Database,
    app: &AppType,
    providers: &mut indexmap::IndexMap<String, Provider>,
) -> Result<Provider, AppError> {
    native_login_card_with_mode(db, app, providers, false)?
        .ok_or_else(|| AppError::Config("Explicit native-login fallback was skipped".into()))
}

fn native_login_card_with_mode(
    db: &Database,
    app: &AppType,
    providers: &mut indexmap::IndexMap<String, Provider>,
    automatic: bool,
) -> Result<Option<Provider>, AppError> {
    let seed_id = official_seed_for_app(app)
        .map(|seed| seed.id)
        .unwrap_or("agy-official");
    if let Some(card) = providers
        .get(seed_id)
        .into_iter()
        .chain(providers.values())
        .find(|card| {
            is_official_for_app(app, card)
                && bound_official_account_id(app, card).is_none()
                && (*app != AppType::Codex
                    || crate::proxy::providers::is_codex_official_provider(card))
        })
    {
        return Ok(Some(card.clone()));
    }
    let id = if db.provider_exists(seed_id, app)? {
        uuid::Uuid::new_v4().to_string()
    } else {
        seed_id.to_owned()
    };
    let card = build_official_card(
        app,
        id,
        None,
        db.next_sort_index_for_app(app)?,
        chrono::Utc::now().timestamp_millis(),
    );
    if automatic {
        if !db.save_provider_from_automatic_import(app, &card)? {
            return Ok(None);
        }
    } else {
        db.save_provider(app, &card)?;
    }
    providers.insert(card.id.clone(), card.clone());
    Ok(Some(card))
}

/// Antigravity has no official seed card, and while a third-party card is in use its gateway in
/// `config.json` keeps agy from signing in to Google, so the Authorization Center cannot add the
/// account whose card would lead back (#10539). When the list holds a third-party card but no
/// official card the user can see, add the unbound native-login card as the way back.
/// `is_local` says whether a bound account is on this device (cards of other accounts are
/// hidden). Callers hold the agy switch lock. Returns whether a card was created.
pub(crate) fn ensure_agy_native_login_card(
    db: &Database,
    is_local: impl Fn(&str) -> bool,
) -> Result<bool, AppError> {
    let app = AppType::Agy;
    let mut providers = db.get_provider_rows(&app)?.readable;
    let has_visible_official = providers.values().any(|card| {
        agy_direct::is_official(card)
            && bound_official_account_id(&app, card).is_none_or(|id| is_local(&id))
    });
    let has_third_party = providers
        .values()
        .any(|card| !agy_direct::is_official(card));
    if has_visible_official || !has_third_party {
        return Ok(false);
    }
    let Some(card) = native_login_card_with_mode(db, &app, &mut providers, true)? else {
        return Ok(false);
    };
    log::info!(
        "[OfficialAccountCards] Antigravity 只有第三方卡，补一张本机登录官方卡 {}",
        card.id
    );
    Ok(true)
}

/// Cards bound to an account that is not on this device are hidden. Before accounts and their
/// cards were removed together, deleting an account left its card behind, and that card can still
/// be the direct pointer: the page then shows nothing in use. The pointer is device-local, so the
/// account was deleted here; point it at the native-login card instead. The client files are not
/// rewritten — the hidden card was an official card too, so the client already uses the native
/// login. `accounts` must be the complete local list. Returns whether the pointer moved.
pub(crate) fn release_hidden_current(
    db: &Database,
    app: &AppType,
    accounts: &[OfficialAccountEntry],
) -> Result<bool, AppError> {
    if app.spec().additive || auth_provider_for_app(app).is_none() {
        return Ok(false);
    }
    use crate::mode::{current, operation, state as mode};
    let Some(direct) = current::provider_for(db, app, current::Purpose::Direct)? else {
        return Ok(false);
    };
    let mut providers = db.get_provider_rows(app)?.readable;
    let Some(account_id) = providers
        .get(&direct)
        .and_then(|card| bound_official_account_id(app, card))
    else {
        return Ok(false);
    };
    if accounts
        .iter()
        .any(|account| account.id.trim() == account_id)
    {
        return Ok(false);
    }
    let native = native_login_card(db, app, &mut providers)?;
    let store = crate::live::engine::DeviceStore::for_device();
    operation::commit_target(
        db,
        &store,
        app.as_str(),
        &mode::PendingTarget::pointer(Some(native.id.clone())),
    )?;
    log::info!(
        "[OfficialAccountCards] {app} 当前卡 {direct} 绑定的账号已不在本机，改指向 {}",
        native.id
    );
    Ok(true)
}

/// Aligns Antigravity's direct pointer with `current_account_id` when direct mode is active
/// and no third-party gateway is in use.
///
/// - `None` or dangling direct pointer: align to the target official card.
/// - Bound official card for a different account: align to the target official card.
/// - Unbound native-login official card: only migrate when `adopt_unbound` is true (explicit
///   import or newly completed sign-in), so passive refreshes and account switches preserve a
///   deliberate native-login choice.
/// - Proxy mode, active gateway, third-party card, or empty `current_account_id`: no-op.
///
/// When `preferred_card_id` names a card bound to `current_account_id`, that card is chosen
/// first (e.g. opening a terminal from a specific bound card); otherwise the canonical card ID
/// is preferred before falling back to any matching bound card.
///
/// Callers hold the agy switch lock. Returns whether the direct pointer changed.
pub(crate) fn reconcile_agy_official_current(
    db: &Database,
    current_account_id: Option<&str>,
    preferred_card_id: Option<&str>,
    adopt_unbound: bool,
) -> Result<bool, AppError> {
    let Some(account_id) = current_account_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        return Ok(false);
    };
    let app = AppType::Agy;
    crate::mode::operation::settle(db, app.as_str())?;
    if crate::mode::current::is_proxy(&app) || crate::agy_config::live_gateway_enabled() {
        return Ok(false);
    }
    let providers = db.get_provider_rows(&app)?.readable;
    let direct_id =
        crate::mode::current::provider_for(db, &app, crate::mode::current::Purpose::Direct)?;
    if let Some(card) = direct_id.as_deref().and_then(|id| providers.get(id)) {
        if !agy_direct::is_official(card) {
            return Ok(false);
        }
        match bound_official_account_id(&app, card) {
            Some(bound)
                if bound == account_id
                    && preferred_card_id.is_none_or(|preferred| preferred == card.id) =>
            {
                return Ok(false);
            }
            Some(_) => {}
            None if !adopt_unbound => return Ok(false),
            None => {}
        }
    }
    let matches_account =
        |card: &&Provider| bound_official_account_id(&app, card).as_deref() == Some(account_id);
    let canonical_id = official_account_card_id(&app, account_id);
    let Some(target) = preferred_card_id
        .and_then(|id| providers.get(id))
        .filter(matches_account)
        .or_else(|| providers.get(&canonical_id).filter(matches_account))
        .or_else(|| providers.values().find(matches_account))
    else {
        return Ok(false);
    };
    if direct_id.as_deref() == Some(target.id.as_str()) {
        return Ok(false);
    }
    let store = crate::live::engine::DeviceStore::for_device();
    crate::mode::operation::commit_target(
        db,
        &store,
        app.as_str(),
        &crate::mode::state::PendingTarget::pointer(Some(target.id.clone())),
    )?;
    log::info!(
        "[OfficialAccountCards] Antigravity 直连指针对齐到当前登录账号卡 {}",
        target.id
    );
    Ok(true)
}

/// Acquires the Antigravity switch lock and aligns the direct pointer to `account_id`
/// without displacing a deliberate unbound native-login card (`adopt_unbound = false`).
pub(crate) async fn sync_agy_official_current_for_account(
    state: &AppState,
    account_id: &str,
    preferred_card_id: Option<&str>,
) -> Result<bool, AppError> {
    let guard = state
        .proxy_service
        .lock_switch_for_app(AppType::Agy.as_str())
        .await;
    let db = state.db.clone();
    let account_id = account_id.to_owned();
    let preferred_card_id = preferred_card_id.map(str::to_owned);
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        reconcile_agy_official_current(&db, Some(&account_id), preferred_card_id.as_deref(), false)
    })
    .await
    .map_err(|e| AppError::Message(format!("同步 Antigravity 直连指针任务失败: {e}")))?
}

/// Caller holds the app switch lock through credential removal and deletion of the returned rows.
pub(crate) fn prepare_account_card_removal(
    state: &AppState,
    app: &AppType,
    account_id: &str,
) -> Result<Vec<String>, AppError> {
    let db = &state.db;
    let mut providers = db.get_provider_rows(app)?.readable;
    let removed: Vec<_> = providers
        .values()
        .filter(|card| bound_official_account_id(app, card).as_deref() == Some(account_id))
        .map(|card| card.id.clone())
        .collect();
    if removed.is_empty() || app.spec().additive {
        return Ok(removed);
    }

    use crate::mode::{current, operation, state as mode};
    let store = crate::live::engine::DeviceStore::for_device();
    let direct = current::provider_for(db, app, current::Purpose::Direct)?;
    let mode = mode::mode_state(&store, app.as_str())?;
    let replace_direct = direct.as_ref().is_some_and(|id| removed.contains(id));
    let replace_route = mode
        .proxy_route
        .as_ref()
        .is_some_and(|id| removed.contains(id));
    if replace_direct || replace_route {
        let native = native_login_card(db, app, &mut providers)?;
        if replace_direct {
            if mode.is_proxy() && mode.attached {
                // The client still belongs to the proxy. Only change its return-to-direct pointer.
                operation::commit_target(
                    db,
                    &store,
                    app.as_str(),
                    &mode::PendingTarget::pointer(Some(native.id.clone())),
                )?;
            } else if *app == AppType::Agy {
                agy_direct::switch_to(
                    db,
                    direct.as_ref().and_then(|id| providers.get(id)),
                    &native,
                )?;
            } else {
                super::ProviderService::switch_normal(state, app.clone(), &native.id, &providers)?;
            }
        }
        if replace_route {
            tauri::async_runtime::block_on(
                crate::mode::controller::replace_removed_account_route_locked(state, app, &native),
            )
            .map_err(AppError::Message)?;
        }
    }
    for id in &removed {
        if crate::mode::stack::is_member(app, id)? {
            tauri::async_runtime::block_on(crate::mode::controller::set_stack_member_holding_lock(
                state, app, id, false,
            ))
            .map_err(|error| AppError::Message(error.message))?;
        }
    }
    Ok(removed)
}

/// Hide bound cards whose credentials are not available on this device/current edition.
/// Native-login cards without an account binding remain usable (for example enterprise Codex).
pub(crate) fn retain_local_accounts(
    providers: &mut indexmap::IndexMap<String, Provider>,
    app_type: &AppType,
    is_local: impl Fn(&str) -> bool,
) {
    providers.retain(|_, provider| {
        bound_official_account_id(app_type, provider).is_none_or(|id| is_local(&id))
    });
}

pub(crate) fn ensure_card_deletable(
    app_type: &AppType,
    provider: &Provider,
) -> Result<(), AppError> {
    if bound_official_account_id(app_type, provider).is_some() {
        return Err(AppError::localized(
            "provider.official.managedInAuthCenter",
            "官方账号卡在授权中心添加和删除",
            "Add and delete official accounts in the Authorization Center",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use crate::services::provider::ProviderService;
    use crate::test_support::{EnvVars, TempUserHome};
    use serial_test::serial;
    use std::sync::Arc;

    fn test_state() -> (TempUserHome, EnvVars, AppState) {
        let home = TempUserHome::new();
        let env = EnvVars::new().set("CC_SWITCH_TEST_HOME", home.path());
        let db = Arc::new(Database::memory().expect("in-memory db"));
        let state = AppState::new(db);
        (home, env, state)
    }

    fn entry(id: &str, login: &str) -> OfficialAccountEntry {
        OfficialAccountEntry {
            id: id.to_string(),
            login: login.to_string(),
        }
    }

    #[test]
    #[serial]
    fn sync_creates_one_card_per_saved_account_across_all_supported_apps() {
        let (_home, _env, state) = test_state();
        let accounts = vec![
            entry("acct-1", "alice@example.com"),
            entry("acct-2", "bob@example.com"),
        ];

        for (app, expected_auth_provider) in OFFICIAL_CARD_APPS {
            let created = sync_app_cards(&state.db, app, &accounts).unwrap();
            assert_eq!(created, 2, "expected 2 cards for {}", app.as_str());
            assert_eq!(auth_provider_for_app(app), Some(*expected_auth_provider));
            assert_eq!(
                app_for_auth_provider(expected_auth_provider).as_ref(),
                Some(app)
            );

            let providers = state.db.get_all_providers(app).unwrap();
            assert_eq!(providers.len(), 2);

            let card1_id = official_account_card_id(app, "acct-1");
            assert!(is_official_account_card_id(&card1_id));
            let card1 = providers.get(&card1_id).expect("card1 exists");
            assert_eq!(card1.category.as_deref(), Some("official"));
            assert_eq!(
                bound_official_account_id(app, card1).as_deref(),
                Some("acct-1")
            );
            if *app == AppType::Codebuddy {
                assert!(card1_id.starts_with("codebuddy-official-"));
            }
            if *app == AppType::Agy {
                let usage = card1
                    .meta
                    .as_ref()
                    .and_then(|m| m.usage_script.as_ref())
                    .expect("agy card has official usage_script");
                assert!(usage.enabled);
                assert_eq!(
                    usage.template_type.as_deref(),
                    Some("official_subscription")
                );
            }
        }
    }

    #[test]
    #[serial]
    fn sync_is_idempotent_preserves_edits_and_skips_already_bound_accounts() {
        let (_home, _env, state) = test_state();
        state.db.init_default_official_providers().unwrap();

        let mut user_card = Provider::with_id(
            "custom-claude-work".into(),
            "My Work Claude".into(),
            json!({ "env": {} }),
            None,
        );
        user_card.category = Some("official".into());
        user_card.meta = Some(ProviderMeta {
            auth_binding: Some(AuthBinding {
                source: AuthBindingSource::ManagedAccount,
                auth_provider: Some("claude_official".into()),
                account_id: Some("acct-1".into()),
            }),
            ..Default::default()
        });
        state
            .db
            .save_provider(&AppType::Claude, &user_card)
            .unwrap();

        let accounts = vec![
            entry("acct-1", "alice@example.com"),
            entry("acct-2", "bob@example.com"),
        ];
        assert_eq!(
            sync_app_cards(&state.db, &AppType::Claude, &accounts).unwrap(),
            1
        );

        let providers = state.db.get_all_providers(&AppType::Claude).unwrap();
        assert!(providers.contains_key("claude-official"));
        assert!(providers.contains_key("custom-claude-work"));
        assert!(!providers.contains_key(&official_account_card_id(&AppType::Claude, "acct-1")));
        let acct2_id = official_account_card_id(&AppType::Claude, "acct-2");
        assert!(providers.contains_key(&acct2_id));

        let mut renamed = providers.get(&acct2_id).unwrap().clone();
        renamed.name = "Bob Custom Name".into();
        state.db.save_provider(&AppType::Claude, &renamed).unwrap();

        assert_eq!(
            sync_app_cards(&state.db, &AppType::Claude, &accounts).unwrap(),
            0
        );
        let after = state
            .db
            .get_provider_by_id(&acct2_id, &AppType::Claude)
            .unwrap()
            .unwrap();
        assert_eq!(after.name, "Bob Custom Name");
    }

    #[test]
    #[serial]
    fn account_cards_cannot_be_deleted_through_provider_service() {
        let (_home, _env, state) = test_state();
        for (app, _) in OFFICIAL_CARD_APPS {
            sync_app_cards(&state.db, app, &[entry("local", "Local")]).unwrap();
            let id = official_account_card_id(app, "local");
            let error = ProviderService::delete(&state, app.clone(), &id).unwrap_err();
            assert!(error.to_string().contains("授权中心"), "{app:?}: {error}");
            assert!(state.db.get_provider_by_id(&id, app).unwrap().is_some());
        }
    }

    /// #10539: with only third-party Antigravity cards there is no way back to Google login.
    #[test]
    #[serial]
    fn agy_native_login_card_is_added_only_when_no_visible_official_card_exists() {
        let (_home, _env, state) = test_state();
        let app = AppType::Agy;
        let local = |id: &str| id == "alice";

        // No cards at all: agy already uses its own login, nothing to add.
        assert!(!ensure_agy_native_login_card(&state.db, local).unwrap());
        assert!(state.db.get_all_providers(&app).unwrap().is_empty());

        let relay = Provider::with_id(
            "relay".into(),
            "Relay".into(),
            json!({"env":{"GEMINI_API_KEY":"fixture","GOOGLE_GEMINI_BASE_URL":"https://example.test"},"config":{}}),
            None,
        );
        state.db.save_provider(&app, &relay).unwrap();

        // An account card whose account is on another device is hidden: it doesn't count.
        sync_app_cards(&state.db, &app, &[entry("elsewhere", "Elsewhere")]).unwrap();
        assert!(ensure_agy_native_login_card(&state.db, local).unwrap());
        let providers = state.db.get_all_providers(&app).unwrap();
        let native: Vec<_> = providers
            .values()
            .filter(|card| {
                agy_direct::is_official(card) && bound_official_account_id(&app, card).is_none()
            })
            .collect();
        assert_eq!(native.len(), 1);
        assert_eq!(native[0].id, "agy-official");
        // Idempotent.
        assert!(!ensure_agy_native_login_card(&state.db, local).unwrap());
        assert_eq!(state.db.get_all_providers(&app).unwrap().len(), 3);

        // A visible account card is already a way back.
        let other = Database::memory().unwrap();
        other.save_provider(&app, &relay).unwrap();
        sync_app_cards(&other, &app, &[entry("alice", "Alice")]).unwrap();
        assert!(!ensure_agy_native_login_card(&other, local).unwrap());
        assert_eq!(other.get_all_providers(&app).unwrap().len(), 2);
    }

    #[test]
    #[serial]
    fn explicit_agy_removal_moves_current_to_native_and_keeps_other_accounts() {
        let _home = crate::test_support::TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let app = AppType::Agy;
        sync_app_cards(
            &state.db,
            &app,
            &[entry("alice", "Alice"), entry("bob", "Bob")],
        )
        .unwrap();
        let alice = official_account_card_id(&app, "alice");
        state.db.set_current_provider(&app, &alice).unwrap();
        crate::settings::set_current_provider(&app, Some(&alice)).unwrap();
        let removed = prepare_account_card_removal(&state, &app, "alice").unwrap();
        assert_eq!(removed, [alice.as_str()]);
        let native = crate::mode::current::direct_provider(&state.db, &app)
            .unwrap()
            .unwrap();
        assert!(agy_direct::is_official(&native));
        assert_eq!(bound_official_account_id(&app, &native), None);
        state.db.delete_provider_rows(&app, &removed).unwrap();
        assert!(state.db.provider_exists(&native.id, &app).unwrap());
        assert!(state
            .db
            .provider_exists(&official_account_card_id(&app, "bob"), &app)
            .unwrap());
        assert!(!state.db.provider_exists(&alice, &app).unwrap());
    }

    #[test]
    #[serial]
    fn hidden_current_card_falls_back_to_native_login_without_touching_the_card() {
        let (_home, _env, state) = test_state();
        let accounts = [entry("kept", "Kept"), entry("gone", "Gone")];
        for (app, _) in OFFICIAL_CARD_APPS {
            sync_app_cards(&state.db, app, &accounts).unwrap();
            let gone = official_account_card_id(app, "gone");
            let mut card = state.db.get_provider_by_id(&gone, app).unwrap().unwrap();
            card.notes = Some("left behind by an earlier account removal".into());
            state.db.save_provider(app, &card).unwrap();
            state.db.set_current_provider(app, &gone).unwrap();
            crate::settings::set_current_provider(app, Some(&gone)).unwrap();

            let moved = release_hidden_current(&state.db, app, &accounts[..1]).unwrap();
            let current = crate::mode::current::direct_provider(&state.db, app)
                .unwrap()
                .unwrap();
            if app.spec().additive {
                assert!(!moved, "{app}: additive apps have no pointer to fix");
                assert_eq!(current.id, gone);
                continue;
            }
            assert!(moved, "{app}");
            assert!(is_official_for_app(app, &current), "{app}");
            assert_eq!(bound_official_account_id(app, &current), None, "{app}");
            // The hidden card itself stays as it was (it may be another device's card too).
            let kept = state.db.get_provider_by_id(&gone, app).unwrap().unwrap();
            assert_eq!(kept.notes, card.notes);
            assert_eq!(
                bound_official_account_id(app, &kept).as_deref(),
                Some("gone")
            );
            // Idempotent, and a current card whose account is local is left alone.
            assert!(!release_hidden_current(&state.db, app, &accounts[..1]).unwrap());
            let local = official_account_card_id(app, "kept");
            crate::settings::set_current_provider(app, Some(&local)).unwrap();
            assert!(!release_hidden_current(&state.db, app, &accounts[..1]).unwrap());
            assert_eq!(
                crate::mode::current::direct_provider(&state.db, app)
                    .unwrap()
                    .unwrap()
                    .id,
                local
            );
        }
    }

    #[test]
    #[serial]
    fn removing_local_availability_hides_cards_without_changing_current_or_metadata() {
        let (_home, _env, state) = test_state();
        for (app, _) in OFFICIAL_CARD_APPS {
            let accounts = [entry("local", "Local"), entry("remote", "Remote")];
            sync_app_cards(&state.db, app, &accounts).unwrap();
            let id = official_account_card_id(app, "local");
            let mut card = state.db.get_provider_by_id(&id, app).unwrap().unwrap();
            card.name = "My account".into();
            card.notes = Some("Keep these settings".into());
            state.db.save_provider(app, &card).unwrap();
            state.db.set_current_provider(app, &id).unwrap();
            let mut visible = state.db.get_all_providers(app).unwrap();
            retain_local_accounts(&mut visible, app, |id| id == accounts[0].id);
            assert_eq!(visible.len(), 1);
            retain_local_accounts(&mut visible, app, |_| false);
            assert!(visible.is_empty());
            assert_eq!(
                state.db.get_current_provider(app).unwrap().as_deref(),
                Some(id.as_str())
            );
            assert_eq!(sync_app_cards(&state.db, app, &accounts[..1]).unwrap(), 0);
            let mut restored = state.db.get_all_providers(app).unwrap();
            retain_local_accounts(&mut restored, app, |id| id == accounts[0].id);
            assert_eq!(restored[&id].name, card.name);
            assert_eq!(restored[&id].notes, card.notes);
        }
    }

    #[test]
    #[serial]
    fn workbuddy_edition_switch_only_changes_card_visibility() {
        let (_home, _env, state) = test_state();
        let app = AppType::WorkBuddy;
        let cn = entry("user", "Domestic");
        let global = entry("ai:user", "International");
        sync_app_cards(&state.db, &app, &[cn.clone(), global.clone()]).unwrap();
        for selected in [cn, global] {
            let mut visible = state.db.get_all_providers(&app).unwrap();
            retain_local_accounts(&mut visible, &app, |id| id == selected.id);
            assert_eq!(visible.len(), 1);
            assert!(visible.contains_key(&official_account_card_id(&app, &selected.id)));
            assert_eq!(state.db.get_all_providers(&app).unwrap().len(), 2);
        }
    }

    #[test]
    #[serial]
    fn cloud_sync_round_trip_keeps_account_identity_edits_and_endpoints() {
        let (_home, _env, state) = test_state();
        let app = AppType::Codex;
        let accounts = [entry("account", "Account")];
        sync_app_cards(&state.db, &app, &accounts).unwrap();
        let id = official_account_card_id(&app, "account");
        let mut card = state.db.get_provider_by_id(&id, &app).unwrap().unwrap();
        card.name = "Personal mirror".into();
        card.notes = Some("Shared metadata".into());
        state.db.save_provider(&app, &card).unwrap();
        state
            .db
            .add_custom_endpoint(&app, &id, "https://mirror.example/v1")
            .unwrap();
        let remote = Database::memory().unwrap();
        remote
            .import_sql_string_for_sync(&state.db.export_sql_string_for_sync().unwrap())
            .unwrap();
        let synced = remote
            .get_all_providers(&app)
            .unwrap()
            .swap_remove(&id)
            .unwrap();
        assert_eq!(synced.name, card.name);
        assert_eq!(synced.notes, card.notes);
        assert_eq!(
            bound_official_account_id(&app, &synced).as_deref(),
            Some("account")
        );
        assert!(synced
            .meta
            .unwrap()
            .custom_endpoints
            .contains_key("https://mirror.example/v1"));
        let mut visible = remote.get_all_providers(&app).unwrap();
        retain_local_accounts(&mut visible, &app, |_| false);
        assert!(
            visible.is_empty(),
            "foreign account cards stay stored but invisible"
        );
        state
            .db
            .import_sql_string_for_sync(&remote.export_sql_string_for_sync().unwrap())
            .unwrap();
        assert_eq!(sync_app_cards(&state.db, &app, &accounts).unwrap(), 0);
        let mut visible = state.db.get_all_providers(&app).unwrap();
        retain_local_accounts(&mut visible, &app, |id| id == accounts[0].id);
        assert_eq!(visible[&id].name, card.name);
        assert_eq!(
            visible[&id].meta.as_ref().unwrap().custom_endpoints.len(),
            1
        );
    }

    #[test]
    #[serial]
    fn reconcile_agy_official_current_aligns_only_in_direct_non_gateway_mode() {
        let (_home, _env, state) = test_state();
        let app = AppType::Agy;
        let accounts = [entry("alice", "Alice"), entry("bob", "Bob")];
        sync_app_cards(&state.db, &app, &accounts).unwrap();
        let alice_id = official_account_card_id(&app, "alice");
        let bob_id = official_account_card_id(&app, "bob");
        let store = crate::live::engine::DeviceStore::for_device();
        let current_id = || {
            crate::mode::current::direct_provider(&state.db, &app)
                .unwrap()
                .map(|card| card.id)
        };

        // None current_account_id is a no-op.
        assert!(!reconcile_agy_official_current(&state.db, None, None, false).unwrap());
        assert_eq!(current_id(), None);

        // Initial direct == None without gateway aligns to canonical signed-in account card.
        assert!(reconcile_agy_official_current(&state.db, Some("alice"), None, false).unwrap());
        assert_eq!(current_id().as_deref(), Some(alice_id.as_str()));

        // Dangling direct pointer aligns to canonical signed-in account card.
        crate::mode::operation::commit_target(
            &state.db,
            &store,
            app.as_str(),
            &crate::mode::state::PendingTarget::pointer(Some("deleted-card".into())),
        )
        .unwrap();
        assert!(reconcile_agy_official_current(&state.db, Some("alice"), None, false).unwrap());
        assert_eq!(current_id().as_deref(), Some(alice_id.as_str()));

        // External switch to another account updates the direct pointer.
        assert!(reconcile_agy_official_current(&state.db, Some("bob"), None, false).unwrap());
        assert_eq!(current_id().as_deref(), Some(bob_id.as_str()));

        // preferred_card_id selects a second card bound to the same account over canonical ID.
        let mut custom_alice =
            build_official_card(&app, "custom-alice".into(), Some(&accounts[0]), 99, 0);
        custom_alice.name = "Custom Alice".into();
        state.db.save_provider(&app, &custom_alice).unwrap();
        assert!(reconcile_agy_official_current(
            &state.db,
            Some("alice"),
            Some("custom-alice"),
            false
        )
        .unwrap());
        assert_eq!(current_id().as_deref(), Some("custom-alice"));

        // Unbound native card stays when adopt_unbound == false (P2-2 regression guard),
        // and migrates when adopt_unbound == true.
        let mut native = Provider::with_id(
            "agy-official".into(),
            "Antigravity".into(),
            json!({"env":{},"config":{}}),
            None,
        );
        native.category = Some("official".into());
        state.db.save_provider(&app, &native).unwrap();
        crate::mode::operation::commit_target(
            &state.db,
            &store,
            app.as_str(),
            &crate::mode::state::PendingTarget::pointer(Some(native.id.clone())),
        )
        .unwrap();
        assert!(!reconcile_agy_official_current(&state.db, Some("alice"), None, false).unwrap());
        assert_eq!(current_id().as_deref(), Some("agy-official"));

        // Unbound native card + active gateway keeps both pointer and gateway intact (P2-1 guard).
        let gateway = crate::agy_config::gateway_config_path();
        std::fs::create_dir_all(gateway.parent().unwrap()).unwrap();
        std::fs::write(&gateway, r#"{"gateway":{"enabled":true}}"#).unwrap();
        assert!(!reconcile_agy_official_current(&state.db, Some("bob"), None, true).unwrap());
        assert_eq!(current_id().as_deref(), Some("agy-official"));
        assert!(crate::agy_config::live_gateway_enabled());
        std::fs::write(&gateway, r#"{"gateway":{"enabled":false}}"#).unwrap();

        // Explicit import/sign-in migrates unbound native card when gateway is disabled.
        assert!(reconcile_agy_official_current(&state.db, Some("alice"), None, true).unwrap());
        assert_eq!(current_id().as_deref(), Some(alice_id.as_str()));

        // Active gateway blocks reconciliation on bound cards too.
        std::fs::write(&gateway, r#"{"gateway":{"enabled":true}}"#).unwrap();
        assert!(!reconcile_agy_official_current(&state.db, Some("bob"), None, true).unwrap());
        assert_eq!(current_id().as_deref(), Some(alice_id.as_str()));
        assert!(crate::agy_config::live_gateway_enabled());
        std::fs::write(&gateway, r#"{"gateway":{"enabled":false}}"#).unwrap();

        // Proxy mode blocks reconciliation.
        crate::mode::state::update(&store, |live| {
            let entry = live.apps.entry(app.as_str().into()).or_default();
            entry.mode = Some(crate::mode::state::Mode::Proxy);
            entry.attached = true;
            entry.proxy_route = Some(alice_id.clone());
        })
        .unwrap();
        assert!(!reconcile_agy_official_current(&state.db, Some("bob"), None, true).unwrap());
        assert_eq!(current_id().as_deref(), Some(alice_id.as_str()));
        crate::mode::state::update(&store, |live| {
            live.apps.remove(app.as_str());
        })
        .unwrap();

        // Third-party direct card is never overwritten.
        let relay = Provider::with_id(
            "relay".into(),
            "Relay".into(),
            json!({"env":{"GEMINI_API_KEY":"fixture","GOOGLE_GEMINI_BASE_URL":"https://example.test"},"config":{}}),
            None,
        );
        state.db.save_provider(&app, &relay).unwrap();
        crate::mode::operation::commit_target(
            &state.db,
            &store,
            app.as_str(),
            &crate::mode::state::PendingTarget::pointer(Some(relay.id.clone())),
        )
        .unwrap();
        assert!(!reconcile_agy_official_current(&state.db, Some("bob"), None, true).unwrap());
        assert_eq!(current_id().as_deref(), Some("relay"));

        // Async wrapper aligns None pointer and preserves deliberate unbound native card.
        crate::settings::set_current_provider(&app, None).unwrap();
        state.db.set_current_provider(&app, "nonexistent").unwrap();
        assert!(
            tauri::async_runtime::block_on(sync_agy_official_current_for_account(
                &state, "alice", None
            ))
            .unwrap()
        );
        assert_eq!(current_id().as_deref(), Some(alice_id.as_str()));

        crate::mode::operation::commit_target(
            &state.db,
            &store,
            app.as_str(),
            &crate::mode::state::PendingTarget::pointer(Some(native.id.clone())),
        )
        .unwrap();
        assert!(
            !tauri::async_runtime::block_on(sync_agy_official_current_for_account(
                &state, "bob", None
            ))
            .unwrap()
        );
        assert_eq!(current_id().as_deref(), Some("agy-official"));
    }
}
