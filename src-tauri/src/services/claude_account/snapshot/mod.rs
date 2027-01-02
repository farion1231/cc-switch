//! 切卡时切换 Claude Code 的登录。
//!
//! 每个账号仍有自己的 `CLAUDE_CONFIG_DIR`（登录、「打开终端」都照旧）。切到绑了账号 T 的
//! 官方卡时，把 T 的登录「移」进默认槽位：之后任何地方新启动的 `claude`（终端、
//! IDE 插件、脚本）都是 T，不用设环境变量。
//!
//! 一次切换（[`check_out`]）：
//! 1. 收回：默认槽位里现在是谁（O），就把它的账号键写回 O 的账号槽位；O 还不是 CC Switch
//!    管的账号时，写进 O 的暂存槽位（[`layout::stash_dir`]）。不收录成账号：用户没要求就不进
//!    账号表，暂存只为不丢掉这份登录、切换失败时能换回去（换回后删掉）。
//! 2. 放入：默认槽位 = 原来的共享键（MCP 的 OAuth 等，属于这台电脑）+ T 的账号键。这一步
//!    是提交点，在 Claude Code 的写锁里先比对再写（期间被 Claude Code 改过就放弃）。
//! 3. 默认的 `.claude.json`：`oauthAccount` 换成 T 的，删掉跟账号走的缓存。
//! 4. 清空 T 的账号槽位：同一个号的令牌只留一份，免得两份各自刷新、互相作废。
//!
//! 收回时 O 的账号槽位里如果还有另一份能用的登录（同一个号的另一次登录，或者认错了号），
//! 先把它挪到备份槽位（[`backup_dir`]）留一份，不直接覆盖掉；T 的槽位没有能用的登录时，
//! 切换会改用它的备份。
//!
//! 全程持有 Claude Code 自己的刷新锁（挡住它这时刷新令牌）。每一步之前先把进度写进切换日志
//! （[`Journal`]，只有指纹，没有令牌），崩溃后下次启动或下次切换时补完（[`recover`]）。
//!
//! 不联网、不刷新令牌、不登出；令牌只在 Claude Code 的槽位格式里（钥匙串 / `.credentials.json`）
//! 移动，CC Switch 自己的文件里只有指纹和过期时间。

mod creds;
mod files;
mod recover;
mod state;
pub mod store;
mod switch;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use super::{identity, layout};
use crate::error::AppError;
use crate::sync_utils::MutexExt;
use store::{CredentialStore, Slot};

pub use files::backup_dir;
pub use recover::recover;
pub use state::{confirm, load_state, update_state, Journal, State, Step};
pub use switch::{check_back, check_out, replace_live, vacate};

#[cfg(test)]
use creds::{account_fingerprint, login_expiry, merge};
#[cfg(test)]
use state::save_state;
#[cfg(test)]
use store::Secret;

/// 跟账号走的凭据键：切换时整组搬走，其余键（`mcpOAuth`、`pluginSecrets` 等）留在槽位里。
/// 和 Claude Code `/login` 删除的键一致（2.1.309 复核；后两个是 2.1.302 起新增的）。
pub const ACCOUNT_KEYS: &[&str] = &[
    "claudeAiOauth",
    "organizationUuid",
    "trustedDeviceToken",
    "enterpriseGateway",
    "designOauth",
    "trustedDeviceEnrolledAfterRefusalAtMs",
    "cloudSessionsOauth",
];

/// 默认 `.claude.json` 里跟账号走的缓存：Claude Code 登出时清的都在这里（2.1.353 实测），
/// 换号后由它重新拉。最后两个 2.1.309 会清、2.1.353 不再清，旧版仍要。
pub const ACCOUNT_CACHE_KEYS: &[&str] = &[
    "additionalModelOptionsCache",
    "additionalModelOptionsAnsweredAt",
    "additionalModelCostsCache",
    "modelAccessCache",
    "orgModelDefaultCache",
    "cachedArtifactRoster",
    "artifactRosterDenied",
    "lastSeenOrgDefaultUpdatedAt",
    "clientDataCache",
    "clientDataCacheSlots",
    "autoCompactWindowsCache",
    "cachedUsageUtilization",
    "metricsStatusCache",
    "metricsStatusCacheByPrincipal",
    "githubWebConnectionStatusCache",
    "unusedLimitResetStatusCache",
    "startupPrefetchedAt",
    "apiCreditLinkStatusCache",
    "promoCreditCheck",
    "stopHoldSecondsByAccount",
    "leadRecipePointerCache",
    "codeReviewOffer",
    "codeReviewOffOrgUuid",
    "firstWeek",
    "cachedExtraUsageDisabledReason",
    "penguinModeOrgEnabled",
];

