//! agy 官方登录凭据（非 WSL 使用以下系统钥匙串条目）：
//! - 传统槽位：service `gemini`、account `antigravity`（Windows 目标名 `gemini:antigravity`）
//! - Unified Google Session 槽位：service `gemini`、account `antigravity-unified`
//!   （Windows 目标名 `gemini:antigravity-unified`）
//!
//! agy 用 zalando/go-keyring 读写它们；macOS 上 go-keyring 自己就是调 `/usr/bin/security`，
//! 条目的访问控制里信任的也是这个程序，所以这里同样经它读写，不会弹授权框（10-21 真机实测）。
//! macOS 上的值是 `go-keyring-base64:` 加 base64 的 JSON：
//! `{token{access_token,token_type,refresh_token,expiry,expires_in},auth_method,id_token}`。
//! Windows 上 go-keyring 存在「凭据管理器」里：普通凭据，目标名为 `gemini:antigravity` /
//! `gemini:antigravity-unified`，用户名为对应 account，值是裸 JSON 的 UTF-8 字节，
//! 最长 2560 字节（系统上限，go-keyring 也这么拦）。
//! Linux 用 D-Bus Secret Service，条目按 `service` 和 `username` 匹配，值是裸 JSON。
//! WSL 下 agy 直接读写 CLI 目录下的 `antigravity-oauth-token`（Unified 模式为
//! `antigravity-oauth-token-unified`，由同目录 `antigravity-oauth-token-unified-session` 切换，
//! 默认 `~/.gemini/antigravity-cli/`，配置了自定义目录时跟随 `--gemini_dir`）。
//! agy 1.5 起自己写入时不再带 `id_token`，改成 `id_token_email`（可能带 `writer_id`，1.5.2 有、1.5.3 已去掉），
//! 认账号的办法见 `AgyAccountManager::read_live`。旧格式 agy 1.5 照样能读（切过去的号 agy
//! 续期后会改写成新格式），这里不转换，原样读写。
//!
//! 只做切换要用的事：读出整条、整条写入，以及「添加账号」时临时删除条目（取消时写回）。
//! 不碰 `~/.gemini` 下的 Gemini CLI 文件（`oauth_creds.json` 那些是 Gemini CLI 的登录，agy 1.4.3 切号只看钥匙串）。
//! 当前槽位为空就是没登录，不读别处。
//! Desktop standalone language server 使用的 `~/.gemini/jetski-standalone-oauth-token`（传统）与
//! `~/.gemini/jetski-standalone-oauth-token-unified`（Unified Google Session）
//! 只在对应文件已存在且切号核验成功后同步，从不当成 agy 的当前登录。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::Value;

use crate::error::AppError;

#[cfg(target_os = "linux")]
mod linux;

const GO_KEYRING_PREFIX: &str = "go-keyring-base64:";
pub const STANDALONE_TOKEN_FILENAME: &str = "jetski-standalone-oauth-token";
pub const STANDALONE_UNIFIED_TOKEN_FILENAME: &str = "jetski-standalone-oauth-token-unified";
pub const UNIFIED_SESSION_FLAG_FILENAME: &str = "antigravity-unified-session";
pub const DESKTOP_CREDENTIAL_SCOPE_FILENAME: &str = "credential-user-scope";

/// 判断凭据是否属于 Antigravity Unified Google Session（`gemini:antigravity-unified`）。
pub fn is_unified_credential(credential: &Value) -> bool {
    credential.get("unified").and_then(Value::as_bool) == Some(true)
}

/// 钥匙串里那一条的读写。测试换成内存实现，别碰真实钥匙串。
pub trait AgyLoginStore: Send + Sync {
    /// 当前登录的原始值；没登录（条目不存在）时为 `None`。
    fn read(&self) -> Result<Option<String>, AppError>;
    /// 用户主动切号时，允许系统提示解锁钥匙串。
    fn read_for_switch(&self) -> Result<Option<String>, AppError> {
        self.read()
    }
    /// 整条覆盖写入（条目不存在时新建）。
    fn write(&self, value: &str) -> Result<(), AppError>;
    /// 删除当前登录条目（条目不存在时视为成功）。
    fn delete(&self) -> Result<(), AppError>;
    /// 按结构化凭据覆盖写入（由具体存储决定编码方式与回退逻辑）。
    fn write_credential(&self, credential: &Value) -> Result<(), AppError> {
        self.write(&encode(credential)?)
    }
    /// 写入核验或新登录确认后，同步更新已存在的 standalone 回退凭据文件。
    fn sync_fallback(&self, _credential: &Value) -> Result<(), AppError> {
        Ok(())
    }
}

/// 测试用空钥匙串（未启用 unified 时隔离宿主机真实钥匙串）。
#[cfg(test)]
struct EmptyKeychain;

