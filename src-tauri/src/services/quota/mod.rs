//! 额度快照仓库：按来源键存放各家额度查询的最近一次结果（写穿式）。
//!
//! 各额度查询命令、托盘悬停、托盘面板都经统一刷新入口（[`refresh`]）取数，结果由它写入；
//! 系统托盘和主窗口读它。仓库整份落盘（应用配置目录下的一个文件，见 `persist`），启动时
//! 读回：重启后不用等下一次查询就有上次的结果，新不新、失败怎么显示按记下的时间接着算。
//! 额度只落在这一个文件里，读写它的只有落盘模块——
//! `tests::quota_store_file_is_written_only_here` 守着。
//!
//! 快照画成什么（档位、百分比、重置时间、余额、失败原因）只在 `view` 里解释一遍，给出与
//! 语言无关的 [`QuotaPresentation`]（[`view_for_key`]）；托盘和别的
//! 展示面只把它写成文字。
//!
//! 什么时候真的去查（「只手动查询额度」、复用窗口、强制刷新）只在刷新入口决定，仓库也只有
//! 它写：`tests::quota_is_written_only_through_refresh` 守着这条边界。
//!
//! 额度快照只放在这里：`tests::quota_snapshots_stay_in_quota_store` 会在别的文件自己
//! 攒一份额度缓存时让构建失败。
//!
//! 账号被删除 / 登出、卡片关掉或删掉额度查询、客户端换了登录的号之后，对应快照经
//! [`forget_account`]、[`forget_service_accounts`]、[`forget_unused`]、
//! [`forget_client_login`] 立即清除。
//!
//! “这张卡的额度属于谁”也只在这里解析（[`resolve`]）：托盘、脚本查询的写仓库处、供应商卡片
//! 用的是同一份结果，`tests::quota_source_is_resolved_only_here` 守着这条边界。

mod copilot;
mod failure;
mod fetch;
mod forget;
mod interval;
mod key;
mod persist;
mod refresh;
mod source;
mod store;
mod view;

#[cfg(test)]
pub(crate) use copilot::tests::usage as copilot_usage_fixture;
#[cfg(test)]
pub(crate) use copilot::CopilotQuota;
#[cfg(test)]
pub(crate) use failure::KEEP_LAST_GOOD_MS;
pub use failure::{classify, QuotaFailureKind, QuotaFetchError};
#[cfg(test)]
pub(crate) use fetch::workbuddy_quota_with;
pub use forget::{
    forget_account, forget_client_login, forget_missing_providers, forget_service_accounts,
    forget_unused,
};
pub use interval::{SourceIntervals, TRAY_HOVER_COALESCE};
pub use key::{QuotaAccountService, QuotaSourceKey};
pub use refresh::{
    last_known_view, preview_view, read, refresh, refresh_key_view, refresh_view, QuotaRequest,
    QuotaTrigger,
};
#[cfg(test)]
pub(crate) use source::QuotaDisplay;
pub use source::{
    resolve, resolve_as_enabled, resolve_identified, QuotaRuntime, QuotaSource, QuotaSourceSummary,
};
pub use store::{QuotaEntrySummary, QuotaRaw, QuotaShape, QuotaStore};
#[cfg(test)]
pub(crate) use tests::production_part;
#[cfg(test)]
pub(crate) use view::QuotaViewFailure;
pub use view::{
    is_almost_out, view_for_key, worst_left, CopilotItem, QuotaLineSubject, QuotaLineValue,
    QuotaPresentation, QuotaViewLine, QuotaViewStatus, TierGroup, WARN_BELOW_PERCENT,
};
#[cfg(test)]
pub(crate) use view::{
    presentation_of, presentation_of_transport_error, CardTierGroup, QuotaPlanDetail,
    QuotaPlanKind, QuotaPlanTier, QuotaReportedTier, QuotaUnavailableReason,
};

#[cfg(test)]
mod tests {
    /// 允许直接持有额度快照 map 的目录：只有本模块。
    const OWNER_DIR: &str = "services/quota";
    /// `AppState` 是仓库唯一的持有者，只有它可以新建。
    const STORE_HOLDER: &str = "store.rs";
    const FORBIDDEN_CONSTRUCTION: &[&str] = &["QuotaStore::new(", "QuotaStore::default("];
    const FORBIDDEN_CACHE_TYPES: &[&str] = &[
        "struct UsageCache",
        "UsageCache::",
        "UsageCache>",
        "&UsageCache",
    ];
    const MAP_TYPES: &[&str] = &["HashMap<", "BTreeMap<", "DashMap<"];
    const QUOTA_VALUES: &[&str] = &[
        "SubscriptionQuota>",
        "UsageResult>",
        "CopilotQuota>",
        "CopilotUsageResponse>",
        "QuotaEntry>",
        "QuotaRaw>",
        "CodebuddyQuota>",
        "WorkBuddyQuota>",
    ];

    const CFG_TEST: &str = "#[cfg(test)]";
    /// 花括号各只写这一处：本文件自己也要过这个扫描，字面量里的花括号得成对。
    const OPEN_BRACE: u8 = b'{';
    const CLOSE_BRACE: u8 = b'}';

    /// 生产代码：把每个 `#[cfg(test)]` 和紧跟着的那一项（`mod … { … }`、函数、`use …;`、
    /// 结构体字段、枚举成员）抹成空白，其余原样留着——文件中间有一段测试代码，后面的生产
    /// 代码照样要查。换行保留，行号对得上原文件。
    pub(crate) fn production_part(source: &str) -> String {
        let bytes = source.as_bytes();
        let mut out = String::with_capacity(source.len());
        let mut kept_from = 0;
        let mut search_from = 0;
        while let Some(found) = source[search_from..].find(CFG_TEST) {
            let start = search_from + found;
            // 这一项到哪里结束：先遇到 `;` 就到它，先遇到 `{` 就到配对的 `}`。挂在字段、
            // 成员、参数上的到这一项后面的 `,`；后面没有逗号（最后一项）时到外层的右括号
            // 为止，那个括号是外层的，留着。圆括号、方括号、尖括号里的逗号不算这一项的结束。
            let mut braces = 0usize;
            let mut nested = 0usize;
            let mut end = bytes.len();
            let item = start + CFG_TEST.len();
            for (offset, byte) in bytes[item..].iter().copied().enumerate() {
                let at = item + offset;
                let top = braces == 0 && nested == 0;
                if byte == OPEN_BRACE {
                    braces += 1;
                } else if byte == CLOSE_BRACE && braces > 0 {
                    braces -= 1;
                    if braces == 0 && nested == 0 {
                        end = at + 1;
                        break;
                    }
                } else if top && (byte == CLOSE_BRACE || byte == b')' || byte == b']') {
                    end = at;
                    break;
                } else if top && (byte == b';' || byte == b',') {
                    end = at + 1;
                    break;
                } else if braces == 0 && matches!(byte, b'(' | b'[' | b'<') {
                    nested += 1;
                } else if braces == 0 && nested > 0 && matches!(byte, b')' | b']' | b'>') {
                    // `->`、`=>` 里的 `>` 不是括号
                    if byte != b'>' || !matches!(bytes[at - 1], b'-' | b'=') {
                        nested -= 1;
                    }
                }
            }
            out.push_str(&source[kept_from..start]);
            out.extend(source[start..end].chars().filter(|c| *c == '\n'));
            kept_from = end;
            search_from = end;
        }
        out.push_str(&source[kept_from..]);
        out
    }

