//! agy 官方登录在系统钥匙串里的那一条：service `gemini`、account `antigravity`。
//!
//! agy 用 zalando/go-keyring 读写它；macOS 上 go-keyring 自己就是调 `/usr/bin/security`，
//! 条目的访问控制里信任的也是这个程序，所以这里同样经它读写，不会弹授权框（10-21 真机实测）。
//! macOS 上的值是 `go-keyring-base64:` 加 base64 的 JSON：
//! `{token{access_token,token_type,refresh_token,expiry,expires_in},auth_method,id_token}`。
//! Windows 上 go-keyring 存在「凭据管理器」里：普通凭据，目标名 `gemini:antigravity`，
//! 用户名 `antigravity`，值是裸 JSON 的 UTF-8 字节，最长 2560 字节（系统上限，go-keyring 也这么拦）。
//! Linux 用 D-Bus Secret Service，条目按 `service` 和 `username` 匹配，值是裸 JSON。
//! agy 1.5 起自己写入时不再带 `id_token`，改成 `id_token_email`（可能带 `writer_id`，1.5.2 有、1.5.3 已去掉），
//! 认账号的办法见 `AgyAccountManager::read_live`。旧格式 agy 1.5 照样能读（切过去的号 agy
//! 续期后会改写成新格式），这里不转换，原样读写。
//!
//! 只做切换要用的事：读出整条、整条写入，以及「添加账号」时临时删除条目（取消时写回）。
//! 不碰 `~/.gemini` 下的 Gemini CLI 文件（`oauth_creds.json` 那些是 Gemini CLI 的登录，agy 1.4.3 切号只看钥匙串）。
//! 读只认系统钥匙串里的整条凭据（agy CLI 也只认它）：钥匙串为空就是没登录，不读别处。
//! Desktop standalone language server 使用的 `~/.gemini/jetski-standalone-oauth-token`
//! 只在已经存在时、切号核验成功后跟着同步，从不当成 agy 的当前登录。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::Value;

use crate::error::AppError;

#[cfg(target_os = "linux")]
mod linux;

const GO_KEYRING_PREFIX: &str = "go-keyring-base64:";
pub const STANDALONE_TOKEN_FILENAME: &str = "jetski-standalone-oauth-token";
pub const UNIFIED_SESSION_FLAG_FILENAME: &str = "antigravity-unified-session";
pub const DESKTOP_CREDENTIAL_SCOPE_FILENAME: &str = "credential-user-scope";

/// 判断凭据是否属于 Antigravity Unified Google Session（`gemini:antigravity-unified`）。
pub fn is_unified_credential(credential: &Value) -> bool {
    credential.get("unified").and_then(Value::as_bool) == Some(true)
}

