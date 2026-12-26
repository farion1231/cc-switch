//! Muse Code keeps a single active endpoint in `settings.json`, so providers are
//! switch-mode: the saved card is merged into the live file (see
//! [`crate::muse_config`]) and the current-provider pointer moves in the same
//! operation. If the pointer cannot be saved, the file is restored.
use super::SwitchResult;
use crate::{
    app_config::AppType, error::AppError, muse_config, provider::Provider, store::AppState,
};
use std::sync::Mutex;

static SWITCH_LOCK: Mutex<()> = Mutex::new(());

/// Write `provider` to Muse's `settings.json` and make it the current provider.
pub(crate) fn switch(state: &AppState, provider: &Provider) -> Result<SwitchResult, AppError> {
    let _guard = SWITCH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = muse_config::config_path();
    crate::mcode_config::write_and_commit(
        &path,
        || muse_config::write_provider_to(&path, &provider.settings_config),
        || {
            state
                .db
                .set_current_provider(&AppType::Muse, &provider.id)?;
            crate::settings::set_current_provider(&AppType::Muse, Some(provider.id.as_str()))
        },
    )?;
    Ok(SwitchResult::default())
}
