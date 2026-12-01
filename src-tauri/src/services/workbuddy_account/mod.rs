//! WorkBuddy / WorkBuddy AI 桌面端的官方账号：在 CC Switch 里收录、切换。
//!
//! WorkBuddy 有国内版（WorkBuddy）和国际版（WorkBuddy AI）两个可并存的独立应用，均由桌面端
//! 自己完成登录，CC Switch 只能把桌面端已经登好的那份凭据「拍快照」，以后再还原回去。
//!
//! 凭据是一组文件，必须按版本各自存、各自还原（严禁跨版本写回）：
//! - 国内版 WorkBuddy：
//!   - `<auth 目录>/workbuddy-desktop.info`
//!   - `<auth 目录>/workbuddy-desktop.info.<hash>.observation.json`
//!   - `<auth 目录>/workbuddy-desktop.info.logged-out`
//!   - `~/.workbuddy/keyblob`
//! - 国际版 WorkBuddy AI：
//!   - `<auth 目录>/workbuddy-desktop-ai.info`
//!   - `<auth 目录>/workbuddy-desktop-ai.info.<hash>.observation.json`
//!   - `<auth 目录>/workbuddy-desktop-ai.info.logged-out`
//!   - `~/.workbuddy-ai/keyblob`
//!
//! 敏感字段是 WorkBuddy 的字段级加密信封 `{"$wbEncrypted":1,"envelope":"…"}`，CC Switch
//! 不解密，只读明文字段做展示（uid、类型、到期时间）；整份按字节原样保存。
//!
//! 登出标记是 `${info}.logged-out`（WorkBuddy `main/file-authentication-storage.js`
//! 的 `hasLogoutMarker` → `dev-env-override.js` 的 `getLogoutMarkerPath`）。
//! 标记在时 WorkBuddy 无视 `.info`、当作没登录；还原账号时要删掉它。
//!
//! 几条规矩：
//! - 快照只在本机有效：加密信封依赖 keyblob 和系统级保护，换台电脑大概率解不开。
//!   账号表存在 CC Switch 配置目录（`workbuddy_accounts.json`，0600），不参与云同步。
//! - 切换前对应版本的桌面端必须已退出：运行中的客户端会 fs.watch 这些文件并回写覆盖。
//! - 切换前先把当前那组文件收回到当前账号的副本（客户端可能已经刷新过 token）。
//!   认不出账号的整组原样暂存到各自版本的 stash 文件，切走也不会丢。
//! - 查看状态只刷新已收录的号：桌面端没收录过的登录不自动收进账号表，由用户点「收录」
//!   显式收进来（`import_current`）。用户主动发起的新登录和重新登录照常收录。
//! - 从 CC Switch 删账号只删自己的副本，不替客户端登出。
//! - 只管 `workbuddy-desktop` 与 `workbuddy-desktop-ai`：不碰 CodeBuddy
//!   （`Tencent-Cloud.coding-copilot.info`）。
//! - 额度只能经对应版本运行中的本地 IPC 只读查当前登着的号，结果缓存进账号表（见 [`quota`]）。

pub(crate) mod quota;

use crate::sync_utils::MutexExt;
pub use crate::workbuddy_config::WorkBuddyEdition;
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

const STORE_FILENAME: &str = "workbuddy_accounts.json";
/// 锁目录这么久内被碰过就当 WorkBuddy 还在写（proper-lockfile 默认 10 秒内续一次）。
const LOCK_FRESH: Duration = Duration::from_secs(30);
/// 点「重新登录」后这么久内出现的新登录才按重新登录处理，过了就当普通收录。
const REAUTH_WINDOW: Duration = Duration::from_secs(30 * 60);
/// 「重新登录」的结果留这么久给界面读（界面按 `id` 只提示一次）。
const REAUTH_NOTICE: Duration = Duration::from_secs(10 * 60);

/// 单个版本（国内版或国际版）的凭据与数据文件路径。测试用临时目录覆盖，绝不碰真实文件。
#[derive(Debug, Clone)]
pub struct WorkBuddyEditionPaths {
    pub edition: WorkBuddyEdition,
    /// `CodeBuddyExtension/Data/Public/auth`
    pub auth_dir: PathBuf,
    /// `~/.workbuddy/keyblob` 或 `~/.workbuddy-ai/keyblob`
    pub keyblob: PathBuf,
    /// `<data_dir>/storage/skeleton/account-snapshot.json`：客户端自己维护的当前登录画像
    /// （明文 uid / 昵称 / 版型）。只读，用来补上 `.info` 里加密读不到的昵称和套餐。
    pub profile_snapshot: PathBuf,
    /// `<data_dir>/wbipc/endpoint.json`：客户端的本地 IPC 发现文件（端点 + 握手 ticket，0600）。
    /// 只在查额度时读，ticket 不出 [`quota`] 模块。
    pub wbipc_discovery: PathBuf,
}

impl WorkBuddyEditionPaths {
    pub fn in_dirs(edition: WorkBuddyEdition, auth_dir: PathBuf, data_dir: PathBuf) -> Self {
        Self {
            edition,
            auth_dir,
            keyblob: data_dir.join("keyblob"),
            profile_snapshot: data_dir.join("storage/skeleton/account-snapshot.json"),
            wbipc_discovery: data_dir.join("wbipc/endpoint.json"),
        }
    }

    fn info(&self) -> PathBuf {
        self.auth_dir.join(self.edition.info_filename())
    }

    fn logout_marker(&self) -> PathBuf {
        self.auth_dir.join(self.edition.logout_marker_filename())
    }

