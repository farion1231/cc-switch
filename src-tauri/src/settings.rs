use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Duration;

use crate::app_config::AppType;
use crate::error::AppError;
use crate::services::skill::{SkillStorageLocation, SyncMethod};

/// 自定义端点配置（历史兼容，实际存储在 provider.meta.custom_endpoints）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomEndpoint {
    pub url: String,
    pub added_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used: Option<i64>,
}

fn default_true() -> bool {
    true
}

/// Qoder CLI 的版本：国际版（`~/.qoder`、`qodercli`）或国内版（`~/.qoder-cn`、`qoderclicn`）。
/// 两个版本的数据、账号和 MCP / Skills 目录互相独立，CC Switch 只管设备上选中的那一个。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum QoderEdition {
    #[default]
    Global,
    Cn,
}

/// WorkBuddy 桌面端的版本：国际版（WorkBuddy AI、`~/.workbuddy-ai`）或国内版（WorkBuddy、`~/.workbuddy`）。
/// 两个版本的模型、账号、MCP / Skills / MEMORY.md 目录互相独立，CC Switch 只管设备上选中的那一个。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "lowercase")]
pub enum WorkBuddyEdition {
    /// 国际版 WorkBuddy AI（`~/.workbuddy-ai`、`workbuddy-desktop-ai.info`）
    #[serde(alias = "ai")]
    Global,
    /// 国内版 WorkBuddy（`~/.workbuddy`、`workbuddy-desktop.info`）
    #[default]
    Cn,
}

/// 主页面显示的应用配置。缺省值与前端 `DEFAULT_VISIBLE_APPS` 一致（全部显示），
/// 否则应用页开关显示为开、托盘却不列这个应用
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisibleApps {
    #[serde(default = "default_true")]
    pub claude: bool,
    #[serde(
        rename = "claude-desktop",
        alias = "claudeDesktop",
        alias = "claude_desktop",
        default = "default_true"
    )]
    pub claude_desktop: bool,
    #[serde(default = "default_true")]
    pub codex: bool,
    #[serde(default = "default_true")]
    pub gemini: bool,
    #[serde(default = "default_true")]
    pub grokbuild: bool,
    #[serde(default = "default_true")]
    pub opencode: bool,
    #[serde(default = "default_true")]
    pub openclaw: bool,
    #[serde(default = "default_true")]
    pub hermes: bool,
    #[serde(default = "default_true")]
    pub pi: bool,
    #[serde(default = "default_true")]
    pub omp: bool,
    #[serde(default = "default_true")]
    pub mcode: bool,
    #[serde(default = "default_true")]
    pub kimi: bool,
    #[serde(default = "default_true")]
    pub dsh: bool,
    #[serde(default = "default_true")]
    pub agy: bool,
    #[serde(default = "default_true")]
    pub copilot: bool,
    #[serde(default = "default_true")]
    pub workbuddy: bool,
    #[serde(default = "default_true")]
    pub codebuddy: bool,
    #[serde(default = "default_true")]
    pub zcode: bool,
    #[serde(default = "default_true")]
    pub qoder: bool,
    #[serde(default = "default_true")]
    pub stepcode: bool,
}

impl Default for VisibleApps {
    fn default() -> Self {
        Self {
            claude: true,
            claude_desktop: true,
            codex: true,
            gemini: true,
            grokbuild: true,
            opencode: true,
            openclaw: true,
            hermes: true,
            pi: true,
            mcode: true,
            kimi: true,
            dsh: true,
            agy: true,
            omp: true,
            copilot: true,
            workbuddy: true,
            codebuddy: true,
            zcode: true,
            qoder: true,
            stepcode: true,
        }
    }
}

impl VisibleApps {
    /// Check if the specified app is visible
    pub fn is_visible(&self, app: &AppType) -> bool {
        match app {
            AppType::Claude => self.claude,
            AppType::ClaudeDesktop => self.claude_desktop,
            AppType::Codex => self.codex,
            AppType::Gemini => self.gemini,
            AppType::GrokBuild => self.grokbuild,
            AppType::OpenCode => self.opencode,
            AppType::OpenClaw => self.openclaw,
            AppType::Hermes => self.hermes,
            AppType::Pi => self.pi,
            AppType::Mcode => self.mcode,
            AppType::Kimi => self.kimi,
            AppType::Dsh => self.dsh,
            AppType::Agy => self.agy,
            AppType::Omp => self.omp,
            AppType::Copilot => self.copilot,
            AppType::WorkBuddy => self.workbuddy,
            AppType::Codebuddy => self.codebuddy,
            AppType::ZCode => self.zcode,
            AppType::Qoder => self.qoder,
            AppType::StepCode => self.stepcode,
        }
    }
}

/// WebDAV 同步状态（持久化同步进度信息）
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WebDavSyncStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sync_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_remote_etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_local_manifest_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_remote_manifest_hash: Option<String>,
}

fn default_remote_root() -> String {
    "cc-switch-sync".to_string()
}
fn default_profile() -> String {
    "default".to_string()
}

/// WebDAV 同步设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebDavSyncSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub auto_sync: bool,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default = "default_remote_root")]
    pub remote_root: String,
    #[serde(default = "default_profile")]
    pub profile: String,
    /// 云数据加密密钥（留空则不加密）
    #[serde(default)]
    pub encryption_key: String,
    #[serde(default)]
    pub status: WebDavSyncStatus,
}

impl Default for WebDavSyncSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_sync: false,
            base_url: String::new(),
            username: String::new(),
            password: String::new(),
            remote_root: default_remote_root(),
            profile: default_profile(),
            encryption_key: String::new(),
            status: WebDavSyncStatus::default(),
        }
    }
}

impl WebDavSyncSettings {
    pub fn validate(&self) -> Result<(), crate::error::AppError> {
        if self.base_url.trim().is_empty() {
            return Err(crate::error::AppError::localized(
                "webdav.base_url.required",
                "WebDAV 地址不能为空",
                "WebDAV URL is required.",
            ));
        }
        if self.username.trim().is_empty() {
            return Err(crate::error::AppError::localized(
                "webdav.username.required",
                "WebDAV 用户名不能为空",
                "WebDAV username is required.",
            ));
        }
        Ok(())
    }

    pub fn normalize(&mut self) {
        self.base_url = self.base_url.trim().to_string();
        self.username = self.username.trim().to_string();
        self.remote_root = self.remote_root.trim().to_string();
        self.profile = self.profile.trim().to_string();
        if self.remote_root.is_empty() {
            self.remote_root = default_remote_root();
        }
        if self.profile.is_empty() {
            self.profile = default_profile();
        }
    }

    /// Returns true if all credential fields are blank (no config to persist).
    fn is_empty(&self) -> bool {
        self.base_url.is_empty() && self.username.is_empty() && self.password.is_empty()
    }
}

/// S3 同步设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct S3SyncSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub auto_sync: bool,
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub access_key_id: String,
    #[serde(default)]
    pub secret_access_key: String,
    #[serde(default)]
    pub endpoint: String,
    #[serde(default = "default_remote_root")]
    pub remote_root: String,
    #[serde(default = "default_profile")]
    pub profile: String,
    /// Selected S3 provider preset shown in the settings UI. Purely presentational,
    /// but persisted so an explicit choice (e.g. MinIO, whose endpoint cannot be
    /// inferred) survives reopening the page (#6663).
    #[serde(default)]
    pub preset: String,
    /// 云数据加密密钥（留空则不加密）
    #[serde(default)]
    pub encryption_key: String,
    #[serde(default)]
    pub status: WebDavSyncStatus,
}

impl Default for S3SyncSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_sync: false,
            region: String::new(),
            bucket: String::new(),
            access_key_id: String::new(),
            secret_access_key: String::new(),
            endpoint: String::new(),
            remote_root: default_remote_root(),
            profile: default_profile(),
            preset: String::new(),
            encryption_key: String::new(),
            status: WebDavSyncStatus::default(),
        }
    }
}

impl S3SyncSettings {
    pub fn validate(&self) -> Result<(), crate::error::AppError> {
        if self.bucket.trim().is_empty() {
            return Err(crate::error::AppError::localized(
                "s3.bucket.required",
                "S3 存储桶不能为空",
                "S3 bucket is required.",
            ));
        }
        if self.region.trim().is_empty() {
            return Err(crate::error::AppError::localized(
                "s3.region.required",
                "S3 区域不能为空",
                "S3 region is required.",
            ));
        }
        if self.access_key_id.trim().is_empty() {
            return Err(crate::error::AppError::localized(
                "s3.access_key_id.required",
                "S3 Access Key ID 不能为空",
                "S3 Access Key ID is required.",
            ));
        }
        if self.secret_access_key.trim().is_empty() {
            return Err(crate::error::AppError::localized(
                "s3.secret_access_key.required",
                "S3 Secret Access Key 不能为空",
                "S3 Secret Access Key is required.",
            ));
        }
        Ok(())
    }

    pub fn normalize(&mut self) {
        self.region = self.region.trim().to_string();
        self.bucket = self.bucket.trim().to_string();
        self.access_key_id = self.access_key_id.trim().to_string();
        self.endpoint = self.endpoint.trim().to_string();
        self.remote_root = self.remote_root.trim().to_string();
        self.profile = self.profile.trim().to_string();
        self.preset = self.preset.trim().to_string();
        if self.remote_root.is_empty() {
            self.remote_root = default_remote_root();
        }
        if self.profile.is_empty() {
            self.profile = default_profile();
        }
    }

    /// Returns true if all credential fields are blank (no config to persist).
    fn is_empty(&self) -> bool {
        self.bucket.is_empty()
            && self.region.is_empty()
            && self.access_key_id.is_empty()
            && self.secret_access_key.is_empty()
    }
}

/// 本机自动迁移状态。
///
/// 这里记录的是本机启动时执行过的一次性迁移；标记不随数据库同步。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LocalMigrations {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_third_party_history_provider_bucket_v1:
        Option<CodexThirdPartyHistoryProviderBucketMigration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_provider_template_v1: Option<CodexProviderTemplateMigration>,
    /// 统一会话开关的官方历史迁移标记。开关关闭时会被清除，
    /// 这样重新开启能把"关闭期间"落入 openai 桶的官方会话补迁进来。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_official_history_unify_v1: Option<CodexOfficialHistoryUnifyMigration>,
    /// 旧版官方路由桶（`cc-switch-official`）迁回 openai 桶的标记，按 Codex 目录生效。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_legacy_official_history_bucket_v1: Option<CodexLegacyOfficialHistoryBucketMigration>,
    /// 官方额度保护改成默认开启的一次性迁移：旧版每次保存都把 `enabled: false` 整块写进
    /// settings.json，分不出「没碰过」和「主动关掉」，所以没有这个标记的设置一律打开一次。
    /// 之后用户再关掉就以用户为准。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_quota_protection_default_on_v1: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexThirdPartyHistoryProviderBucketMigration {
    pub completed_at: String,
    pub target_provider_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_provider_ids: Vec<String>,
    #[serde(default)]
    pub migrated_jsonl_files: usize,
    #[serde(default)]
    pub migrated_state_rows: usize,
    #[serde(default)]
    pub scanned_history_files: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexProviderTemplateMigration {
    pub completed_at: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub migrated_provider_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexOfficialHistoryUnifyMigration {
    pub completed_at: String,
    pub target_provider_id: String,
    #[serde(default)]
    pub migrated_jsonl_files: usize,
    #[serde(default)]
    pub migrated_state_rows: usize,
    /// 迁移时的规范化 Codex 目录。标记只对同一目录生效：
    /// 切换 codex_config_dir 后旧标记不会挡住新目录的迁移。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_config_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexLegacyOfficialHistoryBucketMigration {
    pub completed_at: String,
    pub target_provider_id: String,
    #[serde(default)]
    pub migrated_jsonl_files: usize,
    #[serde(default)]
    pub migrated_state_rows: usize,
    /// 迁移时的规范化 Codex 目录，切换 codex_config_dir 后新目录照常迁移。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_config_dir: Option<String>,
}

/// Used-percentage cutoffs for the Codex ChatGPT proxy. Independent windows.
/// On by default: an account that reaches 100% makes the Codex app lock its
/// composer (Luna Reserve), third-party models included. Unknown usage never
/// blocks. Settings saved before the default changed are switched on once by
/// [`LocalMigrations::codex_quota_protection_default_on_v1`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct CodexQuotaProtection {
    pub enabled: bool,
    pub five_hour_threshold: u8,
    pub weekly_threshold: u8,
}

impl Default for CodexQuotaProtection {
    fn default() -> Self {
        Self {
            enabled: true,
            five_hour_threshold: 95,
            weekly_threshold: 98,
        }
    }
}

