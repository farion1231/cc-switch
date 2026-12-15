//! #8390 的旧现场（没有归属证明）恢复入口。
//!
//! 4.0.12 / 4.0.13 写坏的设备上，`auth.json` 只剩占位 Key、暂存里还有原生登录，但**没有
//! 归属证明**——自动还原按保守策略不碰它。这里覆盖的是：检测得到、预览只出元数据、快照
//! 对不上就拒绝、明确选择后写回 OAuth 登录，并且把占位 Key 存进暂存不丢。

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde_json::{json, Value};

use cc_switch_lib::codex_recovery;
use cc_switch_lib::{get_codex_auth_path, AppState, AppType, Provider};

use crate::golden::util::{home, official, provider, seed_providers, write_home_file};
use crate::support::{create_test_state, reset_test_fs, test_mutex};

const PLACEHOLDER_KEY: &str = "wbk-placeholder";

/// 2100-01-01T00:00:00Z：固定的「未来」过期时间，保证断言可复现。
const ACCESS_EXP: i64 = 4_102_444_800;

const OAUTH_LOGIN: &str = r#"{"auth_mode":"chatgpt","OPENAI_API_KEY":null,"tokens":{"id_token":"id-token","access_token":"access-token","refresh_token":"refresh-token","account_id":"account-1"},"last_refresh":"2026-09-01T00:00:00Z"}"#;

fn oauth_login() -> Value {
    let mut auth: Value = serde_json::from_str(OAUTH_LOGIN).expect("parse login");
    // 恢复入口只接受「能判断出没过期」的登录；给 access_token 一个未来的 exp。
    // 摘要必须**固定**：用 `now() + 3600` 的话，两次调用跨秒就会生成不同的 token，
    // 断言 `live == oauth_login()` 会在整点边界上偶发失败（并连带毒化测试锁）。
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
    let payload = URL_SAFE_NO_PAD.encode(json!({ "exp": ACCESS_EXP }).to_string());
    auth["tokens"]["access_token"] = json!(format!("{header}.{payload}."));
    auth
}

fn live_auth_json() -> Value {
    let text = std::fs::read_to_string(get_codex_auth_path()).expect("read auth.json");
    serde_json::from_str(&text).expect("parse auth.json")
}

fn stash_json() -> Value {
    let text = std::fs::read_to_string(home().join(".cc-switch/codex-login-stash.json"))
        .expect("read stash");
    serde_json::from_str(&text).expect("parse stash")
}

fn codex(id: &str, key: Option<&str>) -> Provider {
    let auth = match key {
        Some(key) => json!({ "OPENAI_API_KEY": key }),
        None => json!({}),
    };
    provider(id, json!({ "auth": auth, "config": "" }), None)
}

/// 4.0.12 / 4.0.13 留在盘上的现场：`auth.json` 只剩占位 Key，暂存里有一份原生登录，
/// 没有任何归属证明。
fn seed_old_site() -> AppState {
    // 先清盘再开库：反过来会把 state 已经打开的 SQLite 文件删掉。
    reset_test_fs();
    for rel in [
        ".cc-switch/codex-login-stash.json",
        ".cc-switch/codex-auth-takeover.json",
        ".cc-switch/live-state.json",
    ] {
        let _ = std::fs::remove_file(home().join(rel));
    }
    let state = create_test_state().expect("create test state");
    seed_providers(
        &state,
        &AppType::Codex,
        &[
            official(
                "codex-official",
                json!({ "auth": { "OPENAI_API_KEY": PLACEHOLDER_KEY }, "config": "" }),
            ),
            codex("relay", Some("sk-relay")),
        ],
        "codex-official",
    );
    write_home_file(".codex/config.toml", "");
    write_home_file(
        ".codex/auth.json",
        &json!({ "OPENAI_API_KEY": PLACEHOLDER_KEY }).to_string(),
    );
    write_home_file(
        ".cc-switch/codex-login-stash.json",
        &json!({
            "logins": { "account:account-1": oauth_login() },
            "last": "account:account-1",
            "version": 1,
        })
        .to_string(),
    );
    assert!(
        !home().join(".cc-switch/codex-auth-takeover.json").exists(),
        "an old site has no ownership proof"
    );
    state
}

