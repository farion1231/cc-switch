//! Vibe 配置读写的回归测试：正常路径、别名冲突和各种失败时的回滚。
//!
//! 每个用例都用自己的临时 home（`CC_SWITCH_TEST_HOME`），改进程级环境变量，所以全部
//! `#[serial]`。

use super::*;
use crate::test_support::TempUserHome;
use serde_json::json;
use serial_test::serial;

struct Home(TempUserHome);

impl Home {
    fn new() -> Self {
        Self(TempUserHome::new())
    }

    fn vibe(&self) -> PathBuf {
        self.0.path().join(".vibe")
    }

    fn write_config(&self, text: &str) {
        fs::create_dir_all(self.vibe()).expect("create .vibe");
        fs::write(config_path(), text).expect("write config.toml");
    }

    fn write_env(&self, text: &str) {
        fs::create_dir_all(self.vibe()).expect("create .vibe");
        fs::write(env_path(), text).expect("write .env");
    }

    fn config_text(&self) -> String {
        fs::read_to_string(config_path()).expect("read config.toml")
    }

    fn env_text(&self) -> String {
        fs::read_to_string(env_path()).expect("read .env")
    }

    fn parsed(&self) -> toml::Value {
        toml::from_str(&self.config_text()).expect("config.toml parses")
    }
}

fn relay_settings() -> Value {
    json!({
        "provider": {
            "name": "relay",
            "api_base": "https://relay.example/v1",
            "api_style": "openai",
            "backend": "generic",
        },
        "models": [{ "name": "gpt-5.5", "alias": "relay-fast" }],
        "defaultModel": "relay-fast",
        "apiKey": "sk-relay",
    })
}

fn official_settings() -> Value {
    json!({ "defaultModel": "mistral-medium-3.5" })
}

#[test]
#[serial]
fn vibe_refresh_sees_the_committed_config_after_a_failed_switch() {
    use std::{sync::mpsc, thread, time::Duration};
    let home = Home::new();
    home.write_config("active_model = 'original'\n");
    let (started, ready) = mpsc::channel();
    let (send, recv) = mpsc::channel();
    thread::scope(|scope| {
        let result = apply(
            "mistral",
            &official_settings(),
            None,
            Operation::SetDefault,
            || {
                scope.spawn(move || {
                    started.send(()).unwrap();
                    send.send(live_state().unwrap()).unwrap();
                });
                ready.recv().unwrap();
                assert!(matches!(
                    recv.recv_timeout(Duration::from_millis(40)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ));
                Err(AppError::Config("simulated commit failure".into()))
            },
        );
        assert!(result.is_err());
        assert_eq!(
            recv.recv_timeout(Duration::from_secs(3)).unwrap()["activeModel"],
            "original"
        );
    });
}

#[cfg(windows)]
#[test]
#[serial]
fn vibe_reads_config_after_a_brief_native_sharing_violation() {
    use std::{os::windows::fs::OpenOptionsExt, thread, time::Duration};
    let home = Home::new();
    home.write_config("active_model = 'ready'\n");
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(config_path())
        .unwrap();
    assert_eq!(
        fs::read(config_path()).unwrap_err().raw_os_error(),
        Some(32)
    );
    thread::scope(|scope| {
        scope.spawn(move || {
            thread::sleep(Duration::from_millis(20));
            drop(locked);
        });
        assert_eq!(live_state().unwrap()["activeModel"], "ready");
    });
}

#[test]
fn vibe_rollback_reports_read_errors_and_preserves_external_edits() {
    let dir = tempfile::tempdir().unwrap();
    let write = Write {
        path: dir.path().join("config.toml"),
        before: Some(b"original".to_vec()),
        after: b"managed".to_vec(),
        private: false,
    };

    fs::create_dir(&write.path).unwrap();
    assert!(matches!(
        write.try_restore(),
        Err(AppError::Io { path, .. }) if path == write.path.display().to_string()
    ));
    assert!(write.path.is_dir());
    fs::remove_dir(&write.path).unwrap();

    // A file removed or edited by another writer must stay that way.
    write.try_restore().unwrap();
    assert!(!write.path.exists());
    fs::write(&write.path, b"external edit").unwrap();
    write.try_restore().unwrap();
    assert_eq!(fs::read(&write.path).unwrap(), b"external edit");
}

#[cfg(windows)]
#[test]
fn vibe_rollback_keeps_the_sharing_error_when_the_file_remains_locked() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = tempfile::tempdir().unwrap();
    let write = Write {
        path: dir.path().join("config.toml"),
        before: Some(b"original".to_vec()),
        after: b"managed".to_vec(),
        private: false,
    };
    fs::write(&write.path, &write.after).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&write.path)
        .unwrap();
    assert!(matches!(
        write.try_restore(),
        Err(AppError::Io { source, .. }) if matches!(source.raw_os_error(), Some(32 | 33))
    ));
    drop(lock);
    assert_eq!(fs::read(&write.path).unwrap(), write.after);
    write.try_restore().unwrap();
    assert_eq!(fs::read(&write.path).unwrap(), b"original");
}

