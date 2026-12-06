//! Read-only OmO Native provider membership and the current default provider.

use crate::error::AppError;
use crate::store::AppState;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OmoNativeCurrentState {
    pub enabled_provider_ids: Vec<String>,
    pub default_provider_id: Option<String>,
}

pub(crate) struct OmoNativeStateService;

impl OmoNativeStateService {
    pub(crate) fn current(state: &AppState) -> Result<OmoNativeCurrentState, AppError> {
        let _guard = futures::executor::block_on(
            state
                .proxy_service
                .lock_switch_for_app("omo-native"),
        );
        let native = crate::omo_native_config::read_omo_native_providers()?;
        let enabled_provider_ids = native.keys().cloned().collect();
        let default_provider_id = match crate::omo_native_config::read_omo_native_defaults() {
            Ok(defaults) => defaults.default_provider,
            Err(error) => {
                log::warn!(
                    "Failed to read OmO Native default provider for advisory UI: {error}"
                );
                None
            }
        };
        Ok(OmoNativeCurrentState {
            enabled_provider_ids,
            default_provider_id,
        })
    }
}
