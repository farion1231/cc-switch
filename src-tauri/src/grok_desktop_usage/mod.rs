//! Grok Build Desktop（原 Cursor）主对话的用量来源：只有 `stop` hook 每轮都给出 token（后台日志
//! 只记一部分对话，用来补子代理）。这里往 `~/.cursor/hooks.json` 加一条我们的 `stop` hook，让它把
//! 每轮的 token 数追加到本地文件；入库见 [`crate::services::session_usage_grokbuild_desktop`]。
//!
//! 规矩：
//! - `hooks.json` 是用户的文件：只增删我们那一条，读不懂就不写。
//! - 不能改用桌面端的插件：Agents 窗口的后台进程不加载插件里的 hook，只有旧编辑器窗口加载
//!   （3.36.4 真机实测，一轮都没记到）。
//! - 条目里那个空的 `hooks` 列表不能去掉：Grok CLI 也读这个文件，没有它，CLI 每次启动都报
//!   「Hooks loaded with 1 error」（1.0.116 实测）。桌面端不看这个字段。
//! - 记录用独立脚本，不让主程序兼做：用户降级到旧版后，旧版不认识那个参数，每轮对话都会
//!   弹出主窗口。
//! - 脚本只留白名单字段（payload 里有邮箱和路径），永远输出 `{}` 并以 0 退出：`stop` 返回
//!   `followup_message` 会让桌面端自动再发一轮。
//! - 命令必须是单条：macOS / Linux 上桌面端把数据用 heredoc 接在命令末尾，写成 `a && b`
//!   数据就喂给了 `b`。

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::app_config::AppType;
use crate::config::{atomic_write, atomic_write_with_unix_mode, get_default_app_config_dir};
use crate::error::AppError;
use crate::scope::Feature;
use crate::sync_utils::MutexExt;

/// 认出 `hooks.json` 里哪条是我们的，就看命令里有没有它。改名会认不出旧条目。
const SCRIPT_STEM: &str = "cc-switch-grok-desktop-usage";

#[cfg(windows)]
const SCRIPT: (&str, &str) = ("ps1", include_str!("record.ps1"));
#[cfg(not(windows))]
const SCRIPT: (&str, &str) = ("sh", include_str!("record.sh"));

/// 桌面端要等脚本跑完才结束这一轮，不设就是 60 秒。平时不到 0.1 秒；Windows 上要先启动
/// PowerShell，留得宽一点。
const TIMEOUT_SECS: u64 = if cfg!(windows) { 10 } else { 3 };

/// 启动、设置页和功能开关可能同时来改。
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// 脚本和它写的记录都放在这里。固定在 `~/.cc-switch`，不跟随自定义配置目录：那个目录常放在
/// 云盘里，几台电脑会互相覆盖。
pub(crate) fn data_dir() -> PathBuf {
    get_default_app_config_dir().join("hooks")
}

fn hooks_path() -> PathBuf {
    crate::grok_desktop::cursor_dot_dir().join("hooks.json")
}

fn script_path() -> PathBuf {
    data_dir().join(format!("{SCRIPT_STEM}.{}", SCRIPT.0))
}

fn command_for(script: &Path) -> String {
    let path = script.to_string_lossy();
    if cfg!(windows) {
        format!("powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"{path}\"")
    } else {
        // 直接执行脚本，不写成 `sh 脚本`：脚本不在时 dash 以 2 退出，那是 hook 的「拦截」码。
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrokDesktopUsageStatus {
    /// 本机有桌面端，且 Grok Build 和用量统计都没有停用
    pub available: bool,
    pub enabled: bool,
    /// `hooks.json` 读不懂，装不上
    pub blocked: bool,
}

pub fn status() -> GrokDesktopUsageStatus {
    let available = can_manage();
    GrokDesktopUsageStatus {
        available,
        enabled: crate::settings::get_settings().grok_desktop_usage,
        blocked: available && plan(&hooks_path(), true).is_err(),
    }
}

fn can_manage() -> bool {
    Feature::Usage.enabled_for(&AppType::GrokBuild) && crate::grok_desktop::is_desktop_detected()
}

/// 让 `hooks.json` 和当前设置一致：该有就装上（或更新），不该有就去掉。启动时、停用或启用
/// Grok Build / 用量统计之后调用。不在定时任务里调：用户手动删了那条，不该过几分钟又冒出来。
pub fn reconcile_logged() {
    if let Err(error) = apply(crate::settings::get_settings().grok_desktop_usage && can_manage()) {
        log::warn!("[GROK-DESKTOP-USAGE] 更新用量 hook 失败: {error}");
    }
}

/// 设置页的开关。先改 `hooks.json`，成功了才记设置：失败时开关留在原位并报错。
pub fn set_enabled(enabled: bool) -> Result<(), AppError> {
    apply(enabled && can_manage())?;
    crate::settings::set_grok_desktop_usage(enabled)
}

/// 装的时候先放脚本再加条目，去掉时反过来，条目不会指向不存在的脚本。
fn apply(wanted: bool) -> Result<(), AppError> {
    let _guard = WRITE_LOCK.lock_recover();
    let hooks = hooks_path();
    let script = script_path();
    let edit = plan(&hooks, wanted)?;
    if wanted {
        install_script(&script)?;
    }
    match edit {
        Edit::Keep => {}
        Edit::Write(text) => atomic_write(&hooks, text.as_bytes())?,
        // 软链接（dotfiles 仓库）是用户自己放的，留着链接、只清空内容
        Edit::Delete if hooks.is_symlink() => {
            atomic_write(&hooks, b"{\n  \"version\": 1,\n  \"hooks\": {}\n}\n")?
        }
        Edit::Delete => remove_file(&hooks)?,
    }
    if !wanted {
        remove_file(&script)?;
    }
    Ok(())
}

fn remove_file(path: &Path) -> Result<(), AppError> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(AppError::io(path, e)),
        _ => Ok(()),
    }
}