    fn lock_dir(&self) -> PathBuf {
        self.auth_dir.join(self.edition.lock_dirname())
    }

    fn is_observation_name(&self, name: &str) -> bool {
        self.edition.is_observation_name(name)
    }

    fn has_local_footprint(&self) -> bool {
        self.info().is_file()
            || self.logout_marker().is_file()
            || self.keyblob.is_file()
            || self.wbipc_discovery.is_file()
            || self.profile_snapshot.is_file()
    }
}

/// 国内版与国际版的凭据路径集合。测试用临时目录覆盖，绝不碰真实文件。
#[derive(Debug, Clone)]
pub struct WorkBuddyPaths {
    pub cn: WorkBuddyEditionPaths,
    pub ai: WorkBuddyEditionPaths,
}

impl WorkBuddyPaths {
    pub fn system() -> Self {
        let auth_dir = crate::workbuddy_config::shared_auth_dir();
        Self {
            cn: WorkBuddyEditionPaths::in_dirs(
                WorkBuddyEdition::Cn,
                auth_dir.clone(),
                crate::workbuddy_config::data_dir_for(WorkBuddyEdition::Cn),
            ),
            ai: WorkBuddyEditionPaths::in_dirs(
                WorkBuddyEdition::Ai,
                auth_dir,
                crate::workbuddy_config::data_dir_for(WorkBuddyEdition::Ai),
            ),
        }
    }

    pub fn for_edition(&self, edition: WorkBuddyEdition) -> &WorkBuddyEditionPaths {
        match edition {
            WorkBuddyEdition::Cn => &self.cn,
            WorkBuddyEdition::Ai => &self.ai,
        }
    }

    fn ensure_isolated(&self) -> Result<(), AppError> {
        for (cn, ai) in [
            (&self.cn.keyblob, &self.ai.keyblob),
            (&self.cn.profile_snapshot, &self.ai.profile_snapshot),
            (&self.cn.wbipc_discovery, &self.ai.wbipc_discovery),
        ] {
            if credential_target(cn) == credential_target(ai) {
                return Err(AppError::localized(
                    "workbuddy.account.shared_data_path",
                    "WorkBuddy 与 WorkBuddy AI 共用了凭据文件。请检查 WORKBUDDY_CONFIG_DIR、WORKBUDDY_AI_CONFIG_DIR 及符号链接，为两个版本使用独立的数据目录后重试。",
                    "WorkBuddy and WorkBuddy AI share credential files. Check WORKBUDDY_CONFIG_DIR, WORKBUDDY_AI_CONFIG_DIR and symbolic links, then use separate data directories for the two editions and try again.",
                ));
            }
        }
        Ok(())
    }
}

/// 与原子写保持一致地解析文件软链；目录软链也要解析，文件尚未创建时比较实际父目录。
fn credential_target(path: &Path) -> PathBuf {
    let target = crate::config::resolve_symlink_target(path);
    std::fs::canonicalize(&target).unwrap_or_else(|_| {
        target
            .parent()
            .and_then(|parent| parent.canonicalize().ok())
            .zip(target.file_name())
            .map(|(parent, name)| parent.join(name))
            .unwrap_or_else(|| target.clone())
    })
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
    /// 所属版本（国内版 `cn` / 国际版 `ai`）。旧账号表无此字段，默认国内版。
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
    /// 明文的刷新到期时间已经过了：还原回去客户端也得重新登录
    pub expired: bool,
}

impl WorkBuddyAccount {
    /// 界面上显示的名字：明文昵称 > 原始 uid（去掉 `ai:` 命名空间前缀）。
    pub fn label(&self) -> String {
        self.nickname
            .clone()
            .unwrap_or_else(|| self.id.strip_prefix("ai:").unwrap_or(&self.id).to_string())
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
    /// 各版本当前登着的、已收录的号（国内版与国际版并存时可同时各登一个）
    pub current_account_ids: Vec<String>,
    /// 兼容字段：优先当前在用的第一个号
    pub current_account_id: Option<String>,
}

/// 单个版本（国内版 / 国际版）的运行与登录状态。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkBuddyEditionLiveState {
    pub edition: WorkBuddyEdition,
    /// 检测到安装包、数据目录、凭据文件或运行中进程
    pub installed: bool,
    pub running: bool,
    pub signed_in: bool,
    pub recognized: bool,
    pub imported: bool,
    /// 该版本当前未收录登录的显示名。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uncollected_login: Option<String>,
}

/// WorkBuddy / WorkBuddy AI 这边当前的登录情况（界面提示用）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkBuddyLiveState {
    pub running: bool,
    /// 至少有一个版本有 `.info` 且没有登出标记
    pub signed_in: bool,
    /// 至少有一个当前登录认得出是谁（uid 是明文）
    pub recognized: bool,
    /// 所有认得出的当前登录都已收录过
    pub imported: bool,
    /// 各版本独立状态（按国内版、国际版顺序）
    pub editions: Vec<WorkBuddyEditionLiveState>,
    /// 默认操作目标版本（如仅安装或登录国际版时为 `ai`）
    pub primary_edition: WorkBuddyEdition,
    /// 兼容字段：第一个未收录登录的显示名（昵称 > uid），各版本提示使用 `editions`。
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
    edition: WorkBuddyEdition,
    /// 重新登录的账号；`None` 是「登录另一个账号」，只等一个发起时之外的号
    target: Option<String>,
    /// 发起时客户端这边那份登录（`.info` 的 base64）和它的账号 id：没变就不算新登录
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
    edition: WorkBuddyEdition,
    kind: Option<String>,
    nickname: Option<String>,
    /// 版型 / 套餐；`.info` 里没有明文，从客户端的明文画像补
    plan: Option<String>,
    expires_at: Option<i64>,
    refresh_expires_at: Option<i64>,
}

