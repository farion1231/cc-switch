use tauri::{Emitter, Manager};

use crate::app_config::AppType;
use crate::commands::agy_account::AgyAccountState;
use crate::commands::claude_account::ClaudeAccountState;
use crate::commands::codebuddy_account::CodebuddyAccountState;
use crate::commands::codex_oauth::CodexOAuthState;
use crate::commands::copilot::CopilotAuthState;
use crate::commands::workbuddy_account::{run_workbuddy, WorkBuddyAccountState};
use crate::commands::xai_oauth::XaiOAuthState;
use crate::services::provider::official_account_cards::{
    ensure_agy_native_login_card, reconcile_agy_official_current, release_hidden_current,
    sync_app_cards, OfficialAccountEntry, OFFICIAL_CARD_APPS,
};
use crate::store::AppState;

pub(crate) fn emit_official_cards_updated<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    app_type: &AppType,
) {
    let _ = app.emit(
        "official-account-cards-updated",
        serde_json::json!({ "appType": app_type.as_str() }),
    );
}

/// Read the account list under the same lock as explicit removal so an older snapshot
/// cannot recreate a card after its account has been deleted. The count covers created cards and
/// a direct pointer moved off a hidden card.
pub(super) async fn sync_saved_accounts<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    state: &AppState,
    app_type: &AppType,
    edition: Option<crate::workbuddy_config::WorkBuddyEdition>,
    adopt_unbound_official: bool,
) -> Result<(Vec<OfficialAccountEntry>, usize), String> {
    if crate::services::provider::official_account_cards::auth_provider_for_app(app_type).is_none()
    {
        return Ok((Vec::new(), 0));
    }
    let guard = state
        .proxy_service
        .lock_switch_for_app(app_type.as_str())
        .await;
    // Without a readable account list nothing is known about which accounts are gone.
    let Some(accounts) = collect_saved_official_accounts(app, app_type, edition).await else {
        return Ok((Vec::new(), 0));
    };
    // Antigravity 停用着就不对齐直连指针：对齐要读它的客户端文件
    let agy_current_account_id = (*app_type == AppType::Agy && crate::scope::app_enabled(app_type))
        .then(|| {
            crate::services::agy_account::last_known_status()
                .and_then(|status| status.current_account_id)
        })
        .flatten();
    let db = state.db.clone();
    let app_type = app_type.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let created = sync_app_cards(&db, &app_type, &accounts)?;
        let released = release_hidden_current(&db, &app_type, &accounts)?;
        let native = app_type == AppType::Agy
            && ensure_agy_native_login_card(&db, |id| {
                accounts.iter().any(|account| account.id.trim() == id)
            })?;
        let reconciled = app_type == AppType::Agy
            && reconcile_agy_official_current(
                &db,
                agy_current_account_id.as_deref(),
                None,
                adopt_unbound_official,
            )?;
        Ok((
            accounts,
            created + usize::from(released) + usize::from(native) + usize::from(reconciled),
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) async fn sync_official_cards_and_emit<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    state: &AppState,
    app_type: &AppType,
    edition: Option<crate::workbuddy_config::WorkBuddyEdition>,
    notify_account_change: bool,
) -> bool {
    match sync_saved_accounts(app, state, app_type, edition, notify_account_change).await {
        Ok((_, changed)) => {
            if changed > 0 || notify_account_change {
                emit_official_cards_updated(app, app_type);
            }
            changed > 0
        }
        Err(error) => {
            log::warn!("[OfficialAccountCards] 同步 {app_type} 官方账号卡片失败: {error}");
            false
        }
    }
}

/// `None` when the account list cannot be read, which says nothing about removed accounts.
pub(super) async fn collect_saved_official_accounts<R: tauri::Runtime>(
    app_handle: &tauri::AppHandle<R>,
    app_type: &AppType,
    edition: Option<crate::workbuddy_config::WorkBuddyEdition>,
) -> Option<Vec<OfficialAccountEntry>> {
    let accounts = match app_type {
        AppType::Claude => {
            let state = app_handle.try_state::<ClaudeAccountState>()?;
            state
                .0
                .list()
                .await
                .into_iter()
                .map(|account| OfficialAccountEntry {
                    login: account.label(),
                    id: account.id,
                })
                .collect()
        }
        AppType::Codex => {
            let state = app_handle.try_state::<CodexOAuthState>()?;
            state
                .0
                .list_accounts()
                .await
                .into_iter()
                .map(|account| OfficialAccountEntry {
                    id: account.id,
                    login: account.login,
                })
                .collect()
        }
        AppType::GrokBuild => {
            let state = app_handle.try_state::<XaiOAuthState>()?;
            let manager = state.0.read().await;
            manager
                .list_accounts()
                .await
                .into_iter()
                .map(|account| OfficialAccountEntry {
                    id: account.id,
                    login: account.login,
                })
                .collect()
        }
        AppType::Agy => {
            let state = app_handle.try_state::<AgyAccountState>()?;
            state
                .0
                .list()
                .await
                .into_iter()
                .map(|account| OfficialAccountEntry {
                    login: account.label(),
                    id: account.id,
                })
                .collect()
        }
        AppType::Copilot => {
            let state = app_handle.try_state::<CopilotAuthState>()?;
            let manager = state.0.read().await;
            manager
                .list_accounts()
                .await
                .into_iter()
                .map(|account| OfficialAccountEntry {
                    id: account.id,
                    login: account.login,
                })
                .collect()
        }
        AppType::WorkBuddy => {
            let state = app_handle.try_state::<WorkBuddyAccountState>()?;
            let edition = edition.unwrap_or_else(crate::workbuddy_config::current_edition);
            run_workbuddy(&state.0, move |manager| Ok(manager.list_for(edition)))
                .await
                .map(|accounts| {
                    accounts
                        .into_iter()
                        .map(|account| OfficialAccountEntry {
                            login: account.label(),
                            id: account.id,
                        })
                        .collect()
                })
                .ok()?
        }
        AppType::Codebuddy => {
            let state = app_handle.try_state::<CodebuddyAccountState>()?;
            state
                .0
                .list()
                .await
                .into_iter()
                .map(|account| OfficialAccountEntry {
                    login: account.label(),
                    id: account.id,
                })
                .collect()
        }
        AppType::StepCode => {
            let state = app_handle
                .try_state::<crate::commands::stepcode_account::StepCodeAccountState>()?;
            state
                .0
                .list_accounts()
                .await
                .into_iter()
                .map(|account| OfficialAccountEntry {
                    id: account.id,
                    login: account.login,
                })
                .collect()
        }
        _ => Vec::new(),
    };
    Some(accounts)
}

/// Adds missing cards for the local accounts at startup, preserving synced cards and metadata.
pub(crate) async fn sync_all_official_account_cards_on_startup(app_handle: &tauri::AppHandle) {
    let Some(app_state) = app_handle.try_state::<AppState>() else {
        return;
    };
    let mut changed = false;
    for (app_type, _) in OFFICIAL_CARD_APPS {
        // 停用着就不读它的登录（钥匙串 / 凭据文件）
        if *app_type == AppType::Agy
            && crate::scope::app_enabled(app_type)
            && crate::services::agy_account::last_known_status()
                .and_then(|status| status.current_account_id)
                .is_none()
        {
            if let Some(agy_state) = app_handle.try_state::<AgyAccountState>() {
                if !agy_state.0.list().await.is_empty() {
                    let _ = agy_state.0.current_account_id().await;
                }
            }
        }
        changed |=
            sync_official_cards_and_emit(app_handle, app_state.inner(), app_type, None, false)
                .await;
    }
    if changed {
        crate::tray::refresh_tray_menu(app_handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use crate::test_support::TestHome;
    use std::sync::Arc;

    #[test]
    #[serial_test::serial]
    fn pending_sync_reads_accounts_after_removal_releases_the_switch_lock() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let app = tauri::test::mock_builder()
            .manage(CodexOAuthState(state.codex_oauth_manager.clone()))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        tauri::async_runtime::block_on(async {
            state
                .codex_oauth_manager
                .add_test_account_with_user_identity("gone", "token", "user")
                .await
                .unwrap();
            let guard = state.proxy_service.lock_switch_for_app("codex").await;
            let sync = sync_saved_accounts(app.handle(), &state, &AppType::Codex, None, false);
            futures::pin_mut!(sync);
            assert!(futures::poll!(sync.as_mut()).is_pending());
            state
                .codex_oauth_manager
                .remove_account("gone")
                .await
                .unwrap();
            drop(guard);
            let (accounts, created) = sync.await.unwrap();
            assert!(accounts.is_empty());
            assert_eq!(created, 0);
            assert!(state
                .db
                .get_all_providers(&AppType::Codex)
                .unwrap()
                .is_empty());
        });
    }
}
