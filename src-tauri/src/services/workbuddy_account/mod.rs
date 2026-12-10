//! WorkBuddy 桌面端的官方账号：在 CC Switch 里收录、切换。
//!
//! WorkBuddy（Electron）由桌面端自己完成登录（微信 / 企业微信 / 腾讯云账号，私有接口），
//! CC Switch 发起不了登录，只能把桌面端已经登好的那份凭据「拍快照」，以后再还原回去。
//!
//! 凭据是一组文件，必须一起存、一起还原：
//! - `<auth 目录>/workbuddy-desktop.info`：登录会话（`account` / `auth` / `accounts` …）。
//!   敏感字段是 WorkBuddy 的字段级加密信封 `{"$wbEncrypted":1,"envelope":"…"}`，CC Switch
//!   不解密，只读明文字段做展示（uid、类型、到期时间）；整份按字节原样保存。
//! - `<auth 目录>/workbuddy-desktop.info.<hash>.observation.json`：WorkBuddy 的登录观测记录。
//! - `~/.workbuddy/keyblob`：解密上面那些信封用的密钥包，可能会轮换，所以跟 `.info` 绑在一起。
//!
//! `<auth 目录>` 有新旧两处（#10428）：5.12 及以前是两个版本共用的
//! `CodeBuddyExtension/Data/Public/auth`（靠文件名区分）；5.13 起各自挪到自己的数据目录
//! `<data_dir>/auth`（`~/.workbuddy/auth` / `~/.workbuddy-ai/auth`，文件名不变，首启时复制过去
//! 并留下 `<info>.migrated`，旧目录不再读）。某个版本的新目录里有该版本的登录、登出标记或迁移标记
//! 就用新的，否则用旧的：没升级的 WorkBuddy 只认旧目录；全新装的 5.13 还没登录时写进旧目录，
//! 最多这一次没切成（5.13 登录后新目录就有了），反过来写进新目录却会一直遮住 5.12 在旧目录里
//! 的真登录。同目录的 `workbuddy-desktop*.device-report`、`.migrated` 是设备 / 迁移记录，
//! 不算凭据，不动。
//!
//! 登出标记是 `workbuddy-desktop.info.logged-out`（WorkBuddy `main/file-authentication-storage.js`
//! 的 `hasLogoutMarker` → `dev-env-override.js` 的 `getLogoutMarkerPath`：`${path}.logged-out`）。
//! 标记在时 WorkBuddy 无视 `.info`、当作没登录；还原账号时要删掉它。
//!
//! 几条规矩：
//! - 快照只在本机有效：加密信封依赖 keyblob 和系统级保护，换台电脑大概率解不开。
//!   账号表存在 CC Switch 配置目录（`workbuddy_accounts.json`，0600），不参与云同步。
//! - 切换前 WorkBuddy 必须已退出：运行中的 WorkBuddy 会 fs.watch 这些文件并回写覆盖。
//! - 切换前先把当前那组文件收回到当前账号的副本（WorkBuddy 可能已经刷新过 token）。
//!   认不出账号的整组原样暂存到 `workbuddy-login-stash.json`，切走也不会丢。
//! - 查看状态只刷新已收录的号：桌面端没收录过的登录不自动收进账号表（不会自己冒出来，
//!   与其他应用默认不读取一致），由用户点「收录」显式收进来（`import_current`）。
//! - 从 CC Switch 删账号只删自己的副本，不替 WorkBuddy 登出。
//! - 只管 `workbuddy-desktop`：不要和 WorkBuddy AI（`workbuddy-desktop-ai.info`、
//!   `~/.workbuddy-ai`）或 CodeBuddy（`Tencent-Cloud.coding-copilot.info`）混淆。
//! - 额度只能经运行中的 WorkBuddy 的本地 IPC 只读查当前登着的号，结果缓存进账号表（见 [`quota`]）。

pub(crate) mod quota;

use crate::sync_utils::MutexExt;
#[cfg(test)]
use quota::QuotaUnavailable;
pub use quota::{account_quota, WorkBuddyQuota, WorkBuddyQuotaSnapshot};

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::AppError;
use crate::workbuddy_config::WorkBuddyEdition;

const STORE_FILENAME: &str = "workbuddy_accounts.json";
#[cfg(test)]
const STASH_FILENAME: &str = WorkBuddyEdition::Cn.stash_filename();
const OBSERVATION_SUFFIX: &str = ".observation.json";
/// 锁目录这么久内被碰过就当 WorkBuddy 还在写（proper-lockfile 默认 10 秒内续一次）。
const LOCK_FRESH: Duration = Duration::from_secs(30);
/// 点「重新登录」后这么久内出现的新登录才按重新登录处理，过了就当普通收录。
const REAUTH_WINDOW: Duration = Duration::from_secs(30 * 60);
/// 「重新登录」的结果留这么久给界面读（界面按 `id` 只提示一次）。
const REAUTH_NOTICE: Duration = Duration::from_secs(10 * 60);

/// WorkBuddy 凭据所在的位置。测试用临时目录覆盖，绝不碰真实文件。
#[derive(Debug, Clone)]
pub struct WorkBuddyPaths {
    pub edition: WorkBuddyEdition,
    /// `<data_dir>/auth`（WorkBuddy 5.13 起：`~/.workbuddy/auth` 或 `~/.workbuddy-ai/auth`）
    pub auth_dir: PathBuf,
    /// `CodeBuddyExtension/Data/Public/auth`（WorkBuddy 5.12 及以前）
    pub legacy_auth_dir: PathBuf,
    /// `~/.workbuddy/keyblob` 或 `~/.workbuddy-ai/keyblob`
    pub keyblob: PathBuf,
    /// `<data_dir>/storage/skeleton/account-snapshot.json`：WorkBuddy 自己维护的当前登录画像
    /// （明文 uid / 昵称 / 版型）。只读，用来补上 `.info` 里加密读不到的昵称和套餐。
    pub profile_snapshot: PathBuf,
    /// `<data_dir>/wbipc/endpoint.json`：WorkBuddy 给本机客户端的 IPC 发现文件（端点 + 握手用的
    /// ticket，0600）。只在查额度时读，ticket 不出 [`quota`] 模块。
    pub wbipc_discovery: PathBuf,
}

impl WorkBuddyPaths {
    /// 本机的真实位置。macOS、Windows 已确认（Windows 的新旧两处见 #10428）；Linux 按 Electron
    /// 惯例推断，未实测。
    pub fn system() -> Self {
        Self::for_edition(crate::workbuddy_config::current_edition())
    }

    /// 指定版本的真实位置（国内版用 `~/.workbuddy` 与 `workbuddy-desktop.info`，
    /// 国际版用 `~/.workbuddy-ai` 与 `workbuddy-desktop-ai.info`）。
    pub fn for_edition(edition: WorkBuddyEdition) -> Self {
        let data_dir = crate::workbuddy_config::data_dir_for(edition);
        Self {
            edition,
            auth_dir: data_dir.join("auth"),
            legacy_auth_dir: system_shared_data_dir().join("auth"),
            keyblob: data_dir.join("keyblob"),
            profile_snapshot: data_dir.join("storage/skeleton/account-snapshot.json"),
            wbipc_discovery: data_dir.join("wbipc/endpoint.json"),
        }
    }

    /// 该版本 WorkBuddy 现在读的那个 auth 目录（规则见模块说明）。每次现查：WorkBuddy 可能在
    /// CC Switch 开着时升级。
    pub(crate) fn active_auth_dir(&self) -> PathBuf {
        let relocated = [
            self.edition.info_filename(),
            self.edition.logout_marker_filename(),
            self.edition.migrated_marker_filename(),
        ]
        .iter()
        .any(|name| self.auth_dir.join(name).exists());
        if relocated {
            self.auth_dir.clone()
        } else {
            self.legacy_auth_dir.clone()
        }
    }

    #[cfg(test)]
    pub(crate) fn info(&self) -> PathBuf {
        self.active_auth_dir().join(self.edition.info_filename())
    }

    pub(crate) fn logout_marker(&self) -> PathBuf {
        self.active_auth_dir()
            .join(self.edition.logout_marker_filename())
    }

    fn lock_dir(&self) -> PathBuf {
        self.active_auth_dir().join(self.edition.lock_dirname())
    }