/// 刷新锁持有到提交点的上限：远小于 Claude Code 判它过期的 60 秒（我们不续命，超了它会
/// 当死锁抢走、照常刷新）。
const COMMIT_DEADLINE: Duration = Duration::from_secs(30);

/// 同一进程里的切换串行。
static SWITCH: Mutex<()> = Mutex::new(());

/// 切卡时为什么不能切换登录：
/// - `"wsl"`：Claude 配置目录指向 WSL（Windows）。登录、查额度、打开终端都跑在 Windows 上，
///   用不到 WSL 里的 Claude Code，账号功能整体不可用。
/// - `"overrideDir"`：设了别的 Claude 配置目录覆盖（默认槽位不在 `~/.claude`）。这时绑号卡
///   只能从卡片「打开终端」使用。
pub fn blocked_reason() -> Option<&'static str> {
    if crate::commands::tool_runs_in_wsl("claude") {
        return Some("wsl");
    }
    crate::settings::get_override_dir(&crate::app_config::AppType::Claude).map(|_| "overrideDir")
}

/// 切卡时会不会切换登录。
pub fn active() -> bool {
    blocked_reason().is_none()
}

/// 默认槽位现在登的是不是账号 `account`（被移进去以后它的账号目录是空的，用它要走默认目录）。
pub fn is_live(account: &str) -> bool {
    default_owner(&Slot::default_slot()).as_deref() == Some(account)
}

/// 默认槽位现在登的是哪个账号（只看 `.claude.json` 的资料，不读凭据）。
pub fn default_owner(default: &Slot) -> Option<String> {
    let profile = files::read_profile(&default.global_config())?;
    identity::identity_from_profile(&profile).map(|found| found.key)
}

/// 账号 `account` 现在的登录在哪个槽位，查额度用：它在默认槽位里就是默认槽位，否则是它自己
/// 的账号目录。本机没有这个账号时为 `None`。
///
/// `is_live` 只看默认 `.claude.json` 的资料，默认凭据可能已经是别的号的（旧会话写回旧资料、
/// 终端里 `/login` 过别的号）。所以认定在默认槽位之前还要核对默认凭据确实是这个号，对不上就
/// 读它自己的账号目录，免得把别人的额度显示成它的。
pub fn account_slot(data_dir: &Path, account: &str) -> Option<Slot> {
    resolve_slot(
        account,
        &Slot::default_slot(),
        store::platform_store().as_ref(),
        || crate::services::claude_account::config_dir_on_disk(data_dir, account),
    )
}

/// [`account_slot`] 的判断本体：默认槽位、凭据存储、账号目录的查法都由调用方给，测试里换成假的。
fn resolve_slot(
    account: &str,
    default: &Slot,
    store: &dyn CredentialStore,
    account_dir: impl FnOnce() -> Option<PathBuf>,
) -> Option<Slot> {
    if default_owner(default).as_deref() == Some(account)
        && default_login_is(account, default, store)
    {
        return Some(default.clone());
    }
    account_dir().map(Slot::Account)
}

/// 默认槽位里的凭据（加默认 `.claude.json` 的资料）认出来确实是 `account`。
fn default_login_is(account: &str, default: &Slot, store: &dyn CredentialStore) -> bool {
    let secret = store.read(default).ok().flatten();
    let profile = files::read_profile(&default.global_config());
    creds::owner_of(secret.as_ref(), profile.as_ref())
        .ok()
        .flatten()
        .is_some_and(|found| found.key == account)
}

/// 账号目录里有没有能用的登录（读凭据判断；钥匙串条目在、里面只剩 MCP 授权也算没有）。
pub fn dir_has_login(config_dir: &Path) -> bool {
    creds::read_login(
        store::platform_store().as_ref(),
        &Slot::Account(config_dir.to_path_buf()),
    )
    .ok()
    .flatten()
    .is_some()
}

/// 凭据里 Claude Code 记的套餐。
pub fn credential_plan(secret: &store::Secret) -> crate::services::claude_account::AccountPlan {
    creds::credential_plan(secret)
}