#[tokio::test(flavor = "current_thread")]
#[allow(
    clippy::await_holding_lock,
    reason = "the test HOME and settings are process-global; the guard must span the async calls"
)]
async fn issue_8390_an_old_site_is_detected() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let state = seed_old_site();

    let status = codex_recovery::status(&state.db, &state.codex_oauth_manager).await;
    assert!(status.placeholder, "auth.json is a key-only placeholder");
    assert!(!status.proven, "an old site has no ownership proof");
    assert_eq!(
        status.stash_candidates, 1,
        "the stashed login is a candidate"
    );
    assert!(
        status.needs_recovery && !status.proven,
        "the banner must offer recovery without claiming an automatic fix"
    );
}

/// 路由状态指向的那张卡已经被删掉时，`status()` 必须回退到直连卡（`effective_card` 的回退
/// 分支）。否则「卡自己声明的 Key」会被算成没人声明，横幅把路由的正常状态报成被覆盖。
#[tokio::test(flavor = "current_thread")]
#[allow(
    clippy::await_holding_lock,
    reason = "the test HOME and settings are process-global; the guard must span the async calls"
)]
async fn issue_8390_a_deleted_route_card_falls_back_to_the_direct_card() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    reset_test_fs();
    let state = create_test_state().expect("create test state");
    seed_providers(
        &state,
        &AppType::Codex,
        &[
            official(
                "codex-official",
                json!({ "auth": { "OPENAI_API_KEY": "sk-direct" }, "config": "" }),
            ),
            official(
                "route-card",
                json!({ "auth": { "OPENAI_API_KEY": "sk-route" }, "config": "" }),
            ),
        ],
        "codex-official",
    );
    write_home_file(".codex/config.toml", "");
    write_home_file(
        ".codex/auth.json",
        &json!({ "OPENAI_API_KEY": "sk-direct" }).to_string(),
    );
    // 路由挂着，指向另一张卡（它的 Key 与 live 里的不是同一份）。
    write_home_file(
        ".cc-switch/live-state.json",
        &json!({
            "apps": { "codex": { "mode": "proxy", "attached": true, "proxy_route": "route-card" } }
        })
        .to_string(),
    );

    let routed = codex_recovery::status(&state.db, &state.codex_oauth_manager).await;
    assert!(routed.placeholder);
    assert!(
        !routed.declared_by_card,
        "the route card declares a different key, so it must not claim this one"
    );

    state
        .db
        .delete_provider(&AppType::Codex, "route-card")
        .expect("delete the route card");

    // 路由卡没了：回退到直连卡，它声明的正是 live 里这份 Key，于是属于路由的预期状态。
    let fallback = codex_recovery::status(&state.db, &state.codex_oauth_manager).await;
    assert!(fallback.placeholder);
    assert!(
        fallback.declared_by_card,
        "with the route card gone, the direct card's key must be recognised"
    );
    assert!(
        !fallback.needs_recovery,
        "a running route's own key is normal, even after the route card was deleted"
    );
}

#[tokio::test(flavor = "current_thread")]
#[allow(
    clippy::await_holding_lock,
    reason = "the test HOME and settings are process-global; the guard must span the async calls"
)]
async fn issue_8390_an_old_site_preview_leaks_no_credentials() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let state = seed_old_site();

    let preview = codex_recovery::preview(&state.codex_oauth_manager)
        .await
        .expect("preview");
    assert_eq!(preview.candidates.len(), 1);
    assert!(preview.auth_snapshot.is_some());
    assert!(preview.stash_snapshot.is_some());
    let serialized = serde_json::to_string(&preview).expect("serialize");
    assert!(
        !serialized.contains("refresh-token"),
        "no tokens in the preview"
    );
    assert!(
        !serialized.contains("access-token"),
        "no tokens in the preview"
    );
    assert!(
        !serialized.contains(PLACEHOLDER_KEY),
        "no keys in the preview"
    );
}

