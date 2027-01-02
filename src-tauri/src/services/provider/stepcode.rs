use super::{ProviderService, SwitchResult};
use crate::{
    app_config::AppType,
    error::AppError,
    provider::{Provider, ProviderMeta},
    stepcode_config::{self as cfg, Change},
    store::AppState,
};
use indexmap::IndexMap;
use serde_json::Value;
use std::collections::HashSet;

const APP: AppType = AppType::StepCode;

fn lock_stepcode(state: &AppState) -> tokio::sync::OwnedMutexGuard<()> {
    futures::executor::block_on(state.proxy_service.lock_switch_for_app("stepcode"))
}

fn official_not_a_model() -> AppError {
    AppError::localized(
        "stepcode.official.not_a_model",
        "Step Code 官方登录卡不会写进 models.json，请在供应商列表里点这张卡切换它的账号",
        "Step Code official sign-in cards are not written to models.json; switch its account from the provider card instead",
    )
}

fn maybe_set_initial_default(p: &Provider) {
    if cfg::is_official_provider(p) {
        return;
    }
    let signed_in = cfg::has_native_step_login();
    match cfg::read_stepcode_native_defaults() {
        Ok(d) if d.default_model.is_some() => return,
        Ok(d) => match d.default_provider.as_deref() {
            None => {}
            Some("step") if signed_in => {}
            Some(_) => return,
        },
        Err(e) => return log::warn!("Skipping Step Code initial default for '{}': {e}", p.id),
    }
    let result = if signed_in {
        // Keep requests on the signed-in account; otherwise Step Code may pick this provider.
        cfg::set_stepcode_official_default(&[])
    } else {
        let Some(model) = cfg::first_custom_model_id(&p.settings_config) else {
            return;
        };
        cfg::set_stepcode_default_model(&p.id, Some(model))
    };
    if let Err(e) = result {
        log::warn!(
            "Failed to set initial Step Code default provider '{}': {e}",
            p.id
        );
    }
}

fn validate_for_write(provider: &Provider) -> Result<(), AppError> {
    ProviderService::validate_provider_settings(&APP, provider)?;
    // Models may use matching credentials stored separately by Step Code.
    let config = &provider.settings_config;
    if !cfg::is_official_provider(provider)
        && config["models"]
            .as_array()
            .is_some_and(|models| !models.is_empty())
        && config["apiKey"]
            .as_str()
            .is_none_or(|key| key.trim().is_empty())
        && !cfg::native_auth_provider_ids().contains(&provider.id)
    {
        return Err(AppError::localized(
            "stepcode.provider.api_key_required",
            "Step Code 自定义模型需要 API Key，本地免认证服务也要填写占位值",
            "Step Code custom models require an API key. Use a placeholder for a local server without authentication.",
        ));
    }
    Ok(())
}

fn prepare(provider: &mut Provider) -> Result<(), AppError> {
    let official = cfg::is_official_provider(provider);
    provider.in_failover_queue = false;
    provider.meta = provider.meta.take().map(|meta| ProviderMeta {
        usage_script: meta.usage_script,
        is_partner: meta.is_partner,
        partner_promotion_key: meta.partner_promotion_key,
        proxy_url: if official { None } else { meta.proxy_url },
        auth_binding: if official { meta.auth_binding } else { None },
        ..Default::default()
    });
    if official && cfg::official_account_id(provider).is_none() {
        return Err(AppError::localized(
            "stepcode.official.unbound",
            "Step Code 官方登录卡必须绑定一个托管账号",
            "Step Code official sign-in card must be bound to a managed account",
        ));
    }
    validate_for_write(provider)?;
    ProviderService::normalize_usage_script_credential_overrides(&APP, provider);
    Ok(())
}

fn align_native_display_name(provider: &mut Provider) {
    if let Some(map) = provider.settings_config.as_object_mut() {
        if map.contains_key("name") {
            map.insert("name".into(), Value::String(provider.name.clone()));
        }
    }
}

fn save_ok(state: &AppState, p: &Provider) -> Result<bool, AppError> {
    state.db.save_provider(&APP, p)?;
    Ok(true)
}
fn load_provider(state: &AppState, id: &str) -> Result<Provider, AppError> {
    state
        .db
        .get_provider_by_id(id, &APP)?
        .ok_or_else(|| AppError::Config("stepcode.errors.providerMissing".into()))
}
fn load_custom(state: &AppState, id: &str) -> Result<Provider, AppError> {
    let p = load_provider(state, id)?;
    if cfg::is_official_provider(&p) {
        return Err(official_not_a_model());
    }
    Ok(p)
}
fn insert_into_live(p: &Provider) -> Result<(), AppError> {
    validate_for_write(p)?;
    cfg::change_and_commit(&p.id, Some(&p.settings_config), Change::Insert, |_| Ok(()))
}