fn providers_of(doc: &toml::Value) -> Vec<toml::Value> {
    doc.get("providers")
        .and_then(toml::Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn models_of(doc: &toml::Value) -> Vec<toml::Value> {
    doc.get("models")
        .and_then(toml::Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn named<'a>(entries: &'a [toml::Value], field: &str, wanted: &str) -> &'a toml::Value {
    entries
        .iter()
        .find(|entry| entry.get(field).and_then(toml::Value::as_str) == Some(wanted))
        .unwrap_or_else(|| panic!("no entry with {field} = {wanted}: {entries:?}"))
}

#[test]
#[serial]
fn config_dir_stays_inside_the_test_home() {
    let home = Home::new();
    assert_eq!(config_dir(), home.vibe());
    assert!(!home.vibe().exists(), "只看路径，不该建目录");
}

#[test]
#[serial]
fn config_dir_follows_vibe_home() {
    let dir = tempfile::tempdir().expect("dir");
    let _home = TempUserHome::new();
    let _env = crate::test_support::EnvVars::new()
        .remove("CC_SWITCH_TEST_HOME")
        .set("VIBE_HOME", dir.path());
    assert_eq!(config_dir(), dir.path());

    // 空值不算设过，回落到家目录下的 .vibe。
    std::env::set_var("VIBE_HOME", "");
    assert!(config_dir().ends_with(".vibe"));
    assert_eq!(
        explicit_dir("~/alt".into()).unwrap(),
        get_home_dir().join("alt")
    );
    assert!(explicit_dir("relative-home".into()).unwrap().is_absolute());
}

#[test]
#[serial]
fn live_state_without_a_config_is_the_builtin_default() {
    let home = Home::new();
    let state = live_state().expect("live state");

    assert_eq!(state["providerIds"], json!([OFFICIAL_PROVIDER_ID]));
    assert_eq!(state["activeModel"], json!(""));
    assert!(state["activeProviderId"].is_null());
    assert!(!home.vibe().exists(), "读操作不该建目录或文件");
}

#[test]
#[serial]
fn live_state_reads_hand_edited_providers_and_models() {
    let home = Home::new();
    home.write_config(
        r#"active_model = "relay-fast"

[[providers]]
name = "relay"
api_base = "https://relay.example/v1"

[[providers]]
name = "llamacpp"
api_base = "http://127.0.0.1:8080/v1"

[[models]]
name = "gpt-5.5"
provider = "relay"
alias = "relay-fast"
"#,
    );

    let state = live_state().expect("live state");
    assert_eq!(
        state["providerIds"],
        json!(["mistral", "relay", "llamacpp"]),
        "内置 mistral 永远算已添加，其余按文件里的顺序"
    );
    assert_eq!(state["activeModel"], json!("relay-fast"));
    assert_eq!(state["activeProviderId"], json!("relay"));
}

#[test]
#[serial]
fn live_state_reads_the_table_model_form_and_builtin_aliases() {
    let home = Home::new();
    home.write_config(
        r#"active_model = "fast"

[models.fast]
name = "gpt-5.5"
provider = "relay"
"#,
    );
    assert_eq!(live_state().unwrap()["activeProviderId"], json!("relay"));

    // 手改成 Vibe 内置的 Mistral 模型别名：归官方卡。
    home.write_config("active_model = \"mistral-large-4\"\n");
    let state = live_state().unwrap();
    assert_eq!(state["activeProviderId"], json!(OFFICIAL_PROVIDER_ID));

    // 没有 active_model：跟随 Vibe 自己的默认，不归任何一张卡。
    home.write_config("theme = \"dark\"\n");
    let state = live_state().unwrap();
    assert_eq!(state["activeModel"], json!(""));
    assert!(state["activeProviderId"].is_null());
}

#[test]
#[serial]
fn add_writes_the_provider_its_models_and_its_own_key() {
    let home = Home::new();
    home.write_config(
        r#"# 手写的注释
theme = "dark"

[[providers]]
name = "other"
api_base = "https://other.example/v1"
extra_headers = { "X-Other" = "1" }

[[models]]
name = "keep"
provider = "other"
alias = "keep"

[tools.bash]
allowlist = ["ls"]
"#,
    );

    apply("relay", &relay_settings(), None, Operation::Add, || Ok(())).expect("add relay");

    let text = home.config_text();
    for kept in [
        "# 手写的注释",
        "theme = \"dark\"",
        "[tools.bash]",
        "X-Other",
        "alias = \"keep\"",
    ] {
        assert!(text.contains(kept), "{kept} 应当原样保留:\n{text}");
    }
    assert!(
        !text.contains("active_model"),
        "Add 只登记供应商，不动当前默认:\n{text}"
    );

    let doc = home.parsed();
    let providers = providers_of(&doc);
    assert_eq!(providers.len(), 2);
    let relay = named(&providers, "name", "relay");
    assert_eq!(
        relay.get("api_base").and_then(toml::Value::as_str),
        Some("https://relay.example/v1")
    );
    assert_eq!(
        relay.get("api_style").and_then(toml::Value::as_str),
        Some("openai")
    );
    assert_eq!(
        relay.get("backend").and_then(toml::Value::as_str),
        Some("generic")
    );
    assert_eq!(
        relay.get("api_key_env_var").and_then(toml::Value::as_str),
        Some("VIBE_RELAY_API_KEY")
    );

    let models = models_of(&doc);
    let model = named(&models, "alias", "relay-fast");
    assert_eq!(
        model.get("provider").and_then(toml::Value::as_str),
        Some("relay")
    );
    assert_eq!(
        model.get("name").and_then(toml::Value::as_str),
        Some("gpt-5.5")
    );

    assert_eq!(home.env_text(), "VIBE_RELAY_API_KEY=sk-relay\n");
}

#[test]
#[serial]
fn set_default_pins_the_alias_and_a_second_write_is_byte_stable() {
    let home = Home::new();
    home.write_config("theme = \"dark\"\n");

    let settings = relay_settings();
    apply("relay", &settings, None, Operation::SetDefault, || Ok(())).expect("set default");
    let first = home.config_text();
    assert!(
        first.starts_with("active_model = \"relay-fast\""),
        "根键要排在第一个表头之前:\n{first}"
    );
    assert_eq!(
        home.parsed()
            .get("active_model")
            .and_then(toml::Value::as_str),
        Some("relay-fast")
    );

    apply("relay", &settings, None, Operation::SetDefault, || Ok(())).expect("set default again");
    assert_eq!(home.config_text(), first, "重复写入应当逐字节稳定");
}

#[test]
#[serial]
fn sparse_overrides_and_hand_written_models_of_the_same_provider_survive() {
    let home = Home::new();
    home.write_config(
        r#"[[providers]]
name = "relay"
api_base = "https://old.example/v1"

[[models]]
name = "gpt-5.5"
provider = "relay"
alias = "old-alias"
temperature = 0.3

[[models]]
name = "manual"
provider = "relay"
alias = "manual"
"#,
    );

    apply("relay", &relay_settings(), None, Operation::Add, || Ok(())).expect("add relay");
    let first = home.config_text();
    apply("relay", &relay_settings(), None, Operation::Add, || Ok(())).expect("add relay again");
    assert_eq!(home.config_text(), first, "重复合并应当逐字节稳定");

    let doc = home.parsed();
    let providers = providers_of(&doc);
    assert_eq!(providers.len(), 1, "同一个 id 只该有一条供应商");
    assert_eq!(
        providers[0].get("api_base").and_then(toml::Value::as_str),
        Some("https://relay.example/v1"),
        "受管的字段要跟着设置走"
    );

    let models = models_of(&doc);
    let model = named(&models, "alias", "relay-fast");
    assert_eq!(
        model.get("alias").and_then(toml::Value::as_str),
        Some("relay-fast"),
        "受管的别名要跟着设置走"
    );
    assert_eq!(
        named(&models, "alias", "old-alias")
            .get("temperature")
            .and_then(toml::Value::as_float),
        Some(0.3),
        "我们不管的稀疏覆盖要留着"
    );

    let manual = named(&models, "alias", "manual");
    assert_eq!(
        manual.get("name").and_then(toml::Value::as_str),
        Some("manual"),
        "同一供应商下手写的模型不动"
    );
}

#[test]
#[serial]
fn an_alias_owned_by_another_provider_is_not_stolen() {
    let home = Home::new();
    let original = r#"[[models]]
name = "x"
provider = "other"
alias = "relay-fast"
"#;
    home.write_config(original);

    let error = apply("relay", &relay_settings(), None, Operation::Add, || Ok(()))
        .expect_err("别名冲突必须失败");

    assert!(
        error.to_string().contains("relay-fast"),
        "错误里要说清是哪个别名: {error}"
    );
    assert_eq!(home.config_text(), original, "冲突时一个字节都不写");
    assert!(!env_path().exists(), "冲突时 .env 也不该写");
}

#[test]
#[serial]
fn validate_rejects_broken_cards() {
    // 同一张卡里别名重复。
    let duplicate = json!({
        "provider": { "name": "relay", "api_base": "https://relay.example/v1" },
        "models": [
            { "name": "a", "alias": "same" },
            { "name": "b", "alias": "same" },
        ],
    });
    assert!(validate("relay", &duplicate).is_err());

    // 缺 api_base。
    let no_base = json!({
        "provider": { "name": "relay" },
        "models": [{ "name": "a", "alias": "a" }],
    });
    assert!(validate("relay", &no_base).is_err());

    // provider.name 与 id 不一致。
    let wrong_name = json!({
        "provider": { "name": "other", "api_base": "https://relay.example/v1" },
        "models": [{ "name": "a", "alias": "a" }],
    });
    assert!(validate("relay", &wrong_name).is_err());

    // defaultModel 不是这张卡的别名。
    let dangling_default = json!({
        "provider": { "name": "relay", "api_base": "https://relay.example/v1" },
        "models": [{ "name": "a", "alias": "a" }],
        "defaultModel": "nope",
    });
    assert!(validate("relay", &dangling_default).is_err());

    // 模型的 provider 与 id 不一致。
    let wrong_model_provider = json!({
        "provider": { "name": "relay", "api_base": "https://relay.example/v1" },
        "models": [{ "name": "a", "alias": "a", "provider": "other" }],
    });
    assert!(validate("relay", &wrong_model_provider).is_err());

    // 官方卡自带自定义字段。
    assert!(validate(
        OFFICIAL_PROVIDER_ID,
        &json!({ "provider": { "name": "mistral", "api_base": "https://x" } })
    )
    .is_err());

    // 正常的两张卡。
    assert!(validate("relay", &relay_settings()).is_ok());
    assert!(validate(OFFICIAL_PROVIDER_ID, &official_settings()).is_ok());
}

#[test]
#[serial]
fn the_official_card_only_moves_active_model() {
    let home = Home::new();

    apply(
        OFFICIAL_PROVIDER_ID,
        &official_settings(),
        None,
        Operation::Add,
        || Ok(()),
    )
    .expect("add official");
    assert!(!config_path().exists(), "官方卡添加不该写文件");
    assert!(!env_path().exists(), "官方卡的登录交给 Vibe 自己");

    apply(
        OFFICIAL_PROVIDER_ID,
        &official_settings(),
        None,
        Operation::SetDefault,
        || Ok(()),
    )
    .expect("set default");
    assert_eq!(
        home.config_text(),
        format!("active_model = \"{NATIVE_DEFAULT_MODEL}\"\n")
    );
    assert!(!env_path().exists());
}

#[test]
#[serial]
fn removing_the_current_card_falls_back_to_the_native_default() {
    let home = Home::new();
    home.write_config(
        r#"active_model = "relay-fast"

[[providers]]
name = "other"
api_base = "https://other.example/v1"

[[providers]]
name = "relay"
api_base = "https://relay.example/v1"

[[models]]
name = "keep"
provider = "other"
alias = "keep"

[[models]]
name = "gpt-5.5"
provider = "relay"
alias = "relay-fast"
"#,
    );
    home.write_env("MISTRAL_API_KEY=sk-native\nVIBE_RELAY_API_KEY=sk-relay\nOTHER=1\n");

    apply("relay", &relay_settings(), None, Operation::Remove, || {
        Ok(())
    })
    .expect("remove relay");

    let doc = home.parsed();
    let providers = providers_of(&doc);
    assert_eq!(providers.len(), 1);
    assert_eq!(
        providers[0].get("name").and_then(toml::Value::as_str),
        Some("other")
    );
    let models = models_of(&doc);
    assert_eq!(models.len(), 1);
    assert_eq!(
        models[0].get("alias").and_then(toml::Value::as_str),
        Some("keep")
    );
    assert_eq!(
        doc.get("active_model").and_then(toml::Value::as_str),
        Some(NATIVE_DEFAULT_MODEL),
        "移除当前默认要回到内置的安全默认"
    );
    assert_eq!(
        home.env_text(),
        "MISTRAL_API_KEY=sk-native\nOTHER=1\n",
        "只清自己生成的变量，Mistral 的原生 Key 一个字节都不动"
    );
}

#[test]
#[serial]
fn vibe_table_removal_uses_the_effective_alias_for_the_active_model() {
    let home = Home::new();
    for (active, expected) in [
        ("relay-fast", NATIVE_DEFAULT_MODEL),
        ("internal", "internal"),
    ] {
        home.write_config(&format!(
            "active_model='{active}'\n\
             [models.internal]\nname='fast'\nalias='relay-fast'\nprovider='relay'\n\
             [models.personal]\nname='keep'\nalias='internal'\nprovider='other'\n"
        ));
        apply("relay", &relay_settings(), None, Operation::Remove, || {
            Ok(())
        })
        .unwrap();
        let doc = home.parsed();
        assert!(doc["models"].get("internal").is_none());
        assert_eq!(
            doc["models"]["personal"]["alias"].as_str(),
            Some("internal")
        );
        assert_eq!(doc["active_model"].as_str(), Some(expected));
    }
}

#[test]
#[serial]
fn an_external_env_reference_is_only_cleared_while_the_value_is_still_ours() {
    let home = Home::new();
    home.write_env("MY_SHARED_KEY=rotated\nOTHER=1\n");

    let mut settings = relay_settings();
    settings["provider"]["api_key_env_var"] = json!("MY_SHARED_KEY");

    apply("relay", &settings, None, Operation::Remove, || Ok(())).expect("remove relay");
    assert_eq!(
        home.env_text(),
        "MY_SHARED_KEY=rotated\nOTHER=1\n",
        "外部变量已经被别人改过，不能连坐删掉"
    );

    home.write_env("MY_SHARED_KEY=sk-relay\nOTHER=1\n");
    apply("relay", &settings, None, Operation::Remove, || Ok(())).expect("remove relay");
    assert_eq!(home.env_text(), "OTHER=1\n", "值还是我们写进去的那份才清");
}

#[test]
#[serial]
fn a_broken_config_is_left_alone() {
    let home = Home::new();
    let broken = "theme = \n";
    home.write_config(broken);

    assert!(live_state().is_err(), "坏 TOML 要报错，不能修");
    let error = apply("relay", &relay_settings(), None, Operation::Add, || Ok(()))
        .expect_err("坏 TOML 必须拒绝写入");
    assert!(error.to_string().contains("config.toml"), "{error}");
    assert_eq!(home.config_text(), broken, "坏文件原样留着");
    assert!(!env_path().exists(), "解析失败时 .env 也不该写");
}

#[test]
fn vibe_commit_unwind_restores_written_files_without_repeating_the_callback() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let write = Write {
        path: path.clone(),
        before: None,
        after: b"active_model = 'test'".to_vec(),
        private: true,
    };
    let mut calls = 0;
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        commit_writes(&[write], || -> Result<(), AppError> {
            calls += 1;
            assert!(path.exists());
            panic!("commit interrupted");
        })
    }));
    assert!(panic.is_err());
    assert_eq!(calls, 1);
    assert!(!path.exists());
}