#[cfg(test)]
impl AgyLoginStore for EmptyKeychain {
    fn read(&self) -> Result<Option<String>, AppError> {
        Ok(None)
    }
    fn write(&self, _value: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn delete(&self) -> Result<(), AppError> {
        Ok(())
    }
}

/// Antigravity 原生登录存储：严格按 Antigravity `slottedTokenStorage` 协议读写凭据。
/// 非 WSL 下 `~/.gemini/antigravity-unified-session` 存在时激活 Unified Google Session 槽位
/// （`gemini:antigravity-unified`），否则使用旧版槽位（`gemini:antigravity`）。
/// WSL 下改为读写 `<agy_dir>/antigravity-oauth-token(-unified)`，并跟随同目录下的
/// `antigravity-oauth-token-unified-session` 切换槽位。
/// 已存在的 `~/.gemini/jetski-standalone-oauth-token(-unified)` 只在写入核验成功后同步，不参与读取。
enum UnifiedFlagSource {
    File(PathBuf),
    #[cfg(target_os = "linux")]
    WslCli,
}

pub(crate) struct AgyLogin {
    legacy: Arc<dyn AgyLoginStore>,
    unified: Arc<dyn AgyLoginStore>,
    file: PathBuf,
    unified_file: PathBuf,
    unified_flag: UnifiedFlagSource,
}

impl AgyLogin {
    pub(crate) fn new(file: PathBuf) -> Self {
        let legacy = SystemKeychain::agy();
        let unified = SystemKeychain::agy_unified();
        #[cfg(target_os = "linux")]
        let unified_flag = if legacy.is_wsl() {
            UnifiedFlagSource::WslCli
        } else {
            UnifiedFlagSource::File(file.with_file_name(UNIFIED_SESSION_FLAG_FILENAME))
        };
        #[cfg(not(target_os = "linux"))]
        let unified_flag =
            UnifiedFlagSource::File(file.with_file_name(UNIFIED_SESSION_FLAG_FILENAME));
        let unified_file = file.with_file_name(STANDALONE_UNIFIED_TOKEN_FILENAME);
        Self {
            legacy: Arc::new(legacy),
            unified: Arc::new(unified),
            file,
            unified_file,
            unified_flag,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_keychain(file: PathBuf, keychain: Arc<dyn AgyLoginStore>) -> Self {
        let unified_file = file.with_file_name(STANDALONE_UNIFIED_TOKEN_FILENAME);
        let unified_flag =
            UnifiedFlagSource::File(file.with_file_name(UNIFIED_SESSION_FLAG_FILENAME));
        Self {
            legacy: keychain,
            unified: Arc::new(EmptyKeychain),
            file,
            unified_file,
            unified_flag,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_keychains(
        file: PathBuf,
        legacy: Arc<dyn AgyLoginStore>,
        unified: Arc<dyn AgyLoginStore>,
    ) -> Self {
        let unified_file = file.with_file_name(STANDALONE_UNIFIED_TOKEN_FILENAME);
        let unified_flag =
            UnifiedFlagSource::File(file.with_file_name(UNIFIED_SESSION_FLAG_FILENAME));
        Self {
            legacy,
            unified,
            file,
            unified_file,
            unified_flag,
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn wsl_for_test(file: PathBuf) -> Self {
        let unified_file = file.with_file_name(STANDALONE_UNIFIED_TOKEN_FILENAME);
        Self {
            legacy: Arc::new(SystemKeychain::wsl_for_test()),
            unified: Arc::new(SystemKeychain::wsl_unified_for_test()),
            file,
            unified_file,
            unified_flag: UnifiedFlagSource::WslCli,
        }
    }

    fn unified_flag_path(&self) -> PathBuf {
        match &self.unified_flag {
            UnifiedFlagSource::File(path) => path.clone(),
            #[cfg(target_os = "linux")]
            UnifiedFlagSource::WslCli => {
                crate::agy_config::agy_dir().join(linux::WSL_UNIFIED_SESSION_FLAG_FILENAME)
            }
        }
    }

    fn has_unified_flag(&self) -> Result<bool, AppError> {
        match &self.unified_flag {
            UnifiedFlagSource::File(path) => has_unified_flag_path(path),
            #[cfg(target_os = "linux")]
            UnifiedFlagSource::WslCli => linux::regular_file_exists(&self.unified_flag_path()),
        }
    }

    /// WSL 只认当前 CLI 目录的标记。系统钥匙串模式下，额度查询还需检查
    /// 传给 `agy /usage` 的自定义根目录，避免旧版 CLI 读取旧账号的额度。
    pub(crate) fn has_unified_session_for_quota(&self) -> Result<bool, AppError> {
        if self.has_unified_flag()? {
            return Ok(true);
        }
        if matches!(self.unified_flag, UnifiedFlagSource::File(_)) {
            if let Some(dir) = crate::agy_config::override_root_dir() {
                return has_unified_session_flag_in(&dir);
            }
        }
        Ok(false)
    }

    fn remove_unified_flag(&self) -> Result<(), AppError> {
        let path = self.unified_flag_path();
        #[cfg(target_os = "linux")]
        if matches!(self.unified_flag, UnifiedFlagSource::WslCli) {
            linux::regular_file_exists(&path)?;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(AppError::io(&path, error)),
        }
    }

    fn write_unified_raw(&self, value: &str) -> Result<(), AppError> {
        self.write_unified_raw_with(value, |flag| {
            #[cfg(target_os = "linux")]
            if matches!(self.unified_flag, UnifiedFlagSource::WslCli) {
                linux::regular_file_exists(flag)?;
            }
            crate::config::atomic_write_private(flag, b"")
        })
    }

    fn write_unified_raw_with(
        &self,
        value: &str,
        write_flag: impl FnOnce(&Path) -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        let flag_existed = self.has_unified_flag()?;
        self.unified.write(value)?;
        if !flag_existed {
            let flag_path = self.unified_flag_path();
            if let Err(error) = write_flag(&flag_path) {
                let _ = self.unified.delete();
                return Err(error);
            }
        }
        Ok(())
    }

    fn write_legacy_raw(&self, value: &str) -> Result<(), AppError> {
        let flag_existed = self.has_unified_flag()?;
        self.legacy.write(value)?;
        if flag_existed {
            self.remove_unified_flag()?;
            let _ = self.unified.delete();
        }
        Ok(())
    }

    fn read_inner(&self, allow_unlock: bool) -> Result<Option<String>, AppError> {
        let slot = if self.has_unified_flag()? {
            &self.unified
        } else {
            &self.legacy
        };
        if allow_unlock {
            slot.read_for_switch()
        } else {
            slot.read()
        }
    }
}

fn has_unified_flag_path(flag: &Path) -> Result<bool, AppError> {
    match std::fs::symlink_metadata(flag) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(AppError::io(flag, error)),
    }
}

/// 检查指定 Antigravity 根目录下是否存在 Unified Google Session 标记文件
/// （`antigravity-unified-session`）。
pub(crate) fn has_unified_session_flag_in(root: &Path) -> Result<bool, AppError> {
    has_unified_flag_path(&root.join(UNIFIED_SESSION_FLAG_FILENAME))
}

fn active_login() -> AgyLogin {
    let fallback = crate::config::get_home_dir()
        .join(".gemini")
        .join(STANDALONE_TOKEN_FILENAME);
    AgyLogin::new(fallback)
}

/// 按当前登录的存储方式检查额度查询是否需要 Unified Session 支持。
pub(crate) fn has_active_unified_session() -> Result<bool, AppError> {
    active_login().has_unified_session_for_quota()
}

/// 读取本机当前生效的 Antigravity 凭据（非 WSL 读系统钥匙串，WSL 读 CLI 令牌文件）。
pub(crate) fn read_active_keychain() -> Result<Option<String>, AppError> {
    active_login().read()
}

fn encode_fallback_file(credential: &Value) -> Result<Vec<u8>, AppError> {
    serde_json::to_vec(credential).map_err(|source| AppError::JsonSerialize { source })
}

impl AgyLoginStore for AgyLogin {
    // 回退文件可能残留别的号（agy 里 /logout 不清它）：拿它当当前登录，会把「已是这个号」的切换
    // 跳过写钥匙串，也会让「添加账号」把残留的号当成新登录提前收进来。
    fn read(&self) -> Result<Option<String>, AppError> {
        self.read_inner(false)
    }

    fn read_for_switch(&self) -> Result<Option<String>, AppError> {
        self.read_inner(true)
    }

    fn write(&self, value: &str) -> Result<(), AppError> {
        match decode(value) {
            Ok(credential) if is_unified_credential(&credential) => self.write_unified_raw(value),
            Ok(_) => self.write_legacy_raw(value),
            Err(_) => {
                if self.has_unified_flag()? {
                    self.unified.write(value)
                } else {
                    self.legacy.write(value)
                }
            }
        }
    }

    fn delete(&self) -> Result<(), AppError> {
        // 仅删当前活动槽位的钥匙串条目，保留 unified 标记文件，避免在终端登录暂清期间
        // `read()` 意外穿透回旧槽位中的残留登录。
        if self.has_unified_flag()? {
            self.unified.delete()
        } else {
            self.legacy.delete()
        }
    }

    fn write_credential(&self, credential: &Value) -> Result<(), AppError> {
        // 写入失败必须报错，回退文件在核验成功后才同步。
        let encoded = encode(credential)?;
        if is_unified_credential(credential) {
            self.write_unified_raw(&encoded)
        } else {
            self.write_legacy_raw(&encoded)
        }
    }

    fn sync_fallback(&self, credential: &Value) -> Result<(), AppError> {
        let target = if is_unified_credential(credential) {
            &self.unified_file
        } else {
            &self.file
        };
        let sync = || {
            // 不把权限错误当成「文件不存在」；已有的失效软链接也交给原子写入修复。
            match std::fs::symlink_metadata(target) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(AppError::io(target, error)),
            }
            crate::config::atomic_write_private(target, &encode_fallback_file(credential)?)
        };
        sync().map_err(|error| AppError::localized(
            "agy.account.fallback_sync_failed",
            format!("登录已写入钥匙串，但 Antigravity 桌面端回退凭据同步失败，请修复文件访问问题后重试切换：{error}"),
            format!("The sign-in was saved to the keychain, but Antigravity Desktop's fallback credentials could not be synced. Fix file access and retry switching: {error}"),
        ))
    }
}

/// 返回 Antigravity Desktop 的跨平台用户数据目录。
pub fn default_desktop_user_data_dir() -> Option<PathBuf> {
    let home = crate::config::get_home_dir();
    #[cfg(windows)]
    {
        let appdata = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .or_else(dirs::config_dir)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        Some(appdata.join("Antigravity"))
    }
    #[cfg(target_os = "macos")]
    {
        Some(home.join("Library/Application Support/Antigravity"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let config_dir = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        Some(config_dir.join("Antigravity"))
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = home;
        None
    }
}

/// 清理指定 Desktop 用户数据目录下的 `credential-user-scope` 缓存文件。
pub fn clear_desktop_user_scope_in(dir: &Path) -> Result<(), AppError> {
    let path = dir.join(DESKTOP_CREDENTIAL_SCOPE_FILENAME);
    match std::fs::remove_file(&path) {
        Ok(()) => {
            log::info!(
                "[AgyAccount] 已清理 Antigravity Desktop scope 文件: {}",
                path.display()
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            let error = AppError::io(&path, error);
            return Err(AppError::localized(
                "agy.account.desktop_scope_cleanup_failed",
                format!("登录已写入钥匙串，但 Antigravity 桌面端登录缓存清理失败，请修复文件访问问题后重试切换：{error}"),
                format!("The sign-in was saved to the keychain, but Antigravity Desktop's credential cache could not be cleared. Fix file access and retry switching: {error}"),
            ));
        }
    }
    Ok(())
}

/// 按 go-keyring 的格式解出登录 JSON；没有前缀的当成裸 JSON（Windows / Linux 上就是这样存的）。
pub fn decode(raw: &str) -> Result<Value, AppError> {
    let raw = raw.trim();
    let json = match raw.strip_prefix(GO_KEYRING_PREFIX) {
        Some(encoded) => {
            let bytes = STANDARD
                .decode(encoded)
                .map_err(|_| AppError::Config("Antigravity 登录数据不是有效的 base64".into()))?;
            String::from_utf8(bytes)
                .map_err(|_| AppError::Config("Antigravity 登录数据不是 UTF-8".into()))?
        }
        None => raw.to_string(),
    };
    let value: Value = serde_json::from_str(&json)
        .map_err(|_| AppError::Config("Antigravity 登录数据不是 JSON".into()))?;
    if !value.is_object() {
        return Err(AppError::Config(
            "Antigravity 登录数据不是 JSON 对象".into(),
        ));
    }
    Ok(value)
}

/// 编码成本平台上 go-keyring 写入的格式。
pub fn encode(credential: &Value) -> Result<String, AppError> {
    if cfg!(target_os = "linux") {
        serde_json::to_string(credential).map_err(|source| AppError::JsonSerialize { source })
    } else if cfg!(windows) {
        encode_bare(credential)
    } else {
        encode_base64(credential)
    }
}

/// macOS 上的格式：`go-keyring-base64:` 加 base64 的 JSON。
fn encode_base64(credential: &Value) -> Result<String, AppError> {
    let json =
        serde_json::to_string(credential).map_err(|source| AppError::JsonSerialize { source })?;
    Ok(format!("{GO_KEYRING_PREFIX}{}", STANDARD.encode(json)))
}

/// Windows 凭据管理器一条凭据的值最长 2560 字节。
const WINCRED_BLOB_LIMIT: usize = 2560;

/// Windows 上的格式：裸 JSON。超出凭据上限时去掉 `id_token`、改记 `id_token_email`，
/// 也就是 agy 1.5 起自己写入的样子；认账号靠 refresh token 和邮箱，不靠 id_token。
fn encode_bare(credential: &Value) -> Result<String, AppError> {
    let to_json = |value: &Value| {
        serde_json::to_string(value).map_err(|source| AppError::JsonSerialize { source })
    };
    let json = to_json(credential)?;
    if json.len() <= WINCRED_BLOB_LIMIT {
        return Ok(json);
    }
    let mut slim = credential.clone();
    if let Some(object) = slim.as_object_mut() {
        if let Some(id_token) = object.remove("id_token") {
            let email = id_token
                .as_str()
                .and_then(super::identity::identity)
                .and_then(|claims| claims.email);
            if let (Some(email), false) = (email, object.contains_key("id_token_email")) {
                object.insert("id_token_email".into(), Value::String(email));
            }
        }
    }
    let json = to_json(&slim)?;
    if json.len() <= WINCRED_BLOB_LIMIT {
        return Ok(json);
    }
    Err(AppError::localized(
        "agy.account.credential_too_large",
        "这个账号的登录数据超过了 Windows 凭据管理器的长度上限，没有切换",
        "This account's sign-in data exceeds the Windows Credential Manager size limit; agy was not switched.",
    ))
}

/// 本机钥匙串：macOS Keychain、Windows Credential Manager 或 Linux Secret Service。
#[cfg_attr(
    not(any(target_os = "macos", windows, target_os = "linux")),
    allow(dead_code)
)]
pub struct SystemKeychain {
    service: &'static str,
    account: &'static str,
    #[cfg(target_os = "linux")]
    wsl_token: Option<linux::WslToken>,
}

impl SystemKeychain {
    #[cfg(target_os = "linux")]
    fn wsl_token_for(filename: &'static str) -> Option<linux::WslToken> {
        std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .ok()
            .and_then(|release| linux::WslToken::for_kernel(&release, filename))
    }

    #[cfg(target_os = "linux")]
    fn is_wsl(&self) -> bool {
        self.wsl_token.is_some()
    }

    /// agy 旧版 standalone 那一条（`gemini:antigravity`）。
    pub fn agy() -> Self {
        Self {
            service: "gemini",
            account: "antigravity",
            #[cfg(target_os = "linux")]
            wsl_token: Self::wsl_token_for(linux::WSL_TOKEN_FILENAME),
        }
    }

    /// agy / Desktop 新版 Unified Google Session 那一条（`gemini:antigravity-unified`）。
    pub fn agy_unified() -> Self {
        Self {
            service: "gemini",
            account: "antigravity-unified",
            #[cfg(target_os = "linux")]
            wsl_token: Self::wsl_token_for(linux::WSL_UNIFIED_TOKEN_FILENAME),
        }
    }

    /// 真机测试用的另一条，别动 agy 那条。
    #[cfg(all(test, any(target_os = "macos", windows)))]
    pub fn named(service: &'static str, account: &'static str) -> Self {
        Self { service, account }
    }

    /// 非 WSL 的 Linux CI 下测试 WSL 令牌文件分支用。
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn wsl_for_test() -> Self {
        Self {
            service: "gemini",
            account: "antigravity",
            wsl_token: linux::WslToken::for_kernel(
                "6.18.58.1-microsoft-standard-WSL2",
                linux::WSL_TOKEN_FILENAME,
            ),
        }
    }

    /// 非 WSL 的 Linux CI 下测试 WSL Unified 令牌文件分支用。
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn wsl_unified_for_test() -> Self {
        Self {
            service: "gemini",
            account: "antigravity-unified",
            wsl_token: linux::WslToken::for_kernel(
                "6.18.58.1-microsoft-standard-WSL2",
                linux::WSL_UNIFIED_TOKEN_FILENAME,
            ),
        }
    }
}

pub fn supported() -> bool {
    cfg!(any(target_os = "macos", windows, target_os = "linux"))
}

#[cfg(target_os = "macos")]
mod macos {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use crate::error::AppError;

    const SECURITY: &str = "/usr/bin/security";
    /// `security find-generic-password` 找不到条目时的退出码（errSecItemNotFound）。
    const NOT_FOUND_EXIT: i32 = 44;
    /// `security -i` 的命令行缓冲是 4096 字节，留点余量。
    const INTERACTIVE_LINE_LIMIT: usize = 4000;

    pub fn read(service: &str, account: &str) -> Result<Option<String>, AppError> {
        let output = Command::new(SECURITY)
            .args(["find-generic-password", "-s", service, "-a", account, "-w"])
            .stdin(Stdio::null())
            .output()
            .map_err(|source| AppError::IoContext {
                context: "读取 Antigravity 登录失败".into(),
                source,
            })?;
        if output.status.code() == Some(NOT_FOUND_EXIT) {
            return Ok(None);
        }
        if !output.status.success() {
            return Err(AppError::Config(format!(
                "读取 Antigravity 登录失败（security 退出码 {:?}）",
                output.status.code()
            )));
        }
        let value = String::from_utf8(output.stdout)
            .map_err(|_| AppError::Config("Antigravity 登录数据不是 UTF-8".into()))?;
        let value = value.trim_end_matches(['\r', '\n']).to_string();
        Ok((!value.is_empty()).then_some(value))
    }

    /// `-U` 原地更新，保留条目原有的访问控制（不删再建、不加 `-A`）。值经 `security -i` 的标准
    /// 输入传，不出现在进程参数里；只有超出交互缓冲时才退回命令行参数。
    pub fn write(service: &str, account: &str, value: &str) -> Result<(), AppError> {
        // go-keyring 格式只含 base64 字符，引号里放得下；别的值不写，免得拼坏命令。
        if value.is_empty()
            || !value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | ':' | '-'))
        {
            return Err(AppError::InvalidInput(
                "Antigravity 登录数据含有不能写入钥匙串的字符".into(),
            ));
        }
        let line = format!("add-generic-password -U -s {service} -a {account} -w \"{value}\"\n");
        let output = if line.len() <= INTERACTIVE_LINE_LIMIT {
            let mut child = Command::new(SECURITY)
                .arg("-i")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|source| AppError::IoContext {
                    context: "写入 Antigravity 登录失败".into(),
                    source,
                })?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin
                    .write_all(line.as_bytes())
                    .map_err(|source| AppError::IoContext {
                        context: "写入 Antigravity 登录失败".into(),
                        source,
                    })?;
            }
            child.wait_with_output()
        } else {
            log::warn!("[AgyAccount] 登录数据超出 security -i 缓冲，改经命令行参数写入");
            Command::new(SECURITY)
                .args([
                    "add-generic-password",
                    "-U",
                    "-s",
                    service,
                    "-a",
                    account,
                    "-w",
                    value,
                ])
                .stdin(Stdio::null())
                .output()
        }
        .map_err(|source| AppError::IoContext {
            context: "写入 Antigravity 登录失败".into(),
            source,
        })?;
        // `security -i` 遇到错误也可能退出 0，错误只写在 stderr
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !output.status.success() || !stderr.trim().is_empty() {
            return Err(AppError::Config(format!(
                "写入 Antigravity 登录失败（security 退出码 {:?}）",
                output.status.code()
            )));
        }
        Ok(())
    }

    pub fn delete(service: &str, account: &str) -> Result<(), AppError> {
        let output = Command::new(SECURITY)
            .args(["delete-generic-password", "-s", service, "-a", account])
            .stdin(Stdio::null())
            .output()
            .map_err(|source| AppError::IoContext {
                context: "清除 Antigravity 登录失败".into(),
                source,
            })?;
        if output.status.code() == Some(NOT_FOUND_EXIT) {
            return Ok(());
        }
        if !output.status.success() {
            return Err(AppError::Config(format!(
                "清除 Antigravity 登录失败（security 退出码 {:?}）",
                output.status.code()
            )));
        }
        Ok(())
    }
}

#[cfg(windows)]
mod wincred {
    use std::ptr;

    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
        CRED_TYPE_GENERIC,
    };