impl CodexQuotaProtection {
    pub fn validate(&self) -> Result<(), AppError> {
        if !(1..=99).contains(&self.five_hour_threshold)
            || !(1..=99).contains(&self.weekly_threshold)
        {
            return Err(AppError::Config(
                "Codex quota protection thresholds must be integers from 1 to 99".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum CodexRemoteRestartPolicy {
    #[default]
    Ask,
    Auto,
    Never,
}

fn default_remote_codex_home() -> String {
    "~/.codex".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodexRemoteHost {
    pub id: String,
    #[serde(default)]
    pub label: String,
    pub ssh_target: String,
    #[serde(default = "default_remote_codex_home")]
    pub codex_home: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct CodexRemoteSyncSettings {
    pub enabled: bool,
    pub restart_policy: CodexRemoteRestartPolicy,
    pub hosts: Vec<CodexRemoteHost>,
    /// Keep local Codex account pinned on this machine and apply Codex switches to SSH hosts only.
    #[serde(default)]
    pub ssh_only: bool,
    /// Provider ID currently active on SSH hosts when `ssh_only` is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_provider_id: Option<String>,
}

impl CodexRemoteSyncSettings {
    pub fn validate(&mut self) -> Result<(), AppError> {
        for host in &mut self.hosts {
            host.ssh_target =
                crate::services::codex_remote_sync::validate_ssh_target(&host.ssh_target)
                    .map_err(AppError::Config)?;
            host.codex_home =
                crate::services::codex_remote_sync::validate_remote_codex_home(&host.codex_home)
                    .map_err(AppError::Config)?;
            host.label = host.label.trim().to_string();
        }
        Ok(())
    }
}

/// 用量金额的显示方式。只影响显示：库里的费用一律是美元，按 `exchange_rates`
/// （或自动获取到的 `auto_exchange_rates`）换算后显示；值的合法性（认不认得币种、
/// 汇率是否为正数）由前端兜底。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageDisplaySettings {
    /// 显示币种（"USD" / "CNY" / "JPY" 等，见前端 `DISPLAY_CURRENCIES`），缺省为 USD
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// 1 美元折多少目标币种，按币种存：换回 USD 再换回来，填过的汇率还在
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exchange_rates: BTreeMap<String, f64>,
    /// 侧栏「今日」显示哪几项（"cost" / "tokens" / "requests" / "hitRate"，最多两项），
    /// 缺省只显示金额；空列表＝不显示，所以空列表也要写进文件
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_today_items: Option<Vec<String>>,
    /// 请求日志的列显隐：只存用户改过的列（列 id → 是否显示），没写的按各列默认值，
    /// 以后新加的列也按它自己的默认值出现
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub request_log_columns: BTreeMap<String, bool>,
    /// 用量趋势图的样式（"bar" / "area"），缺省为柱形图
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trend_chart_type: Option<String>,
    /// 汇率来源："auto" 自动获取（每日更新）/"manual" 手动填写，缺省按 manual
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_source: Option<String>,
    /// 自动获取到的汇率，按币种存；和手填的 `exchange_rates` 分开，切回手动不丢手填值
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub auto_exchange_rates: BTreeMap<String, f64>,
    /// 上次成功取到汇率的时间（毫秒时间戳）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_fetched_at: Option<i64>,
    /// 上次取到汇率的实际数据源，界面署名用（open.er-api.com / floatrates.com）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_provider: Option<String>,
}

/// 界面支持的语言，顺序同设置页下拉。前端 `src/i18n/languages.ts` 的 `LANGUAGES`
/// 由 `tray::tests::languages_match_shared_fixture` 生成的 `tests/config/languages.json` 比对。
pub(crate) const LANGUAGES: &[&str] = &["zh", "zh-TW", "en", "de", "ja", "ko", "ru", "tr", "pt-BR"];

/// 应用设置结构
///
/// 存储设备级别设置，保存在本地 `~/.cc-switch/settings.json`，不随数据库同步。
/// 这确保了云同步场景下多设备可以独立运作。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    // ===== 设备级 UI 设置 =====
    #[serde(default = "default_show_in_tray")]
    pub show_in_tray: bool,
    #[serde(default = "default_minimize_to_tray_on_close")]
    pub minimize_to_tray_on_close: bool,
    #[serde(default)]
    pub use_app_window_controls: bool,
    /// 是否启用 Claude 插件联动
    #[serde(default)]
    pub enable_claude_plugin_integration: bool,
    /// Device-local destinations for the Copilot CLI to VS Code model projection.
    #[serde(default)]
    pub copilot_vscode: crate::copilot_vscode::SyncSettings,
    /// 是否跳过 Claude Code 初次安装确认
    #[serde(default)]
    pub skip_claude_onboarding: bool,
    /// 是否开机自启
    #[serde(default)]
    pub launch_on_startup: bool,
    /// 静默启动（程序启动时不显示主窗口，仅托盘运行）
    #[serde(default)]
    pub silent_startup: bool,
    /// 退出时是否处于轻量模式（主窗口已销毁、只留托盘）；下次启动按它恢复。
    /// 只经 [`set_lightweight_mode`] 写，前端全量保存不透传。
    #[serde(default)]
    pub lightweight_mode: bool,
    /// 是否在主页面启用本地代理功能（默认关闭）
    #[serde(default)]
    pub enable_local_proxy: bool,
    /// 是否在主页面显示 Stack 模式开关（默认关闭）。和 `enable_local_proxy` 二选一，只影响
    /// 有聚合模式的应用（能力表 `stack`）：它们的开关换成 Stack 模式开关，其余应用仍显示路由开关。
    #[serde(default)]
    pub enable_stack_mode: bool,
    /// User has confirmed the local proxy first-run notice
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_confirmed: Option<bool>,
    /// User has confirmed the usage query first-run notice
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_confirmed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_dashboard_refresh_interval_ms: Option<u32>,
    /// 用量金额的显示币种与汇率（只影响显示）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_display: Option<UsageDisplaySettings>,
    /// 会话用量自动扫描开关（默认开启=自动模式）。关闭后停止后台定时扫描
    /// 各客户端会话日志，仅在用户点击"立即同步"时手动扫描；只管扫描时机，
    /// 代理接管记账与启动费用回填（不读会话文件）不受此开关影响。
    #[serde(default = "default_session_auto_sync_enabled")]
    pub session_auto_sync_enabled: bool,
    /// 记录 Grok Build Desktop 每轮的 token（默认开启）：往 `~/.cursor/hooks.json` 加一条
    /// hook，见 [`crate::grok_desktop_usage`]。只经 [`set_grok_desktop_usage`] 写，前端全量保存不透传。
    #[serde(default = "default_grok_desktop_usage")]
    pub grok_desktop_usage: bool,
    /// 会话页搜索消息正文（默认关闭，开启后在本地建 `session-index.db` 索引）；关闭时删除索引
    #[serde(default = "default_session_content_search_enabled")]
    pub session_content_search_enabled: bool,
    /// Whether to show the failover toggle independently on the main page
    #[serde(default)]
    pub enable_failover_toggle: bool,
    /// Whether to show the project profile switcher on the main page header
    #[serde(default)]
    pub show_profile_switcher: bool,
    /// Show the provider search button in the provider page header (on by default;
    /// Cmd/Ctrl+F still opens the search when it is hidden)
    #[serde(default = "default_true")]
    pub show_provider_search: bool,
    /// Check installed CLI tools for new versions at startup (off by default:
    /// many users do not want to chase every release).
    #[serde(default)]
    pub check_tool_updates_on_startup: bool,
    /// 自动下载 CC Switch 新版本，下好后问用户要不要安装（默认关）。设备级，不随云同步。
    #[serde(default)]
    pub auto_update_enabled: bool,
    /// 点托盘图标出原生菜单，不出托盘面板（macOS / Windows；Linux 只能出原生菜单，不看这一项）。
    /// 默认关：用托盘面板，想要原生菜单在设置里换回。
    #[serde(default)]
    pub native_tray_menu: bool,
    /// Keep Codex ChatGPT login material in auth.json when switching to third-party providers.
    /// Opt-in: defaults to false so third-party switches cleanly overwrite auth.json.
    #[serde(default)]
    pub preserve_codex_official_auth_on_switch: bool,
    /// Auto-restart the local Codex Desktop app if it is running when Codex accounts/providers change.
    #[serde(default)]
    pub auto_restart_codex_desktop: bool,
    /// Mirror Codex `auth.json` changes to registered SSH hosts.
    #[serde(default)]
    pub codex_remote_sync: CodexRemoteSyncSettings,
    /// Pre-exhaustion protection for ChatGPT requests passing through the Codex proxy.
    #[serde(default)]
    pub codex_quota_protection: CodexQuotaProtection,
    /// 路由 / 聚合模式下暂不让 Codex 用官方登录：写 `requires_openai_auth = false` 的 custom
    /// 表，Codex 当成没登录，就不会因官方额度用完锁住发送键（Luna Reserve）。登录留在
    /// auth.json 里不动；开着期间代理在本地拒绝官方请求，新会话记在 custom 组。直连不受影响。
    /// 手动开关，默认关。
    #[serde(default)]
    pub codex_proxy_without_official_login: bool,
    /// Run official Codex providers under the shared "custom" model_provider id
    /// so official sessions share one resume-history bucket with third-party
    /// providers. Opt-in: defaults to false.
    #[serde(default)]
    pub unify_codex_session_history: bool,
    /// User opted in (via the enable dialog checkbox) to migrate official
    /// sessions ("openai" bucket) into the shared bucket. While set, every
    /// launch also moves official sessions left behind since; cleared when the
    /// toggle turns off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unify_codex_migrate_existing: Option<bool>,
    /// Codex 聚合模式下，合并目录里的每个模型都改用经典子 agent 工具（`multi_agent_version`
    /// 写 `"v1"`）。新版工具（v2）把派给子 agent 的任务加密，只有主 agent 那家后端解得开，
    /// 主、子 agent 不在同一家时子 agent 读不到任务。默认开（代价是没有新版工具的
    /// followup_task 等功能）。v4.0.10–4.0.12 用的是默认关的 `codexStackClassicSubagents`，
    /// 每次保存都会写下 `false`，分不清是不是用户关的：换了键名，旧键不再读，升级后一律按开。
    #[serde(default = "default_true")]
    pub codex_stack_classic_tools: bool,
    /// Codex 聚合模式下子 agent 默认用的模型（合并目录里的 slug，`ccs-<key>/<model>`）。
    /// 不设时跟随主模型。只在这个 slug 还在合并目录里时写进 `[agents]`，否则照样跟随主模型
    /// （成员移除后保留设置，加回来自动恢复）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_stack_subagent_model: Option<String>,
    /// 上面那个模型的推理强度。不在它支持的档位里时不写，用模型的默认档。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_stack_subagent_reasoning_effort: Option<String>,
    /// Codex 聚合模式下自动审批（Auto Review）用的模型（合并目录里的 slug）。不设时用 Codex
    /// 的默认：官方做默认那家时是官方的 `codex-auto-review`，否则由主模型自己审批。只在这个
    /// slug 还在合并目录里时写进目录行，规则同子 agent 模型。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_stack_auto_review_model: Option<String>,
    /// User has confirmed the failover toggle first-run notice
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failover_confirmed: Option<bool>,
    /// User has confirmed the first-run welcome notice
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_run_notice_confirmed: Option<bool>,
    /// User has finished or skipped the onboarding tour. Separate from
    /// `first_run_notice_confirmed` so users who dismissed the old welcome
    /// dialog still get the tour once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub onboarding_tour_seen: Option<bool>,
    /// User has finished or skipped the tour since it started letting them choose apps and
    /// features. Separate from `onboarding_tour_seen` so users who saw the earlier tour get
    /// this one once too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_tour_seen: Option<bool>,
    /// User has confirmed the one-time "new layout" dialog shown to upgrading users
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_layout_notice_confirmed: Option<bool>,
    /// Highest app version whose "what's new" summary the user has seen on this device
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whats_new_seen_version: Option<String>,
    /// User has confirmed the common config first-run notice
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub common_config_confirmed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Qoder CLI 用哪个版本。没选过时按界面语言：中文用国内版，其余用国际版
    /// （前端 `qoderEdition` 同一规则）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qoder_edition: Option<QoderEdition>,
    /// WorkBuddy 用哪个版本。没选过时按界面语言：中文用国内版，其余用国际版
    /// （前端 `workbuddyEdition` 同一规则）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workbuddy_edition: Option<WorkBuddyEdition>,
    /// 按档的额度百分比写「剩余」还是「已用」（`"left"` / `"used"`，缺省为剩余）。卡片、
    /// 授权中心和托盘一起变；余额、Credits、重置次数不受影响（#8024）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_display: Option<String>,
    /// 额度消耗节奏显示范围（`"all"` / `"tray"` / `"main"` / `"off"`，缺省为 `"all"`）。
    /// 分别控制主界面（卡片、明细弹窗、授权中心）与托盘面板是否展示时间进度提示（#10674）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_pace_display: Option<String>,
    /// 官方账号额度只在手动刷新时查询（授权中心开关，#8990）：开着时界面不自动查，托盘
    /// 悬停也不刷新官方账号额度；第三方余额脚本不受影响
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub official_quota_manual_only: bool,

    // ===== 主页面显示的应用 =====
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_apps: Option<VisibleApps>,
    /// 应用页和侧栏的应用顺序（应用 ID）。缺的应用由前端按默认顺序插回，不认识的忽略
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_order: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub preferred_cli_paths: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub disabled_cli_paths: std::collections::BTreeMap<String, Vec<String>>,
    /// Auth Center service section IDs explicitly hidden by the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden_auth_sections: Option<Vec<String>>,
    /// Custom display order for Auth Center service sections.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_section_order: Option<Vec<String>>,
    /// CC Switch 管理哪些应用（应用 ID 的名单）。没有这个字段＝全部管理，老用户升级后不变。
    /// 写过名单后，不在名单里的应用界面不显示，后端也不读写它的客户端文件；以后新增的应用
    /// 默认不在名单里，不会去碰用户没选过的客户端。判断一律经 [`crate::scope`]。
    ///
    /// 只经 [`set_app_managed`] 改：整份保存带来的是前端缓存里的旧值（`merge_settings_for_save`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_apps: Option<Vec<String>>,
    /// 关掉的功能（[`crate::scope::Feature`] 的 ID）。黑名单：没有这个字段＝全部开着，以后新增的
    /// 功能默认可见。关掉的功能入口从界面消失，后端不为它读写任何应用的文件。判断一律经
    /// [`crate::scope::Feature`]。
    ///
    /// 只经 [`set_feature_enabled`] 改，理由同 `managed_apps`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_features: Option<Vec<String>>,

    // ===== 设备级目录覆盖 =====
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_desktop_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grok_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opencode_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openclaw_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hermes_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pi_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcode_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kimi_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omp_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stepcode_config_dir: Option<String>,
    /// DeepSeek Harness 主目录（相当于 `DSH_HOME`，优先于环境变量）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dsh_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agy_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copilot_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workbuddy_config_dir: Option<String>,
    /// 覆盖 WorkBuddy AI（国际版）数据目录（可选）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workbuddy_ai_config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codebuddy_config_dir: Option<String>,
    /// ZCode 配置根目录（相当于 `~/.zcode`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zcode_config_dir: Option<String>,
    /// 覆盖 Qoder CLI（国际版）配置目录（可选）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qoder_config_dir: Option<String>,
    /// 覆盖 Qoder CLI（国内版）配置目录（可选）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qoder_cn_config_dir: Option<String>,

    // ===== 当前供应商 ID（设备级）=====
    /// 当前 Claude 供应商 ID（本地存储，优先于数据库 is_current）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_provider_claude: Option<String>,
    /// 当前 Claude Desktop 供应商 ID（本地存储，优先于数据库 is_current）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_provider_claude_desktop: Option<String>,
    /// 当前 Codex 供应商 ID（本地存储，优先于数据库 is_current）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_provider_codex: Option<String>,
    /// 当前 Gemini 供应商 ID（本地存储，优先于数据库 is_current）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_provider_gemini: Option<String>,
    /// 当前 Grok Build 供应商 ID（本地存储，优先于数据库 is_current）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_provider_grokbuild: Option<String>,
    /// 当前 OpenCode 供应商 ID（本地存储，对 OpenCode 可能无意义，但保持结构一致）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_provider_opencode: Option<String>,
    /// 当前 OpenClaw 供应商 ID（本地存储，对 OpenClaw 可能无意义，但保持结构一致）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_provider_openclaw: Option<String>,
    /// 当前 Hermes 供应商 ID（本地存储，保持结构一致）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_provider_hermes: Option<String>,
    /// 当前 Antigravity CLI 供应商 ID
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_provider_agy: Option<String>,
    /// 当前 GitHub Copilot CLI 供应商 ID（官方登录卡用于打开终端，BYOK 模型卡以累加模式管理在 `~/.copilot/providers.json`，保持结构一致）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_provider_copilot: Option<String>,
    /// 当前 ZCode 供应商 ID（本地存储，保持结构一致）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_provider_zcode: Option<String>,

    // ===== 本地路由（设备级）=====
    /// 写给客户端的代理主机（IP 或主机名），空/未设时按监听地址推（`0.0.0.0` → `127.0.0.1`）。
    /// 客户端和代理不在同一个网络栈时用，比如 WSL2 NAT 模式里的会话连不到 Windows 的回环。
    /// 只对这台机器有意义，所以不放在会随云同步覆盖的 proxy_config 表里。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_client_host: Option<String>,

    // ===== Skill 同步设置 =====
    /// Skill 同步方式：auto（默认，优先 symlink）、symlink、copy
    #[serde(default)]
    pub skill_sync_method: SyncMethod,
    /// Skill 存储位置：cc_switch（默认）或 unified（~/.agents/skills/）
    #[serde(default)]
    pub skill_storage_location: SkillStorageLocation,

    // ===== WebDAV 同步设置 =====
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webdav_sync: Option<WebDavSyncSettings>,

    // ===== S3 同步设置 =====
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s3_sync: Option<S3SyncSettings>,

    // ===== WebDAV 备份设置（旧版，保留向后兼容）=====
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webdav_backup: Option<serde_json::Value>,

    // ===== 备份策略设置 =====
    /// Auto-backup interval in hours (default 24, 0 = disabled)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_interval_hours: Option<u32>,
    /// Maximum number of backup files to retain (default 10)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_retain_count: Option<u32>,
    /// Total size limit for the backups directory in MB (default unset, 0 = unlimited)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_max_total_mb: Option<u32>,

    // ===== 终端设置 =====
    /// 首选终端应用（可选，默认使用系统默认终端）
    /// - macOS: "terminal" | "iterm2" | "warp" | "alacritty" | "kitty" | "ghostty" | "otty" | "oxideterm" | "wezterm" | "kaku"
    /// - Windows: "cmd" | "powershell" | "wt" (Windows Terminal)
    /// - Linux: "gnome-terminal" | "konsole" | "xfce4-terminal" | "alacritty" | "kitty" | "ghostty" | "ptyxis" | "kgx" | "terminator" | "wezterm" | "foot"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_terminal: Option<String>,

    // ===== 本机自动迁移状态 =====
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_migrations: Option<LocalMigrations>,
}

fn default_show_in_tray() -> bool {
    true
}

fn default_minimize_to_tray_on_close() -> bool {
    true
}

fn default_session_auto_sync_enabled() -> bool {
    true
}

fn default_grok_desktop_usage() -> bool {
    true
}

fn default_session_content_search_enabled() -> bool {
    false
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            show_in_tray: true,
            minimize_to_tray_on_close: true,
            use_app_window_controls: false,
            enable_claude_plugin_integration: false,
            copilot_vscode: Default::default(),
            skip_claude_onboarding: false,
            launch_on_startup: false,
            silent_startup: false,
            lightweight_mode: false,
            enable_local_proxy: false,
            enable_stack_mode: false,
            proxy_confirmed: None,
            usage_confirmed: None,
            usage_dashboard_refresh_interval_ms: None,
            usage_display: None,
            session_auto_sync_enabled: true,
            grok_desktop_usage: true,
            session_content_search_enabled: false,
            enable_failover_toggle: false,
            show_profile_switcher: false,
            show_provider_search: true,
            check_tool_updates_on_startup: false,
            auto_update_enabled: false,
            native_tray_menu: false,
            preserve_codex_official_auth_on_switch: false,
            auto_restart_codex_desktop: false,
            codex_remote_sync: CodexRemoteSyncSettings::default(),
            codex_quota_protection: CodexQuotaProtection::default(),
            codex_proxy_without_official_login: false,
            unify_codex_session_history: false,
            unify_codex_migrate_existing: None,
            codex_stack_classic_tools: true,
            codex_stack_subagent_model: None,
            codex_stack_subagent_reasoning_effort: None,
            codex_stack_auto_review_model: None,
            failover_confirmed: None,
            first_run_notice_confirmed: None,
            onboarding_tour_seen: None,
            setup_tour_seen: None,
            new_layout_notice_confirmed: None,
            whats_new_seen_version: None,
            common_config_confirmed: None,
            language: None,
            qoder_edition: None,
            workbuddy_edition: None,
            quota_display: None,
            quota_pace_display: None,
            official_quota_manual_only: false,
            visible_apps: None,
            app_order: None,
            preferred_cli_paths: Default::default(),
            disabled_cli_paths: Default::default(),
            hidden_auth_sections: None,
            auth_section_order: None,
            managed_apps: None,
            disabled_features: None,
            claude_config_dir: None,
            claude_desktop_config_dir: None,
            codex_config_dir: None,
            gemini_config_dir: None,
            grok_config_dir: None,
            opencode_config_dir: None,
            openclaw_config_dir: None,
            hermes_config_dir: None,
            pi_config_dir: None,
            mcode_config_dir: None,
            kimi_config_dir: None,
            omp_config_dir: None,
            stepcode_config_dir: None,
            dsh_config_dir: None,
            agy_config_dir: None,
            copilot_config_dir: None,
            workbuddy_config_dir: None,
            workbuddy_ai_config_dir: None,
            codebuddy_config_dir: None,
            zcode_config_dir: None,
            qoder_config_dir: None,
            qoder_cn_config_dir: None,
            current_provider_claude: None,
            current_provider_claude_desktop: None,
            current_provider_codex: None,
            current_provider_gemini: None,
            current_provider_grokbuild: None,
            current_provider_opencode: None,
            current_provider_openclaw: None,
            current_provider_hermes: None,
            current_provider_agy: None,
            current_provider_copilot: None,
            current_provider_zcode: None,
            proxy_client_host: None,
            skill_sync_method: SyncMethod::default(),
            skill_storage_location: SkillStorageLocation::default(),
            webdav_sync: None,
            s3_sync: None,
            webdav_backup: None,
            backup_interval_hours: None,
            backup_retain_count: None,
            backup_max_total_mb: None,
            preferred_terminal: None,
            local_migrations: None,
        }
    }
}

/// 首启写下的 `(managedApps, disabledFeatures)`，`None`＝不写这个字段。
pub(crate) type InitialSetupLists = (Option<Vec<String>>, Option<Vec<String>>);

impl AppSettings {
    /// 这个应用归不归 CC Switch 管。没有名单时全部都管。
    pub fn manages(&self, app: &AppType) -> bool {
        self.managed_apps
            .as_ref()
            .is_none_or(|apps| apps.iter().any(|id| id == app.as_str()))
    }

    /// 这项功能是不是关着。不认识的 ID（新版本写的）不影响别的功能。
    pub fn feature_disabled(&self, feature: crate::scope::Feature) -> bool {
        self.disabled_features
            .as_ref()
            .is_some_and(|ids| ids.iter().any(|id| id == feature.as_str()))
    }

    /// 打开或关掉一项功能之后的黑名单；没变化返回 `None`。名单按固定顺序排，不认识的 ID
    /// 原样留在后面（降级再升级不丢），空了就整个字段去掉。
    pub(crate) fn disabled_features_after(
        &self,
        feature: crate::scope::Feature,
        enabled: bool,
    ) -> Option<Option<Vec<String>>> {
        use crate::scope::Feature;
        if self.feature_disabled(feature) != enabled {
            return None;
        }
        let mut next: Vec<String> = Feature::ALL
            .into_iter()
            .filter(|candidate| {
                if *candidate == feature {
                    !enabled
                } else {
                    self.feature_disabled(*candidate)
                }
            })
            .map(|candidate| candidate.as_str().to_string())
            .collect();
        let unknown = self.disabled_features.iter().flatten().filter(|id| {
            !Feature::ALL
                .iter()
                .any(|feature| feature.as_str() == id.as_str())
        });
        next.extend(unknown.cloned());
        Some((!next.is_empty()).then_some(next))
    }

    /// 启用或停用一个应用之后的名单，按默认顺序排好；没变化返回 `None`。
    ///
    /// 停用后必须还剩一个既启用、又没从侧栏隐藏的应用，否则侧栏是空的，界面无处可去。
    pub(crate) fn managed_apps_after(
        &self,
        app: &AppType,
        managed: bool,
    ) -> Result<Option<Vec<String>>, AppError> {
        if self.manages(app) == managed {
            return Ok(None);
        }
        // 不看启用：这里在算新的启用名单
        let next: Vec<AppType> = AppType::all()
            .filter(|candidate| {
                if candidate == app {
                    managed
                } else {
                    self.manages(candidate)
                }
            })
            .collect();
        let visible = self.visible_apps.clone().unwrap_or_default();
        if !managed && !next.iter().any(|candidate| visible.is_visible(candidate)) {
            return Err(AppError::localized(
                "apps.keep_one_enabled",
                "至少要保留一个显示在侧栏的应用",
                "Keep at least one app that is shown in the sidebar",
            ));
        }
        Ok(Some(
            next.iter().map(|app| app.as_str().to_string()).collect(),
        ))
    }

    /// 这台设备还没走过首启：没看过教程（也没关过旧版欢迎框），也没动过应用、功能名单。
    /// 启动时再加上「供应商表是空的」，就判定为全新安装，等用户在教程里选好再导入
    /// （[`crate::scope::begin_initial_setup`]）。
    pub fn awaits_initial_setup(&self) -> bool {
        self.onboarding_tour_seen != Some(true)
            && self.first_run_notice_confirmed != Some(true)
            && self.managed_apps.is_none()
            && self.disabled_features.is_none()
    }

    /// 首启选好的应用和关掉的功能，换算成两个名单字段（`managedApps`、`disabledFeatures`）。应用全选＝不写名单（和老用户一样，
    /// 以后新增的应用默认启用）；一个都没选报错。
    pub(crate) fn initial_setup_lists(
        apps: Option<&[AppType]>,
        disabled: &[crate::scope::Feature],
    ) -> Result<InitialSetupLists, AppError> {
        use crate::scope::Feature;
        let managed = match apps {
            None => None,
            Some([]) => {
                return Err(AppError::localized(
                    "apps.choose_one",
                    "至少要选一个应用",
                    "Choose at least one app",
                ))
            }
            Some(apps) => {
                // 不看启用：这里在算新的启用名单
                let picked: Vec<String> = AppType::all()
                    .filter(|candidate| apps.contains(candidate))
                    .map(|app| app.as_str().to_string())
                    .collect();
                // 不看启用：全选时不写名单，要和全部应用比
                (picked.len() < AppType::all().count()).then_some(picked)
            }
        };
        let disabled: Vec<String> = Feature::ALL
            .into_iter()
            .filter(|feature| disabled.contains(feature))
            .map(|feature| feature.as_str().to_string())
            .collect();
        Ok((managed, (!disabled.is_empty()).then_some(disabled)))
    }

    /// 额度百分比按「已用」写（默认按剩余）
    pub fn quota_shows_used(&self) -> bool {
        self.quota_display.as_deref() == Some("used")
    }

    /// 托盘面板是否显示额度消耗节奏（`"all"` 或 `"tray"`；默认显示）
    pub fn tray_shows_quota_pace(&self) -> bool {
        !matches!(self.quota_pace_display.as_deref(), Some("main" | "off"))
    }

    fn settings_path() -> Option<PathBuf> {
        // settings.json 保留用于旧版本迁移和无数据库场景
        Some(crate::config::get_default_app_config_dir().join("settings.json"))
    }

    fn normalize_paths(&mut self) {
        for dir in [
            &mut self.claude_config_dir,
            &mut self.claude_desktop_config_dir,
            &mut self.codex_config_dir,
            &mut self.gemini_config_dir,
            &mut self.grok_config_dir,
            &mut self.opencode_config_dir,
            &mut self.openclaw_config_dir,
            &mut self.hermes_config_dir,
            &mut self.pi_config_dir,
            &mut self.mcode_config_dir,
            &mut self.kimi_config_dir,
            &mut self.omp_config_dir,
            &mut self.stepcode_config_dir,
            &mut self.dsh_config_dir,
            &mut self.agy_config_dir,
            &mut self.copilot_config_dir,
            &mut self.workbuddy_config_dir,
            &mut self.workbuddy_ai_config_dir,
            &mut self.codebuddy_config_dir,
            &mut self.zcode_config_dir,
            &mut self.qoder_config_dir,
            &mut self.qoder_cn_config_dir,
        ] {
            *dir = dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }

        self.language = self
            .language
            .as_ref()
            .map(|s| s.trim())
            .filter(|s| LANGUAGES.contains(s))
            .map(|s| s.to_string());

        self.quota_display = self
            .quota_display
            .as_ref()
            .map(|s| s.trim())
            .filter(|s| matches!(*s, "left" | "used"))
            .map(|s| s.to_string());

        self.quota_pace_display = self
            .quota_pace_display
            .as_ref()
            .map(|s| s.trim())
            .filter(|s| matches!(*s, "all" | "tray" | "main" | "off"))
            .map(|s| s.to_string());

        if let Some(sync) = &mut self.webdav_sync {
            sync.normalize();
            if sync.is_empty() {
                self.webdav_sync = None;
            }
        }

        if let Some(s3) = &mut self.s3_sync {
            s3.normalize();
            if s3.is_empty() {
                self.s3_sync = None;
            }
        }
    }

    fn load_from_file() -> Self {
        let Some(path) = Self::settings_path() else {
            return Self::default();
        };
        let loaded = load_settings_from_path(&path);
        if loaded.lossy {
            // 原文件没被完整读进来：先留一份原样的副本，之后的保存才不会把用户的设置冲掉。
            // 这会儿备份不了（比如文件正被别的进程独占），就记下来，留给第一次保存前再备份。
            match backup_settings_file(&path) {
                Ok(dest) => log::warn!("设置文件未能完整读取，原文件已备份到 {}", dest.display()),
                Err(err) => {
                    log::error!(
                        "设置文件未能完整读取，备份原文件也失败，保存前会再试: {}: {err}",
                        path.display()
                    );
                    SETTINGS_BACKUP_PENDING.store(true, Ordering::SeqCst);
                }
            }
        }
        let mut settings = loaded.settings;
        settings.normalize_paths();
        settings.apply_load_migrations();
        settings
    }

    /// 读入时的一次性调整。只改内存里的值，下次保存时随标记一起落盘；没保存之前每次启动
    /// 重跑一遍，结果一样。
    fn apply_load_migrations(&mut self) {
        let migrations = self.local_migrations.get_or_insert_with(Default::default);
        if migrations.codex_quota_protection_default_on_v1.is_none() {
            migrations.codex_quota_protection_default_on_v1 = Some(true);
            self.codex_quota_protection.enabled = true;
        }
    }
}

/// 读取 settings.json 没能完整读进来、原文件也还没备份成功时置位。置位期间每次保存前
/// 都要先把原文件备份出来，备份不成功就拒绝保存，免得用默认值盖掉用户的设置。
static SETTINGS_BACKUP_PENDING: AtomicBool = AtomicBool::new(false);

/// 读文件的 I/O 错误多是暂时的（Windows 上杀毒软件、同步盘短暂独占文件），重试几次再放弃。
const SETTINGS_READ_ATTEMPTS: u32 = 5;
const SETTINGS_READ_RETRY_DELAY: Duration = Duration::from_millis(200);

struct LoadedSettings {
    settings: AppSettings,
    /// 文件存在，但没有被完整读进来：读不了、不是合法 JSON，或丢弃了部分无效字段。
    lossy: bool,
}

fn load_settings_from_path(path: &Path) -> LoadedSettings {
    let bytes = match read_settings_bytes(path) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            return LoadedSettings {
                settings: AppSettings::default(),
                lossy: false,
            }
        }
        Err(err) => {
            log::error!(
                "读取设置文件失败，本次使用默认设置。路径: {}, 错误: {err}",
                path.display()
            );
            return LoadedSettings {
                settings: AppSettings::default(),
                lossy: true,
            };
        }
    };
    let (text, bad_utf8) = match String::from_utf8(bytes) {
        Ok(text) => (text, false),
        Err(err) => (String::from_utf8_lossy(err.as_bytes()).into_owned(), true),
    };
    let (settings, parse_lossy) = parse_settings_lenient(&text);
    LoadedSettings {
        settings,
        lossy: bad_utf8 || parse_lossy,
    }
}

/// 文件不存在时返回 `None`；其它 I/O 错误重试几次仍失败才返回。
fn read_settings_bytes(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let mut attempt = 1;
    loop {
        match fs::read(path) {
            Ok(bytes) => return Ok(Some(bytes)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) if attempt >= SETTINGS_READ_ATTEMPTS => return Err(err),
            Err(err) => {
                log::warn!(
                    "读取设置文件失败（第 {attempt} 次），稍后重试: {}: {err}",
                    path.display()
                );
                std::thread::sleep(SETTINGS_READ_RETRY_DELAY);
                attempt += 1;
            }
        }
    }
}

/// 解析设置；整体解析失败时逐个字段挑出还能用的，只丢无效的那几项。
/// 返回值第二项表示是否有内容被丢弃。
fn parse_settings_lenient(content: &str) -> (AppSettings, bool) {
    // 记事本等编辑器会写 UTF-8 BOM，serde_json 不认它，去掉不算丢内容。
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let err = match serde_json::from_str::<AppSettings>(content) {
        Ok(settings) => return (settings, false),
        Err(err) => err,
    };
    // 旧版在个别 Windows 环境下保存时文件没被截短（#8429），新内容后面残留着旧内容的尾巴；
    // 开头那个完整的对象就是最后一次保存的内容，只取它，不因尾巴把整份设置丢掉。
    let first = serde_json::Deserializer::from_str(content)
        .into_iter::<serde_json::Value>()
        .next();
    let Some(Ok(serde_json::Value::Object(map))) = first else {
        log::warn!("设置文件不是合法的 JSON 对象，本次使用默认设置: {err}");
        return (AppSettings::default(), true);
    };

    // 每个字段都有默认值，单独一个键能反序列化就说明它本身是有效的。
    let mut kept = serde_json::Map::new();
    let mut dropped = Vec::new();
    for (key, value) in map {
        let single =
            serde_json::Value::Object(serde_json::Map::from_iter([(key.clone(), value.clone())]));
        if serde_json::from_value::<AppSettings>(single).is_ok() {
            kept.insert(key, value);
        } else {
            dropped.push(key);
        }
    }
    log::warn!("设置文件有无效字段，已丢弃 {dropped:?}，其余设置照常读取: {err}");
    let settings = serde_json::from_value(serde_json::Value::Object(kept)).unwrap_or_default();
    (settings, true)
}

/// 把原文件原样复制一份到同目录 `settings.json.broken-<时间>.bak`。
fn backup_settings_file(path: &Path) -> std::io::Result<PathBuf> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "settings.json".to_string());
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let dest = path.with_file_name(format!("{file_name}.broken-{stamp}.bak"));
    // fs::copy 在 Unix 上连同权限位一起复制，副本和原文件一样是 0600（里面可能有同步密码）。
    fs::copy(path, &dest)?;
    Ok(dest)
}