#[test]
#[serial]
fn a_failing_commit_restores_both_files() {
    let home = Home::new();
    let config = "theme = \"dark\"\n";
    let env = "MISTRAL_API_KEY=sk-native\n";
    home.write_config(config);
    home.write_env(env);

    let error = apply(
        "relay",
        &relay_settings(),
        None,
        Operation::SetDefault,
        || Err(AppError::Message("db down".to_string())),
    )
    .expect_err("回调失败要原样返回");
    assert!(error.to_string().contains("db down"), "{error}");
    assert_eq!(home.config_text(), config);
    assert_eq!(home.env_text(), env);
}

#[test]
#[serial]
fn a_failing_commit_leaves_no_new_files_behind() {
    let home = Home::new();

    apply(
        "relay",
        &relay_settings(),
        None,
        Operation::SetDefault,
        || Err(AppError::Message("db down".to_string())),
    )
    .expect_err("回调失败");

    assert!(!config_path().exists(), "回滚要删掉这次新建的 config.toml");
    assert!(!env_path().exists(), "回滚要删掉这次新建的 .env");
    // 留下的空目录不算数据，但绝不能有文件。
    assert!(!home.vibe().join("config.toml").exists());
}

#[test]
#[serial]
fn mistral_api_key_is_never_written() {
    let home = Home::new();

    let mut with_key = relay_settings();
    with_key["provider"]["api_key_env_var"] = json!(MISTRAL_API_KEY);
    assert!(
        validate("relay", &with_key).is_err(),
        "带着自己的 Key 还要写 MISTRAL_API_KEY，必须拒绝"
    );

    with_key.as_object_mut().unwrap().remove("apiKey");
    assert!(apply("relay", &with_key, None, Operation::Add, || Ok(())).is_err());
    assert!(!home.vibe().exists());
}