    use crate::error::AppError;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// go-keyring 的目标名：`service:account`。
    fn target_name(service: &str, account: &str) -> Vec<u16> {
        wide(&format!("{service}:{account}"))
    }

    pub fn read(service: &str, account: &str) -> Result<Option<String>, AppError> {
        let target = target_name(service, account);
        let mut credential: *mut CREDENTIALW = ptr::null_mut();
        // SAFETY: target 以 0 结尾、在调用期间存活；成功时 credential 指向系统分配的结构，下面用完即 CredFree。
        let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) };
        if ok == 0 {
            // SAFETY: 紧跟在失败的系统调用之后取错误码。
            let code = unsafe { GetLastError() };
            if code == ERROR_NOT_FOUND {
                return Ok(None);
            }
            return Err(AppError::Config(format!(
                "读取 Antigravity 登录失败（Windows 错误码 {code}）"
            )));
        }
        // SAFETY: CredReadW 成功，credential 非空；blob 长度由系统给出，复制出来后再释放。
        let bytes = unsafe {
            let blob = &*credential;
            let bytes = if blob.CredentialBlob.is_null() || blob.CredentialBlobSize == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(blob.CredentialBlob, blob.CredentialBlobSize as usize)
                    .to_vec()
            };
            CredFree(credential as *const core::ffi::c_void);
            bytes
        };
        let value = String::from_utf8(bytes)
            .map_err(|_| AppError::Config("Antigravity 登录数据不是 UTF-8".into()))?;
        Ok((!value.is_empty()).then_some(value))
    }

    /// 和 go-keyring 一样整条覆盖：普通凭据、本机持久、用户名就是 account。
    pub fn write(service: &str, account: &str, value: &str) -> Result<(), AppError> {
        let blob = value.as_bytes();
        if blob.is_empty() || blob.len() > super::WINCRED_BLOB_LIMIT {
            return Err(AppError::InvalidInput(
                "Antigravity 登录数据的长度超出 Windows 凭据管理器的上限".into(),
            ));
        }
        let mut target = target_name(service, account);
        let mut user = wide(account);
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_ptr() as *mut u8,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: user.as_mut_ptr(),
            ..Default::default()
        };
        // SAFETY: 结构里的指针都指向本函数里存活的缓冲区；CredWriteW 只读不写它们。
        let ok = unsafe { CredWriteW(&credential, 0) };
        if ok == 0 {
            // SAFETY: 紧跟在失败的系统调用之后取错误码。
            let code = unsafe { GetLastError() };
            return Err(AppError::Config(format!(
                "写入 Antigravity 登录失败（Windows 错误码 {code}）"
            )));
        }
        Ok(())
    }

    pub fn delete(service: &str, account: &str) -> Result<(), AppError> {
        let target = target_name(service, account);
        // SAFETY: target 以 0 结尾、在调用期间存活；CredDeleteW 只读不写它。
        let ok = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            // SAFETY: 紧跟在失败的系统调用之后取错误码。
            let code = unsafe { GetLastError() };
            if code == ERROR_NOT_FOUND {
                return Ok(());
            }
            return Err(AppError::Config(format!(
                "清除 Antigravity 登录失败（Windows 错误码 {code}）"
            )));
        }
        Ok(())
    }
}

