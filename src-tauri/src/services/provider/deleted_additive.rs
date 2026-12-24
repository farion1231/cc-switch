use super::{copilot_direct, qoder};
use crate::{
    app_config::AppType,
    error::AppError,
    provider::Provider,
    services::{omo, OmoService},
    store::AppState,
};
use serde_json::Value;

fn changed() -> AppError {
    AppError::Conflict("Deleted provider's native configuration changed outside CC Switch".into())
}

fn matches_native(native: Option<&Value>, expected: &Value) -> Result<bool, AppError> {
    match native {
        None => Ok(false),
        Some(native) if native == expected => Ok(true),
        Some(_) => Err(changed()),
    }
}

fn cleanup_omo(
    state: &AppState,
    previous: &Provider,
    variant: &omo::OmoVariant,
) -> Result<(), AppError> {
    for category in [omo::STANDARD.category, omo::SLIM.category] {
        if state
            .db
            .get_current_omo_provider(&AppType::OpenCode, category)?
            .is_some()
        {
            return Ok(());
        }
    }
    let native = match OmoService::read_local_file(variant) {
        Ok(native) => native,
        Err(AppError::OmoConfigNotFound) => return Ok(()),
        Err(error) => return Err(error),
    };
    let expected = &previous.settings_config;
    let other = expected
        .get("otherFields")
        .filter(|value| value.as_object().is_some_and(|object| !object.is_empty()));
    if native.agents.as_ref() != expected.get("agents")
        || (variant.has_categories && native.categories.as_ref() != expected.get("categories"))
        || native.other_fields.as_ref() != other
    {
        return Err(changed());
    }
    OmoService::delete_config_file(variant)
}

/// Caller holds the app's provider lock and has checked that the saved row is absent.
pub(super) fn cleanup(
    state: &AppState,
    app_type: &AppType,
    previous: &Provider,
) -> Result<(), AppError> {
    let id = &previous.id;
    let expected = &previous.settings_config;
    match app_type {
        AppType::Codebuddy if crate::codebuddy_config::is_official_provider(previous) => {
            return Ok(())
        }
        AppType::WorkBuddy if crate::workbuddy_config::is_official_provider(previous) => {
            return Ok(())
        }
        AppType::Copilot if copilot_direct::is_official(previous) => return Ok(()),
        AppType::Qoder if qoder::is_official(previous) => return Ok(()),
        AppType::OpenCode => {
            match previous.category.as_deref() {
                Some("omo") => return cleanup_omo(state, previous, &omo::STANDARD),
                Some("omo-slim") => return cleanup_omo(state, previous, &omo::SLIM),
                _ => {}
            }
            let native = crate::opencode_config::get_providers_with_format()?;
            let (expected, format) = crate::opencode_config::provider_fragment(
                id,
                expected,
                previous.opencode_config_format(),
            )?;
            let Some((value, native_format)) = native.get(id) else {
                return Ok(());
            };
            if *native_format != format || !matches_native(Some(value), expected)? {
                return Err(changed());
            }
        }
        AppType::Pi => {
            crate::pi_config::remove_pi_provider_if_matches(id, expected)?;
            return Ok(());
        }
        AppType::Omp => {
            return crate::omp_config::change_and_commit(
                id,
                None,
                crate::omp_config::Change::Remove,
                |native| matches_native(native.as_ref(), expected).map(|_| ()),
            );
        }
        AppType::Qoder => {
            let edition = crate::qoder_config::current_edition();
            return crate::qoder_models::change_and_commit(
                edition,
                |document| {
                    let native = document
                        .get("providers")
                        .and_then(|providers| providers.get(id));
                    if matches_native(native, expected)? {
                        crate::qoder_models::remove_provider_in(document, id)?;
                    }
                    Ok(())
                },
                || Ok(()),
            );
        }
        AppType::Dsh => {
            if !matches_native(crate::dsh_config::get_providers()?.get(id), expected)? {
                return Ok(());
            }
            return crate::dsh_config::save_and_commit(id, None, false, || Ok(()));
        }
        AppType::Kimi => {
            if !matches_native(crate::kimi_config::get_providers()?.get(id), expected)? {
                return Ok(());
            }
            return crate::kimi_config::save_and_commit(id, None, false, || Ok(()));
        }
        AppType::Copilot => {
            if !matches_native(crate::copilot_config::get_providers()?.get(id), expected)? {
                return Ok(());
            }
            return crate::copilot_config::save_and_commit(id, None, false, || Ok(()));
        }
        AppType::OpenClaw => {
            if !matches_native(crate::openclaw_config::get_providers()?.get(id), expected)? {
                return Ok(());
            }
        }
        AppType::Hermes => {
            if !matches_native(crate::hermes_config::get_providers()?.get(id), expected)? {
                return Ok(());
            }
        }
        AppType::Mcode => {
            if !matches_native(crate::mcode_config::get_providers()?.get(id), expected)? {
                return Ok(());
            }
        }
        AppType::ZCode => {
            if !matches_native(crate::zcode_config::get_providers()?.get(id), expected)? {
                return Ok(());
            }
        }
        AppType::Codebuddy => {
            if !matches_native(crate::codebuddy_config::get_providers()?.get(id), expected)? {
                return Ok(());
            }
        }
        AppType::WorkBuddy => {
            if !matches_native(crate::workbuddy_config::get_providers()?.get(id), expected)? {
                return Ok(());
            }
        }
        _ => {
            return Err(AppError::Config(
                "Unexpected switch-mode provider cleanup".into(),
            ))
        }
    }
    super::live::remove_provider_from_live(app_type, id)
}