#[test]
#[serial]
fn launch_model_picks_the_alias_to_use() {
    let _home = Home::new();
    assert!(launch_model("relay", &relay_settings()).is_err());
    apply("relay", &relay_settings(), None, Operation::Add, || Ok(())).unwrap();
    assert_eq!(
        launch_model(OFFICIAL_PROVIDER_ID, &official_settings()).unwrap(),
        NATIVE_DEFAULT_MODEL
    );
    assert_eq!(
        launch_model(OFFICIAL_PROVIDER_ID, &json!({})).unwrap(),
        NATIVE_DEFAULT_MODEL,
        "官方卡没写模型时用内置默认"
    );
    assert_eq!(
        launch_model("relay", &relay_settings()).unwrap(),
        "relay-fast"
    );

    let mut without_default = relay_settings();
    without_default
        .as_object_mut()
        .unwrap()
        .remove("defaultModel");
    assert_eq!(
        launch_model("relay", &without_default).unwrap(),
        "relay-fast",
        "没写 defaultModel 时用第一个模型的别名"
    );
}

#[test]
#[serial]
fn models_written_into_the_table_form_stay_in_that_form() {
    let home = Home::new();
    home.write_config(
        r#"active_model = "fast"

[models.fast]
name = "gpt-5.5"
provider = "relay"

[models.manual]
name = "manual"
provider = "relay"
"#,
    );

    let settings = json!({
        "provider": { "name": "relay", "api_base": "https://relay.example/v1" },
        "models": [
            { "name": "gpt-5.5", "alias": "fast" },
            { "name": "slow-model", "alias": "slow" },
        ],
        "defaultModel": "fast",
    });
    apply("relay", &settings, None, Operation::Add, || Ok(())).expect("add relay");

    let text = home.config_text();
    assert!(
        !text.contains("[[models]]"),
        "文件里是表写法，就继续写表:\n{text}"
    );
    let doc = home.parsed();
    let models = doc
        .get("models")
        .and_then(toml::Value::as_table)
        .expect("table");
    assert_eq!(
        models["slow"].get("name").and_then(toml::Value::as_str),
        Some("slow-model")
    );
    assert_eq!(
        models["manual"].get("name").and_then(toml::Value::as_str),
        Some("manual")
    );
}

