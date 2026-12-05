//! 跟随环境的写入作用域。
//!
//! 现有的写入链路（直连写、MCP、提示词、Skills）都通过 `settings::get_*_override_dir`
//! 找客户端目录、通过 `DeviceStore::for_device` 找设备状态。在作用域里，这两处分别换成
//! 这个目标的目录和这个目标自己的状态目录：写前意图、首写备份、Codex 登录暂存按目标隔离，
//! 不能用一份快照覆盖两边。作用域是线程局部的，只影响当前线程上的这一次写入。

use std::cell::RefCell;
use std::path::PathBuf;

use crate::app_config::AppType;

#[derive(Debug, Clone)]
pub struct TargetScope {
    pub app: AppType,
    /// 目标标识（`windows` / `wsl:<发行版>`）。
    pub key: String,
    /// 目标目录；`None` 表示用应用自己的默认目录（忽略旧单目录设置）。
    pub dir: Option<PathBuf>,
    /// 这个目标自己的设备状态目录（`live-state.json`、备份、登录暂存）。
    pub store_root: PathBuf,
    /// 目标在 WSL 里：Windows 专用的 MCP 命令等不能照搬。
    pub wsl: bool,
    /// 这个目标自己正在用的直连供应商：作用域里「直连指针」读它，不读主环境的。
    pub direct: Option<String>,
    /// 接入路由时写给这个目标的代理主机（WSL 要用能连到 Windows 的地址）。
    pub client_host: Option<String>,
}

thread_local! {
    static CURRENT: RefCell<Option<TargetScope>> = const { RefCell::new(None) };
    static NOTES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct Restore {
    previous: Option<TargetScope>,
    saved_notes: Option<Vec<String>>,
}

impl Drop for Restore {
    fn drop(&mut self) {
        let previous = self.previous.take();
        CURRENT.with(|cell| *cell.borrow_mut() = previous);
        if let Some(notes) = self.saved_notes.take() {
            NOTES.with(|cell| *cell.borrow_mut() = notes);
        }
    }
}

/// 在 `scope` 里运行 `f`；返回 `f` 的结果和期间记下的提示。
pub fn run<R>(scope: TargetScope, f: impl FnOnce() -> R) -> (R, Vec<String>) {
    let previous = CURRENT.with(|cell| cell.borrow_mut().replace(scope));
    let saved_notes = NOTES.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    let mut restore = Restore {
        previous,
        saved_notes: Some(saved_notes),
    };
    let result = f();
    let prev_notes = restore.saved_notes.take().unwrap_or_default();
    let notes = NOTES.with(|cell| std::mem::replace(&mut *cell.borrow_mut(), prev_notes));
    (result, notes)
}

pub fn active() -> bool {
    CURRENT.with(|cell| cell.borrow().is_some())
}

/// 作用域对 `app` 的目录覆盖：`Some(dir)` 表示在作用域里（`dir` 为 `None` 时用默认目录）。
pub fn override_dir(app: &AppType) -> Option<Option<PathBuf>> {
    CURRENT.with(|cell| {
        cell.borrow()
            .as_ref()
            .filter(|scope| &scope.app == app)
            .map(|scope| scope.dir.clone())
    })
}

pub fn store_root() -> Option<PathBuf> {
    CURRENT.with(|cell| cell.borrow().as_ref().map(|scope| scope.store_root.clone()))
}

/// 应用写锁的键：跟随环境用自己的锁（WSL 发行版不区分大小写），和主环境、其他目标的写入互不等待
/// （文件和状态都不重叠），同一目标的两次写入仍然串行。
pub fn lock_key(app: &str) -> String {
    CURRENT.with(|cell| match cell.borrow().as_ref() {
        Some(scope) => format!("{app}@{}", scope.key.to_ascii_lowercase()),
        None => app.to_string(),
    })
}

/// 作用域里的直连指针：`Some(id)` 表示在作用域里（`id` 为 `None` 时这个目标还没选供应商）。
pub fn direct_provider() -> Option<Option<String>> {
    CURRENT.with(|cell| cell.borrow().as_ref().map(|scope| scope.direct.clone()))
}

/// 作用域里给客户端用的代理主机。
pub fn client_host() -> Option<String> {
    CURRENT.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|scope| scope.client_host.clone())
    })
}

pub fn is_wsl() -> bool {
    CURRENT.with(|cell| cell.borrow().as_ref().is_some_and(|scope| scope.wsl))
}

/// 记一条提示（比如跳过了 Windows 专用的 MCP 命令），写入结束后随结果返回。
pub fn note(message: impl Into<String>) {
    if active() {
        NOTES.with(|cell| cell.borrow_mut().push(message.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(key: &str) -> TargetScope {
        TargetScope {
            app: AppType::Claude,
            key: key.to_string(),
            dir: Some(PathBuf::from("/tmp/x")),
            store_root: PathBuf::from("/tmp/store"),
            wsl: true,
            direct: Some("b".into()),
            client_host: Some("172.20.0.1".into()),
        }
    }

    #[test]
    fn scope_applies_only_to_its_app_and_thread() {
        assert!(!active());
        assert_eq!(override_dir(&AppType::Claude), None);
        let ((), notes) = run(scope("wsl:Ubuntu"), || {
            assert_eq!(
                override_dir(&AppType::Claude),
                Some(Some(PathBuf::from("/tmp/x")))
            );
            assert_eq!(override_dir(&AppType::Codex), None);
            assert_eq!(lock_key("claude"), "claude@wsl:ubuntu");
            assert!(is_wsl());
            assert_eq!(direct_provider(), Some(Some("b".to_string())));
            assert_eq!(client_host().as_deref(), Some("172.20.0.1"));
            note("mcp_skipped:a");
            std::thread::spawn(|| assert!(!active())).join().unwrap();
        });
        assert_eq!(notes, vec!["mcp_skipped:a".to_string()]);
        assert!(!active());
        assert_eq!(lock_key("claude"), "claude");
    }

    #[test]
    fn scope_is_restored_after_a_panic() {
        let (_, outer_notes) = run(scope("outer"), || {
            note("outer_before");
            let result = std::panic::catch_unwind(|| {
                run(scope("windows"), || {
                    note("inner_leaked");
                    panic!("boom");
                });
            });
            assert!(result.is_err());
            assert!(active());
            note("outer_after");
        });
        assert!(!active());
        assert_eq!(
            outer_notes,
            vec!["outer_before".to_string(), "outer_after".to_string()]
        );
    }
}