fn save_settings_file(settings: &AppSettings) -> Result<(), AppError> {
    let Some(path) = AppSettings::settings_path() else {
        return Err(AppError::Config("无法获取用户主目录".to_string()));
    };
    write_settings_to_path(&path, settings, &SETTINGS_BACKUP_PENDING)
}

fn write_settings_to_path(
    path: &Path,
    settings: &AppSettings,
    backup_pending: &AtomicBool,
) -> Result<(), AppError> {
    if backup_pending.load(Ordering::SeqCst) {
        match backup_settings_file(path) {
            Ok(dest) => {
                log::warn!("保存设置前已备份未能读取的原文件到 {}", dest.display());
                backup_pending.store(false, Ordering::SeqCst);
            }
            // 原文件已经不在了，没有要保护的内容。
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                backup_pending.store(false, Ordering::SeqCst);
            }
            Err(err) => {
                return Err(AppError::Config(format!(
                    "设置文件之前没能读取，备份原文件也失败，为免覆盖已取消保存 (The settings file could not be read earlier and backing it up failed; saving was cancelled to avoid overwriting it): {}: {err}",
                    path.display()
                )));
            }
        }
    }

    let mut normalized = settings.clone();
    normalized.normalize_paths();
    let json = serde_json::to_string_pretty(&normalized)
        .map_err(|e| AppError::JsonSerialize { source: e })?;
    // 临时文件 + rename：写到一半进程被杀（比如 Windows 更新安装器退出旧进程），
    // 原文件也还是完整的，不会留下截断的 JSON。
    crate::config::atomic_write_private(path, json.as_bytes())
}