#[test]
#[serial]
fn editing_a_card_drops_the_models_it_no_longer_lists() {
    let home = Home::new();
    let first = json!({
        "provider": { "name": "relay", "api_base": "https://relay.example/v1" },
        "models": [
            { "name": "a", "alias": "a" },
            { "name": "b", "alias": "b" },
        ],
        "defaultModel": "a",
    });
    apply("relay", &first, None, Operation::Add, || Ok(())).expect("first add");

    // 用户手写的、不归 CC Switch 管的模型。
    let mut text = home.config_text();
    text.push_str("\n[[models]]\nname = \"manual\"\nprovider = \"relay\"\nalias = \"manual\"\n");
    home.write_config(&text);

    let second = json!({
        "provider": { "name": "relay", "api_base": "https://relay.example/v1" },
        "models": [{ "name": "a", "alias": "a" }],
        "defaultModel": "a",
    });
    apply("relay", &second, Some(&first), Operation::Add, || Ok(())).expect("second add");

    let doc = home.parsed();
    let models = models_of(&doc);
    let aliases: Vec<&str> = models
        .iter()
        .filter_map(|model| model.get("alias").and_then(toml::Value::as_str))
        .collect();
    assert_eq!(aliases, vec!["a", "manual"], "只删这次设置里已经去掉的条目");
}