impl AgyLoginStore for SystemKeychain {
    fn read(&self) -> Result<Option<String>, AppError> {
        #[cfg(target_os = "macos")]
        {
            macos::read(self.service, self.account)
        }
        #[cfg(windows)]
        {
            wincred::read(self.service, self.account)
        }
        #[cfg(target_os = "linux")]
        {
            if let Some(file) = &self.wsl_token {
                return file.read();
            }
            linux::read(self.service, self.account, false)
        }
        #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
        {
            Err(unsupported_error())
        }
    }

    #[cfg(target_os = "linux")]
    fn read_for_switch(&self) -> Result<Option<String>, AppError> {
        if let Some(file) = &self.wsl_token {
            return file.read();
        }
        linux::read(self.service, self.account, true)
    }

    fn write(&self, value: &str) -> Result<(), AppError> {
        #[cfg(target_os = "macos")]
        {
            macos::write(self.service, self.account, value)
        }
        #[cfg(windows)]
        {
            wincred::write(self.service, self.account, value)
        }
        #[cfg(target_os = "linux")]
        {
            if let Some(file) = &self.wsl_token {
                return file.write(value);
            }
            linux::write(self.service, self.account, value)
        }
        #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
        {
            let _ = value;
            Err(unsupported_error())
        }
    }