static SETTINGS_STORE: OnceLock<RwLock<AppSettings>> = OnceLock::new();

fn settings_store() -> &'static RwLock<AppSettings> {
    SETTINGS_STORE.get_or_init(|| RwLock::new(AppSettings::load_from_file()))
}

// Writers hold the write lock while writing settings.json, build a new value
// separately and replace the cached snapshot only after it is ready. A panic cannot expose a partially mutated AppSettings, so
// every reader can recover the same committed value instead of using defaults.
fn read_settings() -> RwLockReadGuard<'static, AppSettings> {
    settings_store().read().unwrap_or_else(|poisoned| {
        let guard = poisoned.into_inner();
        settings_store().clear_poison();
        log::warn!("设置锁已毒化，使用恢复值");
        guard
    })
}

fn write_settings() -> RwLockWriteGuard<'static, AppSettings> {
    settings_store().write().unwrap_or_else(|poisoned| {
        let guard = poisoned.into_inner();
        settings_store().clear_poison();
        log::warn!("设置锁已毒化，使用恢复值");
        guard
    })
}

pub(crate) fn resolve_override_path(raw: &str) -> PathBuf {
    let join_home = |home: PathBuf, suffix: &str| {
        suffix
            .split(['/', '\\'])
            .filter(|component| !component.is_empty())
            .fold(home, |path, component| path.join(component))
    };

    if raw == "~" {
        return crate::config::get_home_dir();
    }
    if let Some(stripped) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return join_home(crate::config::get_home_dir(), stripped);
    }

    PathBuf::from(raw)
}

pub fn get_settings() -> AppSettings {
    read_settings().clone()
}

pub fn get_settings_for_frontend() -> AppSettings {
    let mut settings = get_settings();
    if let Some(sync) = &mut settings.webdav_sync {
        sync.password.clear();
    }
    if let Some(s3) = &mut settings.s3_sync {
        s3.secret_access_key.clear();
    }
    settings.webdav_backup = None;
    settings
}

pub fn update_settings(new_settings: AppSettings) -> Result<(), AppError> {
    update_settings_inner(new_settings, false)
}

/// 设置页的保存和它的回滚用：整份快照可能是切换供应商之前取的，各应用的当前供应商一律保留现值。
pub(crate) fn update_settings_from_frontend(new_settings: AppSettings) -> Result<(), AppError> {
    update_settings_inner(new_settings, true)
}

fn keep_current_providers(target: &mut AppSettings, latest: &AppSettings) {
    target.current_provider_claude = latest.current_provider_claude.clone();
    target.current_provider_claude_desktop = latest.current_provider_claude_desktop.clone();
    target.current_provider_codex = latest.current_provider_codex.clone();
    target.current_provider_gemini = latest.current_provider_gemini.clone();
    target.current_provider_grokbuild = latest.current_provider_grokbuild.clone();
    target.current_provider_opencode = latest.current_provider_opencode.clone();
    target.current_provider_openclaw = latest.current_provider_openclaw.clone();
    target.current_provider_hermes = latest.current_provider_hermes.clone();
    target.current_provider_agy = latest.current_provider_agy.clone();
    target.current_provider_copilot = latest.current_provider_copilot.clone();
    target.current_provider_zcode = latest.current_provider_zcode.clone();
}