#[cfg(test)]
mod tests {
    use super::super::ProviderService;
    use super::*;
    use crate::{database::Database, provider::ProviderMeta, test_support::TestHome};
    use serde_json::json;
    use serial_test::serial;
    use std::sync::Arc;

    fn provider(id: &str) -> Provider {
        let mut provider = Provider::with_id(
            id.into(),
            id.into(),
            json!({"npm":"@ai-sdk/openai-compatible","options":{"baseURL":"https://example.invalid/v1","apiKey":"test"},"models":{"model":{"name":"model"}}}),
            None,
        );
        provider.meta = Some(ProviderMeta {
            live_config_managed: Some(true),
            ..Default::default()
        });
        provider
    }

    #[test]
    #[serial]
    fn deleted_additive_removes_only_the_matching_provider_and_is_idempotent() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let previous = provider("removed");
        crate::opencode_config::set_provider("removed", previous.settings_config.clone()).unwrap();
        crate::opencode_config::set_provider("kept", previous.settings_config.clone()).unwrap();

        ProviderService::remove_deleted_projection(&state, &AppType::OpenCode, &previous, false)
            .unwrap();
        ProviderService::remove_deleted_projection(&state, &AppType::OpenCode, &previous, false)
            .unwrap();

        let native = crate::opencode_config::get_providers().unwrap();
        assert!(!native.contains_key("removed"));
        assert!(native.contains_key("kept"));
    }

    #[test]
    #[serial]
    fn deleted_additive_preserves_external_edits_unmanaged_and_recreated_rows() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut previous = provider("removed");
        let mut changed = previous.settings_config.clone();
        changed["options"]["apiKey"] = json!("external");
        crate::opencode_config::set_provider("removed", changed.clone()).unwrap();

        assert!(ProviderService::remove_deleted_projection(
            &state,
            &AppType::OpenCode,
            &previous,
            false
        )
        .is_err());
        previous.meta.as_mut().unwrap().live_config_managed = Some(false);
        ProviderService::remove_deleted_projection(&state, &AppType::OpenCode, &previous, false)
            .unwrap();
        previous.meta.as_mut().unwrap().live_config_managed = Some(true);
        state
            .db
            .save_provider(&AppType::OpenCode, &previous)
            .unwrap();
        ProviderService::remove_deleted_projection(&state, &AppType::OpenCode, &previous, false)
            .unwrap();

        assert_eq!(
            crate::opencode_config::get_providers().unwrap()["removed"],
            changed
        );
    }

    #[test]
    #[serial]
    fn deleted_additive_extracts_legacy_full_opencode_config_before_comparing() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut previous = provider("removed");
        crate::opencode_config::set_provider("removed", previous.settings_config.clone()).unwrap();
        previous.settings_config =
            json!({"provider":{"removed":previous.settings_config},"theme":"dark"});

        ProviderService::remove_deleted_projection(&state, &AppType::OpenCode, &previous, false)
            .unwrap();

        assert!(!crate::opencode_config::get_providers()
            .unwrap()
            .contains_key("removed"));
    }

    #[test]
    #[serial]
    fn deleted_omo_uses_its_separate_file_and_preserves_opencode_providers() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let mut previous = provider("removed");
        previous.category = Some("omo".into());
        previous.settings_config = json!({"agents":{"planner":{"model":"custom/model"}}});
        OmoService::write_provider_config_to_file(&previous, &omo::STANDARD).unwrap();
        crate::opencode_config::set_provider("removed", provider("removed").settings_config)
            .unwrap();

        ProviderService::remove_deleted_projection(&state, &AppType::OpenCode, &previous, false)
            .unwrap();

        assert!(matches!(
            OmoService::read_local_file(&omo::STANDARD),
            Err(AppError::OmoConfigNotFound)
        ));
        assert!(crate::opencode_config::get_providers()
            .unwrap()
            .contains_key("removed"));
    }
}
