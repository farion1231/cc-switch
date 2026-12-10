//! CC Switch 管哪些应用。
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

use crate::app_config::AppType;
use crate::error::AppError;

#[cfg(test)]
thread_local! {
    /// 测试里按线程指定启用名单，不动进程级的设置：`cargo test` 的各个测试在同一进程里并行，
    /// 改全局设置会让别的测试里的同步被跳过。
    static TEST_ENABLED: std::cell::RefCell<Option<Vec<AppType>>> =
        const { std::cell::RefCell::new(None) };
}

/// 这个应用是否启用（归 CC Switch 管）。
pub fn app_enabled(app: &AppType) -> bool {
    #[cfg(test)]
    if let Some(enabled) = TEST_ENABLED.with(|cell| cell.borrow().clone()) {
        return enabled.contains(app);
    }
    crate::settings::manages_app(app)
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