pub(super) fn list(state: &AppState) -> Result<IndexMap<String, Provider>, AppError> {
    let _guard = lock_stepcode(state);
    if let Err(e) = sync_native(state) {
        log::warn!("Failed to read Step Code providers; showing saved catalog: {e}");
    }
    Ok(state.db.get_provider_rows(&APP)?.readable)
}

fn sync_native(state: &AppState) -> Result<usize, AppError> {
    let native = cfg::get_providers()?;
    let rows = state.db.get_provider_rows(&APP)?;
    for e in &rows.unreadable {
        log::warn!(
            "Skipping unreadable Step Code row '{}' during sync: {}",
            e.id,
            e.error
        );
    }
    let (saved, unreadable_ids) = rows.into_readable_and_unreadable_ids();
    let unreadable: HashSet<&str> = unreadable_ids.iter().map(String::as_str).collect();
    let mut changed = 0;
    for (id, config) in native {
        let is_official = saved.get(&id).is_some_and(cfg::is_official_provider);
        if id.eq_ignore_ascii_case("step") || unreadable.contains(id.as_str()) || is_official {
            continue;
        }
        if let Err(e) = cfg::validate_provider(&id, &config) {
            log::warn!("Skipping invalid native Step Code provider '{id}': {e}");
            continue;
        }
        let mut p = saved.get(&id).cloned().unwrap_or_else(|| {
            let n = config
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty());
            let mut p =
                Provider::with_id(id.clone(), n.unwrap_or(&id).into(), config.clone(), None);
            (p.category, p.icon) = (Some("custom".into()), Some("stepfun".into()));
            p
        });
        if saved.contains_key(&id) && p.settings_config == config {
            continue;
        }
        p.settings_config = config;
        state.db.save_provider(&APP, &p)?;
        changed += 1;
    }
    Ok(changed)
}

pub(super) fn import_from_live(state: &AppState) -> Result<usize, AppError> {
    let _guard = lock_stepcode(state);
    sync_native(state)
}

pub(super) fn add(state: &AppState, mut p: Provider, add_to_live: bool) -> Result<bool, AppError> {
    let _guard = lock_stepcode(state);
    prepare(&mut p)?;
    if state.db.get_provider_by_id(&p.id, &APP)?.is_some() {
        return Err(AppError::Config("stepcode.errors.duplicateProvider".into()));
    }
    if cfg::is_official_provider(&p) {
        return save_ok(state, &p);
    }
    align_native_display_name(&mut p);
    if add_to_live {
        let c = Some(&p.settings_config);
        cfg::change_and_commit(&p.id, c, Change::Insert, |_| save_ok(state, &p))?;
        maybe_set_initial_default(&p);
        Ok(true)
    } else if cfg::provider_exists(&p.id)? {
        Err(AppError::Config("stepcode.errors.duplicateProvider".into()))
    } else {
        save_ok(state, &p)
    }
}

pub(super) fn update(
    state: &AppState,
    orig_id: Option<&str>,
    mut p: Provider,
    editor_base: Option<&Value>,
) -> Result<bool, AppError> {
    let _guard = lock_stepcode(state);
    if orig_id.is_some_and(|id| id != p.id) {
        return Err(AppError::Config("stepcode.errors.renameProvider".into()));
    }
    let existing = load_provider(state, &p.id)?;
    super::official_account_cards::ensure_official_binding_unchanged(&APP, Some(&existing), &p)?;
    prepare(&mut p)?;
    let is_official = cfg::is_official_provider(&p);
    if cfg::is_official_provider(&existing) != is_official {
        let msg = "Cannot change Step Code provider between official and custom";
        return Err(AppError::InvalidInput(msg.into()));
    }
    if is_official {
        return save_ok(state, &p);
    }
    align_native_display_name(&mut p);
    let ch = Change::ReplaceIfPresent(Some(editor_base.unwrap_or(&existing.settings_config)));
    cfg::change_and_commit(&p.id, Some(&p.settings_config), ch, |_| save_ok(state, &p))
}

