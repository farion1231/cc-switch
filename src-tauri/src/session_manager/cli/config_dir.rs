//! 配置目录解析（spec「设计 6」，决策 D16）：与 GUI 得到同一个目录。
//!
//! 1. `--config-dir` 显式指定；
//! 2. Tauri Store 文件 `<系统数据目录>/com.ccswitch.desktop/app_paths.json` 里的
//!    `app_config_dir_override`，规则同 GUI（`app_store`）；
//! 3. 默认目录，规则同 [`crate::config::get_app_config_dir`]。
//!
//! 三级都落到 `app_store` 的覆盖值缓存里，之后索引路径一律经
//! [`crate::config::get_app_config_dir`] 得到，CLI 不另拼路径。

use std::path::{Path, PathBuf};

/// Tauri 应用标识（`tauri.conf.json` 的 `identifier`），Store 文件放在系统数据目录下的这个子目录
const APP_IDENTIFIER: &str = "com.ccswitch.desktop";
/// GUI 保存配置目录覆盖值的 Store 文件
const STORE_FILE: &str = "app_paths.json";

/// `data_dir` 是系统数据目录（Tauri 的 `app_data_dir` 的上一级）；取不到时跳过第 2 级。
/// 返回解析出的配置目录。
pub(crate) fn apply(explicit: Option<&Path>, data_dir: Option<&Path>) -> PathBuf {
    let store_file = data_dir.map(|dir| dir.join(APP_IDENTIFIER).join(STORE_FILE));
    crate::app_store::load_app_config_dir_override_from_file(
        explicit.map(Path::to_path_buf),
        store_file.as_deref(),
    );
    crate::config::get_app_config_dir()
}