fn account_id_for(edition: WorkBuddyEdition, raw_id: &str) -> String {
    match edition {
        WorkBuddyEdition::Cn => raw_id.to_string(),
        WorkBuddyEdition::Ai => format!("ai:{raw_id}"),
    }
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

pub type RunningCheck = Arc<dyn Fn(WorkBuddyEdition) -> bool + Send + Sync>;
pub type InstalledCheck = Arc<dyn Fn(WorkBuddyEdition) -> bool + Send + Sync>;

pub struct WorkBuddyAccountManager {
    data_dir: PathBuf,
    paths: WorkBuddyPaths,
    running: RunningCheck,
    installed: InstalledCheck,
    /// 账号表；同时充当所有改动（含写 WorkBuddy 的文件）的互斥锁
    store: Mutex<StoreFile>,
    /// 额度查询同一时间只开一条 WBIPC 会话
    quota_gate: tokio::sync::Mutex<()>,
    /// 进行中的「重新登录」（只在内存里；先拿 `store` 锁再拿它）
    reauth: Mutex<Option<PendingReauth>>,
    /// 最近一次「重新登录」的结果和完成时刻
    reauth_outcome: Mutex<Option<(Instant, WorkBuddyReauthOutcome)>>,
}

impl WorkBuddyAccountManager {
    pub fn new(data_dir: PathBuf) -> Self {
        Self::with_checks(
            data_dir,
            WorkBuddyPaths::system(),
            Arc::new(workbuddy_running_edition),
            Arc::new(crate::workbuddy_config::is_app_installed),
        )
    }

    pub fn with_paths(data_dir: PathBuf, paths: WorkBuddyPaths, running: RunningCheck) -> Self {
        Self::with_checks(data_dir, paths, running, Arc::new(|_| false))
    }

    pub fn with_checks(
        data_dir: PathBuf,
        paths: WorkBuddyPaths,
        running: RunningCheck,
        installed: InstalledCheck,
    ) -> Self {
        let path = data_dir.join(STORE_FILENAME);
        let store = crate::config::load_json_or_set_aside(&path, "WorkBuddyAccount");
        Self {
            data_dir,
            paths,
            running,
            installed,
            store: Mutex::new(store),
            quota_gate: tokio::sync::Mutex::new(()),
            reauth: Mutex::new(None),
            reauth_outcome: Mutex::new(None),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, StoreFile> {
        self.store.lock_recover()
    }

    /// 列出账号，只刷新各版本已收录的号（客户端可能刷新 token）；没收录过的登录由用户
    /// 显式收录。用户主动发起的新登录和重新登录照常在这里了结。只写 CC Switch 自己的
    /// 账号表，绝不碰客户端的凭据文件。
    pub fn status(&self) -> Result<WorkBuddyAccountStatus, AppError> {
        let mut store = self.lock();
        let mut current_account_ids = Vec::new();
        let mut dirty = false;
        for edition in WorkBuddyEdition::ALL {
            match self.read_live_for(edition) {
                Ok(LiveLogin::Known { bundle, identity }) => {
                    if let Some(pending) = self.take_settled_reauth(edition, &bundle, &identity) {
                        let account = self.settle_reauth(&mut store, pending, bundle, identity);
                        dirty = true;
                        current_account_ids.push(account.id);
                    } else {
                        let (id, changed) =
                            absorb_known(&mut store, bundle, identity, false, false);
                        dirty |= changed;
                        if let Some(id) = id {
                            current_account_ids.push(id);
                        }
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    log::warn!(
                        "[WorkBuddyAccount] 读取 {} 当前登录失败: {error}",
                        edition.display_name()
                    );
                }
            }
        }
        if dirty {
            self.persist(&store)?;
        }
        let current_account_id = current_account_ids.first().cloned();
        Ok(WorkBuddyAccountStatus {
            accounts: sorted_accounts(&store),
            current_account_ids,
            current_account_id,
        })
    }

    pub fn live_state(&self) -> WorkBuddyLiveState {
        let mut store = self.lock();
        let mut editions = Vec::with_capacity(WorkBuddyEdition::ALL.len());
        let mut dirty = false;

        for edition in WorkBuddyEdition::ALL {
            let running = (self.running)(edition);
            let paths = self.paths.for_edition(edition);
            let (signed_in, recognized, imported, uncollected_login) = match self
                .read_live_for(edition)
            {
                Ok(LiveLogin::Known { bundle, identity }) => {
                    // 等着重新登录时顺手收下新登录，好把结果告诉界面
                    if let Some(pending) = self.take_settled_reauth(edition, &bundle, &identity) {
                        self.settle_reauth(&mut store, pending, bundle, identity.clone());
                        dirty = true;
                    }
                    let imported = store.accounts.contains_key(&identity.id);
                    let label = identity.nickname.unwrap_or_else(|| {
                        identity
                            .id
                            .strip_prefix("ai:")
                            .unwrap_or(&identity.id)
                            .to_string()
                    });
                    (
                        true,
                        true,
                        imported,
                        if imported { None } else { Some(label) },
                    )
                }
                Ok(LiveLogin::Unrecognized(_)) => (true, false, false, None),
                Ok(LiveLogin::None) | Err(_) => (false, false, false, None),
            };
            let installed =
                running || signed_in || paths.has_local_footprint() || (self.installed)(edition);
            editions.push(WorkBuddyEditionLiveState {
                edition,
                installed,
                running,
                signed_in,
                recognized,
                imported,
                uncollected_login,
            });
        }
        if dirty {
            if let Err(error) = self.persist(&store) {
                log::warn!("[WorkBuddyAccount] 保存重新登录的账号失败: {error}");
            }
        }

        let running = editions.iter().any(|state| state.running);
        let signed_in = editions.iter().any(|state| state.signed_in);
        let recognized = editions
            .iter()
            .any(|state| state.signed_in && state.recognized);
        let imported = recognized
            && editions
                .iter()
                .filter(|state| state.signed_in && state.recognized)
                .all(|state| state.imported);
        let primary_edition = pick_primary_edition(&editions, &store);
        let uncollected_login = editions
            .iter()
            .find_map(|state| state.uncollected_login.clone());

        let reauth = {
            let mut outcome = self.reauth_outcome.lock_recover();
            if outcome
                .as_ref()
                .is_some_and(|(at, _)| at.elapsed() > REAUTH_NOTICE)
            {
                *outcome = None;
            }
            outcome.as_ref().map(|(_, outcome)| outcome.clone())
        };
        WorkBuddyLiveState {
            running,
            signed_in,
            recognized,
            imported,
            editions,
            primary_edition,
            uncollected_login,
            reauth,
        }
    }

    /// 推断当前优先操作哪个版本（例如未指定版本时打开哪个应用）。
    pub fn preferred_edition(&self) -> WorkBuddyEdition {
        self.live_state().primary_edition
    }

    /// 收录当前登录的账号（已收录的就更新副本）。不指定版本时同时检查国内版和国际版。
    pub fn import_current(&self) -> Result<ImportOutcome, AppError> {
        self.import_current_edition(None)
    }

    pub fn import_current_edition(
        &self,
        edition: Option<WorkBuddyEdition>,
    ) -> Result<ImportOutcome, AppError> {
        let mut store = self.lock();
        let targets: Vec<WorkBuddyEdition> = match edition {
            Some(ed) => vec![ed],
            None => WorkBuddyEdition::ALL.to_vec(),
        };

        let mut known = Vec::new();
        let mut unrecognized: Option<(WorkBuddyEdition, Bundle)> = None;
        for ed in &targets {
            match self.read_live_for(*ed)? {
                LiveLogin::Known { bundle, identity } => known.push((*ed, bundle, identity)),
                LiveLogin::Unrecognized(bundle) => {
                    if unrecognized.is_none() {
                        unrecognized = Some((*ed, bundle));
                    }
                }
                LiveLogin::None => {}
            }
        }

        if !known.is_empty() {
            let mut chosen: Option<ImportOutcome> = None;
            for (ed, bundle, identity) in known {
                let created = !store.accounts.contains_key(&identity.id);
                let account =
                    if let Some(pending) = self.take_settled_reauth(ed, &bundle, &identity) {
                        self.settle_reauth(&mut store, pending, bundle, identity)
                    } else {
                        // 手动收录是明确意愿，解除之前的「删除」标记
                        store.dismissed.remove(&identity.id);
                        upsert(&mut store, bundle, identity)
                    };
                let outcome = ImportOutcome { account, created };
                if chosen.is_none() || (outcome.created && !chosen.as_ref().unwrap().created) {
                    chosen = Some(outcome);
                }
            }
            self.persist(&store)?;
            return Ok(chosen.expect("known is non-empty"));
        }

        if let Some((ed, bundle)) = unrecognized {
            self.stash_unrecognized(ed, &bundle)?;
            let name = ed.display_name();
            return Err(AppError::localized(
                "workbuddy.account.unrecognized",
                format!(
                    "认不出 {name} 当前登录的账号（格式可能变了），暂时无法收录；这组凭据已原样暂存。"
                ),
                format!(
                    "Couldn't recognize the account {name} is signed in with (the format may have changed). It was stashed as-is but can't be added yet."
                ),
            ));
        }

        log::info!(
            "[WorkBuddyAccount] 未检测到已登录账号（已检查 {} / {}）",
            self.paths.cn.info().display(),
            self.paths.ai.info().display()
        );
        match edition {
            Some(ed) => {
                let name = ed.display_name();
                Err(AppError::localized(
                    "workbuddy.account.not_signed_in",
                    format!("{name} 当前没有登录。请先在 {name} 里登录，再回来收录。"),
                    format!(
                        "{name} is not signed in. Sign in in {name} first, then add the account here."
                    ),
                ))
            }
            None => Err(AppError::localized(
                "workbuddy.account.not_signed_in",
                "WorkBuddy / WorkBuddy AI 当前没有登录。请先在客户端里登录，再回来收录。",
                "WorkBuddy / WorkBuddy AI is not signed in. Sign in in the desktop app first, then add the account here.",
            )),
        }
    }

    /// 把对应版本的登录换成这个账号：确认该版本未运行 → 收回当前那组 → 原子还原目标组 →
    /// 清登出标记 → 读回校验。已经是它时什么都不写。绝不跨版本写回。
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
                format!(
                    "This account's sign-in has expired. Sign in again in {app_name}, then add it again."
                ),
            ));
        }
        self.ensure_quiet(edition)?;

        let live = self.read_live_for(edition)?;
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
                    self.settle_reauth(&mut store, pending, bundle, identity);
                    self.persist(&store)?;
                } else {
                    // 当前登着的号即便之前被删过也要收回来，免得切走后这份登录彻底丢了
                    let was_dismissed = store.dismissed.remove(&id);
                    if was_dismissed
                        || store.accounts.get(&id).map(|data| &data.bundle) != Some(&bundle)
                    {
                        upsert(&mut store, bundle, identity);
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
        // 切走以后该版本登的换成了别的号，还没等到的同版本「重新登录」作废
        self.clear_reauth_for(edition);
        // 收回后用最新的副本（目标就是刚收回的那个时上面已经返回了）
        let target_bundle = store
            .accounts
            .get(account_id)
            .map(|data| data.bundle.clone())
            .unwrap_or(target.bundle);

        if let Err(error) = self.restore_for(edition, &target_bundle) {
            // 尽量把原来那组放回去，免得客户端落在半新半旧的状态
            if let Some(previous) = &previous {
                if let Err(rollback) = self.restore_for(edition, previous) {
                    log::error!("[WorkBuddyAccount] 切换失败后回滚也失败: {rollback}");
                }
            }
            return Err(error);
        }
        if !self.verify_for(edition, &target_bundle)? {
            return Err(AppError::localized(
                "workbuddy.account.write_verify_failed",
                format!("写入后核对不一致，{app_name} 的登录可能没有切换成功。"),
                format!(
                    "The written sign-in did not verify; {app_name} may not have switched accounts."
                ),
            ));
        }
        log::info!("[WorkBuddyAccount] 已切换 {app_name} 登录");
        Ok(())
    }

    /// 让 WorkBuddy 下次打开时停在登录页，好登录另一个账号：先收录当前账号，再写登出标记。
    /// 只在本机写标记（和客户端自己登出时一样），不调用服务端登出，`.info` 原样留着。
    pub fn prepare_new_login(&self) -> Result<Option<WorkBuddyAccount>, AppError> {
        self.prepare_new_login_edition(None)
    }

    pub fn prepare_new_login_edition(
        &self,
        edition: Option<WorkBuddyEdition>,
    ) -> Result<Option<WorkBuddyAccount>, AppError> {
        self.prepare_login(None, edition)
    }

    /// 「重新登录」这个账号：走登录另一个账号的流程（收录当前登录 → 写登出标记），并记住
    /// 目标。之后收录到的新登录如果就是它，用新的整组文件替换它的旧快照（账号 id、昵称、
    /// 绑定它的卡都不变）；登进了别的号就按普通收录处理。两种结果都经 `live_state` 的 `reauth` 告诉界面。
    ///
    /// 对应版本的客户端正在运行时照样返回「正在运行」的错误、不写登出标记，但目标已经记下：
    /// 用户直接在客户端里退出再登录这个号，也会替换快照。
    pub fn prepare_reauth(&self, account_id: &str) -> Result<Option<WorkBuddyAccount>, AppError> {
        self.prepare_login(Some(account_id), None)
    }

    fn prepare_login(
        &self,
        reauth_target: Option<&str>,
        requested_edition: Option<WorkBuddyEdition>,
    ) -> Result<Option<WorkBuddyAccount>, AppError> {
        let mut store = self.lock();
        let edition = if let Some(target) = reauth_target {
            store
                .accounts
                .get(target)
                .ok_or_else(|| account_not_found(target))?
                .edition
        } else if let Some(ed) = requested_edition {
            ed
        } else {
            self.resolve_default_edition_locked(&store)
        };

        let live = self.read_live_for(edition);
        let (baseline_info, baseline_uid) = match &live {
            Ok(LiveLogin::Known { bundle, identity }) => {
                (Some(bundle.info.clone()), Some(identity.id.clone()))
            }
            Ok(LiveLogin::Unrecognized(bundle)) => (Some(bundle.info.clone()), None),
            Ok(LiveLogin::None) | Err(_) => (None, None),
        };
        // 新的一轮：旧结果不再提示；普通的「登录另一个账号」也会取消之前没等到的重新登录，
        // 改为等一个新号（登进来后照常收录，不靠查看状态自动收录）
        *self.reauth_outcome.lock_recover() = None;
        *self.reauth.lock_recover() = Some(PendingReauth {
            edition,
            target: reauth_target.map(str::to_string),
            baseline_info,
            baseline_uid,
            started: Instant::now(),
        });
        self.ensure_quiet(edition)?;
        let captured = match live? {
            LiveLogin::Known { bundle, identity } => {
                store.dismissed.remove(&identity.id);
                let account = upsert(&mut store, bundle, identity);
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
        crate::config::atomic_write_private(
            &self.paths.for_edition(edition).logout_marker(),
            &marker,
        )?;
        Ok(captured)
    }

    /// 只删 CC Switch 里的副本，不碰 WorkBuddy 的文件。记进 `dismissed`，这样即便它正是
    /// WorkBuddy 当前登着的号，也不会被自动收录马上加回来（想找回点「收录当前登录」即可）。
    pub fn remove(&self, account_id: &str) -> Result<(), AppError> {
        let mut store = self.lock();
        if store.accounts.remove(account_id).is_none() {
            return Err(account_not_found(account_id));
        }
        store.dismissed.insert(account_id.to_string());
        let mut pending = self.reauth.lock_recover();
        if pending
            .as_ref()
            .is_some_and(|p| p.target.as_deref() == Some(account_id))
        {
            *pending = None;
        }
        drop(pending);
        self.persist(&store)
    }

    // ---------- 额度 ----------

    /// 查额度前要知道的：上次缓存、它是不是对应版本当前登着的号、对应版本在不在运行。
    /// 顺手把当前登录收录 / 更新进账号表（同 `status`）。
    fn quota_context(&self, account_id: &str) -> Result<quota::QuotaContext, AppError> {
        let status = self.status()?;
        let (cached, edition) = {
            let store = self.lock();
            let account = store
                .accounts
                .get(account_id)
                .ok_or_else(|| account_not_found(account_id))?;
            (account.quota.clone(), account.edition)
        };
        let current = status.current_account_ids.iter().any(|id| id == account_id);
        let paths = self.paths.for_edition(edition);
        // 企业号（`.info` 带 `enterpriseId`）的额度走企业接口（同 WorkBuddy `billing()`）
        let enterprise = current
            && live_account(paths)
                .is_some_and(|account| plain(account.get("enterpriseId")).is_some());
        Ok(quota::QuotaContext {
            cached,
            current,
            running: current && (self.running)(edition),
            enterprise,
            discovery: paths.wbipc_discovery.clone(),
        })
    }

    /// 把查到的额度记进账号表。查询期间对应版本换了号（当前登录已经不是它）就不记，返回 false。
    fn save_quota(
        &self,
        account_id: &str,
        snapshot: WorkBuddyQuotaSnapshot,
    ) -> Result<bool, AppError> {
        let mut store = self.lock();
        let Some(edition) = store
            .accounts
            .get(account_id)
            .map(|account| account.edition)
        else {
            return Ok(false);
        };
        let still_current = matches!(
            self.read_live_for(edition),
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

    fn resolve_default_edition_locked(&self, store: &StoreFile) -> WorkBuddyEdition {
        let mut editions = Vec::with_capacity(WorkBuddyEdition::ALL.len());
        for edition in WorkBuddyEdition::ALL {
            let running = (self.running)(edition);
            let paths = self.paths.for_edition(edition);
            let (signed_in, recognized, imported) = match self.read_live_for(edition) {
                Ok(LiveLogin::Known { identity, .. }) => {
                    (true, true, store.accounts.contains_key(&identity.id))
                }
                Ok(LiveLogin::Unrecognized(_)) => (true, false, false),
                Ok(LiveLogin::None) | Err(_) => (false, false, false),
            };
            let installed =
                running || signed_in || paths.has_local_footprint() || (self.installed)(edition);
            editions.push(WorkBuddyEditionLiveState {
                edition,
                installed,
                running,
                signed_in,
                recognized,
                imported,
                uncollected_login: None,
            });
        }
        pick_primary_edition(&editions, store)
    }

    fn clear_reauth_for(&self, edition: WorkBuddyEdition) {
        let mut pending = self.reauth.lock_recover();
        if pending.as_ref().is_some_and(|p| p.edition == edition) {
            *pending = None;
        }
    }

    /// 有进行中的「重新登录」且同一版本出现了它要等的新登录时，取出它。
    /// 新登录指：登的就是目标、且和发起时那份不同；或者登进了发起时之外的另一个号。
    /// 发起时那个号自己刷新 token 不算（还在等）。超时的直接作废。
    fn take_settled_reauth(
        &self,
        edition: WorkBuddyEdition,
        bundle: &Bundle,
        identity: &Identity,
    ) -> Option<PendingReauth> {
        let mut pending = self.reauth.lock_recover();
        let settled = match pending.as_ref() {
            None => return None,
            Some(p) if p.started.elapsed() > REAUTH_WINDOW => {
                *pending = None;
                return None;
            }
            Some(p) if p.edition != edition => return None,
            Some(p) if p.target.as_deref() == Some(identity.id.as_str()) => {
                p.baseline_info.as_deref() != Some(bundle.info.as_str())
            }
            Some(p) => p.baseline_uid.as_deref() != Some(identity.id.as_str()),
        };
        if settled {
            pending.take()
        } else {
            None
        }
    }

    /// 收下重新登录（或登录另一个账号）得到的新登录；重新登录的记下结果等 `live_state` 报给界面。
    fn settle_reauth(
        &self,
        store: &mut StoreFile,
        pending: PendingReauth,
        bundle: Bundle,
        identity: Identity,
    ) -> WorkBuddyAccount {
        let Some(target) = pending.target else {
            // 登录另一个账号：新号收录即可，界面会在账号列表里看到它
            store.dismissed.remove(&identity.id);
            let account = upsert(store, bundle, identity);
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
        let account = upsert(store, bundle, identity);
        log::info!(
            "[WorkBuddyAccount] 重新登录完成（{}）",
            if same_account {
                "同一账号，已替换快照"
            } else {
                "登进了另一个账号"
            }
        );
        *self.reauth_outcome.lock_recover() = Some((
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
        ));
        account
    }

    /// 指定版本的 WorkBuddy 没在运行、也没在写凭据。
    fn ensure_quiet(&self, edition: WorkBuddyEdition) -> Result<(), AppError> {
        let app_name = edition.display_name();
        if (self.running)(edition) {
            return Err(AppError::localized(
                "workbuddy.account.running",
                format!(
                    "{app_name} 正在运行。请先完全退出 {app_name}（含菜单栏/托盘），再切换账号。"
                ),
                format!(
                    "{app_name} is running. Quit {app_name} completely (including the menu bar / tray) before switching accounts."
                ),
            ));
        }
        let paths = self.paths.for_edition(edition);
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

    fn read_live_for(&self, edition: WorkBuddyEdition) -> Result<LiveLogin, AppError> {
        self.paths.ensure_isolated()?;
        let paths = self.paths.for_edition(edition);
        if paths.logout_marker().exists() {
            return Ok(LiveLogin::None);
        }
        let info_path = paths.info();
        let info = match std::fs::read(&info_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LiveLogin::None)
            }
            Err(error) => return Err(AppError::io(&info_path, error)),
        };
        let identity = serde_json::from_slice::<Value>(&info)
            .ok()
            .and_then(|doc| identity_for(edition, &doc))
            .map(|mut identity| {
                // 用对应版本明文画像补上加密读不到的昵称和版型（仅当原始 uid 对得上当前登录）。
                // 昵称不算敏感，可以缓存进账号表的显示名；画像读不到就保持 uid 显示。
                let raw_uid = identity.id.strip_prefix("ai:").unwrap_or(&identity.id);
                if let Some(profile) = read_profile_snapshot(&paths.profile_snapshot) {
                    if profile.uid == raw_uid {
                        if identity.nickname.is_none() {
                            identity.nickname = profile.nickname;
                        }
                        identity.plan = profile.plan;
                    }
                }
                identity
            });

        let mut observations = BTreeMap::new();
        if let Ok(entries) = std::fs::read_dir(&paths.auth_dir) {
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

    /// 把一组文件写回到对应版本：keyblob → 观测文件 → `.info` → 删登出标记。每个文件都是临时文件 + rename。
    fn restore_for(&self, edition: WorkBuddyEdition, bundle: &Bundle) -> Result<(), AppError> {
        self.paths.ensure_isolated()?;
        let paths = self.paths.for_edition(edition);
        let info = decode(&bundle.info)?;
        let keyblob = bundle.keyblob.as_deref().map(decode).transpose()?;
        let mut observations = Vec::new();
        for (name, content) in &bundle.observations {
            if !paths.is_observation_name(name) {
                return Err(AppError::Message(format!("观测文件名不合法: {name}")));
            }
            observations.push((name.as_str(), decode(content)?));
        }

        if let Some(keyblob) = keyblob {
            crate::config::atomic_write_private(&paths.keyblob, &keyblob)?;
        }
        // 上一个账号的观测文件已经收进它的副本，这里只替换同一版本的观测文件
        if let Ok(entries) = std::fs::read_dir(&paths.auth_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if paths.is_observation_name(&name) && !bundle.observations.contains_key(&name) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        for (name, content) in observations {
            crate::config::atomic_write_private(&paths.auth_dir.join(name), &content)?;
        }
        crate::config::atomic_write_private(&paths.info(), &info)?;
        let marker = paths.logout_marker();
        match std::fs::remove_file(&marker) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(AppError::io(&marker, error)),
        }
        Ok(())
    }

    fn verify_for(&self, edition: WorkBuddyEdition, bundle: &Bundle) -> Result<bool, AppError> {
        let paths = self.paths.for_edition(edition);
        if paths.logout_marker().exists() {
            return Ok(false);
        }
        let info = std::fs::read(paths.info()).ok();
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

fn pick_primary_edition(
    editions: &[WorkBuddyEditionLiveState],
    store: &StoreFile,
) -> WorkBuddyEdition {
    let state_of = |ed: WorkBuddyEdition| editions.iter().find(|s| s.edition == ed);
    let cn = state_of(WorkBuddyEdition::Cn);
    let ai = state_of(WorkBuddyEdition::Ai);
    let cn_active = cn.is_some_and(|s| s.signed_in || s.running);
    let ai_active = ai.is_some_and(|s| s.signed_in || s.running);
    if ai_active && !cn_active {
        return WorkBuddyEdition::Ai;
    }
    if cn_active {
        return WorkBuddyEdition::Cn;
    }
    let cn_installed = cn.is_some_and(|s| s.installed);
    let ai_installed = ai.is_some_and(|s| s.installed);
    if ai_installed && !cn_installed {
        return WorkBuddyEdition::Ai;
    }
    if cn_installed {
        return WorkBuddyEdition::Cn;
    }
    let has_cn_account = store
        .accounts
        .values()
        .any(|account| account.edition == WorkBuddyEdition::Cn);
    let has_ai_account = store
        .accounts
        .values()
        .any(|account| account.edition == WorkBuddyEdition::Ai);
    if has_ai_account && !has_cn_account {
        return WorkBuddyEdition::Ai;
    }
    WorkBuddyEdition::Cn
}

/// 把识别出的当前登录并进账号表。返回它的 id 和账号表是否真的变了（变了才需要落盘）。
/// `import_unknown` 为 false 时，没收录的号不自动收录（查看状态只刷新已收录的号，没见过的
/// 等用户点「收录」，不会自己冒出来）。
/// `import_dismissed` 为 false 时，用户删过的号不会被自动加回来；切换/收录等明确意愿为 true。
fn absorb_known(
    store: &mut StoreFile,
    bundle: Bundle,
    identity: Identity,
    import_unknown: bool,
    import_dismissed: bool,
) -> (Option<String>, bool) {
    let id = identity.id.clone();
    if let Some(existing) = store.accounts.get(&id) {
        // 已收录：只有快照或明文字段真的变了才算「变化」，避免每次轮询都写盘
        let unchanged = existing.edition == identity.edition
            && existing.bundle == bundle
            && (identity.kind.is_none() || existing.kind == identity.kind)
            && (identity.nickname.is_none() || existing.nickname == identity.nickname)
            && (identity.plan.is_none() || existing.plan == identity.plan)
            && existing.expires_at == identity.expires_at
            && existing.refresh_expires_at == identity.refresh_expires_at;
        if unchanged {
            return (Some(id), false);
        }
        upsert(store, bundle, identity);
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
    upsert(store, bundle, identity);
    (Some(id), true)
}

fn upsert(store: &mut StoreFile, bundle: Bundle, identity: Identity) -> WorkBuddyAccount {
    let now = chrono::Utc::now().timestamp();
    let entry = store
        .accounts
        .entry(identity.id.clone())
        .or_insert_with(|| AccountData {
            id: identity.id.clone(),
            edition: identity.edition,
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
    entry.edition = identity.edition;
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

fn identity_for(edition: WorkBuddyEdition, doc: &Value) -> Option<Identity> {
    let account = doc.get("account")?.as_object()?;
    let raw_id = plain(account.get("uid"))
        .or_else(|| plain(account.get("uin")).map(|uin| format!("uin:{uin}")))?;
    let auth = doc.get("auth");
    Some(Identity {
        id: account_id_for(edition, &raw_id),
        edition,
        kind: plain(account.get("type")),
        nickname: plain(account.get("nickname")),
        // `.info` 里没有明文版型；交给 read_live_for 用明文画像补
        plan: None,
        expires_at: plain_timestamp(auth.and_then(|auth| auth.get("expiresAt"))),
        refresh_expires_at: plain_timestamp(auth.and_then(|auth| auth.get("refreshExpiresAt"))),
    })
}

#[cfg(test)]
fn identity(doc: &Value) -> Option<Identity> {
    identity_for(WorkBuddyEdition::Cn, doc)
}

/// WorkBuddy 当前账号的数据目录（WorkBuddy `WorkbuddyPathService.userDir`）：登录后是
/// `<数据目录>/user-<uid>-<enterpriseId，没有就是 personal>`，没登录或认不出账号时就是数据目录
/// 本身（WorkBuddy `resolveUserDataDir` 的回落）。用户级说明 `MEMORY.md` 放在这里，换号即换文件。
pub fn user_data_dir() -> PathBuf {
    let edition = crate::workbuddy_config::active_edition();
    let paths = WorkBuddyPaths::system();
    user_data_dir_in(
        paths.for_edition(edition),
        &crate::workbuddy_config::data_dir(),
    )
}

fn user_data_dir_in(paths: &WorkBuddyEditionPaths, root: &Path) -> PathBuf {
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
fn live_account(paths: &WorkBuddyEditionPaths) -> Option<Value> {
    if paths.logout_marker().exists() {
        return None;
    }
    std::fs::read(paths.info())
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|mut doc| doc.get_mut("account").map(Value::take))
}

/// 拼进目录名的明文字段：不能带路径分隔符或 `..`（`.info` 是外部文件）。
fn is_path_segment(value: &str) -> bool {
    !value.contains(['/', '\\']) && !value.contains("..")
}

#[cfg(test)]
fn is_observation_name(name: &str) -> bool {
    WorkBuddyEdition::Cn.is_observation_name(name)
}

fn decode(content: &str) -> Result<Vec<u8>, AppError> {
    STANDARD
        .decode(content)
        .map_err(|error| AppError::Message(format!("WorkBuddy 账号副本已损坏: {error}")))
}

fn account_not_found(account_id: &str) -> AppError {
    AppError::Message(format!("找不到这个 WorkBuddy 账号: {account_id}"))
}

/// 指定版本的 WorkBuddy 有没有在运行。macOS 查 bundle id 和 `.app` 里的进程（主进程叫
/// `Electron`，只看进程名认不出来）；Windows 匹配进程名（含 5.12.1 起的 `WorkBuddy-app.exe`
/// 与国际版 `WorkBuddyAI.exe`）；Linux 按进程名尽力而为。
pub fn workbuddy_running_edition(edition: WorkBuddyEdition) -> bool {
    #[cfg(target_os = "macos")]
    {
        let bundle_id = edition.mac_bundle_id();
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
        String::from_utf8_lossy(&output.stdout).lines().any(|line| {
            line.trim_start_matches('"')
                .split('"')
                .next()
                .is_some_and(|name| is_windows_workbuddy_process(name, edition))
        })
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        ps_lines()
            .iter()
            .any(|line| is_workbuddy_process_for(line, edition))
    }
}

#[allow(dead_code)]
pub fn workbuddy_running() -> bool {
    WorkBuddyEdition::ALL
        .into_iter()
        .any(workbuddy_running_edition)
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn is_windows_workbuddy_process(image_name: &str, edition: WorkBuddyEdition) -> bool {
    let trimmed = image_name.trim();
    edition
        .windows_process_names()
        .iter()
        .any(|expected| trimmed.eq_ignore_ascii_case(expected))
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

/// `ps` 的一行是不是指定版本 WorkBuddy 的进程：路径里有一段正好叫对应 `.app`（别把
/// `CC Switch Dev WorkBuddy.app` 这类名字算进去，也别把国内版和国际版混为一谈），
/// 或进程名就是对应二进制名。
#[cfg_attr(not(any(unix, test)), allow(dead_code))]
fn is_workbuddy_process_for(line: &str, edition: WorkBuddyEdition) -> bool {
    let path = Path::new(line.trim());
    if path.components().any(|part| {
        edition
            .mac_app_bundle_names()
            .iter()
            .any(|bundle| part.as_os_str() == *bundle)
    }) {
        return true;
    }
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            edition
                .linux_bin_names()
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
