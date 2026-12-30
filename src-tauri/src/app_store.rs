use serde_json::Value;
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};
use tauri_plugin_store::StoreExt;

use crate::error::AppError;

/// Store 中的键名
const STORE_KEY_APP_CONFIG_DIR: &str = "app_config_dir_override";

/// 缓存当前的 app_config_dir 覆盖路径，避免存储 AppHandle
static APP_CONFIG_DIR_OVERRIDE: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();

fn override_cache() -> &'static RwLock<Option<PathBuf>> {
    APP_CONFIG_DIR_OVERRIDE.get_or_init(|| RwLock::new(None))
}

fn update_cached_override(value: Option<PathBuf>) {
    if let Ok(mut guard) = override_cache().write() {
        *guard = value;
    }
}

/// 获取缓存中的 app_config_dir 覆盖路径
pub fn get_app_config_dir_override() -> Option<PathBuf> {
    override_cache().read().ok()?.clone()
}

fn read_override_from_store(app: &tauri::AppHandle) -> Option<PathBuf> {
    let store = match app.store_builder("app_paths.json").build() {
        Ok(store) => store,
        Err(e) => {
            log::warn!("无法创建 Store: {e}");
            return None;
        }
    };

    override_from_store_value(store.get(STORE_KEY_APP_CONFIG_DIR).as_ref())
}

/// Store 里 `app_config_dir_override` 的取值规则：去空白、展开 `~`、目录不存在则忽略
fn override_from_store_value(value: Option<&Value>) -> Option<PathBuf> {
    match value {
        Some(Value::String(path_str)) => {
            let path_str = path_str.trim();
            if path_str.is_empty() {
                return None;
            }

            let path = resolve_path(path_str);

            if !path.exists() {
                log::warn!(
                    "Store 中配置的 app_config_dir 不存在: {path:?}\n\
                     将使用默认路径。"
                );
                return None;
            }

            log::info!("使用 Store 中的 app_config_dir: {path:?}");
            Some(path)
        }
        Some(_) => {
            log::warn!("Store 中的 {STORE_KEY_APP_CONFIG_DIR} 类型不正确，应为字符串");
            None
        }
        None => None,
    }
}

/// 不启动 Tauri 的进程（会话 CLI）设置 app_config_dir 覆盖值并更新缓存，之后
/// [`crate::config::get_app_config_dir`] 与 GUI 解析出同一个目录：
///
/// 1. `explicit`（命令行显式指定）优先，原样使用；
/// 2. 否则不经 `AppHandle` 直接读 Store 文件 `store_file`（`app_paths.json`）里的覆盖值，
///    规则同 GUI 读 Store（去空白、展开 `~`、目录不存在则忽略）；文件不存在或读不出来时没有覆盖值；
/// 3. 都没有时清空覆盖值，回到默认目录。
///
/// 返回生效的覆盖值。
#[cfg_attr(not(any(test, feature = "sessions-cli")), allow(dead_code))]
pub fn load_app_config_dir_override_from_file(
    explicit: Option<PathBuf>,
    store_file: Option<&std::path::Path>,
) -> Option<PathBuf> {
    let value = explicit.or_else(|| {
        let raw = std::fs::read(store_file?).ok()?;
        let entries: serde_json::Map<String, Value> = match serde_json::from_slice(&raw) {
            Ok(entries) => entries,
            Err(e) => {
                log::warn!("无法解析 Store 文件 {store_file:?}: {e}");
                return None;
            }
        };
        override_from_store_value(entries.get(STORE_KEY_APP_CONFIG_DIR))
    });
    update_cached_override(value.clone());
    value
}

/// 从 Store 刷新 app_config_dir 覆盖值并更新缓存
pub fn refresh_app_config_dir_override(app: &tauri::AppHandle) -> Option<PathBuf> {
    let value = read_override_from_store(app);
    update_cached_override(value.clone());
    value
}

/// 写入 app_config_dir 到 Tauri Store
pub fn set_app_config_dir_to_store(
    app: &tauri::AppHandle,
    path: Option<&str>,
) -> Result<(), AppError> {
    let store = app
        .store_builder("app_paths.json")
        .build()
        .map_err(|e| AppError::Message(format!("创建 Store 失败: {e}")))?;

    match path {
        Some(p) => {
            let trimmed = p.trim();
            if !trimmed.is_empty() {
                store.set(STORE_KEY_APP_CONFIG_DIR, Value::String(trimmed.to_string()));
                log::info!("已将 app_config_dir 写入 Store: {trimmed}");
            } else {
                store.delete(STORE_KEY_APP_CONFIG_DIR);
                log::info!("已从 Store 中删除 app_config_dir 配置");
            }
        }
        None => {
            store.delete(STORE_KEY_APP_CONFIG_DIR);
            log::info!("已从 Store 中删除 app_config_dir 配置");
        }
    }

    store
        .save()
        .map_err(|e| AppError::Message(format!("保存 Store 失败: {e}")))?;

    refresh_app_config_dir_override(app);
    Ok(())
}

/// 解析路径，支持 ~ 开头的相对路径
fn resolve_path(raw: &str) -> PathBuf {
    if raw == "~" {
        return crate::config::get_home_dir();
    }
    if let Some(stripped) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return crate::config::get_home_dir().join(stripped);
    }

    PathBuf::from(raw)
}

/// 从旧的 settings.json 迁移 app_config_dir 到 Store
pub fn migrate_app_config_dir_from_settings(app: &tauri::AppHandle) -> Result<(), AppError> {
    // app_config_dir 已从 settings.json 移除，此函数保留但不再执行迁移
    // 如果用户在旧版本设置过 app_config_dir，需要在 Store 中手动配置
    log::info!("app_config_dir 迁移功能已移除，请在设置中重新配置");

    let _ = refresh_app_config_dir_override(app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::resolve_path;
    use crate::test_support::EnvVars;

    #[test]
    #[serial_test::serial]
    fn resolve_path_honors_test_home_override() {
        let temp = tempfile::tempdir().expect("tempdir");
        let _guard = EnvVars::new().set("CC_SWITCH_TEST_HOME", temp.path());

        assert_eq!(resolve_path("~"), temp.path());
        assert_eq!(resolve_path("~/custom/dir"), temp.path().join("custom/dir"));
        assert_eq!(
            resolve_path(r"~\custom\dir"),
            temp.path().join(r"custom\dir")
        );
    }
}