    #[test]
    fn production_part_drops_only_the_test_items() {
        let source = "fn a() {}\n\
            #[cfg(test)]\nmod tests {\n    fn t() { let _ = QuotaStore::new(); }\n}\n\
            fn b() {}\n\
            #[cfg(test)]\nuse helper::seed;\n\
            #[cfg(test)]\npub fn seed(&self) {\n    self.put(1);\n}\n\
            fn c() {}\n";
        let production = production_part(source);
        for kept in ["fn a() {}", "fn b() {}", "fn c() {}"] {
            assert!(production.contains(kept), "{kept}");
        }
        for dropped in ["QuotaStore::new", "helper::seed", "self.put", "cfg(test)"] {
            assert!(!production.contains(dropped), "{dropped}");
        }
        assert_eq!(
            production.lines().count(),
            source.lines().count(),
            "行号不变"
        );
        assert_eq!(
            production.lines().position(|line| line == "fn c() {}"),
            source.lines().position(|line| line == "fn c() {}")
        );
    }

    /// `#[cfg(test)]` 挂在结构体字段、枚举成员上：只抹这一项（到它后面的逗号，或者外层的
    /// 右括号之前），后面的字段、整个文件余下的生产代码都要留着接着查。
    #[test]
    fn production_part_drops_only_the_field_under_cfg_test() {
        let source = "struct Manager {\n\
            \x20   client: Client,\n\
            \x20   #[cfg(test)]\n\
            \x20   overrides: Mutex<HashMap<String, (u8, u8)>>,\n\
            \x20   cache: RwLock<HashMap<String, SubscriptionQuota>>,\n\
            \x20   #[cfg(test)]\n\
            \x20   last: Option<TestProbe>\n\
            }\n\
            enum Mode {\n\
            \x20   Live,\n\
            \x20   #[cfg(test)]\n\
            \x20   Fake { reply: String },\n\
            \x20   Offline,\n\
            }\n\
            fn build(a: u8, #[cfg(test)] probe: TestProbe) -> u8 { a }\n\
            fn later() { let _ = QuotaStore::new(); }\n";
        let production = production_part(source);
        for kept in [
            "client: Client,",
            "cache: RwLock<HashMap<String, SubscriptionQuota>>,",
            "Live,",
            "Offline,",
            "fn build(a: u8, ) -> u8 { a }",
            "fn later() { let _ = QuotaStore::new(); }",
        ] {
            assert!(production.contains(kept), "{kept}\n{production}");
        }
        for dropped in ["overrides", "TestProbe", "Fake", "cfg(test)"] {
            assert!(!production.contains(dropped), "{dropped}\n{production}");
        }
        assert_eq!(
            production.matches('{').count(),
            production.matches('}').count()
        );
        assert_eq!(production.lines().count(), source.lines().count());
        // 字段后面的生产代码里藏着的私有额度缓存照样查得到
        assert!(production
            .lines()
            .any(|line| violation(line, false).is_some()));
    }

    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read src dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    fn violation(line: &str, may_construct: bool) -> Option<String> {
        if let Some(pattern) = FORBIDDEN_CACHE_TYPES.iter().find(|p| line.contains(*p)) {
            return Some((*pattern).to_string());
        }
        if !may_construct {
            if let Some(pattern) = FORBIDDEN_CONSTRUCTION.iter().find(|p| line.contains(*p)) {
                return Some((*pattern).to_string());
            }
        }
        let map = MAP_TYPES.iter().find(|p| line.contains(*p))?;
        let value = QUOTA_VALUES.iter().find(|p| line.contains(*p))?;
        Some(format!("{map}..{value}"))
    }

    #[test]
    fn violation_patterns_catch_a_private_quota_cache() {
        let caught = [
            "    codex_oauth: RwLock<HashMap<String, SubscriptionQuota>>,",
            "static CACHE: Mutex<HashMap<(AppType, String), UsageResult>> = todo!();",
            "    usage_cache: &UsageCache,",
            "let store = QuotaStore::new();",
        ];
        for line in caught {
            assert!(violation(line, false).is_some(), "{line}");
        }
        let allowed = [
            "// 经 useUsageCacheBridge 盲写回 query 缓存",
            "    quota_store: &QuotaStore,",
            "static QUERIES: Mutex<HashMap<(AppType, String), Instant>> = todo!();",
            ") -> Result<SubscriptionQuota, String> {",
        ];
        for line in allowed {
            assert_eq!(violation(line, false), None, "{line}");
        }
        assert_eq!(
            violation("quota_store: Arc::new(QuotaStore::new()),", true),
            None
        );
    }

    /// 别的文件不能自己判断额度来源：这些写法只在按用量开关、模板、绑定账号推来源时才出现。
    const FORBIDDEN_SOURCE_RULES: &[&str] = &[
        "TrayUsageSource",
        "tray_usage_source",
        "provider_uses_official_subscription",
        "queries_official_account",
        "has_usage_script_enabled",
    ];
    /// 托盘另外不能自己拼账号键、读用量开关和间隔、认官方订阅模板：都从 `quota::resolve` 拿。
    const FORBIDDEN_IN_TRAY: &[&str] = &[
        "QuotaSourceKey::account(",
        ".auto_query_interval",
        "\"official_subscription\"",
        "script.enabled",
    ];
    const TRAY: &str = "tray.rs";