    fn delete(&self) -> Result<(), AppError> {
        #[cfg(target_os = "macos")]
        {
            macos::delete(self.service, self.account)
        }
        #[cfg(windows)]
        {
            wincred::delete(self.service, self.account)
        }
        #[cfg(target_os = "linux")]
        {
            if let Some(file) = &self.wsl_token {
                return file.delete();
            }
            linux::delete(self.service, self.account)
        }
        #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
        {
            Err(unsupported_error())
        }
    }
}

pub fn unsupported_error() -> AppError {
    AppError::localized(
        "agy.account.unsupported_platform",
        "切换 Antigravity 账号目前只支持 macOS、Windows 和 Linux",
        "Switching Antigravity accounts is only supported on macOS, Windows, and Linux",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn round_trips_the_go_keyring_format() {
        let credential = json!({"token": {"access_token": "a", "refresh_token": "r"}, "auth_method": "consumer", "id_token": "i"});
        let raw = encode_base64(&credential).unwrap();
        assert!(raw.starts_with(GO_KEYRING_PREFIX));
        assert_eq!(decode(&raw).unwrap(), credential);
        let bare = encode_bare(&credential).unwrap();
        assert!(!bare.starts_with(GO_KEYRING_PREFIX));
        assert_eq!(decode(&bare).unwrap(), credential);
    }

    fn fake_id_token(email: &str, padding: usize) -> String {
        let claims = json!({"sub": "1", "email": email, "pad": "x".repeat(padding)});
        format!(
            "h.{}.s",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string())
        )
    }

    #[test]
    fn bare_format_drops_an_oversized_id_token_for_its_email() {
        let small = json!({"token": {"refresh_token": "r"}, "id_token": fake_id_token("a@example.com", 10)});
        assert_eq!(decode(&encode_bare(&small).unwrap()).unwrap(), small);

        let big = json!({"token": {"refresh_token": "r"}, "id_token": fake_id_token("a@example.com", 3000)});
        let slim = decode(&encode_bare(&big).unwrap()).unwrap();
        assert!(slim.get("id_token").is_none());
        assert_eq!(slim["id_token_email"], "a@example.com");
        assert_eq!(slim["token"]["refresh_token"], "r");

        let hopeless = json!({"token": {"refresh_token": "x".repeat(3000)}});
        assert!(encode_bare(&hopeless).is_err());
    }

    #[test]
    fn accepts_bare_json_and_rejects_garbage() {
        assert_eq!(decode(r#"{"token":{}}"#).unwrap(), json!({"token": {}}));
        assert!(decode("go-keyring-base64:!!!").is_err());
        assert!(decode("[1,2]").is_err());
        assert!(decode("not json").is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_writes_bare_json_without_the_windows_size_limit() {
        let credential = json!({"token": {"refresh_token": "x".repeat(3000)}});
        let encoded = encode(&credential).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&encoded).unwrap(), credential);
    }

    #[derive(Default)]
    struct StubKeychain {
        value: std::sync::Mutex<Option<String>>,
        unavailable: std::sync::Mutex<bool>,
        locked: std::sync::Mutex<bool>,
        write_fails: std::sync::Mutex<bool>,
    }

    impl AgyLoginStore for StubKeychain {
        fn read(&self) -> Result<Option<String>, AppError> {
            if *self.unavailable.lock().unwrap() {
                return Err(AppError::Config("keychain unavailable".into()));
            }
            if *self.locked.lock().unwrap() {
                return Err(AppError::Config("keychain locked".into()));
            }
            Ok(self.value.lock().unwrap().clone())
        }

        fn read_for_switch(&self) -> Result<Option<String>, AppError> {
            if *self.unavailable.lock().unwrap() {
                return Err(AppError::Config("keychain unavailable".into()));
            }
            Ok(self.value.lock().unwrap().clone())
        }

        fn write(&self, value: &str) -> Result<(), AppError> {
            if *self.unavailable.lock().unwrap() || *self.write_fails.lock().unwrap() {
                return Err(AppError::Config("keychain write failed".into()));
            }
            *self.value.lock().unwrap() = Some(value.to_string());
            Ok(())
        }

        fn delete(&self) -> Result<(), AppError> {
            if *self.unavailable.lock().unwrap() || *self.write_fails.lock().unwrap() {
                return Err(AppError::Config("keychain delete failed".into()));
            }
            *self.value.lock().unwrap() = None;
            Ok(())
        }
    }

    #[test]
    fn agy_login_does_not_fall_back_to_file_when_keychain_is_locked_or_writable_fails() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("jetski-standalone-oauth-token");
        let keychain = Arc::new(StubKeychain::default());
        let alice =
            json!({"token": {"refresh_token": "r-alice"}, "id_token_email": "alice@example.com"});
        let bob = json!({"token": {"refresh_token": "r-bob"}, "id_token_email": "bob@example.com"});

        *keychain.value.lock().unwrap() = Some(encode(&alice).unwrap());
        *keychain.locked.lock().unwrap() = true;
        *keychain.write_fails.lock().unwrap() = true;

        let login = AgyLogin::with_keychain(file.clone(), keychain.clone());
        assert!(login.write_credential(&bob).is_err());
        assert!(!file.exists());
        assert_eq!(
            decode(&keychain.value.lock().unwrap().clone().unwrap()).unwrap(),
            alice
        );
    }

    #[test]
    fn agy_login_reads_only_the_keychain_and_syncs_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("jetski-standalone-oauth-token");
        let keychain = Arc::new(StubKeychain::default());
        let login = AgyLogin::with_keychain(file.clone(), keychain.clone());

        let alice =
            json!({"token": {"refresh_token": "r-alice"}, "id_token_email": "alice@example.com"});
        let bob = json!({"token": {"refresh_token": "r-bob"}, "id_token_email": "bob@example.com"});

        // A leftover standalone file is never taken as agy's current sign-in (agy only reads
        // the keychain; `/logout` leaves the file behind).
        std::fs::write(&file, serde_json::to_vec(&alice).unwrap()).unwrap();
        assert!(login.read().unwrap().is_none());
        assert!(login.read_for_switch().unwrap().is_none());

        // Keychain takes precedence when populated.
        *keychain.value.lock().unwrap() = Some(encode(&bob).unwrap());
        assert_eq!(decode(&login.read().unwrap().unwrap()).unwrap(), bob);

        // Writing via keychain leaves file alone until sync_fallback is called after verification.
        login.write_credential(&alice).unwrap();
        assert_eq!(
            decode(&keychain.value.lock().unwrap().clone().unwrap()).unwrap(),
            alice
        );
        assert_eq!(
            decode(&std::fs::read_to_string(&file).unwrap()).unwrap(),
            alice
        );
        login.sync_fallback(&bob).unwrap();
        assert_eq!(
            decode(&std::fs::read_to_string(&file).unwrap()).unwrap(),
            bob
        );

        // sync_fallback does not create the standalone file if it did not exist.
        std::fs::remove_file(&file).unwrap();
        login.sync_fallback(&alice).unwrap();
        assert!(!file.exists());

        // delete() clears the keychain without removing an existing standalone fallback file.
        std::fs::write(&file, serde_json::to_vec(&bob).unwrap()).unwrap();
        assert!(login.read().unwrap().is_some());
        login.delete().unwrap();
        assert!(login.read().unwrap().is_none());
        assert_eq!(
            decode(&std::fs::read_to_string(&file).unwrap()).unwrap(),
            bob
        );

        // An unavailable keychain is reported as such, never papered over with the file.
        *keychain.unavailable.lock().unwrap() = true;
        std::fs::write(&file, serde_json::to_vec(&alice).unwrap()).unwrap();
        assert!(login.read().is_err());
        assert!(login.read_for_switch().is_err());
        assert!(login.write_credential(&bob).is_err());
        assert_eq!(
            decode(&std::fs::read_to_string(&file).unwrap()).unwrap(),
            alice
        );
    }

    #[test]
    fn clear_desktop_user_scope_in_removes_file_and_ignores_missing() {
        let dir = tempfile::tempdir().unwrap();
        let scope = dir.path().join(DESKTOP_CREDENTIAL_SCOPE_FILENAME);
        clear_desktop_user_scope_in(dir.path()).unwrap();
        std::fs::write(&scope, "scope-value").unwrap();
        assert!(scope.exists());
        clear_desktop_user_scope_in(dir.path()).unwrap();
        assert!(!scope.exists());
    }

    #[test]
    fn unified_flag_controls_slot_routing_and_bidirectional_switching() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(STANDALONE_TOKEN_FILENAME);
        let unified_file = dir.path().join(STANDALONE_UNIFIED_TOKEN_FILENAME);
        let flag = dir.path().join(UNIFIED_SESSION_FLAG_FILENAME);
        let legacy = Arc::new(StubKeychain::default());
        let unified = Arc::new(StubKeychain::default());
        let login = AgyLogin::with_keychains(file.clone(), legacy.clone(), unified.clone());

        let legacy_alice = json!({
            "token": {"refresh_token": "r-legacy-alice"},
            "auth_method": "consumer",
            "id_token_email": "alice@example.com"
        });
        let unified_bob = json!({
            "token": {"refresh_token": "r-unified-bob"},
            "auth_method": "consumer",
            "unified": true,
            "id_token_email": "bob@example.com"
        });
        let unified_carol = json!({
            "token": {"refresh_token": "r-unified-carol"},
            "auth_method": "consumer",
            "unified": true,
            "id_token_email": "carol@example.com"
        });

        // 1. 无 unified 标记文件时只读旧槽位，即便 unified 槽位有残留凭据也不误读。
        *legacy.value.lock().unwrap() = Some(encode(&legacy_alice).unwrap());
        *unified.value.lock().unwrap() = Some(encode(&unified_bob).unwrap());
        assert_eq!(
            decode(&login.read().unwrap().unwrap()).unwrap(),
            legacy_alice
        );

        // 2. 写入 unified 凭据时写 unified 槽位并创建标记文件（覆盖含先被登出删掉标记的场景）。
        login.write_credential(&unified_carol).unwrap();
        assert!(flag.exists());
        assert_eq!(
            decode(&unified.value.lock().unwrap().clone().unwrap()).unwrap(),
            unified_carol
        );
        assert_eq!(
            decode(&login.read().unwrap().unwrap()).unwrap(),
            unified_carol
        );
        assert_eq!(
            decode(&login.read_for_switch().unwrap().unwrap()).unwrap(),
            unified_carol
        );
        assert_eq!(
            decode(&legacy.value.lock().unwrap().clone().unwrap()).unwrap(),
            legacy_alice
        );

        // 3. 标记文件存在且 unified 槽位为空（如已登出）时，不回退读取旧槽位；
        //    delete() 仅清 unified 槽位而保留标记文件。
        login.delete().unwrap();
        assert!(unified.value.lock().unwrap().is_none());
        assert!(flag.exists());
        assert!(login.read().unwrap().is_none());
        assert_eq!(
            decode(&legacy.value.lock().unwrap().clone().unwrap()).unwrap(),
            legacy_alice
        );

        // 4. write(raw) 恢复 unified 凭据（即便标记被外部删掉也会补回标记）。
        std::fs::remove_file(&flag).unwrap();
        login.write(&encode(&unified_bob).unwrap()).unwrap();
        assert!(flag.exists());
        assert_eq!(
            decode(&login.read().unwrap().unwrap()).unwrap(),
            unified_bob
        );

        // 5. 从 unified 切回 legacy 凭据：写旧槽位、删除标记文件并清理 unified 槽位。
        login.write_credential(&legacy_alice).unwrap();
        assert!(!flag.exists());
        assert!(unified.value.lock().unwrap().is_none());
        assert_eq!(
            decode(&login.read().unwrap().unwrap()).unwrap(),
            legacy_alice
        );

        // 6. sync_fallback 按凭据类型分别同步已存在的回退文件，互不串扰。
        std::fs::write(&file, b"{}").unwrap();
        std::fs::write(&unified_file, b"{}").unwrap();
        login.sync_fallback(&unified_bob).unwrap();
        assert_eq!(
            decode(&std::fs::read_to_string(&unified_file).unwrap()).unwrap(),
            unified_bob
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{}");

        login.sync_fallback(&legacy_alice).unwrap();
        assert_eq!(
            decode(&std::fs::read_to_string(&file).unwrap()).unwrap(),
            legacy_alice
        );
        assert_eq!(
            decode(&std::fs::read_to_string(&unified_file).unwrap()).unwrap(),
            unified_bob
        );
    }

    #[test]
    fn write_unified_rolls_back_slot_when_flag_creation_fails() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(STANDALONE_TOKEN_FILENAME);
        let flag = dir.path().join(UNIFIED_SESSION_FLAG_FILENAME);

        let legacy = Arc::new(StubKeychain::default());
        let unified = Arc::new(StubKeychain::default());
        let login = AgyLogin::with_keychains(file, legacy, unified.clone());

        let unified_bob = json!({
            "token": {"refresh_token": "r-unified-bob"},
            "auth_method": "consumer",
            "unified": true,
            "id_token_email": "bob@example.com"
        });
        let encoded = encode(&unified_bob).unwrap();
        let err = login
            .write_unified_raw_with(&encoded, |_| Err(AppError::Config("disk full".into())))
            .unwrap_err();
        assert!(err.to_string().contains("disk full"));
        assert!(!flag.exists());
        assert!(
            unified.value.lock().unwrap().is_none(),
            "failed flag write must roll back unified keychain slot"
        );
    }
}