#[test]
#[serial]
fn a_cleared_api_key_removes_the_generated_variable() {
    let home = Home::new();
    let first = relay_settings();
    apply("relay", &first, None, Operation::Add, || Ok(())).expect("add");
    assert_eq!(home.env_text(), "VIBE_RELAY_API_KEY=sk-relay\n");

    let mut cleared = relay_settings();
    cleared.as_object_mut().unwrap().remove("apiKey");
    apply("relay", &cleared, Some(&first), Operation::Add, || Ok(())).expect("clear key");
    assert_eq!(home.env_text(), "", "Key 被清空后自己生成的变量要一起清掉");
}

#[test]
#[serial]
fn a_wrong_shape_in_the_file_is_refused() {
    let home = Home::new();
    let original = "providers = \"oops\"\n";
    home.write_config(original);

    let error = apply("relay", &relay_settings(), None, Operation::Add, || Ok(()))
        .expect_err("形状不对必须拒绝");
    assert!(error.to_string().contains("providers"), "{error}");
    assert_eq!(home.config_text(), original);
    assert!(!env_path().exists());

    // `models` 不是数组表也不是表时，要解析当前默认就读不出来了。
    home.write_config("active_model = \"x\"\nmodels = \"oops\"\n");
    assert!(live_state().is_err());
    // 没有 active_model 时不用碰模型表，读操作照常给出结果。
    home.write_config("models = \"oops\"\n");
    assert_eq!(live_state().unwrap()["activeModel"], json!(""));
}

