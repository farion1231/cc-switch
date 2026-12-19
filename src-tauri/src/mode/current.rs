//! 「当前供应商」有两个：直连指针和代理路由，互相独立。
//!
//! 读当前供应商一律经 [`provider_for`]，并说明读它做什么。直接读直连指针
//! （`settings::get_effective_current_provider`、`Database::get_current_provider`）
//! 只允许在这里和它们自己的定义处，由下面的测试把关。

use crate::app_config::AppType;
use crate::database::Database;
use crate::error::AppError;
use crate::live::engine::DeviceStore;
use crate::provider::Provider;

use super::state::{self, ModeState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// 直连指针：直连模式下写进客户端文件的那家，代理模式下退出代理时写回它。
    Direct,
    /// 请求实际发往的那家：代理模式下是代理路由，直连模式下是直连指针。界面上的
    /// 「当前」、用量、测速、项目快照都按它。
    InUse,
}

/// 这个应用的模式状态；没有路由模式的应用恒为直连。
pub fn mode_state(app: &AppType) -> ModeState {
    if !app.spec().route_mode {
        return ModeState::default();
    }
    state::mode_state(&DeviceStore::for_device(), app.as_str()).unwrap_or_else(|err| {
        log::warn!("读取 {} 的模式状态失败，按直连处理: {err}", app.as_str());
        ModeState::default()
    })
}

pub fn is_proxy(app: &AppType) -> bool {
    mode_state(app).is_proxy()
}

/// 同 [`is_proxy`]，一次看几个应用，状态文件只读一次（状态面板每 2 秒轮询一次）。
/// 有没有应用在路由模式（含 Claude Desktop），状态文件只读一次。
pub fn any_proxy() -> bool {
    proxy_flags(AppType::ALL).contains(&true)
}

pub fn proxy_flags<const N: usize>(apps: [AppType; N]) -> [bool; N] {
    let names = apps.each_ref().map(AppType::as_str);
    match state::mode_states(&DeviceStore::for_device(), names) {
        Ok(states) => std::array::from_fn(|i| apps[i].spec().route_mode && states[i].is_proxy()),
        Err(err) => {
            log::warn!("读取模式状态失败，按直连处理: {err}");
            [false; N]
        }
    }
}

pub fn provider_for(
    db: &Database,
    app: &AppType,
    purpose: Purpose,
) -> Result<Option<String>, AppError> {
    if purpose == Purpose::InUse {
        if let Some(route) = proxy_route_id(db, app)? {
            return Ok(Some(route));
        }
    }
    crate::settings::get_effective_current_provider(db, app)
}

/// 正在用的那一行（见 [`Purpose::InUse`]）。
pub fn provider_in_use(db: &Database, app: &AppType) -> Result<Option<Provider>, AppError> {
    match proxy_route_id(db, app)? {
        Some(route) => db.get_provider_by_id(&route, app),
        None => direct_provider(db, app),
    }
}

pub(crate) fn routing_providers(
    db: &Database,
    app: &AppType,
    auto_failover_enabled: bool,
) -> Result<(Option<Provider>, Vec<Provider>), AppError> {
    if !auto_failover_enabled {
        return Ok((provider_in_use(db, app).ok().flatten(), Vec::new()));
    }

    let mode = mode_state(app);
    let proxy_id = if mode.is_proxy() {
        mode.proxy_route
    } else {
        None
    };
    db.get_failover_route(app, proxy_id, local_direct_pointer(app))
}

/// 代理模式下代理路由那一家的 id；不在代理模式、或者路由那家在库里不存在（按直连处理）
/// 时为 `None`。只看在不在、不解析那一行：它读不出来时指针照样指着它。
fn proxy_route_id(db: &Database, app: &AppType) -> Result<Option<String>, AppError> {
    let mode = mode_state(app);
    if !mode.is_proxy() {
        return Ok(None);
    }
    let Some(route) = mode.proxy_route else {
        return Ok(None);
    };
    if db.provider_exists(&route, app)? {
        return Ok(Some(route));
    }
    log::warn!(
        "{} 的代理路由 {route} 在数据库中不存在，按直连指针处理",
        app.as_str()
    );
    Ok(None)
}

/// 直连指针指向的那一行。
pub fn direct_provider(db: &Database, app: &AppType) -> Result<Option<Provider>, AppError> {
    match provider_for(db, app, Purpose::Direct)? {
        Some(id) => db.get_provider_by_id(&id, app),
        None => Ok(None),
    }
}

/// 设备本地记录的直连指针。路由在数据库快照内校验它，回滚直接恢复原值。
pub fn local_direct_pointer(app: &AppType) -> Option<String> {
    crate::settings::get_current_provider(app)
}

/// 正在用的那家的 id（同 [`provider_for`] 的 `InUse`），只看本机记录、不查数据库：给已经
/// 拿着连接锁的会话导入用，再取锁会死锁。
pub(crate) fn id_in_use(app: &AppType) -> Option<String> {
    let mode = mode_state(app);
    if mode.is_proxy() && mode.proxy_route.is_some() {
        return mode.proxy_route;
    }
    local_direct_pointer(app)
}

/// 删除前检查：直连指针（同 [`provider_for`] 的 `Direct`）或代理路由指着它，就算正在用。
///
/// 和界面上禁用删除的判断是同一个集合。不再单独看 DB 的 `is_current`：本地记录有效时
/// 它只是回退值，可能停在别的卡上（例如旧版 Claude Desktop 映射卡迁移后，本地指针改成了
/// 官方、`is_current` 还留在映射卡上），单独看它会让一张界面上可删的卡点了删除却被拒绝。
pub fn is_referenced(db: &Database, app: &AppType, id: &str) -> Result<bool, AppError> {
    if provider_for(db, app, Purpose::Direct)?.as_deref() == Some(id) {
        return Ok(true);
    }
    Ok(mode_state(app).routes_to(id))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    /// 直接读直连指针的地方：定义处、这里，以及只关心直连指针的写入路径。
    const ALLOWED: &[&str] = &[
        "settings.rs",
        "database/dao/providers.rs",
        "mode/current.rs",
    ];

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
            if ALLOWED.contains(&relative.as_str()) {
                continue;
            }
            // 单独测试模块文件只在 `cfg(test)` 编译；它们不是生产路径。
            if relative
                .split('/')
                .any(|part| part == "tests" || part == "tests.rs" || part.ends_with("_tests.rs"))
            {
                continue;
            }
            let text = fs::read_to_string(&path).unwrap();
            // 测试模块里造数据可以直接读写，只查生产代码：跳过顶层的
            // `#[cfg(test)] mod xxx { … }`（到下一个顶格的 `}` 为止）。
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
                previous = line;
                if line.contains("get_effective_current_provider(")
                    || line.contains(".get_current_provider(")
                    || line.contains("settings::get_current_provider(")
                {
                    hits.push(format!("{relative}:{}: {}", index + 1, line.trim()));
                }
            }
        }
    }

    #[test]
    fn current_provider_is_read_through_provider_for() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut hits = Vec::new();
        scan(&root, &root, &mut hits);
        assert!(
            hits.is_empty(),
            "读当前供应商要经 mode::current::provider_for 并说明用途（直连指针还是正在用的那家）:\n{}",
            hits.join("\n")
        );
    }
}