/// ProviderService::delete already holds the official account switch lock.
pub(super) fn delete_holding_lock(state: &AppState, id: &str) -> Result<(), AppError> {
    if state
        .db
        .get_provider_by_id(id, &APP)?
        .is_some_and(|p| cfg::is_official_provider(&p))
    {
        return state.db.delete_provider(&APP, id);
    }
    cfg::change_and_commit(id, None, Change::Remove, |_| {
        state.db.delete_provider(&APP, id)
    })
}

pub(super) fn remove(state: &AppState, id: &str) -> Result<(), AppError> {
    let _guard = lock_stepcode(state);
    let mut p = load_custom(state, id)?;
    cfg::change_and_commit(id, None, Change::Remove, |old| {
        if let Some(config) = old {
            p.settings_config = config.clone();
            state.db.save_provider(&APP, &p)?;
        }
        Ok(())
    })
}

pub(super) fn enable(state: &AppState, id: &str) -> Result<SwitchResult, AppError> {
    let _guard = lock_stepcode(state);
    let mut p = load_custom(state, id)?;
    if let Some(native) = cfg::get_providers()?.get(id) {
        cfg::validate_provider(id, native)?;
        p.settings_config = native.clone();
        state.db.save_provider(&APP, &p)?;
    } else {
        insert_into_live(&p)?;
    }
    maybe_set_initial_default(&p);
    Ok(SwitchResult::default())
}