#[test]
#[serial]
fn extra_provider_fields_survive_as_inline_tables() {
    let home = Home::new();
    let mut settings = relay_settings();
    settings["provider"]["extra_headers"] = json!({ "X-Custom": "1" });
    settings["provider"]["emits_finish_reason"] = json!(false);
    settings["provider"]["sample_rate"] = json!(0.25);
    settings["provider"]["tags"] = json!(["a", "b"]);

    apply("relay", &settings, None, Operation::Add, || Ok(())).expect("add relay");

    let doc = home.parsed();
    let providers = providers_of(&doc);
    let relay = named(&providers, "name", "relay");
    let headers = relay
        .get("extra_headers")
        .and_then(toml::Value::as_table)
        .expect("extra_headers 要是表");
    assert_eq!(
        headers.get("X-Custom").and_then(toml::Value::as_str),
        Some("1")
    );
    assert_eq!(
        relay
            .get("emits_finish_reason")
            .and_then(toml::Value::as_bool),
        Some(false)
    );
    assert_eq!(
        relay.get("sample_rate").and_then(toml::Value::as_float),
        Some(0.25),
        "浮点要写成小数，别被读成整数"
    );
    assert_eq!(
        relay
            .get("tags")
            .and_then(toml::Value::as_array)
            .map(Vec::len),
        Some(2)
    );
}

#[test]
#[serial]
fn a_key_that_dotenv_would_misread_is_quoted() {
    let home = Home::new();
    let mut settings = relay_settings();
    settings["apiKey"] = json!("sk relay #1");

    apply("relay", &settings, None, Operation::Add, || Ok(())).expect("add relay");

    assert_eq!(
        home.env_text(),
        "VIBE_RELAY_API_KEY=\"sk relay #1\"\n",
        "有空白和 # 的 Key 要写成带引号的形式，dotenv 才读得回原值"
    );
}

#[test]
#[serial]
fn crlf_files_keep_their_line_endings() {
    let home = Home::new();
    home.write_config("theme = \"dark\"\r\n");

    apply(
        "relay",
        &relay_settings(),
        None,
        Operation::SetDefault,
        || Ok(()),
    )
    .expect("set default");

    let text = home.config_text();
    assert!(
        text.starts_with("active_model = \"relay-fast\"\r\n"),
        "补在最前面的根键要用文件自己的换行:\n{text:?}"
    );
    assert!(!text.contains("\r\r\n"));
}

#[test]
#[serial]
fn model_aliases_sharing_an_upstream_name_remain_independent_when_edited() {
    let home = Home::new();
    let mut original = relay_settings();
    original["models"].as_array_mut().unwrap().push(json!({
        "name": "gpt-5.5", "alias":"thorough", "thinking":"high"
    }));
    apply("relay", &original, None, Operation::SetDefault, || Ok(())).unwrap();
    let mut edited = original.clone();
    edited["models"][0]["alias"] = json!("swift");
    edited["defaultModel"] = json!("swift");
    edited["models"][1]
        .as_object_mut()
        .unwrap()
        .remove("thinking");
    apply("relay", &edited, Some(&original), Operation::Add, || Ok(())).unwrap();
    let doc = home.parsed();
    assert_eq!(doc["active_model"].as_str(), Some("swift"));
    let rows = models_of(&doc);
    assert_eq!(rows.len(), 2);
    assert!(named(&rows, "alias", "thorough").get("thinking").is_none());
    assert_eq!(
        named(&rows, "alias", "swift")["name"].as_str(),
        Some("gpt-5.5")
    );
}