    fn source_rule_violation(line: &str, in_tray: bool) -> Option<&'static str> {
        let tray_only = if in_tray { FORBIDDEN_IN_TRAY } else { &[] };
        FORBIDDEN_SOURCE_RULES
            .iter()
            .chain(tray_only)
            .find(|pattern| line.contains(*pattern))
            .copied()
    }

    #[test]
    fn source_rule_patterns_catch_a_private_source_decision() {
        let caught = [
            "enum TrayUsageSource {",
            "fn tray_usage_source(app_type: &AppType, provider: &Provider) -> Option<Source> {",
            "    if provider.has_usage_script_enabled() {",
        ];
        for line in caught {
            assert!(source_rule_violation(line, false).is_some(), "{line}");
        }
        let tray_only = [
            "let key = QuotaSourceKey::account(QuotaAccountService::Codex, id);",
            "script.template_type.as_deref() == Some(\"official_subscription\")",
            "        .map(|script| script.enabled)",
            "        .and_then(|script| script.auto_query_interval)",
        ];
        for line in tray_only {
            assert!(source_rule_violation(line, true).is_some(), "{line}");
            assert_eq!(source_rule_violation(line, false), None, "{line}");
        }
        let allowed = [
            "let key = tray_usage_key(app_type, provider, runtime);",
            "    pub auto_query_interval: Option<u64>,",
            "quota_store.invalidate(&QuotaSourceKey::client_login(app_type.clone()));",
            "    // commands::provider 的 token_plan / official_subscription 分支把每档扁平化成一条",
        ];
        for line in allowed {
            assert_eq!(source_rule_violation(line, true), None, "{line}");
        }
    }

    #[test]
    fn quota_source_is_resolved_only_here() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let owner_dir = src.join(OWNER_DIR);
        let tray = src.join(TRAY);
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        files.sort();

        let mut violations = Vec::new();
        for path in files {
            if path.starts_with(&owner_dir) || path.file_name().is_some_and(|n| n == "tests.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("read source");
            for (index, line) in production_part(&source).lines().enumerate() {
                if let Some(pattern) = source_rule_violation(line, path == tray) {
                    let relative = path.strip_prefix(&src).unwrap_or(&path);
                    violations.push(format!(
                        "src/{}:{}: `{pattern}`",
                        relative.display(),
                        index + 1
                    ));
                }
            }
        }

        assert!(
            violations.is_empty(),
            "quota source decided outside src/{OWNER_DIR}:\n  {}\n\
             Ask services::quota::resolve(app, provider, &QuotaRuntime) which key a card's \
             quota lives under (and QuotaSource::queries_official_api for the manual-only \
             policy); do not re-derive it from usage_script, templates or account bindings.",
            violations.join("\n  ")
        );
    }

    /// 写仓库的调用：只有刷新入口可以有。
    const STORE_WRITES: &[&str] = &[
        ".put(",
        ".put_error(",
        ".put_at(",
        ".put_error_at(",
        ".restore(",
        ".mark_workbuddy_not_current(",
    ];
    /// 仓库在别处的名字：`AppState.quota_store`。
    const STORE_FIELD: &str = "quota_store";
    const REFRESH_ENTRY: &str = "refresh.rs";
    const STORE_FILE: &str = "store.rs";

    /// 去掉空白后找“对额度仓库的写入”：`quota_store` 后面直接跟着写入方法（链式调用常被
    /// rustfmt 折成几行）。
    fn store_write(source: &str) -> Option<String> {
        let compact: String = source.chars().filter(|c| !c.is_whitespace()).collect();
        STORE_WRITES
            .iter()
            .map(|write| format!("{STORE_FIELD}{write}"))
            .find(|pattern| compact.contains(pattern.as_str()))
    }

    #[test]
    fn store_write_patterns_catch_a_direct_put() {
        let caught = [
            "app_state.quota_store.put(key, quota.clone());",
            "state\n    .quota_store\n    .put(\n        key,\n        raw,\n    );",
            "state.quota_store.put_error(key, &message);",
            "state.quota_store.restore(key, raw);",
        ];
        for source in caught {
            assert!(store_write(source).is_some(), "{source}");
        }
        let allowed = [
            "quota::refresh(app, key, max_age, QuotaTrigger::Auto).await",
            "quota::read(&app_state.quota_store, &key)",
            "app_state.quota_store.invalidate_all();",
            "state.quota_store.snapshot()",
        ];
        for source in allowed {
            assert_eq!(store_write(source), None, "{source}");
        }
    }

    /// 写入只经统一刷新入口：别的文件不直接写额度仓库（`put` 本来也只在本模块内可见，
    /// 这里再按源码守一道，连同模块内部——只有 `refresh.rs` 调写入方法）。
    #[test]
    fn quota_is_written_only_through_refresh() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let owner_dir = src.join(OWNER_DIR);
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        files.sort();

        let mut violations = Vec::new();
        for path in files {
            if path.file_name().is_some_and(|n| n == "tests.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("read source");
            let production = production_part(&source);
            let production = production.as_str();
            let relative = path
                .strip_prefix(&src)
                .unwrap_or(&path)
                .display()
                .to_string();
            if !path.starts_with(&owner_dir) {
                if let Some(pattern) = store_write(production) {
                    violations.push(format!("src/{relative}: `{pattern}`"));
                }
                continue;
            }
            // 模块内部：仓库本体定义写入方法，刷新入口调用它们，其余文件都不写
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if name == REFRESH_ENTRY || name == STORE_FILE {
                continue;
            }
            if let Some(write) = STORE_WRITES.iter().find(|w| production.contains(**w)) {
                violations.push(format!("src/{relative}: `{write}`"));
            }
        }

        assert!(
            violations.is_empty(),
            "quota store written outside the refresh entry:\n  {}\n\
             Fetch through services::quota::refresh(app, key, max_age, trigger) (or \
             the same entry for a command); it applies the manual-only policy and the \
             reuse window, writes the store, emits usage-cache-updated and refreshes the tray. \
             Do not put results into AppState.quota_store yourself.",
            violations.join("\n  ")
        );
    }

    /// 经统一刷新入口取数的额度命令：函数体里必须调 `quota::refresh`（或刷新后读模型的 `refresh_view` / `refresh_key_view`）。
    const QUOTA_FETCH_COMMANDS: &[&str] = &["get_quota_view", "get_source_quota_view"];
    /// 名字里带 quota / usage / balance、但不经刷新入口的命令，各有原因。
    const NOT_THROUGH_REFRESH: &[(&str, &str)] = &[
        (
            "agy_account_last_quota",
            "只读仓库里这个号上一次的结果画成什么（quota::last_known_view），不取数",
        ),
        ("quota_store_snapshot", "诊断：只读仓库的摘要和来源解析"),
        (
            "get_balance",
            "用量配置弹窗的「测试」：拿表单里还没保存的地址和 Key 试查，不属于哪张卡",
        ),
        ("get_coding_plan_quota", "同 get_balance，试查 Coding Plan"),
        (
            "testUsageScript",
            "用量配置弹窗的「测试」：试跑还没保存的脚本，不落仓库",
        ),
        ("update_pi_provider_usage_script", "保存用量配置，不取数"),
        ("get_usage_summary", "用量统计（本地会话日志），不是额度"),
        ("get_usage_summary_by_app", "用量统计，不是额度"),
        ("get_usage_trends", "用量统计，不是额度"),
        ("get_usage_first_date", "用量统计，不是额度"),
        ("get_session_usage_summary", "用量统计，不是额度"),
        ("get_session_usage_last_sync", "用量统计，不是额度"),
        ("sync_session_usage", "用量统计，不是额度"),
        ("rebuild_codex_usage", "用量统计，不是额度"),
        ("get_codex_sessions_disk_usage", "磁盘占用，不是额度"),
    ];
    const QUOTA_COMMAND_WORDS: &[&str] = &["quota", "usage", "balance"];
    const REFRESH_CALLS: &[&str] = &[
        "quota::refresh(",
        // 刷新之后顺手读出展示模型（`refresh.rs`，里面调的就是 `refresh`）
        "quota::refresh_view(",
        // 同上，按来源键（授权中心的账号、客户端登录）
        "quota::refresh_key_view(",
    ];

    /// `lib.rs` 里 `generate_handler![…]` 注册的命令名（路径的最后一段）。
    fn registered_commands(lib: &str) -> Vec<String> {
        let list = lib
            .split("generate_handler![")
            .nth(1)
            .and_then(|rest| rest.split("])").next())
            .expect("generate_handler! list in lib.rs");
        list.lines()
            .map(|line| line.split("//").next().unwrap_or_default().trim())
            .flat_map(|line| line.split(','))
            .filter_map(|path| path.trim().rsplit("::").next())
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// `fn name(` 的函数体（到配对的右花括号为止）；找不到返回 `None`。
    fn function_body<'a>(source: &'a str, name: &str) -> Option<&'a str> {
        let start = source.find(&format!("fn {name}("))?;
        let open = start + source[start..].find(OPEN_BRACE as char)?;
        let mut depth = 0usize;
        for (offset, byte) in source.as_bytes()[open..].iter().copied().enumerate() {
            if byte == OPEN_BRACE {
                depth += 1;
            } else if byte == CLOSE_BRACE {
                depth -= 1;
                if depth == 0 {
                    return Some(&source[open..=open + offset]);
                }
            }
        }
        None
    }

    #[test]
    fn command_scanners_read_names_and_bodies() {
        let lib = "x.invoke_handler(tauri::generate_handler![\n\
            commands::get_providers,\n\
            // commands::old_one,\n\
            commands::queryProviderUsage, commands::quota_store_snapshot,\n\
            crate::other::path::get_balance,\n\
            ])\n.run(commands::not_a_command)";
        assert_eq!(
            registered_commands(lib),
            [
                "get_providers",
                "queryProviderUsage",
                "quota_store_snapshot",
                "get_balance"
            ]
        );
        let source =
            "pub async fn a_quota(app: X) -> R {\n    if x { quota::refresh(a).await }\n}\n\
            pub fn b_quota() -> R { direct() }\n";
        assert!(function_body(source, "a_quota")
            .unwrap()
            .contains("quota::refresh("));
        assert_eq!(function_body(source, "b_quota"), Some("{ direct() }"));
        assert_eq!(function_body(source, "quota"), None);
    }

    /// 注册给界面的额度命令都经统一刷新入口：名单里的命令函数体必须调刷新入口；名字里带
    /// quota / usage / balance 的已注册命令必须在名单或例外表里表态。新加一个直接调取数
    /// 函数的额度命令（绕开「只手动查询额度」、复用窗口、写仓库）过不了这里。
    #[test]
    fn registered_quota_commands_fetch_through_refresh() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let lib = std::fs::read_to_string(src.join("lib.rs")).expect("read lib.rs");
        let registered = registered_commands(&lib);
        let mut files = Vec::new();
        rust_files(&src.join("commands"), &mut files);
        let sources: Vec<String> = files
            .iter()
            .map(|path| production_part(&std::fs::read_to_string(path).expect("read source")))
            .collect();
        let exempt = |name: &str| {
            NOT_THROUGH_REFRESH
                .iter()
                .any(|(exempt, _)| *exempt == name)
        };

        let mut problems = Vec::new();
        for name in QUOTA_FETCH_COMMANDS {
            if exempt(name) {
                problems.push(format!("`{name}` is in both lists"));
            }
            if !registered.iter().any(|registered| registered == name) {
                problems.push(format!("`{name}` is not registered in lib.rs"));
            }
            match sources
                .iter()
                .find_map(|source| function_body(source, name))
            {
                None => problems.push(format!("`{name}` not found under src/commands")),
                Some(body) if !REFRESH_CALLS.iter().any(|call| body.contains(call)) => {
                    problems.push(format!("`{name}` does not call quota::refresh"))
                }
                Some(_) => {}
            }
        }
        for (name, reason) in NOT_THROUGH_REFRESH {
            if reason.trim().is_empty() {
                problems.push(format!("`{name}` is exempt without a reason"));
            }
            if !registered.iter().any(|registered| registered == name) {
                problems.push(format!("`{name}` is exempt but no longer registered"));
            }
        }
        for name in &registered {
            let lower = name.to_lowercase();
            let quota_like = QUOTA_COMMAND_WORDS.iter().any(|word| lower.contains(word));
            if quota_like && !QUOTA_FETCH_COMMANDS.contains(&name.as_str()) && !exempt(name) {
                problems.push(format!(
                    "`{name}` looks like a quota command but is in neither list"
                ));
            }
        }

        assert!(
            problems.is_empty(),
            "quota commands and the refresh entry disagree:\n  {}\n\
             A command that fetches quota must go through services::quota::refresh \
             (add it to QUOTA_FETCH_COMMANDS). One that does not fetch, or fetches something \
             that is not a card's quota, goes into NOT_THROUGH_REFRESH with its reason.",
            problems.join("\n  ")
        );
    }

    /// 去掉几个函数的函数体之后的源码（函数签名留着）。同名函数有几个就去几个。
    fn without_bodies(source: &str, functions: &[&str]) -> String {
        let mut rest = source.to_string();
        for name in functions {
            let mut searched = 0;
            while let Some(found) = rest[searched..].find(&format!("fn {name}(")) {
                let at = searched + found;
                let Some(body) = function_body(&rest[at..], name).map(str::to_string) else {
                    break;
                };
                let body_at = at + rest[at..].find(&body).unwrap_or(0);
                rest.replace_range(body_at..body_at + body.len(), "");
                searched = body_at;
            }
        }
        rest
    }

    /// `needle` 作为完整的字段 / 方法名出现了几次（后面紧跟标识符字符的不算：`.quota_gate`
    /// 不是 `.quota`）。
    fn mentions(source: &str, needle: &str) -> usize {
        source
            .match_indices(needle)
            .filter(|(at, _)| {
                // 以括号结尾的写法本身就是完整的调用
                needle.ends_with('(')
                    || !source[at + needle.len()..]
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_')
            })
            .count()
    }

    /// `name(` 的调用次数：出现的次数减去 `fn name(` 的定义。
    fn calls(source: &str, name: &str) -> usize {
        mentions(source, &format!("{name}(")) - mentions(source, &format!("fn {name}("))
    }

    /// 唯一定额度间隔 / 新鲜度窗口的文件。
    const INTERVAL_FILE: &str = "services/quota/interval.rs";
    /// 额度模块里别的带时间的常量：各是什么、为什么不算刷新间隔。
    const OTHER_TIME_CONSTANTS: &[(&str, &str, &str)] = &[
        (
            "services/quota/failure.rs",
            "KEEP_LAST_GOOD_MS",
            "瞬时失败后上一次的结果还展示多久（展示规则，不决定查不查）",
        ),
        (
            "services/quota/store.rs",
            "STALE_AFTER_MS",
            "载入仓库文件时多久没查过的条目不要（清理，不决定查不查）",
        ),
        (
            "services/quota/persist.rs",
            "DEBOUNCE",
            "仓库变更后等多久写文件",
        ),
        (
            "services/quota/persist.rs",
            "VERSION",
            "仓库文件格式的版本号，不是时间",
        ),
        (
            "services/quota/persist.rs",
            "MESSAGE_MAX_CHARS",
            "落盘的报错原文留多少个字符，不是时间",
        ),
    ];
    /// 托盘这一侧：查不查只问刷新入口，自己不带时效。
    const TRAY_FILES: &[&str] = &["tray.rs", "tray_panel.rs"];

    /// 一段源码里定义的带数值类型的常量名（`const NAME: Duration / 整数`）。
    fn timed_constants(source: &str) -> Vec<String> {
        let mut names = Vec::new();
        for line in source.lines() {
            let line = line.trim_start();
            let line = line
                .strip_prefix("pub(super) ")
                .or_else(|| line.strip_prefix("pub(crate) "))
                .or_else(|| line.strip_prefix("pub "))
                .unwrap_or(line);
            let Some(rest) = line
                .strip_prefix("const ")
                .or_else(|| line.strip_prefix("static "))
            else {
                continue;
            };
            let Some((name, ty)) = rest.split_once(':') else {
                continue;
            };
            let ty = ty.trim_start();
            if [
                "Duration",
                "std::time::Duration",
                "i64",
                "u64",
                "u32",
                "usize",
            ]
            .iter()
            .any(|numeric| ty.starts_with(numeric))
            {
                names.push(name.trim().to_string());
            }
        }
        names
    }

    /// 这个文件的生产代码里，自己定额度间隔 / 新鲜度窗口的写法。
    fn interval_violations(relative: &str, production: &str) -> Vec<String> {
        let mut found = Vec::new();
        if relative == INTERVAL_FILE {
            return found;
        }
        if relative.starts_with("services/quota/") {
            for name in timed_constants(production) {
                let listed = OTHER_TIME_CONSTANTS
                    .iter()
                    .any(|(file, constant, _)| *file == relative && *constant == name);
                if !listed {
                    found.push(format!("const {name}"));
                }
            }
            // 写死的时长：只有列出来的那几个常量自己的定义里可以有
            let literal_durations = production
                .lines()
                .filter(|line| {
                    [
                        "Duration::from_secs(",
                        "Duration::from_millis(",
                        "Duration::from_mins(",
                    ]
                    .iter()
                    .any(|pattern| line.contains(pattern))
                })
                .filter(|line| {
                    // 分钟数换成时长（数来自间隔表 / 请求）不是写死的
                    !OTHER_TIME_CONSTANTS
                        .iter()
                        .any(|(file, constant, _)| *file == relative && line.contains(constant))
                })
                .count();
            if literal_durations > 0 {
                found.push("Duration::from_*(".to_string());
            }
        }
        if TRAY_FILES.contains(&relative) {
            for pattern in ["max_age", "MAX_AGE", "tray_max_age", "interactive_max_age"] {
                if production.contains(pattern) {
                    found.push(pattern.to_string());
                }
            }
        }
        // 已经删掉的按展示面 / 按服务写死的窗口，不该再回来
        for pattern in [
            "TRAY_HOVER_MAX_AGE",
            "AGY_TRAY_MAX_AGE",
            "AGY_INTERACTIVE_MAX_AGE",
            "BUDDY_MAX_AGE",
        ] {
            if production.contains(pattern) {
                found.push(pattern.to_string());
            }
        }
        found
    }

    #[test]
    fn interval_scanner_catches_a_window_of_its_own() {
        let caught = interval_violations;
        assert_eq!(
            timed_constants(
                "pub const A_MS: i64 = 1;\nconst B: Duration = x;\nconst NAME: &str = \"\";\n\
                 pub(super) static C: u64 = 2;"
            ),
            ["A_MS", "B", "C"]
        );
        // 额度模块里另起一个窗口
        assert_eq!(
            caught(
                "services/quota/refresh.rs",
                "const AGY_TRAY_MAX_AGE: Duration = Duration::from_secs(300);"
            ),
            [
                "const AGY_TRAY_MAX_AGE",
                "Duration::from_*(",
                "AGY_TRAY_MAX_AGE"
            ]
        );
        assert_eq!(
            caught(
                "services/quota/fetch.rs",
                "let max_age = Duration::from_secs(20);"
            ),
            ["Duration::from_*("]
        );
        // 间隔文件自己、列出来的别的常量
        assert!(caught(
            INTERVAL_FILE,
            "pub const X: Duration = Duration::from_secs(1);"
        )
        .is_empty());
        assert!(caught(
            "services/quota/persist.rs",
            "const DEBOUNCE: Duration = Duration::from_millis(400);"
        )
        .is_empty());
        assert_eq!(
            caught(
                "services/quota/store.rs",
                "const DEBOUNCE: Duration = todo!();"
            ),
            ["const DEBOUNCE"],
            "列出来的常量只在它自己的文件里算"
        );
        // 托盘自己带时效
        assert_eq!(
            caught(
                "tray.rs",
                "let max_age = quota::tray_max_age(&request.key);"
            ),
            ["max_age", "tray_max_age"]
        );
        assert!(caught(
            "tray.rs",
            "quota::refresh(app, request, QuotaTrigger::Auto).await; \
             std::thread::sleep(Duration::from_millis(50));"
        )
        .is_empty());
    }

    /// 额度多久重查一次、快照多久算新，只在间隔文件里定：额度模块别处、托盘里再出现写死
    /// 的窗口（按展示面、按服务各一个常量）过不了这里。
    #[test]
    fn quota_intervals_are_decided_only_here() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        files.sort();

        let mut violations = Vec::new();
        let mut listed_seen = Vec::new();
        for path in files {
            let relative = path
                .strip_prefix(&src)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let source = std::fs::read_to_string(&path).expect("read source");
            let production = production_part(&source);
            for (file, constant, _) in OTHER_TIME_CONSTANTS {
                if *file == relative && timed_constants(&production).iter().any(|n| n == constant) {
                    listed_seen.push(*constant);
                }
            }
            for pattern in interval_violations(&relative, &production) {
                violations.push(format!("src/{relative}: `{pattern}`"));
            }
        }
        for (file, constant, why) in OTHER_TIME_CONSTANTS {
            assert!(!why.trim().is_empty());
            assert!(
                listed_seen.contains(constant),
                "{file} no longer defines {constant}: drop it from OTHER_TIME_CONSTANTS"
            );
        }

        assert!(
            violations.is_empty(),
            "a quota interval / freshness window decided outside services/quota/interval.rs:\n  \
             {}\n\
             How often a source is re-queried belongs to the source and is decided in one place \
             (interval.rs: the card's own setting, the global default, the shortest among cards \
             sharing the source). Callers pass only a trigger to quota::refresh; do not add a \
             per-surface or per-service window.",
            violations.join("\n  ")
        );
    }

    /// 仓库文件的名字（拆开写，这一行自己不算一次出现）。
    const STORE_FILE_NAME: &str = concat!("quota-", "store.json");
    /// 唯一读写仓库文件的模块。
    const PERSIST_FILE: &str = "services/quota/persist.rs";
    /// 这一版之前 Antigravity、WorkBuddy 的账号表里各自备份着每个号上一次查到的额度，
    /// 读写它们的访问器和字段已经删掉（仓库自己落盘）：不该再出现。
    const ACCOUNT_FILE_QUOTA: &[&str] = &[
        "persisted_quota(",
        "load_persisted(",
        "record_quota(",
        "save_quota(",
        ".last_quota",
    ];

    /// 这个文件里提到仓库文件、或者又往账号表里存额度的写法。
    fn persistence_violations(relative: &str, source: &str) -> Vec<String> {
        let mut found = Vec::new();
        if relative != PERSIST_FILE && source.contains(STORE_FILE_NAME) {
            found.push(STORE_FILE_NAME.to_string());
        }
        found.extend(
            ACCOUNT_FILE_QUOTA
                .iter()
                .filter(|pattern| source.contains(**pattern))
                .map(|pattern| (*pattern).to_string()),
        );
        found
    }

    #[test]
    fn persistence_scanner_catches_a_second_writer_and_a_second_copy() {
        let caught = persistence_violations;
        let named = format!("let path = dir.join(\"{STORE_FILE_NAME}\");");
        assert!(caught(PERSIST_FILE, &named).is_empty());
        assert_eq!(caught("tray.rs", &named), [STORE_FILE_NAME]);
        assert_eq!(
            caught("commands/misc.rs", "std::fs::remove_file(quota_file())"),
            Vec::<String>::new(),
            "只认文件名：不提名字就碰不到这个文件"
        );
        assert_eq!(
            caught(
                "services/agy_account/mod.rs",
                "account.last_quota = Some(q); self.persist(&store)"
            ),
            [".last_quota"]
        );
        assert_eq!(
            caught("commands/agy_account.rs", "m.record_quota(id, &q).await;"),
            ["record_quota("]
        );
        assert_eq!(
            caught(
                "services/workbuddy_account/quota.rs",
                "m.save_quota(&id, s)"
            ),
            ["save_quota("]
        );
        assert!(caught("lib.rs", "commands::agy_account_last_quota,").is_empty());
    }

    /// 仓库文件只有落盘模块读写；额度也只落在这一个文件里——账号表里不再另存一份。
    /// 新加一处自己读写仓库文件、或者把额度又存进别的文件的代码过不了这里。
    #[test]
    fn quota_store_file_is_written_only_here() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        files.sort();

        let mut violations = Vec::new();
        let mut named_by_owner = false;
        for path in files {
            let relative = path
                .strip_prefix(&src)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let source = std::fs::read_to_string(&path).expect("read source");
            // 测试代码也不许碰：测试里的仓库在临时目录，经 `QuotaStore::open` 的测试入口
            let checked = if relative == "services/quota/mod.rs" {
                production_part(&source)
            } else {
                source
            };
            named_by_owner |= relative == PERSIST_FILE && checked.contains(STORE_FILE_NAME);
            for pattern in persistence_violations(&relative, &checked) {
                violations.push(format!("src/{relative}: `{pattern}`"));
            }
        }
        assert!(named_by_owner, "{PERSIST_FILE} should name the store file");

        assert!(
            violations.is_empty(),
            "quota persisted outside the quota store's own file:\n  {}\n\
             The store saves itself (services/quota/persist.rs, loaded by QuotaStore::open). \
             Read quota through services::quota (read / last_known / view_for_key) and change \
             it through the refresh entry or forget_*; do not open the store file or keep \
             another copy of the quota in an account file.",
            violations.join("\n  ")
        );
    }

    /// 向 GitHub 取 Copilot 用量、造一份「查到了」的 Copilot 结果的写法。生产代码里只有
    /// `fetch.rs` 的 `fetch_copilot` 可以有，而它只在按 Copilot 账号键分派的那一条里被调。
    const COPILOT_FETCHES: &[&str] = &[
        ".fetch_usage_for_account(",
        ".fetch_usage(",
        "CopilotQuota::fetched(",
        "fetch_copilot(",
    ];
    /// Copilot 的用量换成脚本结果（`UsageResult`）的写法：已经删掉，不该再出现。
    const COPILOT_AS_SCRIPT: &[&str] = &["into_usage_result", "COPILOT_UNIT_PREMIUM"];
    /// 定义这些取数方法的文件（授权管理器本身）和唯一可以调它们的 (文件, 函数)。
    const COPILOT_AUTH: &str = "proxy/providers/copilot_auth.rs";
    const COPILOT_FETCHER: (&str, &str) = ("services/quota/fetch.rs", "fetch_copilot");
    /// 按来源键分派的函数，和它里面按供应商存的那一条的开头。
    const FETCH_DISPATCH: &str = "fetch";
    const PROVIDER_ARM: &str = "QuotaSourceKey::Provider {";
    /// 脚本查询路径（结果按供应商存、脚本形状）：取数函数和它调的那一层。
    const SCRIPT_PATH: (&str, &[&str]) = (
        "commands/provider.rs",
        &["query_usage_by_script", "query_usage_for"],
    );
    /// 脚本查询路径里不能出现的：Copilot 的授权状态、结果类型、取数方法。
    const COPILOT_IN_SCRIPT_PATH: &[&str] = &[
        "CopilotAuthState",
        "CopilotQuota",
        "copilot_auth",
        "fetch_usage",
        "fetch_copilot",
    ];

    /// 这个文件的生产代码里，Copilot 用量被取到 / 写成了不该有的样子：返回各处的写法。
    fn copilot_storage_violations(relative: &str, production: &str) -> Vec<String> {
        let mut found = Vec::new();
        for pattern in COPILOT_AS_SCRIPT {
            if production.contains(pattern) {
                found.push((*pattern).to_string());
            }
        }
        {
            // 取数：只有 `fetch_copilot` 的函数体里可以有
            let (fetcher_file, fetcher) = COPILOT_FETCHER;
            let outside = if relative == fetcher_file {
                without_bodies(production, &[fetcher])
            } else {
                production.to_string()
            };
            for pattern in COPILOT_FETCHES {
                // 授权管理器定义这两个取数方法、内部互相调；别的写法在它里面一样不许有
                if relative == COPILOT_AUTH && pattern.starts_with(".fetch_usage") {
                    continue;
                }
                // `fetch_copilot(` 自己的定义不算调用
                let hits = if *pattern == "fetch_copilot(" {
                    calls(&outside, "fetch_copilot")
                } else {
                    mentions(&outside, pattern)
                };
                let allowed = usize::from(relative == fetcher_file && *pattern == "fetch_copilot(");
                if hits > allowed {
                    found.push((*pattern).to_string());
                }
            }
            // 那一次调用必须在按账号键分派的部分，不在按供应商存的那一条里
            if relative == fetcher_file {
                // 那一条从它的模式开始，到下一个键的模式（或函数体末尾）为止：排在哪都认
                let in_provider_arm = function_body(production, FETCH_DISPATCH)
                    .and_then(|body| {
                        let rest = &body[body.find(PROVIDER_ARM)?..];
                        let end = rest[PROVIDER_ARM.len()..]
                            .find("QuotaSourceKey::")
                            .map_or(rest.len(), |next| PROVIDER_ARM.len() + next);
                        Some(&rest[..end])
                    })
                    .is_some_and(|arm| arm.to_lowercase().contains("copilot"));
                if in_provider_arm {
                    found.push(format!("{PROVIDER_ARM} .. copilot"));
                }
            }
        }
        let (script_file, script_functions) = SCRIPT_PATH;
        if relative == script_file {
            for function in script_functions {
                let body = function_body(production, function).unwrap_or_default();
                for pattern in COPILOT_IN_SCRIPT_PATH {
                    if body.contains(pattern) {
                        found.push(format!("{function}: {pattern}"));
                    }
                }
            }
        }
        found
    }

    #[test]
    fn copilot_storage_scanner_tells_the_account_fetch_from_a_script_path_fetch() {
        let caught = |file: &str, source: &str| copilot_storage_violations(file, source);
        let fetcher = "async fn fetch_copilot(s: &S, id: &str) -> R {\n\
            \x20   match m.fetch_usage_for_account(id).await { Ok(u) => Ok(CopilotQuota::fetched(u)) }\n}\n";
        let dispatch = "async fn fetch(app: &A, request: &R) -> F {\n    match &request.key {\n\
            \x20       QuotaSourceKey::Account { service, account_id } => fetch_copilot(&s, account_id).await,\n\
            \x20       QuotaSourceKey::Provider { app, provider_id } => by_script(app, provider_id).await,\n\
            \x20   }\n}\n";
        assert!(caught("services/quota/fetch.rs", &format!("{fetcher}{dispatch}")).is_empty());

        // 按供应商存的那一条里取 Copilot 用量
        let borrowed = dispatch.replace(
            "by_script(app, provider_id)",
            "fetch_copilot(&s, provider_id)",
        );
        let found = caught("services/quota/fetch.rs", &format!("{fetcher}{borrowed}"));
        assert!(
            found.iter().any(|pattern| pattern.contains(PROVIDER_ARM)),
            "{found:?}"
        );
        // 那一条不排在最后也认得出；排在它后面的账号分派不算它的
        let provider_first = "async fn fetch(app: &A, request: &R) -> F {\n    match &request.key {\n\
            \x20       QuotaSourceKey::Provider { app, provider_id } => fetch_copilot(&s, provider_id).await,\n\
            \x20       QuotaSourceKey::ClientLogin { app } => login(app).await,\n\
            \x20   }\n}\n";
        let found = caught(
            "services/quota/fetch.rs",
            &format!("{fetcher}{provider_first}"),
        );
        assert!(
            found.iter().any(|pattern| pattern.contains(PROVIDER_ARM)),
            "{found:?}"
        );
        let account_last = "async fn fetch(app: &A, request: &R) -> F {\n    match &request.key {\n\
            \x20       QuotaSourceKey::Provider { app, provider_id } => by_script(app, provider_id).await,\n\
            \x20       QuotaSourceKey::Account { service, account_id } => fetch_copilot(&s, account_id).await,\n\
            \x20   }\n}\n";
        assert!(caught(
            "services/quota/fetch.rs",
            &format!("{fetcher}{account_last}")
        )
        .is_empty());
        // 授权管理器里造「查到了」的结果、调分派之外的取数函数同样不许
        assert_eq!(
            caught(
                COPILOT_AUTH,
                "pub async fn quota(&self) -> Q { CopilotQuota::fetched(self.fetch_usage().await?) }"
            ),
            ["CopilotQuota::fetched("]
        );
        // 脚本查询路径自己去取 Copilot 用量，再换成脚本结果
        let script_path =
            "async fn query_usage_for(s: &S, copilot_state: &CopilotAuthState) -> R {\n\
            \x20   let usage = copilot_state.0.read().await.fetch_usage().await?;\n\
            \x20   Ok(CopilotQuota::fetched(usage).into_usage_result())\n}\n";
        let found = caught("commands/provider.rs", script_path);
        for expected in [
            "into_usage_result",
            ".fetch_usage(",
            "CopilotQuota::fetched(",
            "query_usage_for: CopilotQuota",
            "query_usage_for: fetch_usage",
        ] {
            assert!(
                found.iter().any(|pattern| pattern == expected),
                "{expected}: {found:?}"
            );
        }
        // 别的命令直接取数（绕开按账号键的刷新）
        assert_eq!(
            caught(
                "commands/copilot.rs",
                "async fn usage(m: &M, id: &str) -> R { m.fetch_usage_for_account(id).await }"
            ),
            [".fetch_usage_for_account("]
        );
        // 授权管理器自己定义取数方法；命令经刷新入口按账号键查
        assert!(caught(
            COPILOT_AUTH,
            "pub async fn usage(&self) -> R { self.fetch_usage_for_account(&id).await }"
        )
        .is_empty());
        assert!(caught(
            "commands/copilot.rs",
            "let key = QuotaSourceKey::account(QuotaAccountService::Copilot, id);\n\
             quota::refresh(&app, key, trigger).await"
        )
        .is_empty());
    }

    /// Copilot 的额度只按 GitHub 账号的键存、只有原始用量一种形状。三道：
    /// 1. 形状：只有 Copilot 账号键是 Copilot 形状，按供应商存的键是脚本形状；
    /// 2. 来源解析：凡是用量查询查 Copilot 额度的卡（反代卡、Copilot 用量模板、只按旧地址
    ///    认出来的、Copilot CLI 官方卡），解析出的键要么是 Copilot 账号键，要么没有键
    ///    （定不出账号，不查）——不借按供应商存的键；「测试」查的来源同理；
    /// 3. 源码：向 GitHub 取 Copilot 用量只在按账号键分派的那一条里，脚本查询路径不碰
    ///    Copilot，也没有把 Copilot 用量换成脚本结果的代码。
    #[test]
    fn copilot_quota_is_stored_only_under_copilot_account_keys() {
        use super::{
            resolve, resolve_as_enabled, QuotaAccountService, QuotaDisplay, QuotaRuntime,
            QuotaShape, QuotaSource, QuotaSourceKey,
        };
        use crate::app_config::AppType;
        use crate::provider::Provider;
        use crate::provider_identity::identify;
        use serde_json::{json, Value};

        // 1. 形状
        for service in QuotaAccountService::ALL {
            let shape = QuotaSourceKey::account(service, "id").shape();
            assert_eq!(
                shape == QuotaShape::Copilot,
                service == QuotaAccountService::Copilot,
                "{service:?}"
            );
        }
        for app in AppType::ALL {
            assert_eq!(
                QuotaSourceKey::provider(app.clone(), "card").shape(),
                QuotaShape::Script
            );
            assert_ne!(
                QuotaSourceKey::client_login(app).shape(),
                QuotaShape::Copilot
            );
        }

        // 2. 来源解析
        let script = |enabled: bool, template: &str| json!({ "enabled": enabled, "language": "javascript", "code": "", "templateType": template });
        let bindings = [
            Value::Null,
            json!({ "source": "managed_account", "authProvider": "github_copilot", "accountId": "gh-1" }),
            json!({ "source": "managed_account", "authProvider": "github_copilot", "accountId": "  " }),
            json!({ "source": "managed_account", "authProvider": "codex_oauth", "accountId": "cx-1" }),
        ];
        let provider_types = [
            Value::Null,
            json!("github_copilot"),
            json!("codex_oauth"),
            json!("xai_oauth"),
        ];
        let scripts = [
            Value::Null,
            script(true, "github_copilot"),
            script(false, "github_copilot"),
            script(true, "custom"),
            script(false, "custom"),
            script(true, "official_subscription"),
        ];
        let settings = [
            json!({}),
            json!({ "env": { "ANTHROPIC_BASE_URL": "https://api.githubcopilot.com" } }),
            json!({ "env": { "ANTHROPIC_BASE_URL": "https://relay.example", "ANTHROPIC_AUTH_TOKEN": "sk" } }),
            json!({ "provider": { "type": "openai", "baseUrl": "https://relay.example" } }),
        ];
        let categories = [None, Some("official"), Some("third_party")];
        let signed_in = QuotaRuntime {
            codex_default_account: Some("cx-default".into()),
            copilot_default_account: Some("gh-default".into()),
            xai_default_account: Some("xai-default".into()),
            copilot_cli_account: Some("gh-cli".into()),
            copilot_cli_login: Some("octo".into()),
            agy_current_account: Some("agy-current".into()),
            agy_can_switch: true,
            default_auto_query_minutes: None,
            qoder_native: None,
        };
        let signed_out = QuotaRuntime {
            codex_default_account: None,
            copilot_default_account: None,
            xai_default_account: None,
            copilot_cli_account: None,
            copilot_cli_login: None,
            agy_current_account: None,
            agy_can_switch: true,
            default_auto_query_minutes: None,
            qoder_native: None,
        };
        let copilot_key_or_none = |source: &QuotaSource| match &source.key {
            None => true,
            Some(QuotaSourceKey::Account { service, .. }) => {
                *service == QuotaAccountService::Copilot
            }
            Some(_) => false,
        };
        let mut copilot_cards = 0;
        let mut undetermined = 0;
        for app in AppType::ALL {
            for category in categories {
                for settings in &settings {
                    for provider_type in &provider_types {
                        for binding in &bindings {
                            for usage_script in &scripts {
                                let provider: Provider = serde_json::from_value(json!({
                                    "id": "card",
                                    "name": "Card",
                                    "category": category,
                                    "settingsConfig": settings,
                                    "meta": {
                                        "providerType": provider_type,
                                        "authBinding": binding,
                                        "usage_script": usage_script,
                                    },
                                }))
                                .expect("provider fixture");
                                for runtime in [&signed_in, &signed_out] {
                                    let identity = identify(&app, &provider, runtime);
                                    let label = || {
                                        format!(
                                            "{} {category:?} {settings} {provider_type} {binding} {usage_script}",
                                            app.as_str()
                                        )
                                    };
                                    for source in [
                                        resolve(&app, &provider, runtime),
                                        resolve_as_enabled(&app, &provider, runtime),
                                    ]
                                    .into_iter()
                                    .flatten()
                                    {
                                        let copilot_display = matches!(
                                            source.display,
                                            QuotaDisplay::Copilot { .. }
                                                | QuotaDisplay::CopilotCli { .. }
                                        );
                                        if copilot_display {
                                            assert!(
                                                copilot_key_or_none(&source),
                                                "Copilot quota under {:?}: {}",
                                                source.key,
                                                label()
                                            );
                                            copilot_cards += 1;
                                            undetermined += usize::from(source.key.is_none());
                                        }
                                        // 按供应商存的键：这张卡的用量查询不能是查 Copilot 的
                                        if matches!(
                                            source.key,
                                            Some(QuotaSourceKey::Provider { .. })
                                        ) {
                                            assert!(
                                                !identity.script_path_queries_copilot(),
                                                "a Copilot-querying card resolved to a provider key: {}",
                                                label()
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // 这张表确实走到了要守的两种情况
        assert!(copilot_cards > 0 && undetermined > 0);

        // 3. 源码
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        files.sort();
        let mut violations = Vec::new();
        let mut account_fetches = 0;
        for path in files {
            if path.file_name().is_some_and(|n| n == "tests.rs") {
                continue;
            }
            let relative = path
                .strip_prefix(&src)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let source = std::fs::read_to_string(&path).expect("read source");
            let production = production_part(&source);
            if relative == COPILOT_FETCHER.0 {
                account_fetches += calls(&production, COPILOT_FETCHER.1);
            }
            for pattern in copilot_storage_violations(&relative, &production) {
                violations.push(format!("src/{relative}: `{pattern}`"));
            }
        }
        assert_eq!(
            account_fetches, 1,
            "fetch.rs should fetch Copilot usage exactly once, for a Copilot account key"
        );
        assert!(
            violations.is_empty(),
            "Copilot usage fetched or stored outside its GitHub-account key:\n  {}\n\
             Copilot quota belongs to a GitHub account: it is fetched only for \
             QuotaSourceKey::Account {{ service: Copilot, .. }} (services::quota::refresh with \
             that key) and stored there as the raw usage. A card whose account cannot be \
             determined resolves to a source without a key and is not queried; do not fetch it \
             on the usage-script path, store it under QuotaSourceKey::Provider, or convert it \
             into a UsageResult.",
            violations.join("\n  ")
        );
    }

    #[test]
    fn quota_snapshots_stay_in_quota_store() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let owner_dir = src.join(OWNER_DIR);
        let holder = src.join(STORE_HOLDER);
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        files.sort();

        let mut violations = Vec::new();
        for path in files {
            // `tests.rs` 是 `#[cfg(test)]` 子模块，整个文件都是测试代码
            if path.starts_with(&owner_dir) || path.file_name().is_some_and(|n| n == "tests.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("read source");
            for (index, line) in production_part(&source).lines().enumerate() {
                if let Some(pattern) = violation(line, path == holder) {
                    let relative = path.strip_prefix(&src).unwrap_or(&path);
                    violations.push(format!(
                        "src/{}:{}: `{pattern}`",
                        relative.display(),
                        index + 1
                    ));
                }
            }
        }

        assert!(
            violations.is_empty(),
            "quota snapshots cached outside src/{OWNER_DIR}:\n  {}\n\
             Read quota snapshots from AppState.quota_store (quota::read / with_entry) keyed \
             by QuotaSourceKey and fetch through quota::refresh; do not keep another map of \
             SubscriptionQuota / UsageResult.",
            violations.join("\n  ")
        );
    }
}