#[tokio::test(flavor = "current_thread")]
#[allow(
    clippy::await_holding_lock,
    reason = "the test HOME and settings are process-global; the guard must span the async calls"
)]
async fn issue_8390_an_old_site_restores_after_an_explicit_choice() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let state = seed_old_site();

    let preview = codex_recovery::preview(&state.codex_oauth_manager)
        .await
        .expect("preview");
    let candidate = preview.candidates.first().expect("candidate").id.clone();

    // 快照对不上：拒绝，什么都不写。
    let error = codex_recovery::restore_stash(
        &state.db,
        &candidate,
        Some("stale-snapshot"),
        preview.stash_snapshot.as_deref(),
        preview.takeover_snapshot.as_deref(),
    )
    .expect_err("a changed auth.json is rejected");
    assert!(error.to_string().contains("auth.json"));
    assert_eq!(
        live_auth_json(),
        json!({ "OPENAI_API_KEY": PLACEHOLDER_KEY }),
        "nothing was written"
    );

    // 明确选择后写回 OAuth 登录。
    codex_recovery::restore_stash(
        &state.db,
        &candidate,
        preview.auth_snapshot.as_deref(),
        preview.stash_snapshot.as_deref(),
        preview.takeover_snapshot.as_deref(),
    )
    .expect("restore");
    assert_eq!(
        live_auth_json(),
        oauth_login(),
        "the ChatGPT login comes back"
    );
    assert_eq!(
        stash_json()["logins"]["api-key"],
        json!({ "OPENAI_API_KEY": PLACEHOLDER_KEY }),
        "the placeholder key is stashed, not lost"
    );
    assert!(
        !codex_recovery::status(&state.db, &state.codex_oauth_manager)
            .await
            .placeholder,
        "the site is healed"
    );
}

#[tokio::test(flavor = "current_thread")]
#[allow(
    clippy::await_holding_lock,
    reason = "the test HOME and settings are process-global; the guard must span the async calls"
)]
async fn issue_8390_restore_refuses_when_codex_is_signed_in() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let state = seed_old_site();
    // 用户已经在 Codex 里重新登录：恢复入口必须停手。
    write_home_file(".codex/auth.json", &oauth_login().to_string());

    let preview = codex_recovery::preview(&state.codex_oauth_manager)
        .await
        .expect("preview");
    let candidate = preview.candidates.first().expect("candidate").id.clone();
    let error = codex_recovery::restore_stash(&state.db, &candidate, None, None, None)
        .expect_err("a signed-in Codex is left alone");
    assert!(error.to_string().contains("不需要恢复"));
    assert_eq!(live_auth_json(), oauth_login());
}

/// 预览之后又发生了一次接管（证明被重新写出来）：旧恢复窗口点确认必须被拒绝，
/// 而且不能删掉那份新证明（review 第一条）。
#[tokio::test(flavor = "current_thread")]
#[allow(
    clippy::await_holding_lock,
    reason = "the test HOME and settings are process-global; the guard must span the async calls"
)]
async fn issue_8390_restore_rejects_a_proof_written_after_preview() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let state = seed_old_site();

    let preview = codex_recovery::preview(&state.codex_oauth_manager)
        .await
        .expect("preview");
    let candidate = preview.candidates.first().expect("candidate").id.clone();
    assert!(
        preview.takeover_snapshot.is_none(),
        "an old site has no proof yet"
    );

    // 期间发生了一次新的接管：证明被写出来。
    write_home_file(
        ".cc-switch/codex-auth-takeover.json",
        &json!({
            "version": 2,
            "key_sha256": "60346356e7f0904171852267fd1ec7f29259a6a45e2159a687b4c52187afccc7",
            "intent": "takeover",
            "provider_id": "codex-official",
            "displaced": "account:account-1",
        })
        .to_string(),
    );

    let error = codex_recovery::restore_stash(
        &state.db,
        &candidate,
        preview.auth_snapshot.as_deref(),
        preview.stash_snapshot.as_deref(),
        preview.takeover_snapshot.as_deref(),
    )
    .expect_err("a proof that appeared after preview is a conflict");

    assert!(
        error.to_string().contains("证明"),
        "the error names the proof: {error}"
    );
    assert_eq!(
        live_auth_json(),
        json!({ "OPENAI_API_KEY": PLACEHOLDER_KEY }),
        "nothing was written"
    );
    assert!(
        home().join(".cc-switch/codex-auth-takeover.json").exists(),
        "the new proof survives"
    );
}

