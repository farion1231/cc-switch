//! CC Switch 管哪些应用、开着哪些功能。
//!
//! 用户在应用页把一个应用停用后，它不只是从界面上消失：后端不再读写它的客户端文件
//! （供应商、MCP、Skills、提示词、会话用量导入、托盘都跳过它）。库里的数据原样留着，
//! 重新启用时再投影一次。这和「从侧栏隐藏」（`visibleApps`，只藏界面）是两回事。
//!
//! 名单存在设备级 `settings.json` 的 `managedApps`（见
//! [`AppSettings::managed_apps`](crate::settings::AppSettings::managed_apps)），没有名单＝全部启用。
//!
//! 约定：生产代码里遍历应用一律用 [`enabled_apps`]。确实要遍历全部应用的地方（定义清单、
//! 只读数据库、路径安全检查），在 `AppType::all()` / `AppType::ALL` 的同一行或上一行写一条
//! `// 不看启用：<原因>`，否则本模块的测试 `app_loops_go_through_enabled_apps` 会拦下。
//!
//! 功能（[`Feature`]）是另一个维度：MCP、Skills、提示词、插件、会话、授权中心、用量统计、路由、聚合可以关掉，
//! 存在 `settings.json` 的 `disabledFeatures`（黑名单，没有＝全部开着）。关掉的功能入口从界面
//! 消失，后端不为它读写任何应用的文件，库里的数据原样留着。属于某项功能的门控一律用
//! [`Feature::enabled_for`] / [`Feature::apps`] / [`Feature::require_for`]：功能关着时它们把每个
//! 应用都当成停用的，于是「应用停用」已有的行为（标志照记、文件不动）原样适用。
//! 授权中心例外，关掉只隐藏入口（见 [`Feature::Auth`]）；路由和聚合关掉时，正在用的应用先退回
//! 直连（见 [`Feature::Routing`]）。

use crate::app_config::AppType;
use crate::error::AppError;

#[cfg(test)]
thread_local! {
    /// 测试里按线程指定启用名单，不动进程级的设置：`cargo test` 的各个测试在同一进程里并行，
    /// 改全局设置会让别的测试里的同步被跳过。
    static TEST_ENABLED: std::cell::RefCell<Option<Vec<AppType>>> =
        const { std::cell::RefCell::new(None) };
    /// 同上，按线程指定关掉的功能。
    static TEST_DISABLED_FEATURES: std::cell::RefCell<Option<Vec<Feature>>> =
        const { std::cell::RefCell::new(None) };
}

/// 可以整项关掉的功能。`as_str` 是 `settings.json` 里 `disabledFeatures` 的值，也是前端的
/// `FeatureId`（`src/config/features.ts`），两边的清单经 `tests/config/backendConstants.json` 比对。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    Mcp,
    Skills,
    Prompts,
    /// 只有界面：插件由各应用自己的命令行管，后端没有后台任务要停。
    Plugins,
    /// 会话列表和正文索引。
    Sessions,
    /// 授权中心。只有界面：官方卡、额度和路由都要用里面的账号，所以关掉只隐藏侧栏入口，后端
    /// 不拿它做任何门控。
    Auth,
    /// 用量统计页和会话日志里的用量导入。路由的请求记账不受影响，重新打开时数据不断档。
    Usage,
    /// 本地路由。关掉时正在用路由或聚合的应用都退回直连、路由服务停掉
    /// （[`turn_off_feature`](crate::mode::controller::turn_off_feature)）；关着时进不了这两种模式，
    /// 服务也起不来。路由目标、故障转移队列和设置都留着。
    Routing,
    /// 聚合模式。请求也要经过路由服务，所以路由关着时它一定是关着的；自己的开关另外记，路由重新
    /// 打开后照旧。
    Stack,
}