    fn is_observation_name(&self, name: &str) -> bool {
        is_observation_name_for(self.edition, name)
    }
}

/// WorkBuddy 的 `filePathService.sharedDataPath`。
fn system_shared_data_dir() -> PathBuf {
    let home = crate::config::get_home_dir();
    #[cfg(target_os = "macos")]
    {
        home.join("Library/Application Support/CodeBuddyExtension/Data/Public")
    }
    // 推断：%LOCALAPPDATA%\CodeBuddyExtension\Data\Public（未实测）
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| home.join("AppData").join("Local"))
            .join("CodeBuddyExtension")
            .join("Data")
            .join("Public")
    }
    // 推断：$XDG_DATA_HOME（默认 ~/.local/share）/CodeBuddyExtension/Data/Public（未实测）
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"))
            .join("CodeBuddyExtension/Data/Public")
    }
}

/// 一组凭据文件的原样字节（base64 存在账号表里）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Bundle {
    info: String,
    /// 文件名 → 内容
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    observations: BTreeMap<String, String>,
    /// 收录时 keyblob 不存在就是 `None`，还原时不动 keyblob
    #[serde(default, skip_serializing_if = "Option::is_none")]
    keyblob: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AccountData {
    id: String,
    #[serde(default)]
    edition: WorkBuddyEdition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    nickname: Option<String>,
    /// 版型 / 套餐（来自 WorkBuddy 明文画像的 `editionType`，如 free / pro）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan: Option<String>,
    /// 会话到期（秒）；明文才有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<i64>,
    /// 刷新凭据到期（秒）；过了就切不过去了
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_expires_at: Option<i64>,
    bundle: Bundle,
    /// 第一次收录的时间（秒）
    added_at: i64,
    /// 最近一次收回副本的时间（秒）
    captured_at: i64,
    /// 最近一次经 WorkBuddy 查到的套餐与积分（不敏感）；WorkBuddy 没运行时照样显示它
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quota: Option<WorkBuddyQuotaSnapshot>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoreFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    accounts: BTreeMap<String, AccountData>,
    /// 用户手动删掉的账号 id：别再被自动收录悄悄加回来（切换时例外，见 `absorb_known`）。
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    dismissed: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkBuddyAccount {
    pub id: String,
    pub edition: WorkBuddyEdition,
    pub kind: Option<String>,
    pub nickname: Option<String>,
    /// 版型 / 套餐（WorkBuddy 明文画像里的 `editionType`，如 free / pro）
    pub plan: Option<String>,
    pub expires_at: Option<i64>,
    pub refresh_expires_at: Option<i64>,
    pub added_at: i64,
    pub captured_at: i64,
    /// 明文的刷新到期时间已经过了：还原回去 WorkBuddy 也得重新登录
    pub expired: bool,
}

impl WorkBuddyAccount {
    /// 界面上显示的名字：明文昵称 > uid（去掉国际版内部前缀）。
    pub fn label(&self) -> String {
        self.nickname
            .clone()
            .unwrap_or_else(|| WorkBuddyEdition::strip_account_prefix(&self.id).to_string())
    }
}

impl From<&AccountData> for WorkBuddyAccount {
    fn from(data: &AccountData) -> Self {
        Self {
            id: data.id.clone(),
            edition: data.edition,
            kind: data.kind.clone(),
            nickname: data.nickname.clone(),
            plan: data.plan.clone(),
            expires_at: data.expires_at,
            refresh_expires_at: data.refresh_expires_at,
            added_at: data.added_at,
            captured_at: data.captured_at,
            expired: data
                .refresh_expires_at
                .is_some_and(|at| at <= chrono::Utc::now().timestamp()),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkBuddyAccountStatus {
    pub accounts: Vec<WorkBuddyAccount>,
    /// WorkBuddy 现在登着的、已收录的号（单版本或主版本）
    pub current_account_id: Option<String>,
    /// 双版本并存时，各个版本各自当前登录的账号 id 列表
    pub current_account_ids: Vec<String>,
}

/// WorkBuddy 这边当前的登录情况（界面提示用）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkBuddyLiveState {
    pub edition: WorkBuddyEdition,
    pub installed: bool,
    pub running: bool,
    /// 有 `.info` 且没有登出标记
    pub signed_in: bool,
    /// 当前登录认得出是谁（uid 是明文）
    pub recognized: bool,
    /// 当前登录已经收录过
    pub imported: bool,
    /// 当前登录没收录时给出它的显示名（昵称 > uid）。状态读取不自动收录（不会自己冒出来），
    /// 界面凭它提示用户点「收录」。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uncollected_login: Option<String>,
    /// 最近一次「重新登录」的结果（留一会儿，界面按 `id` 只提示一次）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reauth: Option<WorkBuddyReauthOutcome>,
}

/// 「重新登录」的结果：登回了原来的号（替换了它的快照），还是登进了别的号（按普通收录处理）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkBuddyReauthOutcome {
    /// 这次结果的标识（完成时刻，毫秒）
    pub id: i64,
    /// 发起重新登录的账号
    pub target_id: String,
    pub target_login: String,
    /// 实际登进来的账号
    pub account_id: String,
    pub login: String,
    /// 登回的就是目标账号
    pub same_account: bool,
    /// 登进了别的号，而且是新收录的
    pub created: bool,
}

/// 等着 WorkBuddy 出现新登录的「重新登录」或「登录另一个账号」：用户自己点的加号流程，
/// 登进来的新号照常收录（查看状态不自动收录没见过的号，这两个流程是例外）。
struct PendingReauth {
    /// 重新登录的账号；`None` 是「登录另一个账号」，只等一个发起时之外的号
    target: Option<String>,
    /// 发起时 WorkBuddy 这边那份登录（`.info` 的 base64）和它的 uid：没变就不算新登录
    baseline_info: Option<String>,
    baseline_uid: Option<String>,
    started: Instant,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportOutcome {
    pub account: WorkBuddyAccount,
    /// 新收录的（否则是更新了已有账号的副本）
    pub created: bool,
}

/// 从 `.info` 明文字段里认出来的身份。
#[derive(Debug, Clone, PartialEq)]
struct Identity {
    id: String,
    raw_id: String,
    edition: WorkBuddyEdition,
    kind: Option<String>,
    nickname: Option<String>,
    /// 版型 / 套餐；`.info` 里没有明文，从 WorkBuddy 的明文画像补
    plan: Option<String>,
    expires_at: Option<i64>,
    refresh_expires_at: Option<i64>,
}

/// WorkBuddy 自己维护的明文登录画像（`account-snapshot.json` 的 `primary`）。只取展示用的
/// uid / 昵称 / 版型；绝不碰 token、手机号等任何加密或敏感字段。
#[derive(Debug, Clone)]
struct ProfileSnapshot {
    uid: String,
    nickname: Option<String>,
    plan: Option<String>,
}

/// 读 WorkBuddy 的明文画像。读不到、解析失败、没有 uid 都当没有，调用方安全降级到 uid 显示。
fn read_profile_snapshot(path: &Path) -> Option<ProfileSnapshot> {
    let bytes = std::fs::read(path).ok()?;
    let doc: Value = serde_json::from_slice(&bytes).ok()?;
    let primary = doc.get("primary")?.as_object()?;
    let uid = plain(primary.get("uid"))?;
    Some(ProfileSnapshot {
        uid,
        nickname: plain(primary.get("nickname")),
        plan: plain(primary.get("editionType")),
    })
}

enum LiveLogin {
    /// 没有 `.info`，或者有登出标记
    None,
    Known {
        bundle: Bundle,
        identity: Identity,
    },
    /// 读得到但认不出账号（uid 也加密了、格式变了）
    Unrecognized(Bundle),
}

pub type RunningCheck = Arc<dyn Fn() -> bool + Send + Sync>;
pub type InstalledCheck = Arc<dyn Fn() -> bool + Send + Sync>;
pub type EditionPathsFn = Arc<dyn Fn(WorkBuddyEdition) -> WorkBuddyPaths + Send + Sync>;
pub type EditionCheck = Arc<dyn Fn(WorkBuddyEdition) -> bool + Send + Sync>;
pub type DefaultEditionFn = Arc<dyn Fn() -> WorkBuddyEdition + Send + Sync>;

pub struct WorkBuddyAccountManager {
    data_dir: PathBuf,
    paths_for: EditionPathsFn,
    running: EditionCheck,
    installed: EditionCheck,
    default_edition: DefaultEditionFn,
    /// 账号表；同时充当所有改动（含写 WorkBuddy 的文件）的互斥锁
    store: Mutex<StoreFile>,
    /// 额度查询同一时间只开一条 WBIPC 会话
    quota_gate: tokio::sync::Mutex<()>,
    /// 进行中的「重新登录」（按版本隔离；只在内存里，先拿 `store` 锁再拿它）
    reauth: Mutex<BTreeMap<WorkBuddyEdition, PendingReauth>>,
    /// 最近一次「重新登录」的结果和完成时刻（按版本隔离）
    reauth_outcome: Mutex<BTreeMap<WorkBuddyEdition, (Instant, WorkBuddyReauthOutcome)>>,
}

impl WorkBuddyAccountManager {
    pub fn new(data_dir: PathBuf) -> Self {
        Self::with_edition_checks_and_default(
            data_dir,
            Arc::new(WorkBuddyPaths::for_edition),
            Arc::new(workbuddy_running_for),
            Arc::new(workbuddy_installed_for),
            Arc::new(crate::workbuddy_config::current_edition),
        )
    }

    pub fn with_paths(data_dir: PathBuf, paths: WorkBuddyPaths, running: RunningCheck) -> Self {
        Self::with_checks(data_dir, paths, running, Arc::new(|| true))
    }

    pub fn with_checks(
        data_dir: PathBuf,
        paths: WorkBuddyPaths,
        running: RunningCheck,
        installed: InstalledCheck,
    ) -> Self {
        let target_edition = paths.edition;
        Self::with_edition_checks_and_default(
            data_dir,
            Arc::new(move |edition| {
                if edition == target_edition {
                    paths.clone()
                } else {
                    WorkBuddyPaths::for_edition(edition)
                }
            }),
            Arc::new(move |edition| edition == target_edition && running()),
            Arc::new(move |edition| edition == target_edition && installed()),
            Arc::new(move || target_edition),
        )
    }

    pub fn with_edition_checks(
        data_dir: PathBuf,
        paths_for: EditionPathsFn,
        running: EditionCheck,
        installed: EditionCheck,
    ) -> Self {
        Self::with_edition_checks_and_default(
            data_dir,
            paths_for,
            running,
            installed,
            Arc::new(|| WorkBuddyEdition::Cn),
        )
    }

    pub fn with_edition_checks_and_default(
        data_dir: PathBuf,
        paths_for: EditionPathsFn,
        running: EditionCheck,
        installed: EditionCheck,
        default_edition: DefaultEditionFn,
    ) -> Self {
        let path = data_dir.join(STORE_FILENAME);
        let store = crate::config::load_json_or_set_aside(&path, "WorkBuddyAccount");
        Self {
            data_dir,
            paths_for,
            running,
            installed,
            default_edition,
            store: Mutex::new(store),
            quota_gate: tokio::sync::Mutex::new(()),
            reauth: Mutex::new(BTreeMap::new()),
            reauth_outcome: Mutex::new(BTreeMap::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, StoreFile> {
        self.store.lock_recover()
    }

    /// 没传显式版本时，跟随设置页/应用页选中的默认版本（`workbuddyEdition` / 界面语言），与 Qoder 一致。
    pub fn resolve_edition(&self, edition: Option<WorkBuddyEdition>) -> WorkBuddyEdition {
        edition.unwrap_or_else(|| (self.default_edition)())
    }

    fn sync_edition_live(
        &self,
        store: &mut StoreFile,
        edition: WorkBuddyEdition,
    ) -> Result<(Option<String>, bool), AppError> {
        if !(self.installed)(edition) {
            return Ok((None, false));
        }
        let paths = (self.paths_for)(edition);
        match self.read_live_for(edition, &paths) {
            Ok(LiveLogin::Known { bundle, identity }) => {
                if let Some(pending) = self.take_settled_reauth(edition, &bundle, &identity) {
                    let account = self.settle_reauth(store, edition, pending, bundle, identity);
                    Ok((Some(account.id), true))
                } else {
                    Ok(absorb_known(store, edition, bundle, identity, false, false))
                }
            }
            Ok(_) => Ok((None, false)),
            Err(error) => {
                log::warn!(
                    "[WorkBuddyAccount] 读取 {} 当前登录失败: {error}",
                    edition.display_name()
                );
                Ok((None, false))
            }
        }
    }

    /// 列出账号。只刷新已收录的号（WorkBuddy 续期后把快照更新成最新）；桌面端没收录过
    /// 的登录不自动收进账号表（不会自己冒出来，与其他应用默认不读取一致），由用户点
    /// 「收录」显式收进来。重新登录的结果照常在这里了结（用户主动发起的流程）。用户删过
    /// 的号不会被自动加回来。只写 CC Switch 自己的账号表，绝不碰 WorkBuddy 的凭据文件。
    pub fn status(&self) -> Result<WorkBuddyAccountStatus, AppError> {
        self.status_for(None)
    }

    pub fn status_for(
        &self,
        edition: Option<WorkBuddyEdition>,
    ) -> Result<WorkBuddyAccountStatus, AppError> {
        let mut store = self.lock();
        let editions: Vec<WorkBuddyEdition> = match edition {
            Some(ed) => vec![ed],
            None => vec![WorkBuddyEdition::Cn, WorkBuddyEdition::Global],
        };
        let mut any_changed = false;
        let mut current_map: BTreeMap<WorkBuddyEdition, Option<String>> = BTreeMap::new();
        for ed in &editions {
            let (current, changed) = self.sync_edition_live(&mut store, *ed)?;
            any_changed |= changed;
            current_map.insert(*ed, current);
        }
        if any_changed {
            self.persist(&store)?;
        }

        let current_account_ids: Vec<String> = editions
            .iter()
            .filter_map(|ed| current_map.get(ed).and_then(|id| id.clone()))
            .collect();
        let preferred = self.resolve_edition(edition);
        let current_account_id = current_map
            .get(&preferred)
            .and_then(|id| id.clone())
            .or_else(|| current_account_ids.first().cloned());

        let accounts: Vec<WorkBuddyAccount> = sorted_accounts(&store)
            .into_iter()
            .filter(|account| edition.is_none_or(|ed| account.edition == ed))
            .collect();

        Ok(WorkBuddyAccountStatus {
            accounts,
            current_account_id,
            current_account_ids,
        })
    }

    pub fn live_state(&self) -> WorkBuddyLiveState {
        self.live_state_for(None)
    }

    pub fn live_state_for(&self, edition: Option<WorkBuddyEdition>) -> WorkBuddyLiveState {
        let edition = self.resolve_edition(edition);
        let installed = (self.installed)(edition);
        let running = installed && (self.running)(edition);
        let paths = (self.paths_for)(edition);
        let mut store = self.lock();
        let (signed_in, recognized, imported, uncollected_login) = if !installed {
            (false, false, false, None)
        } else {
            match self.read_live_for(edition, &paths) {
                Ok(LiveLogin::Known { bundle, identity }) => {
                    // 等着重新登录时顺手收下新登录，好把结果告诉界面
                    if let Some(pending) = self.take_settled_reauth(edition, &bundle, &identity) {
                        self.settle_reauth(&mut store, edition, pending, bundle, identity.clone());
                        if let Err(error) = self.persist(&store) {
                            log::warn!("[WorkBuddyAccount] 保存重新登录的账号失败: {error}");
                        }
                    }
                    let imported = store.accounts.contains_key(&identity.id);
                    let label = identity
                        .nickname
                        .clone()
                        .unwrap_or_else(|| identity.raw_id.clone());
                    (
                        true,
                        true,
                        imported,
                        if imported { None } else { Some(label) },
                    )
                }
                Ok(LiveLogin::Unrecognized(_)) => (true, false, false, None),
                Ok(LiveLogin::None) | Err(_) => (false, false, false, None),
            }
        };
        let reauth = {
            let mut outcomes = self.reauth_outcome.lock_recover();
            if outcomes
                .get(&edition)
                .is_some_and(|(at, _)| at.elapsed() > REAUTH_NOTICE)
            {
                outcomes.remove(&edition);
            }
            outcomes.get(&edition).map(|(_, outcome)| outcome.clone())
        };
        WorkBuddyLiveState {
            edition,
            installed,
            running,
            signed_in,
            recognized,
            imported,
            uncollected_login,
            reauth,
        }
    }

    /// 收录 WorkBuddy 当前登录的账号（已收录的就更新副本）。
    pub fn import_current(&self) -> Result<ImportOutcome, AppError> {
        self.import_current_for(None)
    }

    pub fn import_current_for(
        &self,
        edition: Option<WorkBuddyEdition>,
    ) -> Result<ImportOutcome, AppError> {
        let edition = self.resolve_edition(edition);
        let paths = (self.paths_for)(edition);
        let app_name = edition.display_name();
        let mut store = self.lock();
        match self.read_live_for(edition, &paths)? {
            LiveLogin::None => Err(AppError::localized(
                "workbuddy.account.not_signed_in",
                format!("{app_name} 当前没有登录。请先在 {app_name} 里登录，再回来收录。"),
                format!("{app_name} is not signed in. Sign in in {app_name} first, then add the account here."),
            )),
            LiveLogin::Unrecognized(bundle) => {
                self.stash_unrecognized(edition, &bundle)?;
                Err(AppError::localized(
                    "workbuddy.account.unrecognized",
                    format!("认不出 {app_name} 当前登录的账号（格式可能变了），暂时无法收录；这组凭据已原样暂存。"),
                    format!("Couldn't recognize the account {app_name} is signed in with (the format may have changed). It was stashed as-is but can't be added yet."),
                ))
            }
            LiveLogin::Known { bundle, identity } => {
                let created = !store.accounts.contains_key(&identity.id);
                let account =
                    if let Some(pending) = self.take_settled_reauth(edition, &bundle, &identity) {
                        self.settle_reauth(&mut store, edition, pending, bundle, identity)
                    } else {
                        // 手动收录是明确意愿，解除之前的「删除」标记
                        store.dismissed.remove(&identity.id);
                        upsert(&mut store, edition, bundle, identity)
                    };
                self.persist(&store)?;
                Ok(ImportOutcome { account, created })
            }
        }
    }

    /// 把 WorkBuddy 的登录换成这个账号：确认未运行 → 收回当前那组 → 原子还原目标组 →
    /// 清登出标记 → 读回校验。已经是它时什么都不写。
    pub fn switch_to(&self, account_id: &str) -> Result<(), AppError> {
        let mut store = self.lock();
        let target = store
            .accounts
            .get(account_id)
            .cloned()
            .ok_or_else(|| account_not_found(account_id))?;
        let edition = target.edition;
        let app_name = edition.display_name();
        if WorkBuddyAccount::from(&target).expired {
            return Err(AppError::localized(
                "workbuddy.account.expired",
                format!("这个账号的登录已过期，请在 {app_name} 里重新登录后再收录。"),
                format!("This account's sign-in has expired. Sign in again in {app_name}, then add it again."),
            ));
        }
        let paths = (self.paths_for)(edition);
        self.ensure_quiet_for(edition, &paths)?;

        let live = self.read_live_for(edition, &paths)?;
        let previous = match &live {
            LiveLogin::Known { bundle, .. } | LiveLogin::Unrecognized(bundle) => {
                Some(bundle.clone())
            }
            LiveLogin::None => None,
        };
        let current = match live {
            LiveLogin::Known { bundle, identity } => {
                let id = identity.id.clone();
                if let Some(pending) = self.take_settled_reauth(edition, &bundle, &identity) {
                    // 等着的重新登录先了结，再切走
                    self.settle_reauth(&mut store, edition, pending, bundle, identity);
                    self.persist(&store)?;
                } else {
                    // 当前登着的号即便之前被删过也要收回来，免得切走后这份登录彻底丢了
                    let was_dismissed = store.dismissed.remove(&id);
                    if was_dismissed
                        || store.accounts.get(&id).map(|data| &data.bundle) != Some(&bundle)
                    {
                        upsert(&mut store, edition, bundle, identity);
                        self.persist(&store)?;
                    }
                }
                Some(id)
            }
            LiveLogin::Unrecognized(bundle) => {
                self.stash_unrecognized(edition, &bundle)?;
                None
            }
            LiveLogin::None => None,
        };
        if current.as_deref() == Some(account_id) {
            return Ok(());
        }
        // 切走以后这个版本登的换成了别的号，该版本还没等到的「重新登录」作废
        self.clear_reauth(edition);
        // 收回后用最新的副本（目标就是刚收回的那个时上面已经返回了）
        let target_bundle = store
            .accounts
            .get(account_id)
            .map(|data| data.bundle.clone())
            .unwrap_or(target.bundle);

        if let Err(error) = Self::restore(&paths, &target_bundle) {
            // 尽量把原来那组放回去，免得 WorkBuddy 落在半新半旧的状态
            if let Some(previous) = &previous {
                if let Err(rollback) = Self::restore(&paths, previous) {
                    log::error!("[WorkBuddyAccount] 切换失败后回滚也失败: {rollback}");
                }
            }
            return Err(error);
        }
        if !Self::verify(&paths, &target_bundle)? {
            return Err(AppError::localized(
                "workbuddy.account.write_verify_failed",
                format!("写入后核对不一致，{app_name} 的登录可能没有切换成功。"),
                format!("The written sign-in did not verify; {app_name} may not have switched accounts."),
            ));
        }
        log::info!("[WorkBuddyAccount] 已切换 {app_name} 登录");
        Ok(())
    }

    /// 让 WorkBuddy 下次打开时停在登录页，好登录另一个账号：先收录当前账号，再写登出标记。
    /// 只在本机写标记（和 WorkBuddy 自己登出时一样），不调用服务端登出，`.info` 原样留着。
    pub fn prepare_new_login(&self) -> Result<Option<WorkBuddyAccount>, AppError> {
        self.prepare_new_login_for(None)
    }

    pub fn prepare_new_login_for(
        &self,
        edition: Option<WorkBuddyEdition>,
    ) -> Result<Option<WorkBuddyAccount>, AppError> {
        let edition = self.resolve_edition(edition);
        self.prepare_login(edition, None)
    }

    /// 「重新登录」这个账号：走登录另一个账号的流程（收录当前登录 → 写登出标记），并记住
    /// 目标。之后收录到的新登录如果就是它，用新的整组文件替换它的旧快照（账号 id、昵称、
    /// 绑定它的卡都不变）；登进了别的号就按普通收录处理。两种结果都经 `live_state` 的 `reauth` 告诉界面。
    ///
    /// WorkBuddy 正在运行时照样返回「正在运行」的错误、不写登出标记，但目标已经记下：
    /// 用户直接在 WorkBuddy 里退出再登录这个号，也会替换快照。
    pub fn prepare_reauth(&self, account_id: &str) -> Result<Option<WorkBuddyAccount>, AppError> {
        self.prepare_reauth_for(account_id, None)
    }

    pub fn prepare_reauth_for(
        &self,
        account_id: &str,
        edition: Option<WorkBuddyEdition>,
    ) -> Result<Option<WorkBuddyAccount>, AppError> {
        let target_edition = {
            let store = self.lock();
            store
                .accounts
                .get(account_id)
                .map(|account| account.edition)
                .ok_or_else(|| account_not_found(account_id))?
        };
        if let Some(requested) = edition {
            if requested != target_edition {
                return Err(AppError::Message(format!(
                    "账号 {account_id} 属于 {}，不能用 {} 重新登录",
                    target_edition.display_name(),
                    requested.display_name()
                )));
            }
        }
        self.prepare_login(target_edition, Some(account_id))
    }

    fn prepare_login(
        &self,
        edition: WorkBuddyEdition,
        reauth_target: Option<&str>,
    ) -> Result<Option<WorkBuddyAccount>, AppError> {
        let mut store = self.lock();
        if let Some(target) = reauth_target {
            if !store.accounts.contains_key(target) {
                return Err(account_not_found(target));
            }
        }
        let paths = (self.paths_for)(edition);
        let live = self.read_live_for(edition, &paths);
        let (baseline_info, baseline_uid) = match &live {
            Ok(LiveLogin::Known { bundle, identity }) => {
                (Some(bundle.info.clone()), Some(identity.id.clone()))
            }
            Ok(LiveLogin::Unrecognized(bundle)) => (Some(bundle.info.clone()), None),
            Ok(LiveLogin::None) | Err(_) => (None, None),
        };
        // 新的一轮：旧结果不再提示；普通的「登录另一个账号」也会取消该版本之前没等到的重新登录，
        // 改为等一个新号（登进来后照常收录，不靠查看状态自动收录）
        self.reauth_outcome.lock_recover().remove(&edition);
        self.reauth.lock_recover().insert(
            edition,
            PendingReauth {
                target: reauth_target.map(str::to_string),
                baseline_info,
                baseline_uid,
                started: Instant::now(),
            },
        );
        self.ensure_quiet_for(edition, &paths)?;
        let captured = match live? {
            LiveLogin::Known { bundle, identity } => {
                store.dismissed.remove(&identity.id);
                let account = upsert(&mut store, edition, bundle, identity);
                self.persist(&store)?;
                Some(account)
            }
            LiveLogin::Unrecognized(bundle) => {
                self.stash_unrecognized(edition, &bundle)?;
                None
            }
            LiveLogin::None => return Ok(None),
        };
        let marker = chrono::Utc::now()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            .into_bytes();
        crate::config::atomic_write_private(&paths.logout_marker(), &marker)?;
        Ok(captured)
    }

    /// 只删 CC Switch 里的副本，不碰 WorkBuddy 的文件。记进 `dismissed`，这样即便它正是
    /// WorkBuddy 当前登着的号，也不会被自动收录马上加回来（想找回点「收录当前登录」即可）。
    pub fn remove(&self, account_id: &str) -> Result<(), AppError> {
        let mut store = self.lock();
        let removed = store
            .accounts
            .remove(account_id)
            .ok_or_else(|| account_not_found(account_id))?;
        store.dismissed.insert(account_id.to_string());
        let mut reauth = self.reauth.lock_recover();
        if reauth
            .get(&removed.edition)
            .is_some_and(|p| p.target.as_deref() == Some(account_id))
        {
            reauth.remove(&removed.edition);
        }
        drop(reauth);
        self.persist(&store)
    }

    // ---------- 额度 ----------

    /// 查额度前要知道的：上次缓存、它是不是 WorkBuddy 当前登着的号、WorkBuddy 在不在运行。
    /// 顺手把当前登录收录 / 更新进账号表（同 `status`）。
    fn quota_context(&self, account_id: &str) -> Result<quota::QuotaContext, AppError> {
        let edition = {
            let store = self.lock();
            store
                .accounts
                .get(account_id)
                .ok_or_else(|| account_not_found(account_id))?
                .edition
        };
        let current = self.status_for(Some(edition))?.current_account_id;
        let cached = {
            let store = self.lock();
            store
                .accounts
                .get(account_id)
                .ok_or_else(|| account_not_found(account_id))?
                .quota
                .clone()
        };
        let paths = (self.paths_for)(edition);
        let current = current.as_deref() == Some(account_id);
        // 企业号（`.info` 带 `enterpriseId`）的额度走企业接口（同 WorkBuddy `billing()`）
        let enterprise = current
            && live_account(&paths)
                .is_some_and(|account| plain(account.get("enterpriseId")).is_some());
        Ok(quota::QuotaContext {
            cached,
            current,
            running: current && (self.running)(edition),
            enterprise,
            discovery: paths.wbipc_discovery,
        })
    }

    /// 把查到的额度记进账号表。查询期间 WorkBuddy 换了号（当前登录已经不是它）就不记，返回 false。
    fn save_quota(
        &self,
        account_id: &str,
        snapshot: WorkBuddyQuotaSnapshot,
    ) -> Result<bool, AppError> {
        let mut store = self.lock();
        let Some(edition) = store.accounts.get(account_id).map(|a| a.edition) else {
            return Ok(false);
        };
        let paths = (self.paths_for)(edition);
        let still_current = matches!(
            self.read_live_for(edition, &paths),
            Ok(LiveLogin::Known { ref identity, .. }) if identity.id == account_id
        );
        let Some(account) = store.accounts.get_mut(account_id) else {
            return Ok(false);
        };
        if !still_current {
            return Ok(false);
        }
        account.quota = Some(snapshot);
        self.persist(&store)?;
        Ok(true)
    }

    // ---------- 内部 ----------

    fn clear_reauth(&self, edition: WorkBuddyEdition) {
        self.reauth.lock_recover().remove(&edition);
    }

    /// 有进行中的「重新登录」且 WorkBuddy 这边出现了它要等的新登录时，取出它。
    /// 新登录指：登的就是目标、且和发起时那份不同；或者登进了发起时之外的另一个号。
    /// 发起时那个号自己刷新 token 不算（还在等）。超时的直接作废。
    fn take_settled_reauth(
        &self,
        edition: WorkBuddyEdition,
        bundle: &Bundle,
        identity: &Identity,
    ) -> Option<PendingReauth> {
        let mut reauth = self.reauth.lock_recover();
        let settled = match reauth.get(&edition) {
            None => return None,
            Some(p) if p.started.elapsed() > REAUTH_WINDOW => {
                reauth.remove(&edition);
                return None;
            }
            Some(p) if p.target.as_deref() == Some(identity.id.as_str()) => {
                p.baseline_info.as_deref() != Some(bundle.info.as_str())
            }
            Some(p) => p.baseline_uid.as_deref() != Some(identity.id.as_str()),
        };
        if settled {
            reauth.remove(&edition)
        } else {
            None
        }
    }

    /// 收下重新登录（或登录另一个账号）得到的新登录；重新登录的记下结果等 `live_state` 报给界面。
    fn settle_reauth(
        &self,
        store: &mut StoreFile,
        edition: WorkBuddyEdition,
        pending: PendingReauth,
        bundle: Bundle,
        identity: Identity,
    ) -> WorkBuddyAccount {
        let Some(target) = pending.target else {
            // 登录另一个账号：新号收录即可，界面会在账号列表里看到它
            store.dismissed.remove(&identity.id);
            let account = upsert(store, edition, bundle, identity);
            log::info!("[WorkBuddyAccount] 已收录新登录的账号");
            return account;
        };
        let target_login = store
            .accounts
            .get(&target)
            .map(|data| WorkBuddyAccount::from(data).label())
            .unwrap_or_else(|| target.clone());
        let same_account = identity.id == target && store.accounts.contains_key(&target);
        let created = !store.accounts.contains_key(&identity.id);
        store.dismissed.remove(&identity.id);
        // 同一个号时 `upsert` 就是替换快照：账号 id、收录时间、额度缓存不变（绑定它的官方卡按 id
        // 找它，不受影响），昵称读不到时保留旧的；到期时间换成新会话的，过期状态随之清掉。
        let account = upsert(store, edition, bundle, identity);
        log::info!(
            "[WorkBuddyAccount] 重新登录完成（{}）",
            if same_account {
                "同一账号，已替换快照"
            } else {
                "登进了另一个账号"
            }
        );
        self.reauth_outcome.lock_recover().insert(
            edition,
            (
                Instant::now(),
                WorkBuddyReauthOutcome {
                    id: chrono::Utc::now().timestamp_millis(),
                    target_id: target,
                    target_login,
                    account_id: account.id.clone(),
                    login: account.label(),
                    same_account,
                    created: !same_account && created,
                },
            ),
        );
        account
    }

    /// WorkBuddy 没在运行、也没在写凭据。
    fn ensure_quiet_for(
        &self,
        edition: WorkBuddyEdition,
        paths: &WorkBuddyPaths,
    ) -> Result<(), AppError> {
        let app_name = edition.display_name();
        if (self.running)(edition) {
            return Err(AppError::localized(
                "workbuddy.account.running",
                format!("{app_name} 正在运行。请先完全退出 {app_name}（含菜单栏/托盘），再切换账号。"),
                format!("{app_name} is running. Quit {app_name} completely (including the menu bar / tray) before switching accounts."),
            ));
        }
        let fresh_lock = std::fs::metadata(paths.lock_dir())
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age < LOCK_FRESH);
        if fresh_lock {
            return Err(AppError::localized(
                "workbuddy.account.locked",
                format!("{app_name} 正在写入登录凭据，请稍后再试。"),
                format!("{app_name} is writing its sign-in right now. Try again in a moment."),
            ));
        }
        Ok(())
    }

    fn read_live_for(
        &self,
        edition: WorkBuddyEdition,
        paths: &WorkBuddyPaths,
    ) -> Result<LiveLogin, AppError> {
        let auth_dir = paths.active_auth_dir();
        if auth_dir.join(edition.logout_marker_filename()).exists() {
            return Ok(LiveLogin::None);
        }
        let info_path = auth_dir.join(edition.info_filename());
        let info = match std::fs::read(&info_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LiveLogin::None)
            }
            Err(error) => return Err(AppError::io(&info_path, error)),
        };
        let identity = serde_json::from_slice::<Value>(&info)
            .ok()
            .and_then(|doc| identity(&doc, edition))
            .map(|mut identity| {
                // 用 WorkBuddy 明文画像补上加密读不到的昵称和版型（仅当 uid 对得上当前登录）。
                // 昵称不算敏感，可以缓存进账号表的显示名；画像读不到就保持 uid 显示。
                if let Some(profile) = read_profile_snapshot(&paths.profile_snapshot) {
                    if profile.uid == identity.raw_id {
                        if identity.nickname.is_none() {
                            identity.nickname = profile.nickname;
                        }
                        identity.plan = profile.plan;
                    }
                }
                identity
            });

        let mut observations = BTreeMap::new();
        if let Ok(entries) = std::fs::read_dir(&auth_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !paths.is_observation_name(&name) {
                    continue;
                }
                match std::fs::read(entry.path()) {
                    Ok(bytes) => {
                        observations.insert(name, STANDARD.encode(bytes));
                    }
                    Err(error) => {
                        log::warn!("[WorkBuddyAccount] 读取观测文件失败，跳过: {error}");
                    }
                }
            }
        }
        let keyblob = match std::fs::read(&paths.keyblob) {
            Ok(bytes) => Some(STANDARD.encode(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(AppError::io(&paths.keyblob, error)),
        };
        let bundle = Bundle {
            info: STANDARD.encode(info),
            observations,
            keyblob,
        };
        Ok(match identity {
            Some(identity) => LiveLogin::Known { bundle, identity },
            None => LiveLogin::Unrecognized(bundle),
        })
    }

    /// 把一组文件写回去：keyblob → 观测文件 → `.info` → 删登出标记。每个文件都是临时文件 + rename。
    fn restore(paths: &WorkBuddyPaths, bundle: &Bundle) -> Result<(), AppError> {
        let info = decode(&bundle.info)?;
        let keyblob = bundle.keyblob.as_deref().map(decode).transpose()?;
        let mut observations = Vec::new();
        for (name, content) in &bundle.observations {
            if !paths.is_observation_name(name) {
                return Err(AppError::Message(format!("观测文件名不合法: {name}")));
            }
            observations.push((name.as_str(), decode(content)?));
        }

        // 先定下写哪个目录，写到一半也不会换地方
        let auth_dir = paths.active_auth_dir();
        if let Some(keyblob) = keyblob {
            crate::config::atomic_write_private(&paths.keyblob, &keyblob)?;
        }
        // 上一个账号的观测文件已经收进它的副本，这里换成目标账号那一份（绝不碰另一个版本的观测文件）
        if let Ok(entries) = std::fs::read_dir(&auth_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if paths.is_observation_name(&name) && !bundle.observations.contains_key(&name) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        for (name, content) in observations {
            crate::config::atomic_write_private(&auth_dir.join(name), &content)?;
        }
        crate::config::atomic_write_private(&auth_dir.join(paths.edition.info_filename()), &info)?;
        let marker = auth_dir.join(paths.edition.logout_marker_filename());
        match std::fs::remove_file(&marker) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(AppError::io(&marker, error)),
        }
        Ok(())
    }

    fn verify(paths: &WorkBuddyPaths, bundle: &Bundle) -> Result<bool, AppError> {
        let auth_dir = paths.active_auth_dir();
        if auth_dir
            .join(paths.edition.logout_marker_filename())
            .exists()
        {
            return Ok(false);
        }
        let info = std::fs::read(auth_dir.join(paths.edition.info_filename())).ok();
        if info.as_deref() != Some(decode(&bundle.info)?.as_slice()) {
            return Ok(false);
        }
        if let Some(keyblob) = &bundle.keyblob {
            let written = std::fs::read(&paths.keyblob).ok();
            if written.as_deref() != Some(decode(keyblob)?.as_slice()) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn stash_unrecognized(
        &self,
        edition: WorkBuddyEdition,
        bundle: &Bundle,
    ) -> Result<(), AppError> {
        let content = serde_json::to_vec_pretty(&serde_json::json!({
            "edition": edition,
            "bundle": bundle,
            "saved_at": chrono::Utc::now().timestamp_millis(),
        }))
        .map_err(|source| AppError::JsonSerialize { source })?;
        crate::config::atomic_write_private(&self.data_dir.join(edition.stash_filename()), &content)
    }

    fn persist(&self, store: &StoreFile) -> Result<(), AppError> {
        let snapshot = StoreFile {
            version: 1,
            accounts: store.accounts.clone(),
            dismissed: store.dismissed.clone(),
        };
        let content = serde_json::to_vec_pretty(&snapshot)
            .map_err(|source| AppError::JsonSerialize { source })?;
        crate::config::atomic_write_private(&self.data_dir.join(STORE_FILENAME), &content)
    }
}

/// 把识别出的当前登录并进账号表。返回它的 id 和账号表是否真的变了（变了才需要落盘）。
/// `import_unknown` 为 false 时，没收录的号不自动收录（查看状态只刷新已收录的号，没见过的
/// 等用户点「收录」，不会自己冒出来）。
/// `import_dismissed` 为 false 时，用户删过的号不会被自动加回来；切换/收录等明确意愿为 true。
fn absorb_known(
    store: &mut StoreFile,
    edition: WorkBuddyEdition,
    bundle: Bundle,
    identity: Identity,
    import_unknown: bool,
    import_dismissed: bool,
) -> (Option<String>, bool) {
    let id = identity.id.clone();
    if let Some(existing) = store.accounts.get(&id) {
        // 已收录：只有快照或明文字段真的变了才算「变化」，避免每次轮询都写盘
        let unchanged = existing.edition == edition
            && existing.bundle == bundle
            && (identity.kind.is_none() || existing.kind == identity.kind)
            && (identity.nickname.is_none() || existing.nickname == identity.nickname)
            && (identity.plan.is_none() || existing.plan == identity.plan)
            && existing.expires_at == identity.expires_at
            && existing.refresh_expires_at == identity.refresh_expires_at;
        if unchanged {
            return (Some(id), false);
        }
        upsert(store, edition, bundle, identity);
        return (Some(id), true);
    }
    if store.dismissed.contains(&id) && !import_dismissed {
        return (None, false);
    }
    if !import_unknown {
        // 没收录的号：查看状态不自动收录，等用户点「收录」
        return (None, false);
    }
    store.dismissed.remove(&id);
    upsert(store, edition, bundle, identity);
    (Some(id), true)
}

fn upsert(
    store: &mut StoreFile,
    edition: WorkBuddyEdition,
    bundle: Bundle,
    identity: Identity,
) -> WorkBuddyAccount {
    let now = chrono::Utc::now().timestamp();
    let entry = store
        .accounts
        .entry(identity.id.clone())
        .or_insert_with(|| AccountData {
            id: identity.id.clone(),
            edition,
            kind: None,
            nickname: None,
            plan: None,
            expires_at: None,
            refresh_expires_at: None,
            bundle: bundle.clone(),
            added_at: now,
            captured_at: now,
            quota: None,
        });
    entry.edition = edition;
    entry.bundle = bundle;
    entry.captured_at = now;
    // 新会话里加密了的字段读不出来时保留旧值
    if identity.kind.is_some() {
        entry.kind = identity.kind;
    }
    if identity.nickname.is_some() {
        entry.nickname = identity.nickname;
    }
    // 画像暂时读不到时保留旧版型
    if identity.plan.is_some() {
        entry.plan = identity.plan;
    }
    entry.expires_at = identity.expires_at;
    entry.refresh_expires_at = identity.refresh_expires_at;
    WorkBuddyAccount::from(&*entry)
}

fn sorted_accounts(store: &StoreFile) -> Vec<WorkBuddyAccount> {
    let mut accounts: Vec<WorkBuddyAccount> = store
        .accounts
        .values()
        .map(WorkBuddyAccount::from)
        .collect();
    accounts.sort_by_key(|account| account.added_at);
    accounts
}

/// 明文字段：字符串（非空）或数字。加密信封（对象）当作读不到。
fn plain(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.trim().to_string()).filter(|text| !text.is_empty()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// 明文时间戳统一成秒（毫秒的也认）。
fn plain_timestamp(value: Option<&Value>) -> Option<i64> {
    let raw = match value? {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value as i64))?,
        Value::String(text) => text.trim().parse::<i64>().ok()?,
        _ => return None,
    };
    if raw <= 0 {
        return None;
    }
    Some(if raw > 100_000_000_000 {
        raw / 1000
    } else {
        raw
    })
}

fn identity(doc: &Value, edition: WorkBuddyEdition) -> Option<Identity> {
    let account = doc.get("account")?.as_object()?;
    let raw_id = plain(account.get("uid"))
        .or_else(|| plain(account.get("uin")).map(|uin| format!("uin:{uin}")))?;
    let auth = doc.get("auth");
    Some(Identity {
        id: edition.account_id(&raw_id),
        raw_id,
        edition,
        kind: plain(account.get("type")),
        nickname: plain(account.get("nickname")),
        // `.info` 里没有明文版型；交给 read_live 用明文画像补
        plan: None,
        expires_at: plain_timestamp(auth.and_then(|auth| auth.get("expiresAt"))),
        refresh_expires_at: plain_timestamp(auth.and_then(|auth| auth.get("refreshExpiresAt"))),
    })
}

/// WorkBuddy 当前账号的数据目录（WorkBuddy `WorkbuddyPathService.userDir`）：登录后是
/// `<数据目录>/user-<uid>-<enterpriseId，没有就是 personal>`，没登录或认不出账号时就是数据目录
/// 本身（WorkBuddy `resolveUserDataDir` 的回落）。用户级说明 `MEMORY.md` 放在这里，换号即换文件。
pub fn user_data_dir() -> PathBuf {
    user_data_dir_in(
        &WorkBuddyPaths::system(),
        &crate::workbuddy_config::data_dir(),
    )
}

fn user_data_dir_in(paths: &WorkBuddyPaths, root: &Path) -> PathBuf {
    let Some(account) = live_account(paths) else {
        return root.to_path_buf();
    };
    let Some(uid) = plain(account.get("uid")).filter(|uid| is_path_segment(uid)) else {
        return root.to_path_buf();
    };
    let scope = plain(account.get("enterpriseId"))
        .filter(|scope| is_path_segment(scope))
        .unwrap_or_else(|| "personal".to_string());
    root.join(format!("user-{uid}-{scope}"))
}

/// `.info` 里明文的 `account`（uid、版型、`enterpriseId` 等，不含 token）；没登录或读不出时为 `None`。
fn live_account(paths: &WorkBuddyPaths) -> Option<Value> {
    let auth_dir = paths.active_auth_dir();
    if auth_dir
        .join(paths.edition.logout_marker_filename())
        .exists()
    {
        return None;
    }
    std::fs::read(auth_dir.join(paths.edition.info_filename()))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|mut doc| doc.get_mut("account").map(Value::take))
}

/// 拼进目录名的明文字段：不能带路径分隔符或 `..`（`.info` 是外部文件）。
fn is_path_segment(value: &str) -> bool {
    !value.contains(['/', '\\']) && !value.contains("..")
}

fn is_observation_name_for(edition: WorkBuddyEdition, name: &str) -> bool {
    let prefix = edition.observation_prefix();
    name.len() > prefix.len() + OBSERVATION_SUFFIX.len()
        && name.starts_with(prefix)
        && name.ends_with(OBSERVATION_SUFFIX)
        && !name.contains(['/', '\\'])
        && !name.contains("..")
}

#[cfg(test)]
fn is_observation_name(name: &str) -> bool {
    is_observation_name_for(WorkBuddyEdition::Cn, name)
}

fn decode(content: &str) -> Result<Vec<u8>, AppError> {
    STANDARD
        .decode(content)
        .map_err(|error| AppError::Message(format!("WorkBuddy 账号副本已损坏: {error}")))
}

fn account_not_found(account_id: &str) -> AppError {
    AppError::Message(format!("找不到这个 WorkBuddy 账号: {account_id}"))
}

/// macOS 上两个版本对应的 bundle id。
#[cfg(target_os = "macos")]
pub(crate) fn mac_bundle_id(edition: WorkBuddyEdition) -> &'static str {
    match edition {
        WorkBuddyEdition::Cn => "com.tencent.workbuddy.mac",
        WorkBuddyEdition::Global => "com.workbuddy.workbuddy-ai",
    }
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn exe_names_for(edition: WorkBuddyEdition) -> &'static [&'static str] {
    match edition {
        WorkBuddyEdition::Cn => &["WorkBuddy.exe", "WorkBuddy-app.exe"],
        WorkBuddyEdition::Global => &[
            "WorkBuddyAI.exe",
            "WorkBuddy AI.exe",
            "WorkBuddyAI-app.exe",
            "WorkBuddy AI-app.exe",
        ],
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_version_suffix(rest: &str) -> bool {
    let trimmed = rest.trim();
    if trimmed.is_empty() {
        return false;
    }
    let version_part = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    version_part.starts_with(|c: char| c.is_ascii_digit())
}

/// Windows 卸载注册表里的 DisplayName 是否属于指定版本的 WorkBuddy 桌面端。
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_workbuddy_display_name_for(name: &str, edition: WorkBuddyEdition) -> bool {
    let trimmed = name.trim();
    match edition {
        WorkBuddyEdition::Cn => {
            if trimmed.eq_ignore_ascii_case("workbuddy") {
                return true;
            }
            let Some(rest) = trimmed
                .get(..10)
                .filter(|prefix| prefix.eq_ignore_ascii_case("workbuddy "))
                .map(|_| &trimmed[10..])
            else {
                return false;
            };
            is_version_suffix(rest)
        }
        WorkBuddyEdition::Global => {
            for exact in ["workbuddy ai", "workbuddyai"] {
                if trimmed.eq_ignore_ascii_case(exact) {
                    return true;
                }
                let prefix_len = exact.len() + 1;
                if let Some(rest) = trimmed
                    .get(..prefix_len)
                    .filter(|prefix| {
                        prefix.as_bytes()[..exact.len()].eq_ignore_ascii_case(exact.as_bytes())
                            && prefix.as_bytes()[exact.len()] == b' '
                    })
                    .map(|_| &trimmed[prefix_len..])
                {
                    if is_version_suffix(rest) {
                        return true;
                    }
                }
            }
            false
        }
    }
}

/// Windows 卸载注册表里的 DisplayName 是否属于 WorkBuddy 国内版桌面端（排除 WorkBuddy AI）。
#[cfg(test)]
pub(crate) fn is_workbuddy_desktop_display_name(name: &str) -> bool {
    is_workbuddy_display_name_for(name, WorkBuddyEdition::Cn)
}

#[cfg(windows)]
fn strip_wrapping_quotes(raw: &str) -> &str {
    raw.trim().trim_matches('"').trim()
}

#[cfg(windows)]
fn parse_display_icon_exe(raw: &str, edition: WorkBuddyEdition) -> Option<PathBuf> {
    let trimmed = strip_wrapping_quotes(raw);
    let path_str = match trimmed.rsplit_once(',') {
        Some((head, idx))
            if !idx.is_empty()
                && idx
                    .trim()
                    .trim_start_matches('-')
                    .chars()
                    .all(|c| c.is_ascii_digit()) =>
        {
            strip_wrapping_quotes(head)
        }
        _ => trimmed,
    };
    if path_str.is_empty() {
        return None;
    }
    let path = PathBuf::from(path_str);
    let is_exe = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        exe_names_for(edition)
            .iter()
            .any(|expected| n.eq_ignore_ascii_case(expected))
    });
    is_exe.then_some(path)
}

#[cfg(windows)]
fn parse_uninstall_dir(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let exe_str = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split_once('"')?.0
    } else {
        trimmed.split_whitespace().next()?
    };
    Path::new(exe_str).parent().map(Path::to_path_buf)
}

/// 探测本机安装的指定版本 WorkBuddy 可执行文件（不把卸载后残留的数据目录或 `.info` 当成已安装）。
pub fn detect_workbuddy_executable_for(edition: WorkBuddyEdition) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
        use winreg::RegKey;

        let exes = exe_names_for(edition);
        let roots = [
            (
                HKEY_CURRENT_USER,
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
            (
                HKEY_LOCAL_MACHINE,
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
            (
                HKEY_LOCAL_MACHINE,
                r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
        ];
        for (hive, subkey) in roots {
            let Ok(parent) = RegKey::predef(hive).open_subkey(subkey) else {
                continue;
            };
            for name in parent.enum_keys().flatten() {
                let Ok(item) = parent.open_subkey(&name) else {
                    continue;
                };
                let Ok(display_name) = item.get_value::<String, _>("DisplayName") else {
                    continue;
                };
                if !is_workbuddy_display_name_for(&display_name, edition) {
                    continue;
                }
                let mut candidates = Vec::new();
                if let Ok(icon) = item.get_value::<String, _>("DisplayIcon") {
                    if let Some(path) = parse_display_icon_exe(&icon, edition) {
                        candidates.push(path);
                    }
                }
                if let Ok(loc) = item.get_value::<String, _>("InstallLocation") {
                    let dir = strip_wrapping_quotes(&loc);
                    if !dir.is_empty() {
                        let base = PathBuf::from(dir);
                        for exe in exes {
                            candidates.push(base.join(exe));
                        }
                    }
                }
                if let Ok(uninst) = item.get_value::<String, _>("UninstallString") {
                    if let Some(dir) = parse_uninstall_dir(&uninst) {
                        for exe in exes {
                            candidates.push(dir.join(exe));
                        }
                    }
                }
                for candidate in candidates {
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
        let mut standard = Vec::new();
        let dir_names: &[&str] = match edition {
            WorkBuddyEdition::Cn => &["WorkBuddy"],
            WorkBuddyEdition::Global => &["WorkBuddyAI", "WorkBuddy AI"],
        };
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            let programs = PathBuf::from(local).join("Programs");
            for dir_name in dir_names {
                for exe in exes {
                    standard.push(programs.join(dir_name).join(exe));
                }
            }
        }
        for env_var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(pf) = std::env::var_os(env_var).filter(|v| !v.is_empty()) {
                let root = PathBuf::from(pf);
                for dir_name in dir_names {
                    for exe in exes {
                        standard.push(root.join(dir_name).join(exe));
                    }
                }
            }
        }
        standard.into_iter().find(|exe| exe.is_file())
    }
    #[cfg(target_os = "macos")]
    {
        let bundle_name = match edition {
            WorkBuddyEdition::Cn => "WorkBuddy.app",
            WorkBuddyEdition::Global => "WorkBuddy AI.app",
        };
        let bundles = [
            PathBuf::from("/Applications").join(bundle_name),
            crate::config::get_home_dir()
                .join("Applications")
                .join(bundle_name),
        ];
        bundles
            .into_iter()
            .find(|bundle| bundle.is_dir() && bundle.join("Contents").join("Info.plist").is_file())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let home = crate::config::get_home_dir();
        let bins: Vec<PathBuf> = match edition {
            WorkBuddyEdition::Cn => vec![
                PathBuf::from("/opt/WorkBuddy/workbuddy"),
                PathBuf::from("/usr/bin/workbuddy"),
                PathBuf::from("/usr/local/bin/workbuddy"),
                home.join(".local/bin/workbuddy"),
            ],
            WorkBuddyEdition::Global => vec![
                PathBuf::from("/opt/WorkBuddyAI/workbuddy-ai"),
                PathBuf::from("/opt/WorkBuddy AI/workbuddy-ai"),
                PathBuf::from("/usr/bin/workbuddy-ai"),
                PathBuf::from("/usr/local/bin/workbuddy-ai"),
                home.join(".local/bin/workbuddy-ai"),
            ],
        };
        bins.into_iter().find(|bin| bin.is_file())
    }
}

/// 指定版本的 WorkBuddy 桌面端是否仍安装在本机（不看卸载后残留的数据目录或 `.info` 凭据文件）。
pub fn workbuddy_installed_for(edition: WorkBuddyEdition) -> bool {
    detect_workbuddy_executable_for(edition).is_some() || workbuddy_running_for(edition)
}

/// 探测本机实际安装的所有 WorkBuddy 版本（顺序与 Qoder 一致：`[global, cn]`）。
pub fn installed_workbuddy_editions() -> Vec<WorkBuddyEdition> {
    [WorkBuddyEdition::Global, WorkBuddyEdition::Cn]
        .into_iter()
        .filter(|&edition| workbuddy_installed_for(edition))
        .collect()
}

/// 指定版本的 WorkBuddy 有没有在运行。macOS 查 bundle id 和 `.app` 里的进程（主进程叫
/// `Electron`，只看进程名认不出来）；Windows 兼容 5.12.1 起国内版 `WorkBuddy-app.exe` 与
/// 国际版 `WorkBuddyAI.exe` 等；Linux 按二进制名匹配。
pub fn workbuddy_running_for(edition: WorkBuddyEdition) -> bool {
    #[cfg(target_os = "macos")]
    {
        let bundle_id = mac_bundle_id(edition);
        let by_bundle = std::process::Command::new("lsappinfo")
            .args(["find", &format!("bundleid={bundle_id}")])
            .stdin(std::process::Stdio::null())
            .output()
            .is_ok_and(|output| !String::from_utf8_lossy(&output.stdout).trim().is_empty());
        by_bundle
            || ps_lines()
                .iter()
                .any(|line| is_workbuddy_process_for(line, edition))
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let Ok(output) = std::process::Command::new("tasklist")
            .args(["/FO", "CSV", "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .output()
        else {
            return false;
        };
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|row| is_workbuddy_tasklist_row_for(row, edition))
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        ps_lines()
            .iter()
            .any(|line| is_workbuddy_process_for(line, edition))
    }
}

/// `tasklist /FO CSV` 的一行是不是指定 WorkBuddy 版本的进程：第一列是映像名。5.12.1 起主进程从
/// `WorkBuddy.exe` 改名为 `WorkBuddy-app.exe`，两个都认。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn is_workbuddy_tasklist_row_for(row: &str, edition: WorkBuddyEdition) -> bool {
    let expected = exe_names_for(edition);
    row.trim_start_matches('"')
        .split('"')
        .next()
        .is_some_and(|name| {
            expected
                .iter()
                .any(|known| name.eq_ignore_ascii_case(known))
        })
}

#[cfg(test)]
fn is_workbuddy_tasklist_row(row: &str) -> bool {
    is_workbuddy_tasklist_row_for(row, WorkBuddyEdition::Cn)
}

#[cfg(unix)]
fn ps_lines() -> Vec<String> {
    let Ok(output) = std::process::Command::new("ps")
        .args(["-axo", "comm="])
        .stdin(std::process::Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim().to_string())
        .collect()
}

/// `ps` 的一行是不是指定版本 WorkBuddy 的进程：路径里有一段正好是对应的 `.app`
/// （别把 `CC Switch Dev WorkBuddy.app` 这类名字算进去），或进程名就是对应的可执行文件。
#[cfg_attr(not(unix), allow(dead_code))]
fn is_workbuddy_process_for(line: &str, edition: WorkBuddyEdition) -> bool {
    let path = Path::new(line.trim());
    let (bundle_part, bin_names): (&str, &[&str]) = match edition {
        WorkBuddyEdition::Cn => ("WorkBuddy.app", &["workbuddy"]),
        WorkBuddyEdition::Global => ("WorkBuddy AI.app", &["workbuddy-ai", "workbuddyai"]),
    };
    if path
        .components()
        .any(|part| part.as_os_str() == bundle_part)
    {
        return true;
    }
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            bin_names
                .iter()
                .any(|expected| name.eq_ignore_ascii_case(expected))
        })
}

#[cfg(test)]
fn is_workbuddy_process(line: &str) -> bool {
    is_workbuddy_process_for(line, WorkBuddyEdition::Cn)
}

#[cfg(test)]
mod tests;