pub(super) fn set_default_model(
    state: &AppState,
    provider_id: &str,
    model_id: Option<&str>,
) -> Result<(), AppError> {
    let _guard = lock_stepcode(state);
    let pid = provider_id.trim();
    if pid.is_empty() {
        return Err(AppError::InvalidInput(
            "Step Code default provider ID cannot be empty".into(),
        ));
    }
    let explicit = model_id.map(str::trim).filter(|m| !m.is_empty());
    if pid.eq_ignore_ascii_case("step") {
        return match explicit {
            Some(model) => cfg::set_stepcode_default_model("step", Some(model)),
            None => cfg::set_stepcode_official_default(&[]),
        };
    }
    let saved = state.db.get_provider_by_id(pid, &APP)?;
    if saved.as_ref().is_some_and(cfg::is_official_provider) {
        return Err(official_not_a_model());
    }
    let native = cfg::get_providers()?;
    let (config, enable) = if let Some(config) = native.get(pid) {
        (config, false)
    } else {
        let p = saved
            .as_ref()
            .ok_or_else(|| AppError::Config("stepcode.errors.providerMissing".into()))?;
        validate_for_write(p)?;
        (&p.settings_config, true)
    };
    let model = explicit.or_else(|| cfg::first_custom_model_id(config));
    if model.is_none_or(cfg::is_builtin_model) {
        return Err(AppError::InvalidInput(
            "stepcode.errors.unavailableDefaultModel".into(),
        ));
    }
    if explicit.is_some_and(|id| !cfg::model_ids(config).any(|m| m == id)) {
        return Err(AppError::Conflict("stepcode.errors.externalChange".into()));
    }
    let set_default = || cfg::set_stepcode_default_model(pid, model);
    if !enable {
        return set_default();
    }
    cfg::change_and_commit(pid, Some(config), Change::Insert, |_| set_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        database::Database, stepcode_config::test_support::TestAgentDir, test_support::EnvVars,
    };
    use serde_json::json;
    use std::{fs, path::PathBuf, sync::Arc};

    type Svc = ProviderService;

    fn w(p: &std::path::Path, s: &str) {
        fs::write(p, s).unwrap();
    }
    fn env() -> (TestAgentDir, AppState) {
        let db = Arc::new(Database::memory().unwrap());
        (TestAgentDir::new(), AppState::new(db))
    }
    fn mpath() -> PathBuf {
        cfg::get_stepcode_models_path().unwrap()
    }
    fn live() -> IndexMap<String, Value> {
        cfg::get_providers().unwrap()
    }
    fn assert_defs(p: Option<&str>, m: Option<&str>) {
        let d = cfg::read_stepcode_native_defaults().unwrap();
        assert!(d.default_provider.as_deref() == p && d.default_model.as_deref() == m);
    }
    fn p_id(id: &str) -> Provider {
        let c = json!({"baseUrl": "https://example.com/v1", "apiKey": "sk-test", "api": "openai-completions", "models": [{"id": "model-a"}]});
        Provider::with_id(id.into(), "Test".into(), c, None)
    }
    fn official_card(id: &str, acc: Option<&str>) -> Provider {
        let mut card = Provider::with_id(id.into(), "Step Official".into(), json!({}), None);
        card.category = Some("official".into());
        if let Some(a) = acc {
            let v = json!({"authBinding": {"source": "managed_account", "authProvider": "stepcode_oauth", "accountId": a}});
            card.meta = Some(serde_json::from_value(v).unwrap());
        }
        card
    }

    #[test]
    #[serial_test::serial]
    fn membership_lifecycle_reserved_key_and_config_preservation() {
        let (_a, s) = env();
        let cfg_path = cfg::get_stepcode_config_path().unwrap();
        let raw = "defaultProvider = \"step\"\ndefaultModel = \"step-3.5-flash\"\n";
        w(&cfg_path, raw);

        let err = Svc::add(&s, APP, p_id("STEP"), true).unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(k) if k == "stepcode.errors.reservedStepKey"));
        assert!(!mpath().exists());

        let mut missing_key = p_id("t");
        missing_key
            .settings_config
            .as_object_mut()
            .unwrap()
            .remove("apiKey");
        assert!(Svc::add(&s, APP, missing_key, true).is_err());
        assert!(!mpath().exists());

        Svc::add(&s, APP, p_id("t"), true).unwrap();
        assert!(live().contains_key("t"));
        let mut ch = p_id("t");
        ch.settings_config["models"][0]["id"] = json!("model-b");
        Svc::update(&s, APP, None, ch).unwrap();
        assert!(live()["t"]["models"][0]["id"] == "model-b");

        Svc::remove_from_live_config(&s, APP, "t").unwrap();
        assert!(live().is_empty());
        Svc::switch(&s, APP, "t").unwrap();
        assert!(live()["t"]["models"][0]["id"] == "model-b");
        Svc::delete(&s, APP, "t").unwrap();
        assert!(live().is_empty() && fs::read_to_string(&cfg_path).unwrap() == raw);
    }

    #[test]
    #[serial_test::serial]
    fn native_sync_imports_valid_skips_reserved_invalid_and_unreadable_rows() {
        let (_a, s) = env();
        let save = |id: &str| s.db.save_provider(&APP, &p_id(id)).unwrap();
        save("corrupted");
        let sql = "UPDATE providers SET settings_config = '{not-json' WHERE app_type = 'stepcode' AND id = 'corrupted'";
        s.db.conn.lock().unwrap().execute(sql, []).unwrap();
        w(
            &mpath(),
            r#"{"providers":{"step":{"baseUrl":"https://api.stepfun.com/v1"},"deepseek":{"name":"DeepSeek","baseUrl":"https://api.deepseek.com/v1","api":"openai-completions","models":[{"id":"deepseek-chat"}]},"good":{"name":"Good","baseUrl":"https://good.example/v1","api":"google-generative-ai","models":[{"id":"gemini-2.5-pro","contextWindow":1000000}]},"broken":{"baseUrl":"https://broken.example/v1","models":[{"id":"bad","contextWindow":0.5}]},"corrupted":{"baseUrl":"https://corrupted.example/v1","models":[{"id":"m"}]}}}"#,
        );

        let listed = list(&s).unwrap();
        assert!(listed.contains_key("good") && !listed.contains_key("step"));
        assert!(!listed.contains_key("broken") && !listed.contains_key("corrupted"));
        let ds = &listed["deepseek"];
        assert!(ds.name == "DeepSeek" && ds.icon.as_deref() == Some("stepfun"));
        assert!(ds.category.as_deref() == Some("custom"));
        let rows = s.db.get_provider_rows(&APP).unwrap();
        assert!(rows.unreadable.len() == 1 && rows.unreadable[0].id == "corrupted");
        save("broken");
        assert!(enable(&s, "broken").is_err());
    }

    #[test]
    #[serial_test::serial]
    fn external_rotation_usage_script_display_name_validation_and_rollback() {
        let (_a, s) = env();
        let mut base = p_id("t");
        base.name = "Initial".into();
        base.settings_config["name"] = json!("Initial");

        let bad = |b: &Provider| {
            let (mut icon, mut sc) = (b.clone(), b.clone());
            icon.icon = Some("data:image/png;base64,not-a-valid-png".into());
            let v = json!({"enabled": true, "language": "javascript", "code": "return {}", "autoQueryInterval": 1441});
            let usage_script = Some(serde_json::from_value(v).unwrap());
            sc.meta = Some(ProviderMeta {
                usage_script,
                ..Default::default()
            });
            [icon, sc]
        };
        for b in bad(&base) {
            assert!(Svc::add(&s, APP, b, false).is_err());
        }
        Svc::add(&s, APP, base.clone(), false).unwrap();
        assert!(!mpath().exists());
        for b in bad(&base) {
            assert!(Svc::update(&s, APP, Some("t"), b).is_err());
        }
        enable(&s, "t").unwrap();

        let mut ext = base.settings_config.clone();
        ext["apiKey"] = json!("sk-rotated-outside");
        let ch = Change::ReplaceIfPresent(None);
        cfg::change_and_commit("t", Some(&ext), ch, |_| Ok(())).unwrap();
        let bytes = fs::read(mpath()).unwrap();
        let v = json!({"enabled": true, "language": "javascript", "code": "return {}"});
        Svc::update_pi_usage_script(&s, APP, "t", serde_json::from_value(v).unwrap()).unwrap();
        assert!(fs::read(mpath()).unwrap() == bytes);

        let mut stale = base.clone();
        stale.settings_config["models"][0]["id"] = json!("model-b");
        let err = update(&s, Some("t"), stale.clone(), None).unwrap_err();
        assert!(matches!(err, AppError::Conflict(k) if k == "stepcode.errors.externalChange"));
        assert!(live()["t"]["apiKey"] == "sk-rotated-outside");

        let mut fresh = list(&s).unwrap()["t"].clone();
        let err = Svc::update_from_editor(
            &s,
            APP,
            Some("t"),
            stale,
            Some(super::super::EditorSave {
                base: base.settings_config.clone(),
                draft: None,
                on_conflict: Default::default(),
            }),
        )
        .unwrap_err();
        assert!(matches!(err, AppError::Conflict(k) if k == "stepcode.errors.externalChange"));
        assert_eq!(fs::read(mpath()).unwrap(), bytes);
        let usage = fresh.meta.as_ref().unwrap().usage_script.as_ref().unwrap();
        assert!(fresh.settings_config == ext && usage.code == "return {}");
        fresh.name = "Renamed".into();
        fresh.settings_config["models"][0]["id"] = json!("model-b");
        update(&s, Some("t"), fresh, Some(&ext)).unwrap();
        assert!(live()["t"]["apiKey"] == "sk-rotated-outside");
        assert!(live()["t"]["models"][0]["id"] == "model-b");
        let listed = &list(&s).unwrap()["t"];
        assert!(listed.name == "Renamed" && listed.settings_config["name"] == "Renamed");

        let snap = fs::read(mpath()).unwrap();
        {
            let db = s.db.conn.lock().unwrap();
            db.execute_batch("PRAGMA query_only = ON").unwrap();
        }
        assert!(remove(&s, "t").is_err() && fs::read(mpath()).unwrap() == snap);
        assert!(Svc::delete(&s, APP, "t").is_err() && fs::read(mpath()).unwrap() == snap);
    }

    #[test]
    #[serial_test::serial]
    fn official_card_never_touches_models_json_and_requires_account_binding() {
        let _clean = EnvVars::new().remove("STEPCODE_AUTH_PATH");
        let (_a, s) = env();

        assert!(Svc::add(&s, APP, official_card("off-1", None), true).is_err());
        assert!(!mpath().exists());
        let card = official_card("off-1", Some("acc-1"));
        Svc::add(&s, APP, card.clone(), true).unwrap();
        assert!(!mpath().exists());
        assert_defs(None, None);
        assert!(cfg::official_account_id(&list(&s).unwrap()["off-1"]).as_deref() == Some("acc-1"));

        let mut upd = card.clone();
        upd.name = "Step Work".into();
        Svc::update(&s, APP, Some("off-1"), upd).unwrap();
        assert!(!mpath().exists() && list(&s).unwrap()["off-1"].name == "Step Work");

        let mut bad_icon = card;
        bad_icon.icon = Some("data:image/png;base64,not-a-valid-png".into());
        assert!(Svc::update(&s, APP, Some("off-1"), bad_icon).is_err());
        assert!(Svc::switch(&s, APP, "off-1").is_err());
        assert!(Svc::remove_from_live_config(&s, APP, "off-1").is_err() && !mpath().exists());
        assert!(Svc::update(
            &s,
            APP,
            Some("off-1"),
            official_card("off-1", Some("acc-2"))
        )
        .is_err());
        assert!(Svc::delete(&s, APP, "off-1").is_err());
        assert_eq!(
            cfg::official_account_id(&list(&s).unwrap()["off-1"]).as_deref(),
            Some("acc-1")
        );
        assert!(!mpath().exists());
    }

    #[test]
    #[serial_test::serial]
    fn default_model_auto_selection_activation_and_cleanup() {
        let _clean = EnvVars::new().remove("STEPCODE_AUTH_PATH");
        let (_a, s) = env();
        let cfg_path = cfg::get_stepcode_config_path().unwrap();

        let mut first = p_id("deepseek");
        first.settings_config["models"] =
            json!([{"id": "step-3.5-flash"}, {"id": "deepseek-chat"}]);
        Svc::add(&s, APP, first, true).unwrap();
        assert_defs(Some("deepseek"), Some("deepseek-chat"));
        Svc::add(&s, APP, p_id("openrouter"), true).unwrap();
        assert_defs(Some("deepseek"), Some("deepseek-chat"));
        Svc::remove_from_live_config(&s, APP, "deepseek").unwrap();
        assert_defs(None, None);

        let auth = cfg::get_stepcode_auth_path().unwrap();
        w(&auth, r#"{"step":{"type":"oauth","access":"tok-live"}}"#);
        // With an official login, adding a custom provider must not redirect requests to it.
        for native in ["", "defaultProvider = \"step\"\n"] {
            w(&cfg_path, native);
            Svc::switch(&s, APP, "deepseek").unwrap();
            assert_defs(Some("step"), Some("step-3.7-flash"));
        }

        let tpl = "#:schema https://stepcode.example/schema.json\n# User comment\n\n[mcp_servers.fs]\ncommand = \"npx\"\n";
        w(&cfg_path, tpl);
        let mut cat = p_id("relay");
        cat.settings_config["models"] = json!([{"id": "claude-sonnet-4"}, {"id": "gpt-4.1"}]);
        Svc::add(&s, APP, cat, false).unwrap();
        assert!(!live().contains_key("relay"));

        Svc::set_stepcode_default_model(&s, "relay", None).unwrap();
        assert!(live().contains_key("relay"));
        assert_defs(Some("relay"), Some("claude-sonnet-4"));
        let kept = |extra: Option<&str>| {
            let t = fs::read_to_string(&cfg_path).unwrap();
            assert!(t.contains("#:schema https://stepcode.example/schema.json"));
            assert!(t.contains("[mcp_servers.fs]") && extra.is_none_or(|e| t.contains(e)));
        };
        kept(Some("# User comment"));

        Svc::set_stepcode_default_model(&s, "relay", Some("gpt-4.1")).unwrap();
        assert_defs(Some("relay"), Some("gpt-4.1"));
        Svc::delete(&s, APP, "relay").unwrap();
        assert_defs(None, None);
        kept(None);

        // A native model-only default must survive enabling another provider.
        fs::remove_file(auth).unwrap();
        w(&cfg_path, "defaultModel = \"native-model\"\n");
        Svc::add(&s, APP, p_id("another"), true).unwrap();
        assert_defs(None, Some("native-model"));

        // A failed default change must undo enabling the previously inactive provider.
        Svc::add(&s, APP, p_id("inactive"), false).unwrap();
        let native_before = fs::read(mpath()).unwrap();
        w(&cfg_path, "invalid = [");
        assert!(Svc::set_stepcode_default_model(&s, "inactive", None).is_err());
        assert_eq!(fs::read(mpath()).unwrap(), native_before);
    }

    #[test]
    #[serial_test::serial]
    fn provider_delete_waits_for_stepcode_switch_lock() {
        let (_a, s) = env();
        Svc::add(&s, APP, p_id("locked-del"), true).unwrap();

        let guard = futures::executor::block_on(s.proxy_service.lock_switch_for_app("stepcode"));
        let (tx, rx) = std::sync::mpsc::channel();
        let state_bg = s.clone();
        let handle = std::thread::spawn(move || {
            let res = Svc::delete(&state_bg, APP, "locked-del");
            tx.send(res).unwrap();
        });

        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(80))
                .is_err(),
            "ProviderService::delete must wait while the stepcode switch lock is held"
        );
        drop(guard);
        rx.recv_timeout(std::time::Duration::from_secs(2))
            .unwrap()
            .unwrap();
        handle.join().unwrap();
        assert!(!live().contains_key("locked-del"));
    }

    #[test]
    #[serial_test::serial]
    fn editing_only_repairs_defaults_invalidated_by_the_live_change() {
        let _env = EnvVars::new().remove("STEPCODE_AUTH_PATH");
        let (_agent, s) = env();
        let mut p = p_id("custom");
        Svc::add(&s, APP, p.clone(), true).unwrap();
        assert_defs(Some("custom"), Some("model-a"));
        let mut edit = |models: Value| {
            let old = p.settings_config.clone();
            p.settings_config["models"] = models;
            update(&s, Some("custom"), p.clone(), Some(&old)).unwrap();
        };
        edit(json!([{"id":"model-b"}]));
        assert_eq!(live()["custom"]["models"][0]["id"], "model-b");
        assert_defs(Some("custom"), Some("model-b"));

        edit(json!([{"id":"model-c"}, {"id":"model-b"}]));
        assert_defs(Some("custom"), Some("model-b"));
        edit(json!([{"id":"STEP-3.5-FLASH:high"}, {"id":"model-c"}]));
        assert_defs(Some("custom"), Some("model-c"));
        edit(json!([{"id":"STEP-3.5-FLASH:high"}]));
        assert_defs(None, None);

        // An unmanaged default was already absent from the old entry.
        cfg::set_stepcode_default_model("custom", Some("external")).unwrap();
        edit(json!([{"id":"model-d"}]));
        assert_defs(Some("custom"), Some("external"));
        cfg::set_stepcode_default_model("other", Some("model-d")).unwrap();
        edit(json!([{"id":"model-e"}]));
        assert_defs(Some("other"), Some("model-d"));
    }

    #[test]
    #[serial_test::serial]
    fn native_auth_allows_edit_and_reenable_without_copying_credentials() {
        let _env = EnvVars::new().remove("STEPCODE_AUTH_PATH");
        let (_agent, s) = env();
        let path = cfg::get_stepcode_auth_path().unwrap();
        let auth = r#"{"custom":{"type":"api_key","key":"fixture"}}"#;
        w(&path, auth);
        w(
            &mpath(),
            r#"{"providers":{"custom":{"baseUrl":"https://example.com/v1","api":"openai-completions","models":[{"id":"model-a"}]}}}"#,
        );
        let mut p = Svc::list(&s, APP).unwrap()["custom"].clone();
        p.settings_config["models"][0]["id"] = json!("edited");
        Svc::update(&s, APP, Some("custom"), p.clone()).unwrap();
        Svc::remove_from_live_config(&s, APP, "custom").unwrap();
        assert!(!live().contains_key("custom"));
        w(&path, r#"{"other":{"type":"api_key","key":"fixture"}}"#);
        assert!(Svc::switch(&s, APP, "custom").is_err());
        assert!(!live().contains_key("custom"));
        w(&path, auth);
        Svc::switch(&s, APP, "custom").unwrap();
        assert_eq!(live()["custom"], p.settings_config);
        assert_eq!(
            load_custom(&s, "custom").unwrap().settings_config,
            p.settings_config
        );
        assert_eq!(fs::read_to_string(path).unwrap(), auth);
    }

    #[test]
    #[serial_test::serial]
    fn locked_config_or_failed_db_preserves_both_files_and_the_saved_provider() {
        let _env = EnvVars::new().remove("STEPCODE_AUTH_PATH");
        let (_agent, s) = env();
        Svc::add(&s, APP, p_id("custom"), true).unwrap();
        assert_defs(Some("custom"), Some("model-a"));
        let config = cfg::get_stepcode_config_path().unwrap();
        let original =
            "# keep\ndefaultProvider = 'custom'\ndefaultModel = 'model-a'\n[extra]\nx = 1\n";
        w(&config, original);
        let models = fs::read(mpath()).unwrap();
        let check = || {
            assert_eq!(fs::read_to_string(&config).unwrap(), original);
            assert_eq!(fs::read(mpath()).unwrap(), models);
            assert_eq!(
                load_custom(&s, "custom").unwrap().settings_config,
                p_id("custom").settings_config
            );
        };
        let try_changes = || {
            let mut changed = p_id("custom");
            changed.settings_config["models"][0]["id"] = json!("model-b");
            assert!(Svc::update(&s, APP, Some("custom"), changed).is_err());
            check();
            assert!(Svc::remove_from_live_config(&s, APP, "custom").is_err());
            check();
            assert!(Svc::delete(&s, APP, "custom").is_err());
            check();
        };
        {
            let _lock = cfg::acquire_config_lock(&config).unwrap();
            try_changes();
        }
        s.db.conn
            .lock()
            .unwrap()
            .execute_batch("PRAGMA query_only = ON")
            .unwrap();
        try_changes();
        s.db.conn
            .lock()
            .unwrap()
            .execute_batch("PRAGMA query_only = OFF")
            .unwrap();
        Svc::delete(&s, APP, "custom").unwrap();
        assert_defs(None, None);
        assert!(!live().contains_key("custom"));
        assert!(load_custom(&s, "custom").is_err());
        assert!(fs::read_to_string(config).unwrap().contains("[extra]"));
    }

    #[test]
    #[serial_test::serial]
    fn custom_defaults_never_route_to_the_builtin_step_account() {
        let _env = EnvVars::new().remove("STEPCODE_AUTH_PATH");
        let (_agent, s) = env();
        let id = "cc-switch-step-fun-en";
        let mut p = p_id(id);
        let mut models = json!([{"id":"step-3.5-flash"}, {"id":"STEP-5-PREVIEW:XHIGH"}]);
        p.settings_config["models"] = models.clone();
        Svc::add(&s, APP, p, false).unwrap();
        for selection in [None, Some("step-3.5-flash"), Some(" STEP-5-PREVIEW:XHIGH ")] {
            let err = Svc::set_stepcode_default_model(&s, id, selection).unwrap_err();
            assert!(
                matches!(err, AppError::InvalidInput(k) if k == "stepcode.errors.unavailableDefaultModel")
            );
            assert!(!live().contains_key(id));
        }
        Svc::switch(&s, APP, id).unwrap();
        assert_defs(None, None);
        let mut p = p_id("mixed");
        models.as_array_mut().unwrap().push(json!({"id":"step-5"}));
        p.settings_config["models"] = models;
        Svc::add(&s, APP, p, true).unwrap();
        assert_defs(Some("mixed"), Some("step-5"));
        assert!(Svc::set_stepcode_default_model(&s, "mixed", Some("step-3.5-flash")).is_err());
        assert!(Svc::set_stepcode_default_model(&s, "mixed", Some("stale")).is_err());
        assert_defs(Some("mixed"), Some("step-5"));
        Svc::set_stepcode_default_model(&s, "step", Some("step-3.5-flash")).unwrap();
        assert_defs(Some("step"), Some("step-3.5-flash"));
    }

    #[test]
    #[serial_test::serial]
    fn provider_proxy_survives_add_update_and_usage_metadata_save() {
        let _clean = EnvVars::new().remove("STEPCODE_AUTH_PATH");
        let (_a, s) = env();
        let proxy = "socks5://user:pass@127.0.0.1:1080";
        let saved_proxy = |state: &AppState, id: &str| {
            state
                .db
                .get_provider_by_id(id, &APP)
                .unwrap()
                .unwrap()
                .meta
                .and_then(|meta| meta.proxy_url)
        };

        let mut provider = p_id("custom-proxy");
        provider.meta = Some(ProviderMeta {
            proxy_url: Some(proxy.into()),
            custom_user_agent: Some("dropped".into()),
            ..Default::default()
        });
        Svc::add(&s, APP, provider.clone(), true).unwrap();
        assert_eq!(saved_proxy(&s, "custom-proxy").as_deref(), Some(proxy));

        provider.settings_config["models"][0]["id"] = json!("model-b");
        Svc::update(&s, APP, None, provider).unwrap();
        assert_eq!(saved_proxy(&s, "custom-proxy").as_deref(), Some(proxy));

        let script = serde_json::from_value(json!({
            "enabled": true,
            "language": "javascript",
            "code": "return {}",
        }))
        .unwrap();
        Svc::update_pi_usage_script(&s, APP, "custom-proxy", script).unwrap();
        assert_eq!(saved_proxy(&s, "custom-proxy").as_deref(), Some(proxy));
        assert_eq!(
            s.db.get_provider_by_id("custom-proxy", &APP)
                .unwrap()
                .unwrap()
                .meta
                .unwrap()
                .custom_user_agent,
            None
        );

        let mut off = official_card("off-proxy", Some("acc-1"));
        off.meta.as_mut().unwrap().proxy_url = Some(proxy.into());
        Svc::add(&s, APP, off, true).unwrap();
        assert_eq!(saved_proxy(&s, "off-proxy"), None);
    }
}