impl Feature {
    pub const ALL: [Feature; 9] = [
        Feature::Mcp,
        Feature::Skills,
        Feature::Prompts,
        Feature::Plugins,
        Feature::Sessions,
        Feature::Auth,
        Feature::Usage,
        Feature::Routing,
        Feature::Stack,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Feature::Mcp => "mcp",
            Feature::Skills => "skills",
            Feature::Prompts => "prompts",
            Feature::Plugins => "plugins",
            Feature::Sessions => "sessions",
            Feature::Auth => "auth",
            Feature::Usage => "usage",
            Feature::Routing => "routing",
            Feature::Stack => "stack",
        }
    }

    /// 报错里用的名字：(中文, 英文)，和侧栏上的叫法一致。
    fn names(self) -> (&'static str, &'static str) {
        match self {
            Feature::Mcp => ("MCP", "MCP"),
            Feature::Skills => ("Skills", "Skills"),
            Feature::Prompts => ("提示词", "Prompts"),
            Feature::Plugins => ("插件", "Plugins"),
            Feature::Sessions => ("会话", "Sessions"),
            Feature::Auth => ("授权中心", "Accounts"),
            Feature::Usage => ("用量统计", "Usage"),
            Feature::Routing => ("路由", "Routing"),
            Feature::Stack => ("聚合", "Aggregation"),
        }
    }

    /// 这项功能是否开着。聚合离不开路由：路由关着，它就关着。
    pub fn enabled(self) -> bool {
        self.switched_on() && (self != Feature::Stack || Feature::Routing.switched_on())
    }

    /// 它自己的开关，不看依赖的功能。
    fn switched_on(self) -> bool {
        #[cfg(test)]
        if let Some(disabled) = TEST_DISABLED_FEATURES.with(|cell| cell.borrow().clone()) {
            return !disabled.contains(&self);
        }
        !crate::settings::feature_disabled(self)
    }

    /// 这项功能要不要管这个应用：功能开着，应用也启用着。
    pub fn enabled_for(self, app: &AppType) -> bool {
        self.enabled() && app_enabled(app)
    }

    /// 这项功能要管的应用；功能关着时一个都没有。
    pub fn apps(self) -> impl Iterator<Item = AppType> {
        let enabled = self.enabled();
        enabled_apps().filter(move |_| enabled)
    }

    /// 功能关着就拒绝。
    pub fn require(self) -> Result<(), AppError> {
        if self.enabled() {
            return Ok(());
        }
        // 聚合自己开着、是路由关着：说要打开的那一项
        let off = if self.switched_on() {
            Feature::Routing
        } else {
            self
        };
        let (zh, en) = off.names();
        Err(AppError::localized(
            "features.not_enabled",
            format!("「{zh}」功能已关闭，请先在「设置 → 通用」里打开"),
            format!("{en} is turned off. Turn it on in Settings → General first"),
        ))
    }

    /// 要为这项功能写某个应用的文件之前调用：功能关着或应用停用着都拒绝。
    pub fn require_for(self, app: &AppType) -> Result<(), AppError> {
        self.require()?;
        require_enabled(app)
    }
}

impl std::str::FromStr for Feature {
    type Err = AppError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Feature::ALL
            .into_iter()
            .find(|feature| feature.as_str() == value)
            .ok_or_else(|| AppError::InvalidInput(format!("unknown feature: {value}")))
    }
}

/// 全新安装、用户还没在教程里选好管哪些应用：这段时间一个应用都不管。
///
/// 启动时判定（[`crate::settings::AppSettings::awaits_initial_setup`] 且供应商表是空的），
/// 用户在教程的「初始设置」一步确认、或跳过教程（全部启用）时由 `complete_initial_setup`
/// 收起。只存在进程里：选之前退出了，下次启动还是全新安装，会再问一次。
///
/// 放在 [`app_enabled`] / [`enabled_apps`] 里，而不是在启动流程里逐段跳过：首启导入、
/// 会话用量导入、Claude 账号同步、模式接上……凡是经启用名单门控的地方都自动等用户选完。
static INITIAL_SETUP_PENDING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// 是不是还在等用户完成初始设置。
pub fn initial_setup_pending() -> bool {
    INITIAL_SETUP_PENDING.load(std::sync::atomic::Ordering::SeqCst)
}