/// 托管账号的身份 / 路由上下文快照也要核对：对不上就不去取凭据，更不写文件。
#[tokio::test(flavor = "current_thread")]
#[allow(
    clippy::await_holding_lock,
    reason = "the test HOME and settings are process-global; the guard must span the async calls"
)]
async fn issue_8390_restore_managed_rejects_a_changed_account_or_context() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let state = seed_old_site();
    let account = "account-unknown";

    // 身份对不上：直接拒绝，不去取凭据。
    let error = codex_recovery::restore_managed(
        &state.db,
        &state.codex_oauth_manager,
        account,
        Some("bogus-identity"),
        None,
        None,
        None,
        None,
        None,
    )
    .await
    .expect_err("a changed identity is rejected");
    assert!(
        error.to_string().contains("账号"),
        "the error names the account: {error}"
    );

    // 身份对得上、路由状态对不上：同样拒绝。（这里没有真实托管账号，指纹按「不存在」算，
    // 所以身份快照传 None；账号存在的场景由 `account_fingerprint` 的单元测试覆盖。）
    let error = codex_recovery::restore_managed(
        &state.db,
        &state.codex_oauth_manager,
        account,
        None,
        Some("bogus-context"),
        None,
        None,
        None,
        None,
    )
    .await
    .expect_err("a changed routing context is rejected");
    assert!(
        error.to_string().contains("路由状态"),
        "the error names the context: {error}"
    );

    assert_eq!(
        live_auth_json(),
        json!({ "OPENAI_API_KEY": PLACEHOLDER_KEY }),
        "nothing was written"
    );
}

/// review #8390 第 1 条：托管账号备份要在**取凭据之前**核对。取凭据这一步自己可能刷新
/// token 并改写这个文件，放到之后核对就永远对不上，恢复会被自己的更新阻断。
#[tokio::test(flavor = "current_thread")]
#[allow(
    clippy::await_holding_lock,
    reason = "the test HOME and settings are process-global; the guard must span the async calls"
)]
async fn issue_8390_restore_managed_rejects_a_changed_backup_before_any_fetch() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let state = seed_old_site();
    let account = "account-unknown";

    let preview = codex_recovery::preview(&state.codex_oauth_manager)
        .await
        .expect("preview");
    assert!(
        preview.managed_snapshot.is_none(),
        "no managed backup on an old site"
    );

    // 期间托管账号备份被改写（另一个窗口登录了账号）。
    write_home_file(
        ".cc-switch/codex_oauth_auth.json",
        &json!({ "accounts": { account: { "refresh_token": "rotated" } } }).to_string(),
    );

    let error = codex_recovery::restore_managed(
        &state.db,
        &state.codex_oauth_manager,
        account,
        None,
        preview.context_snapshot.as_deref(),
        preview.managed_snapshot.as_deref(),
        preview.auth_snapshot.as_deref(),
        preview.stash_snapshot.as_deref(),
        preview.takeover_snapshot.as_deref(),
    )
    .await
    .expect_err("a backup that changed after preview is rejected");

    assert!(
        error.to_string().contains("托管账号备份"),
        "the error names the managed backup (and fires before any token fetch): {error}"
    );
    assert_eq!(
        live_auth_json(),
        json!({ "OPENAI_API_KEY": PLACEHOLDER_KEY }),
        "nothing was written"
    );
}