fn update_settings_inner(
    mut new_settings: AppSettings,
    from_frontend: bool,
) -> Result<(), AppError> {
    new_settings.codex_quota_protection.validate()?;
    new_settings.codex_remote_sync.validate()?;
    new_settings.normalize_paths();
    // 写文件也在写锁内，并发保存时文件和内存的先后顺序一致。
    let mut guard = write_settings();
    // 必须在写锁内取现值：合并快照之后、落盘之前也可能切换。
    if from_frontend {
        keep_current_providers(&mut new_settings, &guard);
        // 启用名单和功能名单同理：只经 [`set_app_managed`] / [`set_feature_enabled`] 改，这期间也可能变了。
        new_settings.managed_apps = guard.managed_apps.clone();
        new_settings.disabled_features = guard.disabled_features.clone();
    }
    new_settings.preferred_cli_paths = guard.preferred_cli_paths.clone();
    new_settings.disabled_cli_paths = guard.disabled_cli_paths.clone();
    save_settings_file(&new_settings)?;
    *guard = new_settings;
    Ok(())
}

fn mutate_settings<F>(mutator: F) -> Result<(), AppError>
where
    F: FnOnce(&mut AppSettings),
{
    let mut guard = write_settings();
    let mut next = guard.clone();
    mutator(&mut next);
    next.normalize_paths();
    save_settings_file(&next)?;
    *guard = next;
    Ok(())
}

pub(crate) fn cli_installation_policy(tool: &str) -> (Option<String>, Vec<String>) {
    let settings = read_settings();
    (
        settings.preferred_cli_paths.get(tool).cloned(),
        settings
            .disabled_cli_paths
            .get(tool)
            .cloned()
            .unwrap_or_default(),
    )
}

pub(crate) fn matches_cli_installation(
    saved: &str,
    launcher: &std::path::Path,
    real: Option<&std::path::Path>,
) -> bool {
    let saved = std::path::Path::new(saved);
    saved == launcher
        || real.is_some_and(|real| {
            saved.is_absolute()
                && (saved == real || saved.canonicalize().is_ok_and(|path| path == real))
        })
}

pub(crate) fn clear_cli_preference_if_unchanged(
    tool: &str,
    expected: &str,
) -> Result<(), AppError> {
    mutate_settings(|settings| {
        if settings
            .preferred_cli_paths
            .get(tool)
            .is_some_and(|saved| saved == expected)
        {
            settings.preferred_cli_paths.remove(tool);
        }
    })
}

pub(crate) fn set_cli_installation_policy(
    tool: String,
    path: Option<String>,
    enabled: Option<bool>,
) -> Result<(), AppError> {
    mutate_settings(|settings| {
        if let Some(path) = path {
            let launcher = std::path::Path::new(&path);
            let real = launcher
                .is_absolute()
                .then(|| launcher.canonicalize().ok())
                .flatten();
            let matches = |saved: &str| matches_cli_installation(saved, launcher, real.as_deref());
            if enabled == Some(false) {
                if settings
                    .preferred_cli_paths
                    .get(&tool)
                    .is_some_and(|saved| matches(saved))
                {
                    settings.preferred_cli_paths.remove(&tool);
                }
                let disabled = settings.disabled_cli_paths.entry(tool).or_default();
                if !disabled.iter().any(|saved| matches(saved)) {
                    disabled.push(path);
                }
            } else {
                if let Some(disabled) = settings.disabled_cli_paths.get_mut(&tool) {
                    disabled.retain(|entry| !matches(entry));
                    if disabled.is_empty() {
                        settings.disabled_cli_paths.remove(&tool);
                    }
                }
                if enabled.is_none() {
                    settings.preferred_cli_paths.insert(tool, path);
                }
            }
        } else {
            settings.preferred_cli_paths.remove(&tool);
        }
    })
}

pub fn is_codex_third_party_history_provider_bucket_migrated() -> bool {
    get_settings()
        .local_migrations
        .as_ref()
        .and_then(|migrations| {
            migrations
                .codex_third_party_history_provider_bucket_v1
                .as_ref()
        })
        .is_some_and(|m| m.scanned_history_files)
}

pub fn mark_codex_third_party_history_provider_bucket_migrated(
    migration: CodexThirdPartyHistoryProviderBucketMigration,
) -> Result<(), AppError> {
    mutate_settings(|settings| {
        let migrations = settings
            .local_migrations
            .get_or_insert_with(Default::default);
        migrations.codex_third_party_history_provider_bucket_v1 = Some(migration);
    })
}

pub fn is_codex_provider_template_migrated() -> bool {
    get_settings()
        .local_migrations
        .as_ref()
        .and_then(|migrations| migrations.codex_provider_template_v1.as_ref())
        .is_some()
}

pub fn mark_codex_provider_template_migrated(
    migration: CodexProviderTemplateMigration,
) -> Result<(), AppError> {
    mutate_settings(|settings| {
        let migrations = settings
            .local_migrations
            .get_or_insert_with(Default::default);
        migrations.codex_provider_template_v1 = Some(migration);
    })
}

/// 统一会话迁移标记是否覆盖指定目录。标记里没记目录（不应出现的旧格式）
/// 视为不匹配——重跑迁移是幂等的，宁可重迁也不漏迁。
pub fn is_codex_official_history_unify_migrated_for_dir(codex_dir: &str) -> bool {
    get_settings()
        .local_migrations
        .as_ref()
        .and_then(|migrations| migrations.codex_official_history_unify_v1.as_ref())
        .is_some_and(|migration| migration.codex_config_dir.as_deref() == Some(codex_dir))
}

/// 条件写入迁移完成标记：仅当此刻开关仍开启且迁移意愿仍在时才写。
/// 检查与写入在 settings 写锁内原子完成，与关闭开关路径
/// （`update_settings` / 清标记）串行，消除"迁移线程复查开关后、写标记前
/// 用户恰好关闭开关"的竞态窗口。返回是否实际写入。
pub fn mark_codex_official_history_unify_migrated_if_enabled(
    migration: CodexOfficialHistoryUnifyMigration,
) -> Result<bool, AppError> {
    let mut written = false;
    mutate_settings(|settings| {
        if settings.unify_codex_session_history
            && settings.unify_codex_migrate_existing.unwrap_or(false)
        {
            settings
                .local_migrations
                .get_or_insert_with(Default::default)
                .codex_official_history_unify_v1 = Some(migration);
            written = true;
        }
    })?;
    Ok(written)
}

pub fn clear_codex_official_history_unify_migration() -> Result<(), AppError> {
    mutate_settings(|settings| {
        if let Some(migrations) = settings.local_migrations.as_mut() {
            migrations.codex_official_history_unify_v1 = None;
        }
    })
}

pub fn is_codex_legacy_official_history_bucket_migrated_for_dir(codex_dir: &str) -> bool {
    get_settings()
        .local_migrations
        .as_ref()
        .and_then(|migrations| migrations.codex_legacy_official_history_bucket_v1.as_ref())
        .is_some_and(|migration| migration.codex_config_dir.as_deref() == Some(codex_dir))
}

pub fn mark_codex_legacy_official_history_bucket_migrated(
    migration: CodexLegacyOfficialHistoryBucketMigration,
) -> Result<(), AppError> {
    mutate_settings(|settings| {
        settings
            .local_migrations
            .get_or_insert_with(Default::default)
            .codex_legacy_official_history_bucket_v1 = Some(migration);
    })
}

pub fn unify_codex_migrate_existing_requested() -> bool {
    get_settings().unify_codex_migrate_existing.unwrap_or(false)
}

pub fn clear_codex_unify_migrate_existing() -> Result<(), AppError> {
    mutate_settings(|settings| {
        settings.unify_codex_migrate_existing = None;
    })
}

/// 这个应用归不归 CC Switch 管。门控点一律调 [`crate::scope::app_enabled`]，不要直接调这里。
pub(crate) fn manages_app(app: &AppType) -> bool {
    read_settings().manages(app)
}

/// 当前的启用名单；`None`＝全部启用。
pub(crate) fn managed_apps() -> Option<Vec<String>> {
    read_settings().managed_apps.clone()
}

/// 启用或停用一个应用。返回名单有没有变。读名单和写名单在同一把写锁里，并发的两次开关
/// 不会互相冲掉。
pub fn set_app_managed(app: &AppType, managed: bool) -> Result<bool, AppError> {
    let mut guard = write_settings();
    let Some(next_apps) = guard.managed_apps_after(app, managed)? else {
        return Ok(false);
    };
    let mut next = guard.clone();
    next.managed_apps = Some(next_apps);
    save_settings_file(&next)?;
    *guard = next;
    Ok(true)
}

/// 首启选好之后一次写下应用名单和功能名单（见 [`AppSettings::initial_setup_lists`]）。
pub fn apply_initial_setup(
    apps: Option<&[AppType]>,
    disabled: &[crate::scope::Feature],
) -> Result<(), AppError> {
    let (managed_apps, disabled_features) = AppSettings::initial_setup_lists(apps, disabled)?;
    let mut guard = write_settings();
    let mut next = guard.clone();
    next.managed_apps = managed_apps;
    next.disabled_features = disabled_features;
    save_settings_file(&next)?;
    *guard = next;
    Ok(())
}

/// 这项功能是不是关着。门控点一律经 [`crate::scope::Feature`]，不要直接调这里。
pub(crate) fn feature_disabled(feature: crate::scope::Feature) -> bool {
    read_settings().feature_disabled(feature)
}

/// 打开或关掉一项功能。返回名单有没有变。
pub fn set_feature_enabled(
    feature: crate::scope::Feature,
    enabled: bool,
) -> Result<bool, AppError> {
    let mut guard = write_settings();
    let Some(next_features) = guard.disabled_features_after(feature, enabled) else {
        return Ok(false);
    };
    let mut next = guard.clone();
    next.disabled_features = next_features;
    save_settings_file(&next)?;
    *guard = next;
    Ok(true)
}

/// 记下当前是否处于轻量模式（见 [`AppSettings::lightweight_mode`]），值没变就不写盘。
pub fn set_lightweight_mode(enabled: bool) -> Result<(), AppError> {
    if get_settings().lightweight_mode == enabled {
        return Ok(());
    }
    mutate_settings(|settings| settings.lightweight_mode = enabled)
}

/// 记下是否记录 Grok Build Desktop 的用量（见 [`AppSettings::grok_desktop_usage`]），值没变就不写盘。
/// 只改设置；hook 由 [`crate::grok_desktop_usage::set_enabled`] 一起改。
pub(crate) fn set_grok_desktop_usage(enabled: bool) -> Result<(), AppError> {
    if get_settings().grok_desktop_usage == enabled {
        return Ok(());
    }
    mutate_settings(|settings| settings.grok_desktop_usage = enabled)
}

/// 客户端地址（见 [`AppSettings::proxy_client_host`]），去掉首尾空白；没设或为空时是 `None`。
pub fn get_proxy_client_host() -> Option<String> {
    get_settings()
        .proxy_client_host
        .map(|host| host.trim().to_string())
        .filter(|host| !host.is_empty())
}

pub fn set_proxy_client_host(host: &str) -> Result<(), AppError> {
    let host = host.trim();
    mutate_settings(|settings| {
        settings.proxy_client_host = (!host.is_empty()).then(|| host.to_string());
    })
}

/// 从文件重新加载设置到内存缓存
/// 用于导入配置等场景，确保内存缓存与文件同步
pub fn reload_settings() -> Result<(), AppError> {
    // 在写锁内读文件，避免读到旧文件后覆盖并发写入的新值。
    let mut guard = write_settings();
    *guard = AppSettings::load_from_file();
    Ok(())
}

/// 用户在设置里为该应用指定的配置目录。每个应用都在 match 中显式映射，新增应用时漏写会编译不过。
pub fn get_override_dir(app: &AppType) -> Option<PathBuf> {
    let settings = read_settings();
    let dir = match app {
        AppType::Claude => &settings.claude_config_dir,
        AppType::ClaudeDesktop => &settings.claude_desktop_config_dir,
        AppType::Codex => &settings.codex_config_dir,
        AppType::Gemini => &settings.gemini_config_dir,
        AppType::GrokBuild => &settings.grok_config_dir,
        AppType::OpenCode => &settings.opencode_config_dir,
        AppType::OpenClaw => &settings.openclaw_config_dir,
        AppType::Hermes => &settings.hermes_config_dir,
        AppType::Pi => &settings.pi_config_dir,
        AppType::Mcode => &settings.mcode_config_dir,
        AppType::Kimi => &settings.kimi_config_dir,
        AppType::Omp => &settings.omp_config_dir,
        AppType::Dsh => &settings.dsh_config_dir,
        AppType::Agy => &settings.agy_config_dir,
        AppType::Copilot => &settings.copilot_config_dir,
        AppType::WorkBuddy => match crate::workbuddy_config::edition_for(&settings) {
            WorkBuddyEdition::Cn => &settings.workbuddy_config_dir,
            WorkBuddyEdition::Global => &settings.workbuddy_ai_config_dir,
        },
        AppType::Codebuddy => &settings.codebuddy_config_dir,
        AppType::ZCode => &settings.zcode_config_dir,
        AppType::Qoder => match crate::qoder_config::edition_for(&settings) {
            QoderEdition::Global => &settings.qoder_config_dir,
            QoderEdition::Cn => &settings.qoder_cn_config_dir,
        },
        AppType::StepCode => &settings.stepcode_config_dir,
    };
    dir.as_deref().map(resolve_override_path)
}