/// 启动时判定为全新安装：先什么都不管，等用户选。
pub(crate) fn begin_initial_setup() {
    INITIAL_SETUP_PENDING.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// 用户选完了。返回这次是不是真的从「等待」变成「完成」（并发的第二次调用拿到 false）。
pub(crate) fn finish_initial_setup() -> bool {
    INITIAL_SETUP_PENDING.swap(false, std::sync::atomic::Ordering::SeqCst)
}

/// 这个应用是否启用（归 CC Switch 管）。
pub fn app_enabled(app: &AppType) -> bool {
    #[cfg(test)]
    if let Some(enabled) = TEST_ENABLED.with(|cell| cell.borrow().clone()) {
        return enabled.contains(app);
    }
    !initial_setup_pending() && crate::settings::manages_app(app)
}

/// 启用的应用，按默认顺序。名单只读一次，遍历途中名单变了也是同一份快照。
pub fn enabled_apps() -> impl Iterator<Item = AppType> {
    #[cfg(test)]
    if let Some(enabled) = TEST_ENABLED.with(|cell| cell.borrow().clone()) {
        // 不看启用：按测试指定的名单过滤
        return AppType::all()
            .filter(|app| enabled.contains(app))
            .collect::<Vec<_>>()
            .into_iter();
    }
    if initial_setup_pending() {
        return Vec::new().into_iter();
    }
    let managed = crate::settings::managed_apps();
    // 不看启用：这里就是按名单过滤的地方
    AppType::all()
        .filter(|app| {
            managed
                .as_ref()
                .is_none_or(|apps| apps.iter().any(|id| id == app.as_str()))
        })
        .collect::<Vec<_>>()
        .into_iter()
}

/// 要写某个应用的客户端文件之前调用：应用停用着就拒绝，什么都不写。
pub fn require_enabled(app: &AppType) -> Result<(), AppError> {
    if app_enabled(app) {
        return Ok(());
    }
    if initial_setup_pending() {
        return Err(AppError::localized(
            "apps.initial_setup_pending",
            "请先在使用教程里选好要管理的应用",
            "Choose the apps to manage in the tutorial first",
        ));
    }
    let name = app.display_name();
    Err(AppError::localized(
        "apps.not_enabled",
        format!("{name} 没有启用，请先在「应用」页启用它"),
        format!("{name} is not enabled. Enable it on the Apps page first"),
    ))
}

/// 测试用：在当前线程上只启用这些应用，守卫析构时恢复。
#[cfg(test)]
pub(crate) fn enable_only_for_test(apps: &[AppType]) -> TestScope {
    let previous = TEST_ENABLED.with(|cell| cell.replace(Some(apps.to_vec())));
    TestScope { previous }
}

/// 测试用：在当前线程上关掉这些功能，守卫析构时恢复。
#[cfg(test)]
pub(crate) fn disable_features_for_test(features: &[Feature]) -> TestFeatures {
    let previous = TEST_DISABLED_FEATURES.with(|cell| cell.replace(Some(features.to_vec())));
    TestFeatures { previous }
}

#[cfg(test)]
pub(crate) struct TestFeatures {
    previous: Option<Vec<Feature>>,
}

#[cfg(test)]
impl Drop for TestFeatures {
    fn drop(&mut self) {
        let previous = self.previous.take();
        TEST_DISABLED_FEATURES.with(|cell| *cell.borrow_mut() = previous);
    }
}

#[cfg(test)]
pub(crate) struct TestScope {
    previous: Option<Vec<AppType>>,
}

#[cfg(test)]
impl Drop for TestScope {
    fn drop(&mut self) {
        let previous = self.previous.take();
        TEST_ENABLED.with(|cell| *cell.borrow_mut() = previous);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    #[test]
    fn test_scope_filters_and_restores() {
        assert!(app_enabled(&AppType::Codex));
        {
            let _scope = enable_only_for_test(&[AppType::Claude, AppType::Gemini]);
            assert!(app_enabled(&AppType::Claude));
            assert!(!app_enabled(&AppType::Codex));
            assert_eq!(
                enabled_apps().collect::<Vec<_>>(),
                vec![AppType::Claude, AppType::Gemini]
            );
            let error = require_enabled(&AppType::Codex).unwrap_err();
            assert!(
                matches!(error, AppError::Localized { key, .. } if key == "apps.not_enabled"),
                "{error}"
            );
        }
        assert!(app_enabled(&AppType::Codex));
        assert!(require_enabled(&AppType::Codex).is_ok());
    }

    #[test]
    fn writes_to_a_disabled_app_are_refused_before_anything_is_touched() {
        use crate::services::provider::ProviderService;
        use crate::store::AppState;
        use std::sync::Arc;

        let state = AppState::new(Arc::new(crate::database::Database::memory().unwrap()));
        let _scope = enable_only_for_test(&[AppType::Claude]);

        let refused = |error: AppError| {
            assert!(
                matches!(error, AppError::Localized { key, .. } if key == "apps.not_enabled"),
                "{error}"
            );
        };
        refused(ProviderService::switch(&state, AppType::Codex, "any").unwrap_err());
        refused(ProviderService::add_to_live_config(&state, AppType::OpenCode, "any").unwrap_err());
        refused(
            ProviderService::remove_from_live_config(&state, AppType::OpenCode, "any").unwrap_err(),
        );
        // 尽力而为的重投影不报错，直接跳过。
        ProviderService::sync_current_provider_for_app(&state, AppType::Codex).unwrap();
        crate::services::SkillService::sync_to_app(&state.db, &AppType::Codex).unwrap();
        crate::services::PromptService::sync_to_live(&state, AppType::Codex).unwrap();
        assert!(
            crate::services::PromptService::enable_prompt(&state, AppType::Codex, "any").is_err()
        );
    }

    #[test]
    fn feature_ids_are_unique_and_round_trip() {
        let ids: Vec<&str> = Feature::ALL.into_iter().map(Feature::as_str).collect();
        // 前端 `src/config/features.ts` 的 FEATURE_IDS 经 tests/config/backendConstants.json 和这份清单比对
        assert_eq!(
            ids.iter().collect::<std::collections::HashSet<_>>().len(),
            ids.len()
        );
        for feature in Feature::ALL {
            assert_eq!(feature.as_str().parse::<Feature>().unwrap(), feature);
        }
        assert!("someday".parse::<Feature>().is_err());
    }

    #[test]
    fn aggregation_is_off_while_routing_is_off() {
        assert!(Feature::Stack.enabled());
        {
            let _features = disable_features_for_test(&[Feature::Routing]);
            assert!(!Feature::Stack.enabled());
            // 要打开的是路由，不是聚合
            let error = Feature::Stack.require().unwrap_err().to_string();
            assert!(error.contains("路由"), "{error}");
        }
        let _features = disable_features_for_test(&[Feature::Stack]);
        assert!(Feature::Routing.enabled());
        assert!(!Feature::Stack.enabled());
    }

    #[test]
    fn a_disabled_feature_treats_every_app_as_disabled() {
        assert!(Feature::Mcp.enabled());
        assert!(Feature::Mcp.apps().count() > 0);
        {
            let _features = disable_features_for_test(&[Feature::Mcp]);
            assert!(!Feature::Mcp.enabled());
            assert!(!Feature::Mcp.enabled_for(&AppType::Claude));
            assert_eq!(Feature::Mcp.apps().count(), 0);
            let error = Feature::Mcp.require_for(&AppType::Claude).unwrap_err();
            assert!(
                matches!(&error, AppError::Localized { key, .. } if *key == "features.not_enabled"),
                "{error}"
            );
            // 别的功能不受影响，应用本身也还启用着
            assert!(Feature::Skills.enabled_for(&AppType::Claude));
            assert!(app_enabled(&AppType::Claude));
        }
        assert!(Feature::Mcp.enabled());

        // 功能开着，应用停用：按应用拒绝
        let _scope = enable_only_for_test(&[AppType::Claude]);
        assert!(!Feature::Skills.enabled_for(&AppType::Codex));
        let error = Feature::Skills.require_for(&AppType::Codex).unwrap_err();
        assert!(
            matches!(&error, AppError::Localized { key, .. } if *key == "apps.not_enabled"),
            "{error}"
        );
    }

    #[test]
    fn a_disabled_feature_refuses_writes_and_skips_background_work() {
        use crate::store::AppState;
        use std::sync::Arc;

        let state = AppState::new(Arc::new(crate::database::Database::memory().unwrap()));
        let _features = disable_features_for_test(&[Feature::Skills, Feature::Prompts]);

        let refused = |error: String| {
            assert!(error.contains("is turned off"), "{error}");
        };
        refused(
            crate::services::PromptService::enable_prompt(&state, AppType::Claude, "any")
                .unwrap_err()
                .to_string(),
        );
        refused(
            crate::services::SkillService::toggle_app(&state.db, "any", &AppType::Claude, true)
                .unwrap_err()
                .to_string(),
        );
        // 尽力而为的重投影不报错，直接跳过；「立即重新同步」没有可同步的应用。
        crate::services::SkillService::sync_to_app(&state.db, &AppType::Claude).unwrap();
        crate::services::PromptService::sync_to_live(&state, AppType::Claude).unwrap();
        assert!(crate::services::SkillService::resync_all_apps(&state.db).is_empty());
        crate::services::PromptService::import_when_empty(&state);
        assert!(state.db.is_prompts_table_empty().unwrap());
    }

    /// 属于某项功能的服务里，应用门控必须带上功能（`Feature::X.enabled_for` 等）：裸的
    /// `scope::app_enabled` 在功能关着时照常放行，会继续读写应用的文件。
    #[test]
    fn feature_services_gate_through_their_feature() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for file in [
            "services/mcp.rs",
            "services/skill.rs",
            "services/skill/sync.rs",
            "services/prompt.rs",
            "services/session_usage.rs",
            "session_manager/mod.rs",
        ] {
            let text = fs::read_to_string(root.join(file)).unwrap();
            for bare in [
                "scope::app_enabled(",
                "scope::enabled_apps()",
                "scope::require_enabled(",
            ] {
                assert!(
                    !text.contains(bare),
                    "{file} 用了 {bare}，请改用所属功能的 Feature::X.enabled_for / apps / require_for"
                );
            }
        }
    }

    /// 定义应用清单的文件本身不查。
    const ALLOWED: &[&str] = &["app_config.rs"];
    const MARKER: &str = "不看启用：";

    fn scan(dir: &Path, root: &Path, hits: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, root, hits);
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            // 测试文件里造数据、逐应用断言可以遍历全部应用。
            if ALLOWED.contains(&relative.as_str())
                || relative.ends_with("tests.rs")
                || relative.contains("/tests/")
                || relative.ends_with("_test.rs")
            {
                continue;
            }
            let text = fs::read_to_string(&path).unwrap();
            // 只查生产代码：跳过顶层的 `#[cfg(test)] mod xxx { … }`（到下一个顶格的 `}` 为止）。
            let mut in_tests = false;
            let mut previous = "";
            for (index, line) in text.lines().enumerate() {
                if in_tests {
                    in_tests = line != "}";
                    previous = line;
                    continue;
                }
                if previous == "#[cfg(test)]" && line.starts_with("mod ") && line.ends_with('{') {
                    in_tests = true;
                    previous = line;
                    continue;
                }
                let loops_all = line.contains("AppType::all()") || line.contains("AppType::ALL");
                if loops_all
                    && !line.trim_start().starts_with("//")
                    && !line.contains(MARKER)
                    && !previous.contains(MARKER)
                {
                    hits.push(format!("{relative}:{}: {}", index + 1, line.trim()));
                }
                previous = line;
            }
        }
    }

    #[test]
    fn app_loops_go_through_enabled_apps() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut hits = Vec::new();
        scan(&root, &root, &mut hits);
        assert!(
            hits.is_empty(),
            "遍历应用要用 scope::enabled_apps()，停用的应用不该被读写；确实要遍历全部应用的，\
             在同一行或上一行写 `// 不看启用：<原因>`:\n{}",
            hits.join("\n")
        );
    }
}