#[test]
#[serial]
fn shared_or_reserved_credentials_and_aliases_cannot_be_overwritten() {
    let home = Home::new();
    let mut settings = relay_settings();
    settings["provider"]["api_key_env_var"] = json!("SHARED_KEY");
    home.write_config("[[providers]]\nname = 'other'\napi_key_env_var = 'SHARED_KEY'\n");
    home.write_env("SHARED_KEY=other\n");
    assert!(apply("relay", &settings, None, Operation::Add, || Ok(())).is_err());
    assert_eq!(home.env_text(), "SHARED_KEY=other\n");
    settings["provider"]["api_key_env_var"] = json!("NOT A NAME");
    assert!(validate("relay", &settings).is_err());
    settings["provider"]
        .as_object_mut()
        .unwrap()
        .remove("api_key_env_var");
    settings["models"][0]["alias"] = json!(NATIVE_DEFAULT_MODEL);
    settings["defaultModel"] = json!(NATIVE_DEFAULT_MODEL);
    assert!(validate("relay", &settings).is_err());
    assert_ne!(generated_env_var("my-a"), generated_env_var("my_a"));
}

#[test]
#[serial]
fn selecting_an_existing_card_preserves_live_edits_and_rotated_credentials() {
    let home = Home::new();
    home.write_config("providers = [{name='relay',api_base='http://localhost/new'}]\nmodels = [{alias='relay-fast',provider='relay',name='manual-name'}]\n");
    home.write_env("VIBE_RELAY_API_KEY=rotated\n");
    let card = relay_settings();
    apply(
        "relay",
        &card,
        Some(&card),
        Operation::SetDefault,
        || Ok(()),
    )
    .unwrap();
    assert_eq!(home.env_text(), "VIBE_RELAY_API_KEY=rotated\n");
    assert_eq!(
        home.parsed()["providers"][0]["api_base"].as_str(),
        Some("http://localhost/new")
    );
    assert_eq!(
        home.parsed()["models"][0]["name"].as_str(),
        Some("manual-name")
    );
    assert_eq!(home.parsed()["active_model"].as_str(), Some("relay-fast"));
}

#[test]
#[serial]
fn first_add_accepts_explicit_empty_arrays() {
    let home = Home::new();
    home.write_config("providers = []\nmodels = []\n");
    apply("relay", &relay_settings(), None, Operation::Add, || Ok(())).unwrap();
    assert_eq!(
        home.parsed()["models"][0]["alias"].as_str(),
        Some("relay-fast")
    );
}

#[test]
#[serial]
fn removing_a_reference_only_card_preserves_user_credentials() {
    let home = Home::new();
    let mut card = relay_settings();
    card.as_object_mut().unwrap().remove("apiKey");
    card["provider"]["api_key_env_var"] = json!("VIBE_RELAY_API_KEY");
    home.write_env("VIBE_RELAY_API_KEY=manual\n");
    apply("relay", &card, None, Operation::Add, || Ok(())).unwrap();
    apply("relay", &card, Some(&card), Operation::Remove, || Ok(())).unwrap();
    assert_eq!(home.env_text(), "VIBE_RELAY_API_KEY=manual\n");
}

#[test]
#[serial]
fn vibe_occupied_table_key_preserves_manual_model_and_env() {
    let home = Home::new();
    let original =
        "[models.relay-fast]\nname='other'\nalias='personal-fast'\nprovider='personal'\n";
    home.write_config(original);
    home.write_env("KEEP=yes\n");
    assert!(apply("relay", &relay_settings(), None, Operation::Add, || Ok(())).is_err());
    assert_eq!(home.config_text(), original);
    assert_eq!(home.env_text(), "KEEP=yes\n");
}

#[test]
#[serial]
fn vibe_usage_config_snapshot_preserves_case_namespaces_and_provider_endpoints() {
    let home = Home::new();
    home.write_config(
        "[[providers]]\nname='relay'\napi_base='HTTPS://Relay.Example/v1/'\n\
         [models.short]\nname='org/Case-Sensitive:V2'\nprovider='relay'\n",
    );
    let snap = usage_config_snapshot().unwrap();
    assert_eq!(
        snap.models.get("short"),
        Some(&ConfiguredModelInfo {
            name: Some("org/Case-Sensitive:V2".to_string()),
            provider: Some("relay".to_string()),
        })
    );
    assert_eq!(
        snap.provider_endpoints
            .get("https://relay.example/v1")
            .map(String::as_str),
        Some("relay")
    );
}