/// 用户在设置里为指定 WorkBuddy 版本指定的配置目录（国内版 / 国际版彼此独立）。
pub fn get_workbuddy_override_dir(edition: WorkBuddyEdition) -> Option<PathBuf> {
    let settings = read_settings();
    let dir = match edition {
        WorkBuddyEdition::Cn => &settings.workbuddy_config_dir,
        WorkBuddyEdition::Global => &settings.workbuddy_ai_config_dir,
    };
    dir.as_deref().map(resolve_override_path)
}

/// 用户在设置里为指定 Qoder 版本指定的配置目录（国际版 / 国内版彼此独立）。
pub fn get_qoder_override_dir(edition: QoderEdition) -> Option<PathBuf> {
    let settings = read_settings();
    let dir = match edition {
        QoderEdition::Global => &settings.qoder_config_dir,
        QoderEdition::Cn => &settings.qoder_cn_config_dir,
    };
    dir.as_deref().map(resolve_override_path)
}

/// ZCode 配置根目录覆盖（相当于 `~/.zcode`）
pub fn get_zcode_override_dir() -> Option<PathBuf> {
    read_settings()
        .zcode_config_dir
        .as_deref()
        .map(resolve_override_path)
}

pub fn preserve_codex_official_auth_on_switch() -> bool {
    read_settings().preserve_codex_official_auth_on_switch
}

pub fn auto_restart_codex_desktop() -> bool {
    read_settings().auto_restart_codex_desktop
}

pub fn codex_remote_sync() -> CodexRemoteSyncSettings {
    read_settings().codex_remote_sync.clone()
}

pub fn set_codex_remote_provider_id(id: Option<String>) -> Result<(), AppError> {
    let mut guard = write_settings();
    let mut next = guard.clone();
    next.codex_remote_sync.remote_provider_id = id;
    save_settings_file(&next)?;
    *guard = next;
    Ok(())
}

pub fn codex_proxy_without_official_login() -> bool {
    read_settings().codex_proxy_without_official_login
}

pub fn unify_codex_session_history() -> bool {
    read_settings().unify_codex_session_history
}

pub fn codex_stack_classic_tools() -> bool {
    read_settings().codex_stack_classic_tools
}

/// Codex 聚合模式下的子 agent 设置：(模型 slug, 推理强度)，空串当作没设。
pub fn codex_stack_subagent() -> (Option<String>, Option<String>) {
    let settings = read_settings();
    let non_empty = |value: &Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    (
        non_empty(&settings.codex_stack_subagent_model),
        non_empty(&settings.codex_stack_subagent_reasoning_effort),
    )
}

/// Codex 聚合模式下的自动审批模型 slug，空串当作没设。
pub fn codex_stack_auto_review_model() -> Option<String> {
    read_settings()
        .codex_stack_auto_review_model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(str::to_string)
}

// ===== 当前供应商管理函数 =====

/// 获取指定应用类型的当前供应商 ID（从本地 settings 读取）
///
/// 这是设备级别的设置，不随数据库同步。
/// 如果本地没有设置，调用者应该 fallback 到数据库的 `is_current` 字段。
pub fn get_current_provider(app_type: &AppType) -> Option<String> {
    let settings = read_settings();
    match app_type {
        AppType::Claude => settings.current_provider_claude.clone(),
        AppType::ClaudeDesktop => settings.current_provider_claude_desktop.clone(),
        AppType::Codex => settings.current_provider_codex.clone(),
        AppType::Gemini => settings.current_provider_gemini.clone(),
        AppType::GrokBuild => settings.current_provider_grokbuild.clone(),
        AppType::OpenCode => settings.current_provider_opencode.clone(),
        AppType::OpenClaw => settings.current_provider_openclaw.clone(),
        AppType::Hermes => settings.current_provider_hermes.clone(),
        AppType::Agy => settings.current_provider_agy.clone(),
        AppType::Copilot => settings.current_provider_copilot.clone(),
        AppType::ZCode => settings.current_provider_zcode.clone(),
        AppType::Pi
        | AppType::Mcode
        | AppType::Kimi
        | AppType::Dsh
        | AppType::Omp
        | AppType::WorkBuddy
        | AppType::Codebuddy
        | AppType::Qoder
        | AppType::StepCode => None,
    }
}

/// 设置指定应用类型的当前供应商 ID（保存到本地 settings）
///
/// 这是设备级别的设置，不随数据库同步。
/// 传入 `None` 会清除当前供应商设置。
pub fn set_current_provider(app_type: &AppType, id: Option<&str>) -> Result<(), AppError> {
    let id_owned = id.map(|s| s.to_string());
    mutate_settings(|settings| match app_type {
        AppType::Claude => settings.current_provider_claude = id_owned.clone(),
        AppType::ClaudeDesktop => settings.current_provider_claude_desktop = id_owned.clone(),
        AppType::Codex => settings.current_provider_codex = id_owned.clone(),
        AppType::Gemini => settings.current_provider_gemini = id_owned.clone(),
        AppType::GrokBuild => settings.current_provider_grokbuild = id_owned.clone(),
        AppType::OpenCode => settings.current_provider_opencode = id_owned.clone(),
        AppType::OpenClaw => settings.current_provider_openclaw = id_owned.clone(),
        AppType::Hermes => settings.current_provider_hermes = id_owned.clone(),
        AppType::Agy => settings.current_provider_agy = id_owned.clone(),
        AppType::Copilot => settings.current_provider_copilot = id_owned.clone(),
        AppType::ZCode => settings.current_provider_zcode = id_owned.clone(),
        AppType::Pi
        | AppType::Mcode
        | AppType::Kimi
        | AppType::Dsh
        | AppType::Omp
        | AppType::WorkBuddy
        | AppType::Codebuddy
        | AppType::Qoder
        | AppType::StepCode => {}
    })
}

/// 获取有效的当前供应商 ID（验证存在性）
///
/// 逻辑：
/// 1. 从本地 settings 读取当前供应商 ID
/// 2. 验证该 ID 在数据库中存在
/// 3. 如果不存在则清理本地 settings，fallback 到数据库的 is_current
///
/// 这确保了返回的 ID 一定是有效的（在数据库中存在）。
/// 多设备云同步场景下，配置导入后本地 ID 可能失效，此函数会自动修复。
pub fn get_effective_current_provider(
    db: &crate::database::Database,
    app_type: &AppType,
) -> Result<Option<String>, AppError> {
    // 1. 从本地 settings 读取
    if let Some(local_id) = get_current_provider(app_type) {
        // 2. 验证该 ID 在数据库中存在
        if db.provider_exists(&local_id, app_type)? {
            // 存在，直接返回
            return Ok(Some(local_id));
        }

        // 3. 不存在，清理本地 settings
        log::warn!(
            "本地 settings 中的供应商 {} ({}) 在数据库中不存在，将清理并 fallback 到数据库",
            local_id,
            app_type.as_str()
        );
        let _ = set_current_provider(app_type, None);
    }

    // Fallback 到数据库的 is_current
    db.get_current_provider(app_type)
}

// ===== Skill 同步方式管理函数 =====

/// 获取 Skill 同步方式配置
pub fn get_skill_sync_method() -> SyncMethod {
    read_settings().skill_sync_method
}

// ===== Skill 存储位置管理函数 =====

/// 获取 Skill 存储位置配置
pub fn get_skill_storage_location() -> SkillStorageLocation {
    read_settings().skill_storage_location
}

/// 设置 Skill 存储位置
pub fn set_skill_storage_location(location: SkillStorageLocation) -> Result<(), AppError> {
    mutate_settings(|s| {
        s.skill_storage_location = location;
    })
}

// ===== 备份策略管理函数 =====

/// Get the effective auto-backup interval in hours (default 24)
pub fn effective_backup_interval_hours() -> u32 {
    read_settings().backup_interval_hours.unwrap_or(24)
}

/// Get the effective backup retain count (default 10, minimum 1)
pub fn effective_backup_retain_count() -> usize {
    read_settings()
        .backup_retain_count
        .map(|n| (n as usize).max(1))
        .unwrap_or(10)
}

/// Get the total size limit for the backups directory in bytes.
///
/// `None` (unlimited) unless the user picked a limit: an upgrade alone must
/// never start deleting existing restore points.
pub fn effective_backup_max_total_bytes() -> Option<u64> {
    read_settings()
        .backup_max_total_mb
        .filter(|mb| *mb > 0)
        .map(|mb| u64::from(mb) * 1024 * 1024)
}

// ===== 终端设置管理函数 =====

/// 获取首选终端应用
pub fn get_preferred_terminal() -> Option<String> {
    read_settings().preferred_terminal.clone()
}

// ===== WebDAV 同步设置管理函数 =====

/// 获取 WebDAV 同步设置
pub fn get_webdav_sync_settings() -> Option<WebDavSyncSettings> {
    read_settings().webdav_sync.clone()
}

/// 保存 WebDAV 同步设置
pub fn set_webdav_sync_settings(settings: Option<WebDavSyncSettings>) -> Result<(), AppError> {
    mutate_settings(|current| {
        current.webdav_sync = settings;
    })
}

/// 仅更新 WebDAV 同步状态，避免覆写 credentials/root/profile 等字段
pub fn update_webdav_sync_status(status: WebDavSyncStatus) -> Result<(), AppError> {
    mutate_settings(|current| {
        if let Some(sync) = current.webdav_sync.as_mut() {
            sync.status = status;
        }
    })
}

// ===== S3 同步设置管理函数 =====

pub fn get_s3_sync_settings() -> Option<S3SyncSettings> {
    read_settings().s3_sync.clone()
}

pub fn set_s3_sync_settings(settings: Option<S3SyncSettings>) -> Result<(), AppError> {
    mutate_settings(|current| {
        current.s3_sync = settings;
    })
}

