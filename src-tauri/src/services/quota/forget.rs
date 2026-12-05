//! 清快照：账号被删除 / 登出，或者卡片关掉、删掉了额度查询之后，仓库里对应的快照立即清除，
//! 不等下一次托盘重建。
//!
//! 账号键跨卡片、跨应用共用（授权中心的账号行也读它），所以只在账号本身没了时清；
//! 卡片这边只清这个应用自己的键：客户端登录、按供应商存的脚本结果。

use std::collections::{HashMap, HashSet};

use super::key::{QuotaAccountService, QuotaSourceKey};
use super::source::{resolve, QuotaRuntime};
use super::store::QuotaStore;
use crate::app_config::AppType;
use crate::provider::Provider;

/// 授权中心的一个账号被删除（或它的登录被移出列表）：清掉它的快照。
pub fn forget_account(store: &QuotaStore, service: QuotaAccountService, account_id: &str) {
    store.invalidate(&QuotaSourceKey::account(service, account_id));
}

/// 一个服务的账号全部登出：清掉这个服务下所有账号的快照。
pub fn forget_service_accounts(store: &QuotaStore, service: QuotaAccountService) {
    store.remove_where(
        |key| matches!(key, QuotaSourceKey::Account { service: owner, .. } if *owner == service),
    );
}

/// 客户端换了登录的号（授权中心切号、切到绑了别的号的卡）：客户端登录键下那份额度是
/// 上一个号的，立即清掉。开了「只手动查询额度」时没有自动查询来换掉它，不清就会一直显示
/// 上一个号的额度。
pub fn forget_client_login(store: &QuotaStore, app: &AppType) {
    store.invalidate(&QuotaSourceKey::client_login(app.clone()));
    // Antigravity 另记着那份额度是替哪个号查的：条目没了，归属也不留
    if *app == AppType::Agy {
        super::fetch::forget_agy_client_login_owner();
    }
}

/// 一个应用的供应商改过或删过之后：这个应用下已经没有卡指向的快照清掉（关了用量查询、
/// 换成别的来源、卡被删）。`providers` 是这个应用现在的全部供应商。
///
/// 仍有别的卡在用的客户端登录键不动；账号键不在这里清（见 [`forget_account`]）。
///
/// 卡还在查、但查它用的配置改了（用量配置、请求地址、Key）的按供应商存的快照也清掉：
/// 所有改卡的入口写完之后都调这里，所以保存后下一次问就是按新配置重查，不在间隔内接着
/// 给旧配置查到的额度。只改查询间隔不算改配置。
pub fn forget_unused<'a>(
    store: &QuotaStore,
    app: &AppType,
    providers: impl IntoIterator<Item = &'a Provider>,
    runtime: &QuotaRuntime,
) {
    let mut in_use = HashSet::new();
    let mut revisions = HashMap::new();
    for provider in providers {
        let Some(source) = resolve(app, provider, runtime) else {
            continue;
        };
        let Some(key) = source.key.clone() else {
            continue;
        };
        if let Some(revision) = source.revision() {
            revisions.insert(key.clone(), revision.to_string());
        }
        in_use.insert(key);
    }
    store.remove_where(|key| {
        let owner = match key {
            QuotaSourceKey::ClientLogin { app } | QuotaSourceKey::Provider { app, .. } => app,
            QuotaSourceKey::Account { .. } => return false,
        };
        owner == app && !in_use.contains(key)
    });
    // 卡还指着这个键、但查它的配置改了（用量配置、地址、Key）：那份快照是照旧配置查的
    store.forget_other_revisions(&revisions);
}