fn unified_reauth_required_error() -> AppError {
    AppError::localized(
        "agy.account.unified_reauth_required",
        "Antigravity 已启用统一登录（Unified Session），该账号保存的是旧版凭据。请在授权中心重新添加此账号后再切换。",
        "Antigravity is using Unified Google Session, and this account was saved with a legacy credential. Add this account again in Auth Center before switching.",
    )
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
    /// 写入前检查凭据是否与当前存储模式兼容（例如 Unified Session 下拒绝写入旧版凭据）。
    fn check_writable(&self, _credential: &Value) -> Result<(), AppError> {
        Ok(())
    }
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

/// Antigravity 原生登录存储：读写系统钥匙串（支持 Unified Google Session
/// `gemini:antigravity-unified` 与旧版 `gemini:antigravity`）；已存在的
/// `~/.gemini/jetski-standalone-oauth-token`（Desktop standalone language server 的凭据文件）
/// 只在写入核验成功后同步，不参与读取。
pub(crate) struct AgyLogin {
    legacy: Arc<dyn AgyLoginStore>,
    unified: Arc<dyn AgyLoginStore>,
    /// 显式指定的 unified 会话标记文件路径（测试隔离用）；`None` 时动态解析
    /// `<agy_root_dir>/antigravity-unified-session`。
    unified_flag: Option<PathBuf>,
    file: PathBuf,
}

impl AgyLogin {
    pub(crate) fn new(file: PathBuf) -> Self {
        Self {
            legacy: Arc::new(SystemKeychain::agy()),
            unified: Arc::new(SystemKeychain::agy_unified()),
            unified_flag: None,
            file,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_keychain(file: PathBuf, keychain: Arc<dyn AgyLoginStore>) -> Self {
        let unified_flag = file.with_file_name(UNIFIED_SESSION_FLAG_FILENAME);
        Self {
            legacy: keychain,
            unified: Arc::new(EmptyKeychain),
            unified_flag: Some(unified_flag),
            file,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_keychains(
        file: PathBuf,
        unified_flag: PathBuf,
        legacy: Arc<dyn AgyLoginStore>,
        unified: Arc<dyn AgyLoginStore>,
    ) -> Self {
        Self {
            legacy,
            unified,
            unified_flag: Some(unified_flag),
            file,
        }
    }

    fn unified_flag_path(&self) -> PathBuf {
        self.unified_flag.clone().unwrap_or_else(|| {
            crate::agy_config::agy_root_dir().join(UNIFIED_SESSION_FLAG_FILENAME)
        })
    }

    fn has_unified_flag(&self) -> bool {
        std::fs::symlink_metadata(self.unified_flag_path()).is_ok()
    }

    fn is_active_raw(raw: &str) -> bool {
        !decode(raw)
            .ok()
            .as_ref()
            .is_some_and(super::is_logged_out_metadata)
    }

    fn is_unified_active(&self) -> Result<bool, AppError> {
        if self.has_unified_flag() {
            return Ok(true);
        }
        Ok(self
            .unified
            .read()?
            .is_some_and(|raw| Self::is_active_raw(&raw)))
    }

    fn read_inner(&self, allow_unlock: bool) -> Result<Option<String>, AppError> {
        let unified_raw = if allow_unlock {
            self.unified.read_for_switch()?
        } else {
            self.unified.read()?
        };
        if self.has_unified_flag() {
            return Ok(unified_raw);
        }
        if let Some(raw) = unified_raw {
            if Self::is_active_raw(&raw) {
                return Ok(Some(raw));
            }
        }
        if allow_unlock {
            self.legacy.read_for_switch()
        } else {
            self.legacy.read()
        }
    }
}

/// 读取本机当前生效的 Antigravity 钥匙串条目（Unified Session 激活时读
/// `gemini:antigravity-unified`，否则回退到 `gemini:antigravity`）。
pub(crate) fn read_active_keychain() -> Result<Option<String>, AppError> {
    let fallback = crate::agy_config::agy_root_dir().join(STANDALONE_TOKEN_FILENAME);
    AgyLogin::new(fallback).read()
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
        let target_unified = decode(value)
            .ok()
            .as_ref()
            .is_some_and(is_unified_credential)
            || self.is_unified_active()?;
        if target_unified {
            self.unified.write(value)
        } else {
            self.legacy.write(value)
        }
    }

    fn delete(&self) -> Result<(), AppError> {
        if self.is_unified_active()? {
            self.unified.delete()
        } else {
            self.legacy.delete()
        }
    }

    fn check_writable(&self, credential: &Value) -> Result<(), AppError> {
        if !is_unified_credential(credential) && self.is_unified_active()? {
            return Err(unified_reauth_required_error());
        }
        Ok(())
    }

    fn write_credential(&self, credential: &Value) -> Result<(), AppError> {
        self.check_writable(credential)?;
        // agy CLI 只读钥匙串：写入失败必须报错，回退文件在核验成功后才同步。
        let encoded = encode(credential)?;
        if is_unified_credential(credential) {
            self.unified.write(&encoded)
        } else {
            self.legacy.write(&encoded)
        }
    }

    fn sync_fallback(&self, credential: &Value) -> Result<(), AppError> {
        let sync = || {
            // 不把权限错误当成「文件不存在」；已有的失效软链接也交给原子写入修复。
            match std::fs::symlink_metadata(&self.file) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(AppError::io(&self.file, error)),
            }
            crate::config::atomic_write_private(&self.file, &encode_fallback_file(credential)?)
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

/// 清理本机 Antigravity Desktop 的 `credential-user-scope` 缓存文件。
#[allow(dead_code)]
pub fn clear_desktop_user_scope() -> Result<(), AppError> {
    if let Some(dir) = default_desktop_user_data_dir() {
        clear_desktop_user_scope_in(&dir)?;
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
}

impl SystemKeychain {
    /// agy 旧版 standalone 那一条（`gemini:antigravity`）。
    pub fn agy() -> Self {
        Self {
            service: "gemini",
            account: "antigravity",
        }
    }

    /// agy / Desktop 新版 Unified Google Session 那一条（`gemini:antigravity-unified`）。
    pub fn agy_unified() -> Self {
        Self {
            service: "gemini",
            account: "antigravity-unified",
        }
    }

    /// 真机测试用的另一条，别动 agy 那条。
    #[cfg(all(test, any(target_os = "macos", windows)))]
    pub fn named(service: &'static str, account: &'static str) -> Self {
        Self { service, account }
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
            linux::read(self.service, self.account, false)
        }
        #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
        {
            Err(unsupported_error())
        }
    }

    #[cfg(target_os = "linux")]
    fn read_for_switch(&self) -> Result<Option<String>, AppError> {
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
    fn unified_keychain_takes_precedence_and_flag_suppresses_stale_legacy() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(STANDALONE_TOKEN_FILENAME);
        let flag = dir.path().join(UNIFIED_SESSION_FLAG_FILENAME);
        let legacy = Arc::new(StubKeychain::default());
        let unified = Arc::new(StubKeychain::default());
        let login = AgyLogin::with_keychains(file, flag.clone(), legacy.clone(), unified.clone());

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
        let logged_out = json!({"auth_method": "consumer"});

        // 1. 无 unified 标记且 unified 钥匙串为空时，读写旧条目。
        *legacy.value.lock().unwrap() = Some(encode(&legacy_alice).unwrap());
        assert_eq!(
            decode(&login.read().unwrap().unwrap()).unwrap(),
            legacy_alice
        );
        login.check_writable(&legacy_alice).unwrap();

        // 2. 无 unified 标记、unified 条目仅为登出元信息时，仍回退到旧条目。
        *unified.value.lock().unwrap() = Some(encode(&logged_out).unwrap());
        assert_eq!(
            decode(&login.read().unwrap().unwrap()).unwrap(),
            legacy_alice
        );

        // 3. 即使没有 CLI 标记文件（例如 Antigravity Desktop 直接写 unified 条目），
        //    存在有效 unified 凭据时优先读 unified。
        *unified.value.lock().unwrap() = Some(encode(&unified_bob).unwrap());
        assert_eq!(
            decode(&login.read().unwrap().unwrap()).unwrap(),
            unified_bob
        );
        assert_eq!(
            decode(&login.read_for_switch().unwrap().unwrap()).unwrap(),
            unified_bob
        );

        // 4. Unified 激活时，写入 unified 凭据只更新 unified 槽位，不碰旧槽位；
        //    尝试写入旧版非 unified 凭据会直接报错。
        login.write_credential(&unified_carol).unwrap();
        assert_eq!(
            decode(&unified.value.lock().unwrap().clone().unwrap()).unwrap(),
            unified_carol
        );
        assert_eq!(
            decode(&legacy.value.lock().unwrap().clone().unwrap()).unwrap(),
            legacy_alice
        );
        let err = login.write_credential(&legacy_alice).unwrap_err();
        assert!(matches!(
            err,
            AppError::Localized { key, .. } if key == "agy.account.unified_reauth_required"
        ));
        assert_eq!(
            decode(&unified.value.lock().unwrap().clone().unwrap()).unwrap(),
            unified_carol
        );

        // 5. 存在 antigravity-unified-session 标记文件时，即使 unified 钥匙串为空（已登出），
        //    也不回退读取残留的旧条目；delete() 只清 unified 槽位。
        std::fs::write(&flag, b"").unwrap();
        login.delete().unwrap();
        assert!(unified.value.lock().unwrap().is_none());
        assert_eq!(
            decode(&legacy.value.lock().unwrap().clone().unwrap()).unwrap(),
            legacy_alice
        );
        assert!(login.read().unwrap().is_none());
        assert!(login.check_writable(&legacy_alice).is_err());

        // 6. write() 恢复 raw 凭据时按 unified 状态写回 unified 槽位。
        let encoded_bob = encode(&unified_bob).unwrap();
        login.write(&encoded_bob).unwrap();
        assert_eq!(
            decode(&unified.value.lock().unwrap().clone().unwrap()).unwrap(),
            unified_bob
        );
    }
}