pub fn update_s3_sync_status(status: WebDavSyncStatus) -> Result<(), AppError> {
    mutate_settings(|current| {
        if let Some(s3) = current.s3_sync.as_mut() {
            s3.status = status;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn installation_matches_alias_and_real_path() {
        let directory = tempfile::tempdir().unwrap();
        let binary = directory.path().join("opencode");
        let alias = directory.path().join("alias");
        std::fs::write(&binary, []).unwrap();
        std::os::unix::fs::symlink(&binary, &alias).unwrap();
        let real = binary.canonicalize().unwrap();

        assert!(matches_cli_installation(
            alias.to_str().unwrap(),
            &binary,
            Some(&real)
        ));
        assert!(matches_cli_installation(
            binary.to_str().unwrap(),
            &alias,
            Some(&real)
        ));
        assert!(!matches_cli_installation("bundled", &alias, Some(&real)));
    }

    use crate::app_config::AppType;

    #[test]
    #[serial_test::serial]
    fn settings_readers_recover_after_poison_without_losing_local_values() {
        if !crate::sync_utils::in_isolated_process(
            "settings::tests::settings_readers_recover_after_poison_without_losing_local_values",
        ) {
            return;
        }
        let configured = AppSettings {
            claude_config_dir: Some("/custom/claude".into()),
            claude_desktop_config_dir: Some("/custom/claude-desktop".into()),
            codex_config_dir: Some("/custom/codex".into()),
            gemini_config_dir: Some("/custom/gemini".into()),
            grok_config_dir: Some("/custom/grok".into()),
            opencode_config_dir: Some("/custom/opencode".into()),
            openclaw_config_dir: Some("/custom/openclaw".into()),
            hermes_config_dir: Some("/custom/hermes".into()),
            pi_config_dir: Some("/custom/pi".into()),
            mcode_config_dir: Some("/custom/mcode".into()),
            kimi_config_dir: Some("/custom/kimi".into()),
            omp_config_dir: Some("/custom/omp".into()),
            stepcode_config_dir: Some("/custom/stepcode".into()),
            dsh_config_dir: Some("/custom/dsh".into()),
            agy_config_dir: Some("/custom/agy".into()),
            copilot_config_dir: Some("/custom/copilot".into()),
            workbuddy_edition: Some(WorkBuddyEdition::Cn),
            workbuddy_config_dir: Some("/custom/workbuddy".into()),
            workbuddy_ai_config_dir: Some("/custom/workbuddy-ai".into()),
            codebuddy_config_dir: Some("/custom/codebuddy".into()),
            qoder_edition: Some(QoderEdition::Global),
            zcode_config_dir: Some("/custom/zcode".into()),
            qoder_config_dir: Some("/custom/qoder".into()),
            qoder_cn_config_dir: Some("/custom/qoder-cn".into()),
            current_provider_claude: Some("local-provider".into()),
            webdav_sync: Some(WebDavSyncSettings::default()),
            s3_sync: Some(S3SyncSettings::default()),
            ..Default::default()
        };
        *settings_store().write().unwrap() = configured;
        let poison = || {
            assert!(std::panic::catch_unwind(|| {
                let _ = mutate_settings(|next| {
                    next.current_provider_claude = None;
                    panic!("settings edit interrupted before commit");
                });
            })
            .is_err());
            assert!(settings_store().is_poisoned());
        };
        for (app, name) in [
            (AppType::Claude, "claude"),
            (AppType::ClaudeDesktop, "claude-desktop"),
            (AppType::Codex, "codex"),
            (AppType::Gemini, "gemini"),
            (AppType::GrokBuild, "grok"),
            (AppType::OpenCode, "opencode"),
            (AppType::OpenClaw, "openclaw"),
            (AppType::Hermes, "hermes"),
            (AppType::Pi, "pi"),
            (AppType::Mcode, "mcode"),
            (AppType::Kimi, "kimi"),
            (AppType::Omp, "omp"),
            (AppType::Dsh, "dsh"),
            (AppType::Agy, "agy"),
            (AppType::Copilot, "copilot"),
            (AppType::WorkBuddy, "workbuddy"),
            (AppType::Codebuddy, "codebuddy"),
            (AppType::ZCode, "zcode"),
            (AppType::Qoder, "qoder"),
            (AppType::StepCode, "stepcode"),
        ] {
            poison();
            assert_eq!(
                get_override_dir(&app),
                Some(PathBuf::from(format!("/custom/{name}")))
            );
        }
        poison();
        assert_eq!(
            get_workbuddy_override_dir(WorkBuddyEdition::Cn),
            Some(PathBuf::from("/custom/workbuddy"))
        );
        poison();
        assert_eq!(
            get_workbuddy_override_dir(WorkBuddyEdition::Global),
            Some(PathBuf::from("/custom/workbuddy-ai"))
        );
        poison();
        assert_eq!(
            get_qoder_override_dir(QoderEdition::Global),
            Some(PathBuf::from("/custom/qoder"))
        );
        poison();
        assert_eq!(
            get_qoder_override_dir(QoderEdition::Cn),
            Some(PathBuf::from("/custom/qoder-cn"))
        );
        poison();
        assert_eq!(
            get_current_provider(&AppType::Claude).as_deref(),
            Some("local-provider")
        );
        poison();
        assert!(get_webdav_sync_settings().is_some());
        poison();
        assert!(get_s3_sync_settings().is_some());
        poison();
        assert_eq!(
            get_settings().current_provider_claude.as_deref(),
            Some("local-provider")
        );
        assert!(!settings_store().is_poisoned());

        poison();
        set_current_provider(&AppType::Claude, Some("updated-provider")).unwrap();
        assert_eq!(
            get_current_provider(&AppType::Claude).as_deref(),
            Some("updated-provider")
        );
        assert_eq!(
            AppSettings::load_from_file()
                .current_provider_claude
                .as_deref(),
            Some("updated-provider")
        );
        assert!(!settings_store().is_poisoned());
    }

    #[test]
    fn russian_language_survives_normalization() {
        let mut settings = AppSettings {
            language: Some("ru".into()),
            ..Default::default()
        };
        settings.normalize_paths();
        assert_eq!(settings.language.as_deref(), Some("ru"));
    }

    #[test]
    fn korean_language_survives_normalization() {
        let mut settings = AppSettings {
            language: Some("ko".into()),
            ..Default::default()
        };
        settings.normalize_paths();
        assert_eq!(settings.language.as_deref(), Some("ko"));
    }

    #[test]
    fn every_directory_override_is_trimmed_and_a_blank_one_is_cleared() {
        let keys = [
            "claudeConfigDir",
            "claudeDesktopConfigDir",
            "codexConfigDir",
            "geminiConfigDir",
            "grokConfigDir",
            "opencodeConfigDir",
            "openclawConfigDir",
            "hermesConfigDir",
            "piConfigDir",
            "mcodeConfigDir",
            "kimiConfigDir",
            "ompConfigDir",
            "stepcodeConfigDir",
            "dshConfigDir",
            "agyConfigDir",
            "copilotConfigDir",
            "workbuddyConfigDir",
            "workbuddyAiConfigDir",
            "codebuddyConfigDir",
            "zcodeConfigDir",
            "qoderConfigDir",
            "qoderCnConfigDir",
        ];
        for key in keys {
            let mut padded: AppSettings =
                serde_json::from_value(serde_json::json!({ key: "  /custom/dir \n" }))
                    .expect("settings");
            padded.normalize_paths();
            let saved = serde_json::to_value(&padded).expect("serialize");
            assert_eq!(saved[key], "/custom/dir", "{key}");

            let mut blank: AppSettings =
                serde_json::from_value(serde_json::json!({ key: "   " })).expect("settings");
            blank.normalize_paths();
            let saved = serde_json::to_value(&blank).expect("serialize");
            assert!(saved.get(key).is_none(), "{key}");
        }
    }

    #[test]
    fn s3_preset_round_trips_and_stays_absent_from_old_files() {
        // Files written before the preset was persisted must still load; the
        // frontend then derives the preset from the endpoint.
        let old: S3SyncSettings =
            serde_json::from_value(serde_json::json!({ "endpoint": "https://minio.local:9000" }))
                .expect("old s3 settings");
        assert!(old.preset.is_empty());

        let mut settings = S3SyncSettings {
            preset: "  s3-minio  ".to_string(),
            ..S3SyncSettings::default()
        };
        settings.normalize();
        assert_eq!(settings.preset, "s3-minio");

        let saved = serde_json::to_value(&settings).expect("serialize");
        assert_eq!(saved["preset"], "s3-minio");
    }

    #[test]
    fn codex_stack_classic_tools_default_on_and_ignore_the_old_off_key() {
        // v4.0.10–4.0.12 每次保存都写下默认关的旧键：不再读它，升级后按开。
        let old: AppSettings =
            serde_json::from_value(serde_json::json!({ "codexStackClassicSubagents": false }))
                .expect("old settings");
        assert!(old.codex_stack_classic_tools);
        assert!(AppSettings::default().codex_stack_classic_tools);

        let off: AppSettings =
            serde_json::from_value(serde_json::json!({ "codexStackClassicTools": false }))
                .expect("new settings");
        assert!(!off.codex_stack_classic_tools);
        let saved = serde_json::to_value(&off).expect("serialize");
        assert_eq!(saved["codexStackClassicTools"], false);
        assert!(saved.get("codexStackClassicSubagents").is_none());
    }

    #[test]
    fn usage_display_round_trips_and_stays_out_of_old_files() {
        let old: AppSettings = serde_json::from_value(serde_json::json!({})).expect("old settings");
        assert!(old.usage_display.is_none());
        assert!(serde_json::to_value(&old)
            .expect("serialize")
            .get("usageDisplay")
            .is_none());

        let saved: AppSettings = serde_json::from_value(serde_json::json!({
            "usageDisplay": {
                "currency": "CNY",
                "exchangeRates": { "CNY": 6.8 },
                "sidebarTodayItems": ["cost", "requests"],
                "requestLogColumns": { "statusCode": true, "app": false },
                "trendChartType": "area",
                "rateSource": "auto",
                "autoExchangeRates": { "CNY": 6.9 },
                "rateFetchedAt": 1_700_000_000_000i64,
                "rateProvider": "open.er-api.com"
            }
        }))
        .expect("usage display");
        let display = saved.usage_display.as_ref().expect("usage display");
        assert_eq!(display.currency.as_deref(), Some("CNY"));
        assert_eq!(display.exchange_rates.get("CNY"), Some(&6.8));
        assert_eq!(
            display.sidebar_today_items.as_deref(),
            Some(&["cost".to_string(), "requests".to_string()][..])
        );
        assert_eq!(display.request_log_columns.get("app"), Some(&false));
        assert_eq!(display.trend_chart_type.as_deref(), Some("area"));
        assert_eq!(display.rate_source.as_deref(), Some("auto"));
        assert_eq!(display.auto_exchange_rates.get("CNY"), Some(&6.9));
        assert_eq!(display.rate_fetched_at, Some(1_700_000_000_000));
        assert_eq!(display.rate_provider.as_deref(), Some("open.er-api.com"));
        assert_eq!(
            serde_json::to_value(&saved).expect("serialize")["usageDisplay"],
            serde_json::json!({
                "currency": "CNY",
                "exchangeRates": { "CNY": 6.8 },
                "sidebarTodayItems": ["cost", "requests"],
                "requestLogColumns": { "app": false, "statusCode": true },
                "trendChartType": "area",
                "rateSource": "auto",
                "autoExchangeRates": { "CNY": 6.9 },
                "rateFetchedAt": 1_700_000_000_000i64,
                "rateProvider": "open.er-api.com"
            })
        );

        // 侧栏「今日」一项都不勾＝不显示：空列表要原样写回，不能当成没设置
        let hidden: UsageDisplaySettings =
            serde_json::from_value(serde_json::json!({ "sidebarTodayItems": [] }))
                .expect("hidden today label");
        assert_eq!(
            serde_json::to_value(&hidden).expect("serialize"),
            serde_json::json!({ "sidebarTodayItems": [] })
        );
    }

    #[test]
    fn app_order_round_trips_as_camel_case() {
        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "appOrder": ["codex", "claude", "future-app"]
        }))
        .expect("parse settings");
        assert_eq!(
            settings.app_order.as_deref(),
            Some(
                &[
                    "codex".to_string(),
                    "claude".to_string(),
                    "future-app".to_string()
                ][..]
            )
        );
        let value = serde_json::to_value(&settings).expect("serialize settings");
        assert_eq!(
            value["appOrder"],
            serde_json::json!(["codex", "claude", "future-app"])
        );
        let default = serde_json::to_value(AppSettings::default()).expect("serialize default");
        assert!(default.get("appOrder").is_none());
    }

    #[test]
    fn auth_section_preferences_round_trip_as_camel_case() {
        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "hiddenAuthSections": ["github_copilot", "xai_oauth"],
            "authSectionOrder": ["codex_oauth", "claude_official", "future_section"]
        }))
        .expect("parse settings");
        assert_eq!(
            settings.hidden_auth_sections.as_deref(),
            Some(&["github_copilot".to_string(), "xai_oauth".to_string()][..])
        );
        assert_eq!(
            settings.auth_section_order.as_deref(),
            Some(
                &[
                    "codex_oauth".to_string(),
                    "claude_official".to_string(),
                    "future_section".to_string()
                ][..]
            )
        );
        let value = serde_json::to_value(&settings).expect("serialize settings");
        assert_eq!(
            value["hiddenAuthSections"],
            serde_json::json!(["github_copilot", "xai_oauth"])
        );
        assert_eq!(
            value["authSectionOrder"],
            serde_json::json!(["codex_oauth", "claude_official", "future_section"])
        );
        let default = serde_json::to_value(AppSettings::default()).expect("serialize default");
        assert!(default.get("hiddenAuthSections").is_none());
        assert!(default.get("authSectionOrder").is_none());
    }

    #[test]
    fn visible_apps_old_settings_default_claude_desktop_visible() {
        let visible: VisibleApps = serde_json::from_value(serde_json::json!({
            "claude": true,
            "codex": true,
            "gemini": true,
            "opencode": true,
            "openclaw": true,
            "hermes": true
        }))
        .expect("visible apps");

        assert!(visible.is_visible(&AppType::ClaudeDesktop));
    }

    #[test]
    fn disabled_features_is_a_blocklist_that_disappears_when_empty() {
        use crate::scope::Feature;

        let settings: AppSettings = serde_json::from_str("{}").expect("empty settings");
        assert!(Feature::ALL
            .into_iter()
            .all(|feature| !settings.feature_disabled(feature)));
        assert!(serde_json::to_value(&settings)
            .expect("serialize")
            .get("disabledFeatures")
            .is_none());
        // 本来就开着：没变化
        assert_eq!(settings.disabled_features_after(Feature::Mcp, true), None);

        // 按固定顺序排，和点的先后无关
        let mut settings = settings;
        for feature in [Feature::Usage, Feature::Mcp] {
            settings.disabled_features = settings
                .disabled_features_after(feature, false)
                .expect("changed");
        }
        assert_eq!(
            settings.disabled_features,
            Some(vec!["mcp".to_string(), "usage".to_string()])
        );
        assert!(settings.feature_disabled(Feature::Mcp));
        assert!(!settings.feature_disabled(Feature::Skills));
        assert_eq!(settings.disabled_features_after(Feature::Mcp, false), None);
        let saved = serde_json::to_value(&settings).expect("serialize");
        assert_eq!(
            saved["disabledFeatures"],
            serde_json::json!(["mcp", "usage"])
        );

        // 全部打开后字段整个去掉，settings.json 回到没用过这个功能的样子
        for feature in [Feature::Mcp, Feature::Usage] {
            settings.disabled_features = settings
                .disabled_features_after(feature, true)
                .expect("changed");
        }
        assert_eq!(settings.disabled_features, None);
    }

    #[test]
    fn disabled_features_keeps_ids_this_version_does_not_know() {
        use crate::scope::Feature;

        // 新版本写的 ID：不影响已知功能，改名单时原样留着
        let settings: AppSettings =
            serde_json::from_str(r#"{"disabledFeatures":["someday","skills"]}"#).expect("parse");
        assert!(settings.feature_disabled(Feature::Skills));
        assert!(!settings.feature_disabled(Feature::Mcp));
        assert_eq!(
            settings.disabled_features_after(Feature::Skills, true),
            Some(Some(vec!["someday".to_string()]))
        );
        assert_eq!(
            settings.disabled_features_after(Feature::Mcp, false),
            Some(Some(vec![
                "mcp".to_string(),
                "skills".to_string(),
                "someday".to_string()
            ]))
        );
    }

    #[test]
    fn managed_apps_missing_means_every_app_is_managed() {
        let settings: AppSettings = serde_json::from_str("{}").expect("empty settings");
        assert!(settings.managed_apps.is_none());
        // 不看启用：逐个应用断言缺省值
        assert!(AppType::all().all(|app| settings.manages(&app)));
        // 没写过名单就不落盘：老用户的 settings.json 不多出字段
        let saved = serde_json::to_value(&settings).expect("serialize");
        assert!(saved.get("managedApps").is_none());
    }

    #[test]
    fn only_untouched_devices_await_initial_setup() {
        let fresh: AppSettings = serde_json::from_str("{}").expect("empty settings");
        assert!(fresh.awaits_initial_setup());
        for marked in [
            r#"{"onboardingTourSeen":true}"#,
            r#"{"firstRunNoticeConfirmed":true}"#,
            r#"{"managedApps":["claude"]}"#,
            r#"{"disabledFeatures":["mcp"]}"#,
        ] {
            let settings: AppSettings = serde_json::from_str(marked).expect("settings");
            assert!(!settings.awaits_initial_setup(), "{marked}");
        }
    }

    #[test]
    fn initial_setup_lists_drop_fields_that_mean_everything() {
        use crate::scope::Feature;
        // 不看启用：全选
        let all: Vec<AppType> = AppType::all().collect();
        assert_eq!(
            AppSettings::initial_setup_lists(Some(&all), &[]).expect("all"),
            (None, None)
        );
        assert_eq!(
            AppSettings::initial_setup_lists(None, &[]).expect("skip"),
            (None, None)
        );
        // 名单按默认顺序，不按传进来的顺序
        let (managed, disabled) = AppSettings::initial_setup_lists(
            Some(&[AppType::Codex, AppType::Claude]),
            &[Feature::Usage, Feature::Mcp],
        )
        .expect("subset");
        assert_eq!(managed, Some(vec!["claude".into(), "codex".into()]));
        assert_eq!(disabled, Some(vec!["mcp".into(), "usage".into()]));
        assert!(AppSettings::initial_setup_lists(Some(&[]), &[]).is_err());
    }

    #[test]
    fn managed_apps_list_only_manages_listed_apps() {
        let settings: AppSettings =
            serde_json::from_str(r#"{"managedApps":["claude","codex","not-an-app"]}"#)
                .expect("settings with list");
        assert!(settings.manages(&AppType::Claude));
        assert!(settings.manages(&AppType::Codex));
        // 名单里没有的应用（包括以后新增的）不管
        assert!(!settings.manages(&AppType::Gemini));
        assert!(!settings.manages(&AppType::Qoder));
    }

    #[test]
    fn disabling_an_app_materializes_the_list_in_default_order() {
        let settings = AppSettings::default();
        let next = settings
            .managed_apps_after(&AppType::Codex, false)
            .expect("can disable")
            .expect("list changes");
        // 不看启用：对照默认顺序
        let expected: Vec<String> = AppType::all()
            .filter(|app| *app != AppType::Codex)
            .map(|app| app.as_str().to_string())
            .collect();
        assert_eq!(next, expected);

        // 状态没变就不写
        assert!(settings
            .managed_apps_after(&AppType::Codex, true)
            .expect("no-op")
            .is_none());
    }

    #[test]
    fn enabling_an_app_adds_it_back_in_default_order() {
        let settings = AppSettings {
            managed_apps: Some(vec!["gemini".into(), "claude".into()]),
            ..AppSettings::default()
        };
        let next = settings
            .managed_apps_after(&AppType::Codex, true)
            .expect("can enable")
            .expect("list changes");
        assert_eq!(next, vec!["claude", "codex", "gemini"]);
    }

    #[test]
    fn the_last_app_shown_in_the_sidebar_cannot_be_disabled() {
        let only_claude = AppSettings {
            managed_apps: Some(vec!["claude".into()]),
            ..AppSettings::default()
        };
        let error = only_claude
            .managed_apps_after(&AppType::Claude, false)
            .expect_err("last app stays");
        assert!(
            matches!(error, AppError::Localized { key, .. } if key == "apps.keep_one_enabled"),
            "{error}"
        );

        // 剩下的那个启用着、但从侧栏隐藏了，也不行：侧栏会是空的
        let hidden_rest = AppSettings {
            managed_apps: Some(vec!["claude".into(), "codex".into()]),
            visible_apps: Some(VisibleApps {
                codex: false,
                ..VisibleApps::default()
            }),
            ..AppSettings::default()
        };
        assert!(hidden_rest
            .managed_apps_after(&AppType::Claude, false)
            .is_err());
        // 停用那个隐藏着的没问题
        assert!(hidden_rest
            .managed_apps_after(&AppType::Codex, false)
            .expect("can disable")
            .is_some());
    }

    #[test]
    fn visible_apps_defaults_show_every_app_like_the_frontend() {
        // 前端 `DEFAULT_VISIBLE_APPS` 全部为 true；没保存过 / 旧设置缺字段时托盘要跟应用页开关一致
        let missing: VisibleApps =
            serde_json::from_value(serde_json::json!({})).expect("visible apps");
        assert_eq!(missing, VisibleApps::default());
        assert!(AppType::all().all(|app| missing.is_visible(&app)));
    }

    #[test]
    fn visible_apps_accepts_claude_desktop_aliases() {
        let visible: VisibleApps = serde_json::from_value(serde_json::json!({
            "claude": true,
            "claudeDesktop": false,
            "codex": true,
            "gemini": true,
            "opencode": true,
            "openclaw": true,
            "hermes": true
        }))
        .expect("visible apps");

        assert!(!visible.is_visible(&AppType::ClaudeDesktop));
    }

    #[test]
    #[serial_test::serial]
    fn override_paths_expand_windows_style_tilde_separators() {
        let home = crate::config::get_home_dir();
        assert_eq!(
            resolve_override_path(r"~\pi\agent"),
            home.join("pi").join("agent")
        );
    }

    #[test]
    #[serial_test::serial]
    fn override_paths_honor_test_home_override() {
        use crate::test_support::EnvVars;

        let temp = tempfile::tempdir().expect("tempdir");
        let _guard = EnvVars::new().set("CC_SWITCH_TEST_HOME", temp.path());

        assert_eq!(resolve_override_path("~"), temp.path());
        assert_eq!(
            resolve_override_path("~/pi/agent"),
            temp.path().join("pi").join("agent")
        );
        assert_eq!(
            resolve_override_path(r"~\pi\agent"),
            temp.path().join("pi").join("agent")
        );
    }

    #[test]
    fn session_content_search_defaults_off_and_keeps_a_saved_choice() {
        assert!(!AppSettings::default().session_content_search_enabled);
        let missing: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!missing.session_content_search_enabled);
        let on: AppSettings =
            serde_json::from_str(r#"{"sessionContentSearchEnabled":true}"#).unwrap();
        assert!(on.session_content_search_enabled);
    }

    #[test]
    fn native_tray_menu_defaults_off_and_keeps_a_saved_menu_choice() {
        assert!(!AppSettings::default().native_tray_menu);
        let missing: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!missing.native_tray_menu);
        let menu: AppSettings = serde_json::from_str(r#"{"nativeTrayMenu":true}"#).unwrap();
        assert!(menu.native_tray_menu);
    }

    #[test]
    fn lenient_parse_keeps_valid_fields_when_one_is_invalid() {
        let content = serde_json::json!({
            "claudeConfigDir": r"\\wsl$\Ubuntu\home\me\.claude",
            "visibleApps": { "hermes": true, "pi": false },
            "backupIntervalHours": -1,
            "language": "zh"
        })
        .to_string();

        let (settings, lossy) = parse_settings_lenient(&content);
        assert!(lossy);
        assert_eq!(
            settings.claude_config_dir.as_deref(),
            Some(r"\\wsl$\Ubuntu\home\me\.claude")
        );
        let visible = settings.visible_apps.expect("visible apps kept");
        assert!(visible.hermes);
        assert!(!visible.pi);
        assert_eq!(settings.language.as_deref(), Some("zh"));
        assert!(settings.backup_interval_hours.is_none());
    }

    #[test]
    fn lenient_parse_keeps_first_object_when_old_tail_is_left_behind() {
        // #8429：保存较短内容时文件没被截短，合法 JSON 后面跟着旧内容的尾巴。
        let content = format!(
            "{}\n}}\n  \"tail\": true\n}}",
            serde_json::json!({
                "claudeConfigDir": "/tmp/claude",
                "visibleApps": { "claude-desktop": false, "gemini": false }
            })
        );
        assert!(serde_json::from_str::<AppSettings>(&content).is_err());

        let (settings, lossy) = parse_settings_lenient(&content);
        assert!(
            lossy,
            "trailing data still counts as lossy so the file is backed up"
        );
        assert_eq!(settings.claude_config_dir.as_deref(), Some("/tmp/claude"));
        let visible = settings.visible_apps.expect("visible apps kept");
        assert!(!visible.claude_desktop);
        assert!(!visible.gemini);
        assert!(visible.codex);
    }

    #[test]
    fn lenient_parse_strips_utf8_bom_without_losing_anything() {
        let content = format!(
            "\u{feff}{}",
            serde_json::json!({ "claudeConfigDir": "/tmp/claude" })
        );
        let (settings, lossy) = parse_settings_lenient(&content);
        assert!(!lossy);
        assert_eq!(settings.claude_config_dir.as_deref(), Some("/tmp/claude"));
    }

    #[test]
    fn load_reports_missing_file_as_clean_and_garbage_as_lossy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        assert!(!load_settings_from_path(&path).lossy);

        fs::write(&path, "{\"claudeConfigDir\": \"/x\"").expect("write truncated");
        let loaded = load_settings_from_path(&path);
        assert!(loaded.lossy);
        assert!(loaded.settings.claude_config_dir.is_none());
    }

    /// 旧版存下的 `enabled: false` 分不出是不是用户关的，读入时打开一次；带了标记之后
    /// 用户再关掉就以用户为准。
    #[test]
    fn quota_protection_is_switched_on_once_for_settings_saved_before_the_default() {
        let saved_by_old_version = r#"{"codexQuotaProtection":{"enabled":false,"fiveHourThreshold":90,"weeklyThreshold":97}}"#;
        let (mut settings, lossy) = parse_settings_lenient(saved_by_old_version);
        assert!(!lossy);
        settings.apply_load_migrations();
        assert!(settings.codex_quota_protection.enabled);
        assert_eq!(settings.codex_quota_protection.five_hour_threshold, 90);
        assert_eq!(settings.codex_quota_protection.weekly_threshold, 97);

        settings.codex_quota_protection.enabled = false;
        let saved = serde_json::to_string(&settings).expect("serialize");
        assert!(saved.contains("codexQuotaProtectionDefaultOnV1"), "{saved}");
        let (mut reloaded, _) = parse_settings_lenient(&saved);
        reloaded.apply_load_migrations();
        assert!(!reloaded.codex_quota_protection.enabled);

        let (mut fresh, _) = parse_settings_lenient("{}");
        fresh.apply_load_migrations();
        assert!(fresh.codex_quota_protection.enabled);
        assert!(!fresh.codex_proxy_without_official_login);
    }

    #[test]
    fn backup_copies_the_original_bytes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        fs::write(&path, "not json").expect("write");
        let dest = backup_settings_file(&path).expect("backup");
        assert_ne!(dest, path);
        assert_eq!(fs::read_to_string(&dest).expect("read backup"), "not json");
    }

    #[test]
    fn pending_backup_is_taken_before_overwriting() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        fs::write(&path, "original").expect("write");
        let pending = AtomicBool::new(true);

        write_settings_to_path(&path, &AppSettings::default(), &pending).expect("save");

        assert!(!pending.load(Ordering::SeqCst));
        let backups: Vec<_> = fs::read_dir(dir.path())
            .expect("read dir")
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".broken-"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            fs::read_to_string(backups[0].path()).expect("read backup"),
            "original"
        );
        let saved: AppSettings =
            serde_json::from_str(&fs::read_to_string(&path).expect("read saved")).expect("parse");
        assert!(saved.claude_config_dir.is_none());
    }

    #[test]
    fn save_is_refused_when_pending_backup_fails() {
        let dir = tempfile::tempdir().expect("tempdir");
        // 目标是目录：复制失败（且不是 NotFound），保存必须拒绝、不能动原位置。
        let path = dir.path().join("settings.json");
        fs::create_dir(&path).expect("mkdir");
        let pending = AtomicBool::new(true);

        assert!(write_settings_to_path(&path, &AppSettings::default(), &pending).is_err());
        assert!(pending.load(Ordering::SeqCst));
        assert!(path.is_dir());
    }

    #[test]
    fn save_without_pending_backup_writes_atomically() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        let settings = AppSettings {
            claude_config_dir: Some("/tmp/claude".to_string()),
            ..AppSettings::default()
        };

        write_settings_to_path(&path, &settings, &AtomicBool::new(false)).expect("save");

        let loaded = load_settings_from_path(&path);
        assert!(!loaded.lossy);
        assert_eq!(
            loaded.settings.claude_config_dir.as_deref(),
            Some("/tmp/claude")
        );
        let entries = fs::read_dir(dir.path()).expect("read dir").count();
        assert_eq!(entries, 1, "no temp or backup files left behind");
    }

    #[test]
    fn quota_pace_display_controls_tray_and_normalizes_invalid_values() {
        let mut settings = AppSettings::default();
        assert!(settings.tray_shows_quota_pace());

        for (mode, expected_tray) in [
            ("all", true),
            ("tray", true),
            ("main", false),
            ("off", false),
        ] {
            settings.quota_pace_display = Some(format!(" {mode} "));
            settings.normalize_paths();
            assert_eq!(settings.quota_pace_display.as_deref(), Some(mode));
            assert_eq!(settings.tray_shows_quota_pace(), expected_tray);
        }

        settings.quota_pace_display = Some("invalid".to_string());
        settings.normalize_paths();
        assert!(settings.quota_pace_display.is_none());
        assert!(settings.tray_shows_quota_pace());
    }
}