/// review #10342（补）：解析不了的登录暂存不能当空暂存用。
///
/// 预览到提交之间这个文件没变，摘要校验会放行；只有写入路径自己拒绝，才守得住暂存里还读得
/// 出来的登录不被「只剩当前 Key」覆盖。拒绝发生在取凭据之前（不联网、不轮换令牌）。
#[tokio::test(flavor = "current_thread")]
#[allow(
    clippy::await_holding_lock,
    reason = "the test HOME and settings are process-global; the guard must span the async calls"
)]
async fn issue_8390_restore_managed_refuses_an_unreadable_stash() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let state = seed_old_site();

    // 截断的暂存：里面那条 account:account-1 还看得出多半能救，但解析不了。
    let broken = concat!(
        r#"{"logins":{"account:account-1":{"auth_mode":"chatgpt","#,
        r#""tokens":{"refresh_token":"salvageable"}}},"#
    )
    .to_string();
    write_home_file(".cc-switch/codex-login-stash.json", &broken);

    // 预览就在坏文件上做：这正是「从预览到提交没变」的现场。
    let preview = codex_recovery::preview(&state.codex_oauth_manager)
        .await
        .expect("preview");
    assert!(
        preview.candidates.is_empty(),
        "a truncated stash offers nothing"
    );
    assert!(
        preview.stash_snapshot.is_some(),
        "the broken bytes are the snapshot"
    );

    let error = codex_recovery::restore_managed(
        &state.db,
        &state.codex_oauth_manager,
        "account-unknown",
        None,
        preview.context_snapshot.as_deref(),
        preview.managed_snapshot.as_deref(),
        preview.auth_snapshot.as_deref(),
        preview.stash_snapshot.as_deref(),
        preview.takeover_snapshot.as_deref(),
    )
    .await
    .expect_err("an unreadable stash stops the managed restore");

    assert!(error.to_string().contains("登录暂存"), "{error}");
    assert!(error.to_string().contains("无法解析"), "{error}");
    assert_eq!(
        std::fs::read_to_string(home().join(".cc-switch/codex-login-stash.json"))
            .expect("stash still there"),
        broken,
        "the broken stash is not rewritten as a nearly empty one"
    );
    assert_eq!(
        live_auth_json(),
        json!({ "OPENAI_API_KEY": PLACEHOLDER_KEY }),
        "auth.json is untouched"
    );
    assert!(
        !home().join(".cc-switch/codex_oauth_auth.json").exists(),
        "no managed backup was written"
    );
}

/// review #8390 第 1 条：还原出去的登录要从暂存里**取走**，否则 Codex 刷新轮换令牌之后，
/// 用户再点一次恢复会把已经作废的旧令牌写回去。
#[tokio::test(flavor = "current_thread")]
#[allow(
    clippy::await_holding_lock,
    reason = "the test HOME and settings are process-global; the guard must span the async calls"
)]
async fn issue_8390_restore_consumes_the_stashed_login() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let state = seed_old_site();

    let preview = codex_recovery::preview(&state.codex_oauth_manager)
        .await
        .expect("preview");
    let candidate = preview.candidates.first().expect("candidate").id.clone();
    codex_recovery::restore_stash(
        &state.db,
        &candidate,
        preview.auth_snapshot.as_deref(),
        preview.stash_snapshot.as_deref(),
        preview.takeover_snapshot.as_deref(),
    )
    .expect("restore");

    // 暂存里那份登录已经被取走：只剩当前 Key 的槽位。
    let stash = stash_json();
    assert!(
        !stash["logins"]
            .as_object()
            .expect("logins")
            .contains_key("account:account-1"),
        "the restored login is consumed, got {stash}"
    );
    // `last` 不能继续指向一条已经被取走的身份：否则「跟随 Codex 登录」的卡会拿它去取，
    // 什么也取不到。
    assert_ne!(
        stash["last"].as_str(),
        Some("account:account-1"),
        "last no longer points at a consumed login, got {stash}"
    );

    // 再点一次恢复：候选已经不在，直接拒绝（而不是把旧令牌写回去）。
    let second = codex_recovery::preview(&state.codex_oauth_manager)
        .await
        .expect("preview");
    assert!(
        second.candidates.is_empty(),
        "the restored login is no longer offered"
    );
    let error = codex_recovery::restore_stash(&state.db, &candidate, None, None, None)
        .expect_err("a consumed login cannot be restored again");
    // 拒绝的理由可以是「候选不在了」，也可以是「auth.json 已经不是占位」——两者都不写文件。
    assert!(
        error.to_string().contains("不在暂存里") || error.to_string().contains("不需要恢复"),
        "the error explains why: {error}"
    );
    assert_eq!(live_auth_json(), oauth_login(), "nothing was rewritten");
}