/// 一份登录的套餐，带上同一槽位 `.claude.json`（`profile`）里 Claude Code 缓存的服务器显示名。
/// 资料认不出是这份登录的号（和切换时认人同一个判断：有账号、组织和凭据对得上）时不带，
/// 免得把别的号的套餐名安到它头上。
pub fn login_plan(
    secret: &store::Secret,
    profile: Option<&serde_json::Value>,
) -> crate::services::claude_account::AccountPlan {
    let mut plan = creds::credential_plan(secret);
    if matches!(creds::owner_of(Some(secret), profile), Ok(Some(_))) {
        plan.display_name = profile.and_then(identity::plan_display_name);
    }
    plan
}

/// 账号目录里的登录记的套餐；读不到凭据时为 `None`。
pub fn dir_plan(config_dir: &Path) -> Option<crate::services::claude_account::AccountPlan> {
    let secret = store::platform_store()
        .read(&Slot::Account(config_dir.to_path_buf()))
        .ok()??;
    Some(creds::credential_plan(&secret))
}

/// 刚登录完的账号：从它的槽位记下登录过期时间（尽力而为）。
pub fn note_login_expiry(data_dir: &Path, account: &str, config_dir: &Path) {
    let store = store::platform_store();
    let Ok(Some(secret)) = store.read(&Slot::Account(config_dir.to_path_buf())) else {
        return;
    };
    let _ = update_state(data_dir, |state| {
        creds::note_expiry(state, account, &secret)
    });
}

/// 账号 key → 本机账号目录（已收录的）。
pub trait Accounts {
    fn dir_of(&self, account: &str) -> Option<PathBuf>;
}

pub struct Ctx<'a> {
    pub data_dir: &'a Path,
    /// 默认槽位
    pub default: Slot,
    pub store: &'a dyn CredentialStore,
    pub accounts: &'a dyn Accounts,
}

/// 切换的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// 默认槽位里本来就是 T
    AlreadyLive,
    Switched {
        /// 原来默认槽位里的号和它被收回到的目录（账号目录或暂存槽位）：后面的步骤失败时用它切回去
        previous: Option<(String, PathBuf)>,
    },
}

/// 账号 `account`（没收录的）暂存着的登录目录：目录在、资料认得出是它时才有。
pub fn stashed_dir(data_dir: &Path, account: &str) -> Option<PathBuf> {
    let dir = layout::stash_dir(data_dir, account);
    let profile = files::read_profile(&Slot::Account(dir.clone()).global_config())?;
    let found = identity::identity_from_profile(&profile)?;
    (found.key == account).then_some(dir)
}

/// 删掉一个暂存槽位：凭据（含它的备份槽位）和整个暂存目录。切换失败换回原来的号之后用。
/// `dir` 不是暂存槽位时什么都不做。
fn discard_stash(ctx: &Ctx<'_>, dir: &Path) -> Result<(), AppError> {
    let _serial = SWITCH.lock_recover();
    remove_stash(ctx.store, ctx.data_dir, dir)
}

/// 账号 `account` 正式收录成账号之后：它要是还有暂存着的登录，删掉（尽力而为，失败只记日志）。
pub fn discard_stash_of(data_dir: &Path, account: &str) {
    let dir = layout::stash_dir(data_dir, account);
    if !dir.is_dir() {
        return;
    }
    let _serial = SWITCH.lock_recover();
    if let Err(error) = remove_stash(store::platform_store().as_ref(), data_dir, &dir) {
        log::warn!("[ClaudeAccount] 删除暂存的登录失败: {error}");
    } else {
        log::info!("[ClaudeAccount] 账号已收录，删掉它暂存的登录");
    }
}

fn remove_stash(store: &dyn CredentialStore, data_dir: &Path, dir: &Path) -> Result<(), AppError> {
    if !layout::is_stash_dir(data_dir, dir) {
        return Ok(());
    }
    store.delete(&Slot::Account(files::backup_dir(dir)))?;
    store.delete(&Slot::Account(dir.to_path_buf()))?;
    // 外层是 `<暂存根>/<hash>`，里面只有这个槽位和它的备份
    let home = dir.parent().unwrap_or(dir);
    match std::fs::remove_dir_all(home) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(AppError::io(home, source)),
    }
}

#[cfg(test)]
mod tests;