/// 启动时读回来的仓库里，按供应商存的结果只留卡还在的：`existing` 是这个应用现在全部
/// 供应商的 id。应用关着的时候卡可能在别处没了（恢复备份、云同步换了整库），那时没有
/// 人来清它的快照。
///
/// 只看卡在不在，不解析来源（启动这一刻授权中心、客户端登录的状态还没读全）：卡还在但
/// 已经不指向它的快照、客户端登录的键，留给卡下一次改动时的 [`forget_unused`]；账号键
/// 跟着账号走（[`forget_account`]）。都没人清的，太久没查过的条目下次载入时不要
/// （见 `QuotaStore::open`）。
pub fn forget_missing_providers(store: &QuotaStore, app: &AppType, existing: &HashSet<&str>) {
    store.remove_where(|key| {
        matches!(
            key,
            QuotaSourceKey::Provider { app: owner, provider_id }
                if owner == app && !existing.contains(provider_id.as_str())
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::subscription::SubscriptionQuota;
    use serde_json::json;

    fn seed(store: &QuotaStore, key: &QuotaSourceKey) {
        match key.shape() {
            super::super::store::QuotaShape::Script => store.seed(
                key.clone(),
                crate::provider::UsageResult {
                    failure_kind: None,
                    success: true,
                    data: None,
                    error: None,
                },
            ),
            _ => store.seed(key.clone(), SubscriptionQuota::not_found("test")),
        }
    }

    fn account(service: QuotaAccountService, id: &str) -> QuotaSourceKey {
        QuotaSourceKey::account(service, id)
    }

    const ALL_SERVICES: [QuotaAccountService; 8] = [
        QuotaAccountService::Codex,
        QuotaAccountService::Claude,
        QuotaAccountService::Xai,
        QuotaAccountService::Agy,
        QuotaAccountService::Copilot,
        QuotaAccountService::Kimi,
        QuotaAccountService::Codebuddy,
        QuotaAccountService::Workbuddy,
    ];

    #[test]
    fn removing_an_account_drops_only_its_snapshot() {
        for service in ALL_SERVICES {
            let store = QuotaStore::new();
            let removed = account(service, "gone");
            let kept = account(service, "stays");
            let same_id_elsewhere = account(
                if service == QuotaAccountService::Codex {
                    QuotaAccountService::Claude
                } else {
                    QuotaAccountService::Codex
                },
                "gone",
            );
            for key in [&removed, &kept, &same_id_elsewhere] {
                seed(&store, key);
            }

            forget_account(&store, service, "gone");

            assert!(!store.contains(&removed), "{service:?}");
            assert!(store.contains(&kept), "{service:?}");
            assert!(store.contains(&same_id_elsewhere), "{service:?}");
        }
    }

    #[test]
    fn switching_the_client_login_drops_only_that_apps_client_login_snapshot() {
        let store = QuotaStore::new();
        let previous_login = QuotaSourceKey::client_login(AppType::Agy);
        let kept = [
            QuotaSourceKey::client_login(AppType::Claude),
            account(QuotaAccountService::Agy, "alice"),
            QuotaSourceKey::provider(AppType::Agy, "relay"),
        ];
        seed(&store, &previous_login);
        for key in &kept {
            seed(&store, key);
        }

        forget_client_login(&store, &AppType::Agy);

        assert!(!store.contains(&previous_login));
        for key in &kept {
            assert!(store.contains(key), "{key:?}");
        }
        // 本来就没有快照时再清一次也没事
        forget_client_login(&store, &AppType::Agy);
    }

    #[test]
    fn removing_an_account_also_drops_the_trimmed_key() {
        let store = QuotaStore::new();
        let key = account(QuotaAccountService::Claude, "work:org");
        seed(&store, &key);

        forget_account(&store, QuotaAccountService::Claude, " work:org ");

        assert!(!store.contains(&key));
    }

    #[test]
    fn signing_out_of_a_service_drops_all_its_accounts() {
        let store = QuotaStore::new();
        let codex_a = account(QuotaAccountService::Codex, "a");
        let codex_b = account(QuotaAccountService::Codex, "b");
        let xai = account(QuotaAccountService::Xai, "a");
        let client = QuotaSourceKey::client_login(AppType::Codex);
        for key in [&codex_a, &codex_b, &xai, &client] {
            seed(&store, key);
        }

        forget_service_accounts(&store, QuotaAccountService::Codex);

        assert!(!store.contains(&codex_a));
        assert!(!store.contains(&codex_b));
        assert!(store.contains(&xai));
        assert!(store.contains(&client));
    }

    /// 一张第三方卡，用量脚本开着或关着。
    fn script_card(id: &str, enabled: bool) -> Provider {
        serde_json::from_value(json!({
            "id": id,
            "name": id,
            "category": "third_party",
            "settingsConfig": { "env": { "ANTHROPIC_BASE_URL": "https://relay.example.test" } },
            "meta": {
                "usage_script": { "enabled": enabled, "language": "javascript", "code": "" },
            },
        }))
        .expect("provider fixture")
    }

    /// 没绑账号的 Claude 官方卡，开着官方订阅额度查询：读客户端登录的额度。
    fn official_card(id: &str) -> Provider {
        serde_json::from_value(json!({
            "id": id,
            "name": id,
            "category": "official",
            "settingsConfig": { "env": {} },
            "meta": {
                "usage_script": {
                    "enabled": true,
                    "language": "javascript",
                    "code": "",
                    "templateType": "official_subscription",
                },
            },
        }))
        .expect("provider fixture")
    }

    #[test]
    fn turning_a_cards_query_off_drops_its_provider_snapshot() {
        let runtime = QuotaRuntime::default();
        let store = QuotaStore::new();
        let on = script_card("on", true);
        let off = script_card("off", false);
        assert!(resolve(&AppType::Claude, &on, &runtime).is_some());
        assert!(resolve(&AppType::Claude, &off, &runtime).is_none());

        let on_key = QuotaSourceKey::provider(AppType::Claude, "on");
        let off_key = QuotaSourceKey::provider(AppType::Claude, "off");
        let deleted_key = QuotaSourceKey::provider(AppType::Claude, "deleted");
        let other_app = QuotaSourceKey::provider(AppType::Codex, "off");
        let bound_account = account(QuotaAccountService::Codex, "acct");
        for key in [&on_key, &off_key, &deleted_key, &other_app, &bound_account] {
            seed(&store, key);
        }

        forget_unused(&store, &AppType::Claude, [&on, &off], &runtime);

        assert!(store.contains(&on_key));
        assert!(!store.contains(&off_key));
        assert!(!store.contains(&deleted_key));
        // 别的应用、账号键不归这个应用的卡片管
        assert!(store.contains(&other_app));
        assert!(store.contains(&bound_account));
    }

    #[test]
    fn client_login_snapshot_goes_once_no_card_uses_it() {
        let runtime = QuotaRuntime::default();
        let store = QuotaStore::new();
        let client = QuotaSourceKey::client_login(AppType::Claude);
        let other_app = QuotaSourceKey::client_login(AppType::Codex);
        seed(&store, &client);
        seed(&store, &other_app);

        let official = official_card("official");
        let relay = script_card("relay", true);
        assert_eq!(
            resolve(&AppType::Claude, &official, &runtime).and_then(|source| source.key),
            Some(client.clone())
        );

        // 还有一张卡在查客户端登录的额度：别的卡改了不动它
        forget_unused(&store, &AppType::Claude, [&official, &relay], &runtime);
        assert!(store.contains(&client));

        // 那张卡删了，只剩第三方脚本卡
        forget_unused(&store, &AppType::Claude, [&relay], &runtime);

        assert!(!store.contains(&client));
        assert!(store.contains(&other_app));
    }

    #[test]
    fn provider_snapshots_of_missing_cards_are_dropped_at_startup() {
        let store = QuotaStore::new();
        let kept = QuotaSourceKey::provider(AppType::Claude, "kept");
        let gone = QuotaSourceKey::provider(AppType::Claude, "gone");
        let other_app = QuotaSourceKey::provider(AppType::Codex, "gone");
        let login = QuotaSourceKey::client_login(AppType::Claude);
        let account = QuotaSourceKey::account(QuotaAccountService::Codex, "gone");
        for key in [&kept, &gone, &other_app, &login, &account] {
            seed(&store, key);
        }
        forget_missing_providers(&store, &AppType::Claude, &HashSet::from(["kept"]));
        assert!(!store.contains(&gone));
        for key in [&kept, &other_app, &login, &account] {
            assert!(store.contains(key), "{key:?}");
        }
    }

    /// 改了卡的用量配置 / 地址 / Key 并保存之后，仓库里照旧配置查的那份不再用：改卡的入口
    /// 写完都调 `forget_unused`，它把这张卡的快照清掉；没经它的入口（导入、恢复备份）由
    /// 刷新入口在下一次问的时候认出来——间隔内也重查，查不成也不拿旧的当「上一次的结果」。
    /// 只改查询间隔不算改配置。
    #[tokio::test]
    async fn a_card_whose_usage_config_changed_is_queried_again() {
        use crate::services::quota::refresh::{refresh_with, QuotaTrigger};
        use crate::services::quota::{QuotaFetchError, QuotaRaw};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let card = |code: &str, key: &str, interval: u64| -> Provider {
            serde_json::from_value(json!({
                "id": "relay",
                "name": "Relay",
                "category": "third_party",
                "settingsConfig": { "env": {
                    "ANTHROPIC_BASE_URL": "https://relay.example.test",
                    "ANTHROPIC_AUTH_TOKEN": key,
                } },
                "meta": { "usage_script": {
                    "enabled": true, "language": "javascript", "code": code,
                    "autoQueryInterval": interval,
                } },
            }))
            .expect("provider fixture")
        };
        let runtime = QuotaRuntime::default();
        let app = AppType::Claude;
        let key = QuotaSourceKey::provider(app.clone(), "relay");
        let store = QuotaStore::new();
        let fetches = AtomicUsize::new(0);
        // 自动发起、间隔一小时的一次刷新：`fails` 时取数以传输层报错告终
        let ask = |provider: &Provider, fails: bool| {
            let request = resolve(&app, provider, &runtime)
                .and_then(|source| source.request())
                .expect("a script card queries");
            let (store, fetches) = (&store, &fetches);
            async move {
                refresh_with(
                    store,
                    false,
                    &request,
                    Duration::from_secs(3600),
                    QuotaTrigger::Auto,
                    None,
                    || async {
                        fetches.fetch_add(1, Ordering::SeqCst);
                        if fails {
                            return Err(QuotaFetchError::transient("offline"));
                        }
                        let result: crate::provider::UsageResult =
                            serde_json::from_value(json!({ "success": true, "data": [] }))
                                .expect("usage fixture");
                        Ok(QuotaRaw::from(result).into())
                    },
                )
                .await
            }
        };
        let fetched = || fetches.load(Ordering::SeqCst);

        let original = card("return 1", "sk-old", 5);
        assert!(ask(&original, false).await.unwrap().fetched);
        assert!(
            !ask(&original, false).await.unwrap().fetched,
            "间隔内不重查"
        );
        assert_eq!(fetched(), 1);

        // 只改了间隔：还是那份配置查的
        let slower = card("return 1", "sk-old", 30);
        forget_unused(&store, &app, [&slower], &runtime);
        assert!(store.contains(&key));
        assert!(!ask(&slower, false).await.unwrap().fetched);

        // 改了脚本并保存（保存的入口调 forget_unused）：快照清掉，下一次问就重查
        let edited = card("return 2", "sk-old", 30);
        forget_unused(&store, &app, [&edited], &runtime);
        assert!(!store.contains(&key), "照旧配置查的那份不留");
        assert!(ask(&edited, false).await.unwrap().fetched);
        assert_eq!(fetched(), 2);

        // 换了 Key、没经 forget_unused（导入、恢复备份）：下一次问的时候认出来，间隔内也
        // 重查；这次没查成也不拿旧配置的结果顶着
        let rekeyed = card("return 2", "sk-new", 30);
        assert!(ask(&rekeyed, true).await.is_err());
        assert_eq!(fetched(), 3);
        let entry = store.get(&key).expect("the failed attempt is recorded");
        assert!(!entry.raw().success(), "旧配置查到的数据没有留着");
        // 配置没再变：照常按间隔
        store.invalidate(&key);
        assert!(ask(&rekeyed, false).await.unwrap().fetched);
        assert!(!ask(&rekeyed, false).await.unwrap().fetched);
        assert_eq!(fetched(), 4);

        // 指纹是摘要：仓库里、落盘的条目里看不到 Key 和脚本
        let source = resolve(&app, &rekeyed, &runtime).unwrap();
        let revision = source.revision().expect("provider-keyed sources have one");
        assert!(!revision.contains("sk-new") && revision.len() == 24);
    }

    /// Qoder CLI 查额度用的地址和 Key 来自所选版本自己的 settings.json（卡片存库的那份只是
    /// 副本）：在 Qoder 里改了那份配置、或在设置里换了版本（国际版 / 中国版），照旧配置查的
    /// 快照不留；别的没变时照常留着。别的应用不看这份原生配置。
    #[test]
    fn qoder_snapshots_follow_the_edition_and_its_native_config() {
        use crate::services::quota::source::QoderNative;

        let card: Provider = serde_json::from_value(json!({
            "id": "relay", "name": "Relay",
            "settingsConfig": {"baseUrl": "https://relay.example/v1", "apiKey": "sk-db"},
            "meta": {"usage_script": {
                "enabled": true, "language": "javascript", "code": "return 1",
                "templateType": "balance",
            }},
        }))
        .unwrap();
        let native = |edition: &str, key: &str| QuotaRuntime {
            qoder_native: Some(QoderNative {
                edition: edition.to_string(),
                providers: [(
                    "relay".to_string(),
                    json!({"baseUrl": "https://relay.example/v1", "apiKey": key}),
                )]
                .into(),
            }),
            ..QuotaRuntime::default()
        };
        let app = AppType::Qoder;
        let key = QuotaSourceKey::provider(app.clone(), "relay");
        let revision = |runtime: &QuotaRuntime| {
            resolve(&app, &card, runtime)
                .and_then(|source| source.revision().map(str::to_string))
                .expect("provider-keyed sources have a revision")
        };
        let global = native("global", "sk-native");
        let store = QuotaStore::new();
        let queried = |runtime: &QuotaRuntime| {
            seed(&store, &key);
            store.tag_revision(&key, &revision(runtime));
        };

        queried(&global);
        forget_unused(&store, &app, [&card], &global);
        assert!(store.contains(&key), "配置没变：留着");

        // 在 Qoder 里换了 Key
        forget_unused(&store, &app, [&card], &native("global", "sk-rotated"));
        assert!(!store.contains(&key), "原生配置改了：照旧 Key 查的那份不留");

        // 设置里从国际版换到中国版：同一张卡在另一个版本里是另一份配置
        queried(&global);
        forget_unused(&store, &app, [&card], &native("cn", "sk-native"));
        assert!(!store.contains(&key), "换了版本：上一个版本查的那份不留");

        // 原生配置这次没读到：不知道变没变，不给指纹，快照留着；读回来还是那份就接着用
        queried(&global);
        let unreadable = QuotaRuntime::default();
        assert!(unreadable.qoder_native.is_none());
        assert_eq!(
            resolve(&app, &card, &unreadable).and_then(|s| s.revision().map(str::to_string)),
            None
        );
        forget_unused(&store, &app, [&card], &unreadable);
        assert!(store.contains(&key), "读不到原生配置：不当成配置改了");
        forget_unused(&store, &app, [&card], &global);
        assert!(store.contains(&key), "读回来还是那份：留着");
        // 读不到的那段时间里其实改了：读回来就对不上，照旧清掉
        forget_unused(&store, &app, [&card], &unreadable);
        forget_unused(&store, &app, [&card], &native("global", "sk-rotated"));
        assert!(!store.contains(&key));

        // 指纹是摘要，看不出 Key
        assert!(!revision(&global).contains("sk-native") && revision(&global).len() == 24);
        // 别的应用的指纹不受 Qoder 原生配置影响
        let elsewhere = |runtime: &QuotaRuntime| {
            resolve(&AppType::Claude, &card, runtime)
                .and_then(|source| source.revision().map(str::to_string))
        };
        assert_eq!(elsewhere(&global), elsewhere(&native("cn", "sk-other")));
    }
}