/// review #8390 第 3 条：证明跟着 Key 走。证明记的是**另一张卡**、live 里是同一份 Key 时，
/// 退出仍要认得出这是占位，把被顶掉的登录还回来。
#[tokio::test(flavor = "current_thread")]
#[allow(
    clippy::await_holding_lock,
    reason = "the test HOME and settings are process-global; the guard must span the async calls"
)]
async fn issue_8390_a_proof_from_another_card_still_restores_the_login() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let state = seed_old_site();

    // 真实进入路由：写出占位和证明（此时证明记的是 codex-official）。
    let mut config = state
        .db
        .get_global_proxy_config()
        .await
        .expect("proxy config");
    config.listen_port = 0;
    state
        .db
        .update_global_proxy_config(config)
        .await
        .expect("ephemeral port");
    cc_switch_lib::mode::controller::enter(&state, &AppType::Codex, false)
        .await
        .expect("enter routing");

    // 接管期间用户切到另一张卡：证明里的行被改成 codex-team（同一份 Key），live 不变。
    let proof: Value = serde_json::from_str(
        &std::fs::read_to_string(home().join(".cc-switch/codex-auth-takeover.json"))
            .expect("proof"),
    )
    .expect("parse proof");
    assert_eq!(proof["provider_id"], "codex-official");
    write_home_file(
        ".cc-switch/codex-auth-takeover.json",
        &json!({
            "version": 2,
            "key_sha256": proof["key_sha256"],
            "intent": "takeover",
            "provider_id": "codex-team",
            "displaced": "account:account-1",
        })
        .to_string(),
    );

    cc_switch_lib::mode::controller::exit(&state, &AppType::Codex)
        .await
        .expect("exit routing");

    assert_eq!(
        live_auth_json(),
        oauth_login(),
        "the proof is bound to the key, not to the card"
    );
    assert!(
        !home().join(".cc-switch/codex-auth-takeover.json").exists(),
        "the proof is spent"
    );
    cc_switch_lib::mode::controller::exit_all(&state)
        .await
        .expect("exit all");
}

/// review #8390 第 5 条：恢复时当前那份 Key 会进共享槽，原来的另一份进归档槽——两份都在
/// 本机，而且下次切回 API Key 卡写回的是**当前**那份。
#[tokio::test(flavor = "current_thread")]
#[allow(
    clippy::await_holding_lock,
    reason = "the test HOME and settings are process-global; the guard must span the async calls"
)]
async fn issue_8390_both_keys_survive_a_restore() {
    let _guard = test_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let state = seed_old_site();

    // 暂存的共享槽里先放一份**别的** Key（先切过另一张卡）。
    let older = json!({ "OPENAI_API_KEY": "sk-older-card" });
    let mut stash: Value = stash_json();
    stash["logins"]["api-key"] = older.clone();
    write_home_file(".cc-switch/codex-login-stash.json", &stash.to_string());

    let preview = codex_recovery::preview(&state.codex_oauth_manager)
        .await
        .expect("preview");
    let candidate = preview.candidates.first().expect("candidate").id.clone();
    codex_recovery::restore_stash(
        &state.db,
        &candidate,
        preview.auth_snapshot.as_deref(),
        preview.stash_snapshot.as_deref(),
        preview.takeover_snapshot.as_deref(),
    )
    .expect("restore");

    let stash = stash_json();
    let logins = stash["logins"].as_object().expect("logins");
    assert_eq!(
        logins["api-key"],
        json!({ "OPENAI_API_KEY": PLACEHOLDER_KEY }),
        "the current key goes to the shared slot"
    );
    let archived = logins
        .keys()
        .find(|key| key.starts_with("api-key:"))
        .expect("the older key is archived");
    assert_eq!(logins[archived], older, "the older key is not lost");
    assert_eq!(logins.len(), 2, "both keys survive");
}