/// 对 `hooks.json` 要做的事。
#[derive(Debug, PartialEq, Eq)]
enum Edit {
    Keep,
    Write(String),
    /// 去掉我们那条之后什么都不剩，和我们新建它之前一样
    Delete,
}

fn plan(hooks: &Path, wanted: bool) -> Result<Edit, AppError> {
    let text = match fs::read_to_string(hooks) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return Err(AppError::io(hooks, e)),
    };
    plan_edit(&text, &command_for(&script_path()), wanted)
}

fn plan_edit(text: &str, command: &str, wanted: bool) -> Result<Edit, AppError> {
    if !wanted && !text.contains(SCRIPT_STEM) {
        return Ok(Edit::Keep);
    }
    // 带注释的文件（桌面端允许）也算读不懂：重写会把用户的注释弄丢
    let mut doc = if text.trim().is_empty() {
        json!({ "version": 1, "hooks": {} })
    } else {
        serde_json::from_str(text).map_err(|_| unreadable())?
    };
    let root = doc.as_object_mut().ok_or_else(unreadable)?;
    // 没有正整数 version 的文件桌面端整份不认；替用户补上，会把他原来不生效的 hook 一起激活。
    if wanted && root.get("version").and_then(Value::as_u64).unwrap_or(0) == 0 {
        return Err(unreadable());
    }
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(unreadable)?;
    // 有一条是 Claude 式的分组（只有 `hooks`、没有 `command`），桌面端就整份拒收，加了也不会跑。
    if wanted && hooks.values().any(has_matcher_group) {
        return Err(unreadable());
    }

    let entry = json!({ "command": command, "timeout": TIMEOUT_SECS, "hooks": [] });
    let stop = hooks
        .entry("stop")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(unreadable)?;
    let ours: Vec<usize> = (0..stop.len()).filter(|&i| is_ours(&stop[i])).collect();
    if wanted {
        if ours.len() == 1 && stop[ours[0]] == entry {
            return Ok(Edit::Keep);
        }
        let at = ours.first().copied().unwrap_or(stop.len());
        stop.retain(|item| !is_ours(item));
        stop.insert(at, entry);
    } else {
        if ours.is_empty() {
            return Ok(Edit::Keep);
        }
        stop.retain(|item| !is_ours(item));
        if stop.is_empty() {
            hooks.shift_remove("stop");
        }
        if hooks.is_empty() && root.keys().all(|key| key == "version" || key == "hooks") {
            return Ok(Edit::Delete);
        }
    }
    let mut text =
        serde_json::to_string_pretty(&doc).map_err(|source| AppError::JsonSerialize { source })?;
    text.push('\n');
    Ok(Edit::Write(text))
}

fn is_ours(entry: &Value) -> bool {
    entry
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|command| command.contains(SCRIPT_STEM))
}

fn has_matcher_group(step: &Value) -> bool {
    step.as_array().is_some_and(|entries| {
        entries
            .iter()
            .any(|entry| entry.get("hooks").is_some() && entry.get("command").is_none())
    })
}

fn unreadable() -> AppError {
    AppError::localized(
        "grokbuild.desktop.usage_hooks_unreadable",
        "~/.cursor/hooks.json 的格式无法识别，没有改动它",
        "The format of ~/.cursor/hooks.json isn't recognized, so it was left unchanged",
    )
}

fn install_script(path: &Path) -> Result<(), AppError> {
    if fs::read(path).is_ok_and(|current| current == SCRIPT.1.as_bytes()) && is_executable(path) {
        return Ok(());
    }
    atomic_write_with_unix_mode(path, SCRIPT.1.as_bytes(), Some(0o700))
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o100 != 0)
}

#[cfg(not(unix))]
fn is_executable(_path: &Path) -> bool {
    true
}

#[cfg(test)]
mod tests;
