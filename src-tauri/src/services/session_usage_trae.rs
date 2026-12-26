//! 从 Trae / Trae CN 的本地会话库导入用量。
//!
//! 和 WorkBuddy（`<data dir>/projects/**/*.jsonl`）、OpenCode（`opencode.db`）一样，
//! 这里不经过本地代理：读 Trae 客户端自己保存的对话记录，交给
//! [`crate::services::session_usage`] 的统一扫描管线入库（启动定时、手动同步都覆盖）。
//!
//! Trae（VS Code 内核）把每轮对话记在
//! `<数据目录>/ModularData/ai-agent/database.db`（Windows 下是
//! `%APPDATA%\Trae CN\...` 与 `%APPDATA%\Trae\...`），库用 SQLCipher 4 加密：
//! 4096 字节一页，前 16 字节是 salt，页尾 80 字节保留区（16 字节 IV + 64 字节
//! HMAC-SHA512），页面用 AES-256-CBC（无 padding）加密；HMAC 密钥是
//! `PBKDF2-HMAC-SHA512(原始密钥, salt 逐字节 XOR 0x3a, 2 轮, 32 字节)`。
//!
//! 原始密钥由 Trae 进程从服务端取回后放在内存里（不落盘）。所以流程是：
//! 1. 找到 Trae / Trae CN 的运行中进程，读可读内存区里的十六进制 64 位候选密钥，
//!    用第一页 HMAC 验证（只支持 Windows）；
//! 2. 用 DPAPI 加密缓存验证通过的密钥（按用户、按版本各一份），下次 Trae 没开也能同步；
//! 3. 把整库逐页解密到临时副本（不碰原库），只读打开，读
//!    `chat_turn.context` JSON 的 `token_usage`；
//! 4. 去重后写进 `proxy_request_logs`（`app_type = "trae"`、`provider_id = "_trae_session"`、
//!    `data_source = "trae_session"`），和会话日志导入的行同一套统计与费用口径。
//!
//! 口径说明：
//! - 一次 `chat_turn` 算一次请求，`request_id = "trae:<cn|intl>:<turn_id>"`，重读不会重复；
//! - `prompt_tokens` 含缓存读写（`total_tokens = prompt_tokens + completion_tokens`），
//!   入库时把缓存部分扣掉，按「新输入」口径存（`input_token_semantics = FRESH`）；
//! - 模型名取 `context.persist_user_message_context.model_info.config_name`，缺失时依次
//!   回退同级的 `model_name` 等字段；
//! - `created_at` 兼容秒与毫秒，统一存秒；
//! - 只统计 `context.token_usage`，不与 `server_history_info` 相加；
//! - 只解密主库，未合并 `database.db-wal`：Trae 还没 checkpoint 的最新几轮要等它写回
//!   主库后才会出现（游标按主库 mtime + 大小判断是否要重读）。
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::proxy::usage::parser::TokenUsage;
use crate::services::{
    session_usage::{
        cost_columns, metadata_modified_nanos, update_sync_state_on_conn, SessionSyncResult,
        SyncCursors,
    },
    sql_helpers::INPUT_TOKEN_SEMANTICS_FRESH,
    usage_stats::find_model_pricing,
};
use rust_decimal::Decimal;
use serde_json::Value;
use std::{
    fs,
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

const PAGE_SIZE: usize = 4096;
const SALT_SIZE: usize = 16;
const IV_SIZE: usize = 16;
const RESERVE_SIZE: usize = 80;
const HMAC_SIZE: usize = 64;
const KEY_SIZE: usize = 32;
const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";

const DATA_SOURCE: &str = "trae_session";
const PROVIDER_ID: &str = "_trae_session";
/// 游标键前缀。改了「哪些记录算请求」时递增，让已扫过的库重读；已入库的请求由
/// `session_usage_dedup` 的回执挡住。
const CURSOR_PREFIX: &str = "trae:v1:";

/// Trae 的两个版本各有一个数据目录；`request_id` 和密钥缓存都按版本分开。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TraeEdition {
    Cn,
    Intl,
}

impl TraeEdition {
    const ALL: [Self; 2] = [Self::Cn, Self::Intl];

    const fn id(self) -> &'static str {
        match self {
            Self::Cn => "cn",
            Self::Intl => "intl",
        }
    }

    const fn folder_name(self) -> &'static str {
        match self {
            Self::Cn => "Trae CN",
            Self::Intl => "Trae",
        }
    }

    /// 客户端数据目录下的 `ModularData/ai-agent/database.db`。
    fn database_path(self) -> Option<PathBuf> {
        let root = app_data_root()?;
        Some(
            root.join(self.folder_name())
                .join("ModularData")
                .join("ai-agent")
                .join("database.db"),
        )
    }
}

/// Electron 客户端的用户数据根目录：Windows / macOS 是 data_dir，Linux 是 config_dir。
fn app_data_root() -> Option<PathBuf> {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        dirs::data_dir()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        dirs::config_dir()
    }
}

pub(crate) fn sync_trae_usage(
    db: &Database,
    cursors: &SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let mut result = SessionSyncResult::default();
    for edition in TraeEdition::ALL {
        let Some(path) = edition.database_path() else {
            continue;
        };
        if !path.is_file() {
            continue;
        }
        match sync_database(db, &path, edition, cursors) {
            Ok(part) => result.merge(part),
            Err(error) => result
                .errors
                .push(format!("Trae ({}) session: {error}", edition.id())),
        }
    }
    Ok(result)
}

fn cursor_key(path: &Path) -> String {
    format!("{CURSOR_PREFIX}{}", path.to_string_lossy())
}

fn sync_database(
    db: &Database,
    path: &Path,
    edition: TraeEdition,
    cursors: &SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    let meta = fs::metadata(path).map_err(|error| AppError::io(path, error))?;
    let modified = metadata_modified_nanos(&meta);
    let size = meta.len() as i64;
    let key = cursor_key(path);
    if let Some(cursor) = cursors.get(&key) {
        if cursor.last_modified == modified && cursor.last_line_offset == size {
            return Ok(SessionSyncResult::default());
        }
    }

    let header = read_first_page(path)?;
    if header.starts_with(SQLITE_HEADER) {
        // 明文 SQLite（未加密的旧版 / 测试库）：直接只读打开，不复制。
        let entries = read_entries(path)?;
        return write_entries(db, edition, &key, modified, size, entries);
    }
    let Some(enc_key) = resolve_encryption_key(edition, &header) else {
        // Trae 没在运行且没有有效缓存（或非 Windows）：这次拿不到密钥，保持游标不动，
        // 等下次同步再试，不当作错误上报。
        return Ok(SessionSyncResult::default());
    };
    import_encrypted_database(db, edition, path, &header, &enc_key, &key, modified, size)
}

fn import_encrypted_database(
    db: &Database,
    edition: TraeEdition,
    path: &Path,
    page1: &[u8; PAGE_SIZE],
    enc_key: &[u8; KEY_SIZE],
    key: &str,
    modified: i64,
    size: i64,
) -> Result<SessionSyncResult, AppError> {
    if size <= 0 || size as usize % PAGE_SIZE != 0 {
        return Err(AppError::Message(format!(
            "Trae 会话数据库大小未按页对齐（{size} 字节）"
        )));
    }
    let copy = decrypt_database(path, page1, enc_key, size as usize)?;
    let entries = read_entries(&copy)?;
    write_entries(db, edition, key, modified, size, entries)
}

fn read_first_page(path: &Path) -> Result<[u8; PAGE_SIZE], AppError> {
    let mut file = fs::File::open(path).map_err(|error| AppError::io(path, error))?;
    let mut page = [0u8; PAGE_SIZE];
    file.read_exact(&mut page)
        .map_err(|error| AppError::io(path, error))?;
    Ok(page)
}

// ---------------------------------------------------------------------------
// SQLCipher 4 页面解密
// ---------------------------------------------------------------------------

/// 解一整库到临时副本，返回只读查询用的临时路径（离开作用域自动删除）。
fn decrypt_database(
    path: &Path,
    page1: &[u8; PAGE_SIZE],
    enc_key: &[u8; KEY_SIZE],
    total_size: usize,
) -> Result<tempfile::TempPath, AppError> {
    if !verify_page1(page1, enc_key) {
        return Err(AppError::Message(
            "Trae 会话数据库校验失败（密钥或加密格式不匹配）".into(),
        ));
    }
    let temp = tempfile::Builder::new()
        .prefix("ccswitch-trae-")
        .suffix(".db")
        .tempfile()
        .map_err(|error| AppError::Message(format!("创建 Trae 解密临时文件失败: {error}")))?;

    let source = fs::File::open(path).map_err(|error| AppError::io(path, error))?;
    let mut reader = BufReader::with_capacity(1 << 20, source);
    let mut writer = BufWriter::with_capacity(1 << 20, temp.as_file());
    let pages = total_size / PAGE_SIZE;
    let mut page = [0u8; PAGE_SIZE];
    for index in 0..pages {
        reader
            .read_exact(&mut page)
            .map_err(|error| AppError::io(path, error))?;
        let pgno = (index + 1) as u64;
        decrypt_page_in_place(&mut page, enc_key, pgno);
        if pgno == 1 && !page.starts_with(SQLITE_HEADER) {
            return Err(AppError::Message(
                "Trae 会话数据库解密结果不是有效的 SQLite 数据".into(),
            ));
        }
        writer
            .write_all(&page)
            .map_err(|error| AppError::Message(format!("写入 Trae 解密副本失败: {error}")))?;
    }
    writer
        .flush()
        .map_err(|error| AppError::Message(format!("写入 Trae 解密副本失败: {error}")))?;
    drop(writer);
    drop(reader);
    Ok(temp.into_temp_path())
}

fn decrypt_page_in_place(page: &mut [u8; PAGE_SIZE], enc_key: &[u8; KEY_SIZE], pgno: u64) {
    use aes::cipher::{generic_array::GenericArray, BlockDecryptMut, KeyIvInit};

    let iv_offset = PAGE_SIZE - RESERVE_SIZE;
    let mut iv = [0u8; IV_SIZE];
    iv.copy_from_slice(&page[iv_offset..iv_offset + IV_SIZE]);
    let (start, end) = if pgno == 1 {
        (SALT_SIZE, PAGE_SIZE - RESERVE_SIZE)
    } else {
        (0, PAGE_SIZE - RESERVE_SIZE)
    };
    let mut decryptor = cbc::Decryptor::<aes::Aes256>::new(
        GenericArray::from_slice(enc_key),
        GenericArray::from_slice(&iv),
    );
    for block in page[start..end].chunks_exact_mut(16) {
        decryptor.decrypt_block_mut(GenericArray::from_mut_slice(block));
    }
    if pgno == 1 {
        page[..SALT_SIZE].copy_from_slice(SQLITE_HEADER);
    }
    page[PAGE_SIZE - RESERVE_SIZE..].fill(0);
}

/// SQLCipher 4 的页 HMAC 密钥：PBKDF2-HMAC-SHA512(enc_key, salt^0x3a, 2 轮, 32 字节)。
fn derive_mac_key(enc_key: &[u8; KEY_SIZE], salt: &[u8; SALT_SIZE]) -> [u8; KEY_SIZE] {
    let mac_salt: [u8; SALT_SIZE] = std::array::from_fn(|i| salt[i] ^ 0x3a);
    let derived = pbkdf2_hmac_sha512(enc_key, &mac_salt, 2, KEY_SIZE);
    let mut out = [0u8; KEY_SIZE];
    out.copy_from_slice(&derived);
    out
}

fn pbkdf2_hmac_sha512(password: &[u8], salt: &[u8], iterations: u32, dklen: usize) -> Vec<u8> {
    use hmac::{Hmac, Mac};
    type HmacSha512 = Hmac<sha2::Sha512>;

    let mut output = Vec::with_capacity(dklen);
    let mut block_index = 1u32;
    while output.len() < dklen {
        let mut mac = HmacSha512::new_from_slice(password).expect("HMAC accepts any key size");
        mac.update(salt);
        mac.update(&block_index.to_be_bytes());
        let mut u = mac.finalize().into_bytes();
        let mut t = u;
        for _ in 1..iterations {
            let mut mac = HmacSha512::new_from_slice(password).expect("HMAC accepts any key size");
            mac.update(&u);
            u = mac.finalize().into_bytes();
            for (left, right) in t.iter_mut().zip(u.iter()) {
                *left ^= right;
            }
        }
        let take = (dklen - output.len()).min(t.len());
        output.extend_from_slice(&t[..take]);
        block_index += 1;
    }
    output
}

/// 校验第一页 HMAC：覆盖 `page[16..4032] + uint32_le(1)`，与 `page[4032..4096]` 比较。
fn verify_page1(page1: &[u8; PAGE_SIZE], enc_key: &[u8; KEY_SIZE]) -> bool {
    use hmac::{Hmac, Mac};
    type HmacSha512 = Hmac<sha2::Sha512>;

    let mut salt = [0u8; SALT_SIZE];
    salt.copy_from_slice(&page1[..SALT_SIZE]);
    let mac_key = derive_mac_key(enc_key, &salt);
    let Ok(mut mac) = HmacSha512::new_from_slice(&mac_key) else {
        return false;
    };
    mac.update(&page1[SALT_SIZE..PAGE_SIZE - RESERVE_SIZE + IV_SIZE]);
    mac.update(&1u32.to_le_bytes());
    mac.verify_slice(&page1[PAGE_SIZE - HMAC_SIZE..]).is_ok()
}

// ---------------------------------------------------------------------------
// 密钥获取：内存缓存 → DPAPI 缓存 → 扫描 Trae 进程内存
// ---------------------------------------------------------------------------

static KEY_CACHE: OnceLock<Mutex<std::collections::HashMap<[u8; SALT_SIZE], [u8; KEY_SIZE]>>> =
    OnceLock::new();

fn memory_cache() -> &'static Mutex<std::collections::HashMap<[u8; SALT_SIZE], [u8; KEY_SIZE]>> {
    KEY_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn memory_cached_key(salt: &[u8; SALT_SIZE], page1: &[u8; PAGE_SIZE]) -> Option<[u8; KEY_SIZE]> {
    let key = *memory_cache().lock().ok()?.get(salt)?;
    if verify_page1(page1, &key) {
        return Some(key);
    }
    // salt 相同但验证失败：库被重建过，丢掉旧密钥。
    if let Ok(mut cache) = memory_cache().lock() {
        cache.remove(salt);
    }
    None
}

fn remember_key(salt: &[u8; SALT_SIZE], key: &[u8; KEY_SIZE]) {
    if let Ok(mut cache) = memory_cache().lock() {
        cache.insert(*salt, *key);
    }
}

fn resolve_encryption_key(edition: TraeEdition, page1: &[u8; PAGE_SIZE]) -> Option<[u8; KEY_SIZE]> {
    let salt: [u8; SALT_SIZE] = page1[..SALT_SIZE].try_into().ok()?;
    if let Some(key) = memory_cached_key(&salt, page1) {
        return Some(key);
    }
    if let Some(key) = cached_key_from_disk(edition, &salt, page1) {
        remember_key(&salt, &key);
        return Some(key);
    }
    #[cfg(windows)]
    if let Some(key) = scan_key_throttled(page1, &salt) {
        remember_key(&salt, &key);
        store_cached_key(edition, &salt, &key);
        return Some(key);
    }
    #[cfg(not(windows))]
    let _ = edition;
    None
}

fn key_cache_path(edition: TraeEdition) -> PathBuf {
    crate::config::get_app_config_dir().join(format!("trae_usage_key_{}.bin", edition.id()))
}

#[cfg(windows)]
fn cached_key_from_disk(
    edition: TraeEdition,
    salt: &[u8; SALT_SIZE],
    page1: &[u8; PAGE_SIZE],
) -> Option<[u8; KEY_SIZE]> {
    let blob = fs::read(key_cache_path(edition)).ok()?;
    let plain = dpapi::unprotect(&blob)?;
    if plain.len() != SALT_SIZE + KEY_SIZE || plain[..SALT_SIZE] != salt[..] {
        return None;
    }
    let key: [u8; KEY_SIZE] = plain[SALT_SIZE..].try_into().ok()?;
    verify_page1(page1, &key).then_some(key)
}

#[cfg(not(windows))]
fn cached_key_from_disk(
    _edition: TraeEdition,
    _salt: &[u8; SALT_SIZE],
    _page1: &[u8; PAGE_SIZE],
) -> Option<[u8; KEY_SIZE]> {
    None
}

#[cfg(windows)]
fn store_cached_key(edition: TraeEdition, salt: &[u8; SALT_SIZE], key: &[u8; KEY_SIZE]) {
    let mut plain = Vec::with_capacity(SALT_SIZE + KEY_SIZE);
    plain.extend_from_slice(salt);
    plain.extend_from_slice(key);
    let Some(blob) = dpapi::protect(&plain) else {
        return;
    };
    let path = key_cache_path(edition);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = crate::config::atomic_write_private(&path, &blob);
}

#[cfg(not(windows))]
fn store_cached_key(_edition: TraeEdition, _salt: &[u8; SALT_SIZE], _key: &[u8; KEY_SIZE]) {}

/// 进程内存扫描代价高：没找到密钥时 10 分钟内不再重扫（下次同步直接跳过）。
#[cfg(windows)]
fn scan_key_throttled(page1: &[u8; PAGE_SIZE], salt: &[u8; SALT_SIZE]) -> Option<[u8; KEY_SIZE]> {
    static LAST_FAILURE: OnceLock<Mutex<Option<std::time::Instant>>> = OnceLock::new();
    let throttle = LAST_FAILURE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = throttle.lock() {
        if guard
            .as_ref()
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(600))
        {
            return None;
        }
    }
    match windows_key::scan_process_memory(page1, salt) {
        Some(key) => Some(key),
        None => {
            if let Ok(mut guard) = throttle.lock() {
                *guard = Some(std::time::Instant::now());
            }
            None
        }
    }
}

#[cfg(windows)]
mod dpapi {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    pub(super) fn protect(plain: &[u8]) -> Option<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: plain.len() as u32,
            pbData: plain.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = unsafe {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            return None;
        }
        let blob =
            unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
        unsafe { LocalFree(output.pbData as *mut core::ffi::c_void) };
        Some(blob)
    }

    pub(super) fn unprotect(blob: &[u8]) -> Option<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: blob.len() as u32,
            pbData: blob.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            return None;
        }
        let plain =
            unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
        unsafe { LocalFree(output.pbData as *mut core::ffi::c_void) };
        Some(plain)
    }
}

#[cfg(windows)]
mod windows_key {
    use super::{verify_page1, KEY_SIZE, PAGE_SIZE, SALT_SIZE};
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Memory::{
        VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_EXECUTE_READ,
        PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_NOACCESS, PAGE_READONLY,
        PAGE_READWRITE, PAGE_WRITECOPY,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
    };

    const READ_CHUNK: usize = 4 * 1024 * 1024;
    const MAX_REGION_SIZE: usize = 512 * 1024 * 1024;
    const MAX_VERIFY_ATTEMPTS: usize = 20_000;
    const MIN_HEX_RUN: usize = 64;

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    fn open_process(pid: u32) -> Option<OwnedHandle> {
        let handle = unsafe { OpenProcess(PROCESS_VM_READ | PROCESS_QUERY_INFORMATION, 0, pid) };
        (!handle.is_null()).then_some(OwnedHandle(handle))
    }

    /// 枚举进程名以 `Trae` 开头的进程（Trae.exe / Trae CN.exe / Trae SOLO 等）。
    fn trae_process_ids() -> Vec<u32> {
        let mut pids = Vec::new();
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return pids;
            }
            let _guard = OwnedHandle(snapshot);
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snapshot, &mut entry) == 0 {
                return pids;
            }
            loop {
                let name_end = entry
                    .szExeFile
                    .iter()
                    .position(|&unit| unit == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..name_end]).to_lowercase();
                if entry.th32ProcessID != 0
                    && entry.th32ProcessID != std::process::id()
                    && name.starts_with("trae")
                    && name.ends_with(".exe")
                {
                    pids.push(entry.th32ProcessID);
                }
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        pids
    }

    fn readable(protect: u32) -> bool {
        if protect & (PAGE_GUARD | PAGE_NOACCESS) != 0 {
            return false;
        }
        matches!(
            protect & 0xff,
            PAGE_READONLY
                | PAGE_READWRITE
                | PAGE_WRITECOPY
                | PAGE_EXECUTE_READ
                | PAGE_EXECUTE_READWRITE
                | PAGE_EXECUTE_WRITECOPY
        )
    }

    pub(super) fn scan_process_memory(
        page1: &[u8; PAGE_SIZE],
        salt: &[u8; SALT_SIZE],
    ) -> Option<[u8; KEY_SIZE]> {
        for pid in trae_process_ids() {
            let Some(handle) = open_process(pid) else {
                continue;
            };
            if let Some(key) = scan_process(&handle, page1, salt) {
                return Some(key);
            }
        }
        None
    }

    fn scan_process(
        handle: &OwnedHandle,
        page1: &[u8; PAGE_SIZE],
        salt: &[u8; SALT_SIZE],
    ) -> Option<[u8; KEY_SIZE]> {
        let mut buffer = vec![0u8; READ_CHUNK];
        let mut address: usize = 0;
        while address < 0x0000_7FFF_FFFF_FFFF {
            let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            let queried = unsafe {
                VirtualQueryEx(
                    handle.0,
                    address as *const c_void,
                    &mut info,
                    std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            };
            if queried == 0 {
                break;
            }
            let base = info.BaseAddress as usize;
            let size = info.RegionSize;
            if info.State == MEM_COMMIT
                && readable(info.Protect)
                && size > 0
                && size <= MAX_REGION_SIZE
            {
                let mut scanner = HexRunScanner::new(page1, salt);
                let end = base.saturating_add(size);
                let mut cursor = base;
                while cursor < end {
                    let want = (end - cursor).min(buffer.len());
                    let mut read = 0usize;
                    let ok = unsafe {
                        ReadProcessMemory(
                            handle.0,
                            cursor as *const c_void,
                            buffer.as_mut_ptr() as *mut c_void,
                            want,
                            &mut read,
                        )
                    };
                    if ok != 0 && read > 0 {
                        if let Some(key) = scanner.feed(&buffer[..read]) {
                            return Some(key);
                        }
                        cursor += read;
                    } else if read > 0 {
                        if let Some(key) = scanner.feed(&buffer[..read]) {
                            return Some(key);
                        }
                        cursor += read;
                    } else {
                        // 这一页读不了（跨到不可读页），跳过一页继续。
                        cursor += 64 * 1024;
                    }
                }
            }
            let next = base.saturating_add(size);
            if next <= address {
                break;
            }
            address = next;
        }
        None
    }

    /// 在内存字节流里找连续的十六进制串（64 位密钥 / 96 位 key+salt 原文），
    /// 逐段验证 HMAC。支持跨读取块拼接。
    struct HexRunScanner<'a> {
        page1: &'a [u8; PAGE_SIZE],
        salt_hex: [u8; SALT_SIZE * 2],
        run: Vec<u8>,
        attempts: usize,
    }

    impl<'a> HexRunScanner<'a> {
        fn new(page1: &'a [u8; PAGE_SIZE], salt: &[u8; SALT_SIZE]) -> Self {
            let mut salt_hex = [0u8; SALT_SIZE * 2];
            const DIGITS: &[u8; 16] = b"0123456789abcdef";
            for (index, byte) in salt.iter().enumerate() {
                salt_hex[index * 2] = DIGITS[(byte >> 4) as usize];
                salt_hex[index * 2 + 1] = DIGITS[(byte & 0x0f) as usize];
            }
            Self {
                page1,
                salt_hex,
                run: Vec::with_capacity(128),
                attempts: 0,
            }
        }

        fn feed(&mut self, data: &[u8]) -> Option<[u8; KEY_SIZE]> {
            let mut index = 0;
            while index < data.len() {
                if !data[index].is_ascii_hexdigit() {
                    if let Some(key) = self.finish_run() {
                        return Some(key);
                    }
                    index += 1;
                    continue;
                }
                let start = index;
                while index < data.len() && data[index].is_ascii_hexdigit() {
                    index += 1;
                }
                self.run.extend_from_slice(&data[start..index]);
                if self.run.len() > 4096 {
                    // 超长十六进制块（概率极低），不可能是密钥原文。
                    self.run.clear();
                    continue;
                }
                if index < data.len() {
                    if let Some(key) = self.finish_run() {
                        return Some(key);
                    }
                }
            }
            None
        }

        fn finish_run(&mut self) -> Option<[u8; KEY_SIZE]> {
            let key = if self.run.len() >= MIN_HEX_RUN {
                self.check_run()
            } else {
                None
            };
            self.run.clear();
            key
        }

        fn check_run(&mut self) -> Option<[u8; KEY_SIZE]> {
            if self.attempts >= MAX_VERIFY_ATTEMPTS {
                return None;
            }
            let run = &self.run;
            let hex_key: &[u8] = if run.len() == 64 {
                &run[..64]
            } else if run.len() >= 96 {
                // x'<64 hex key><32 hex salt>'：末尾 32 位是库 salt
                if !run[run.len() - 32..].eq_ignore_ascii_case(&self.salt_hex) {
                    return None;
                }
                &run[..64]
            } else {
                return None;
            };
            let key = decode_hex_key(hex_key)?;
            self.attempts += 1;
            verify_page1(self.page1, &key).then_some(key)
        }
    }

    fn decode_hex_key(hex: &[u8]) -> Option<[u8; KEY_SIZE]> {
        if hex.len() != KEY_SIZE * 2 {
            return None;
        }
        let nibble = |byte: u8| -> Option<u8> {
            match byte {
                b'0'..=b'9' => Some(byte - b'0'),
                b'a'..=b'f' => Some(byte - b'a' + 10),
                b'A'..=b'F' => Some(byte - b'A' + 10),
                _ => None,
            }
        };
        let mut key = [0u8; KEY_SIZE];
        for (index, pair) in hex.chunks_exact(2).enumerate() {
            key[index] = (nibble(pair[0])? << 4) | nibble(pair[1])?;
        }
        Some(key)
    }
}

// ---------------------------------------------------------------------------
// 读 chat_turn.context 并解析用量
// ---------------------------------------------------------------------------

struct TraeEntry {
    turn_id: String,
    session_id: String,
    model: String,
    usage: TokenUsage,
    created_at: i64,
}

fn table_columns(conn: &rusqlite::Connection, table: &str) -> Vec<String> {
    let mut columns = Vec::new();
    let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info(\"{table}\")")) else {
        return columns;
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(1)) else {
        return columns;
    };
    for name in rows.flatten() {
        columns.push(name);
    }
    columns
}

fn read_entries(path: &Path) -> Result<Vec<TraeEntry>, AppError> {
    let conn = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| AppError::Database(format!("打开 Trae 会话数据库失败: {error}")))?;

    let columns = table_columns(&conn, "chat_turn");
    if columns.is_empty() {
        return Ok(Vec::new());
    }
    let has = |name: &str| columns.iter().any(|c| c.eq_ignore_ascii_case(name));
    if !(has("session_id") && has("created_at") && has("context")) {
        return Ok(Vec::new());
    }
    // 真实库里同时有 `id`（自增）和 `turn_id`（轮次标识）；优先用 `turn_id`，
    // 个别旧库只有 `id` 时退回它。
    let id_column = match (has("turn_id"), has("id")) {
        (true, true) => "COALESCE(turn_id, CAST(id AS TEXT))",
        (true, false) => "turn_id",
        (false, true) => "CAST(id AS TEXT)",
        (false, false) => return Ok(Vec::new()),
    };

    let sql = format!(
        "SELECT {id_column}, session_id, created_at, context FROM chat_turn WHERE context IS NOT NULL"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|error| AppError::Database(format!("查询 Trae 会话失败: {error}")))?;
    let mut rows = stmt
        .query([])
        .map_err(|error| AppError::Database(format!("查询 Trae 会话失败: {error}")))?;

    let mut entries = Vec::new();
    loop {
        let row = rows
            .next()
            .map_err(|error| AppError::Database(format!("读取 Trae 会话失败: {error}")))?;
        let Some(row) = row else {
            break;
        };
        use rusqlite::types::ValueRef;
        let turn_id = match row.get_ref(0) {
            Ok(ValueRef::Text(text)) => String::from_utf8_lossy(text).trim().to_string(),
            Ok(ValueRef::Integer(value)) => value.to_string(),
            _ => continue,
        };
        if turn_id.is_empty() {
            continue;
        }
        let session_id = row
            .get::<_, Option<String>>(1)
            .ok()
            .flatten()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "unknown".to_string());
        let created_at = row.get::<_, Option<i64>>(2).ok().flatten().unwrap_or(0);
        let context = match row.get_ref(3) {
            Ok(ValueRef::Text(text)) => text,
            Ok(ValueRef::Blob(blob)) => blob,
            _ => continue,
        };
        if let Some(entry) = parse_entry(&turn_id, &session_id, created_at, context) {
            entries.push(entry);
        }
    }
    Ok(entries)
}

fn unix_seconds(raw: i64) -> Option<i64> {
    if raw <= 0 {
        return None;
    }
    // 毫秒时间戳换算成秒；秒级时间戳远小于 1e11。
    let seconds = if raw >= 100_000_000_000 {
        raw / 1000
    } else {
        raw
    };
    (seconds > 0).then_some(seconds)
}

fn context_model(context: &Value) -> Option<&str> {
    let persist = context.get("persist_user_message_context");
    let model_info = persist.and_then(|value| value.get("model_info"));
    [
        model_info.and_then(|value| value.get("config_name")),
        model_info.and_then(|value| value.get("model_name")),
        model_info.and_then(|value| value.get("name")),
        persist.and_then(|value| value.get("model_name")),
        context
            .get("model_info")
            .and_then(|value| value.get("config_name")),
        context.get("model_name"),
        context.get("model"),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
    .map(str::trim)
    .find(|name| !name.is_empty())
}

fn parse_entry(
    turn_id: &str,
    session_id: &str,
    created_at: i64,
    context: &[u8],
) -> Option<TraeEntry> {
    let created_at = unix_seconds(created_at)?;
    let context: Value = serde_json::from_slice(context).ok()?;
    let token_usage = context.get("token_usage")?.as_object()?;

    let count = |key: &str| {
        token_usage
            .get(key)
            .and_then(Value::as_i64)
            .filter(|value| *value > 0)
            .unwrap_or(0) as u64
    };
    let prompt = count("prompt_tokens");
    let completion = count("completion_tokens");
    let cache_read = count("cache_read_input_tokens");
    let cache_write = count("cache_creation_input_tokens");
    let total = match token_usage.get("total_tokens").and_then(Value::as_i64) {
        Some(total) => total,
        None => (prompt + completion) as i64,
    };
    if total <= 0 {
        return None;
    }
    // prompt_tokens 已包含缓存读写，入库按「新输入」口径扣掉。
    let fresh_input = prompt
        .saturating_sub(cache_read)
        .saturating_sub(cache_write);
    let clamp = |value: u64| value.min(u32::MAX as u64) as u32;
    let model = context_model(&context).unwrap_or("unknown").to_string();
    Some(TraeEntry {
        turn_id: turn_id.to_string(),
        session_id: session_id.to_string(),
        usage: TokenUsage {
            input_tokens: clamp(fresh_input),
            output_tokens: clamp(completion),
            cache_read_tokens: clamp(cache_read),
            cache_creation_tokens: clamp(cache_write),
            cache_creation_1h_tokens: 0,
            model: Some(model.clone()),
            message_id: None,
        },
        model,
        created_at,
    })
}

fn write_entries(
    db: &Database,
    edition: TraeEdition,
    key: &str,
    modified: i64,
    size: i64,
    entries: Vec<TraeEntry>,
) -> Result<SessionSyncResult, AppError> {
    let mut result = SessionSyncResult {
        files_scanned: 1,
        ..Default::default()
    };
    let mut conn = lock_conn!(db.conn);
    let tx = conn.transaction()?;
    for entry in entries {
        let request_id = format!("trae:{}:{}", edition.id(), entry.turn_id);
        if tx.execute(
            "INSERT OR IGNORE INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id) VALUES (?1, ?2, ?2, 1)",
            [DATA_SOURCE, &request_id],
        )? == 0
        {
            result.skipped += 1;
            continue;
        }
        let usage = &entry.usage;
        let amounts = cost_columns(
            "trae",
            usage,
            find_model_pricing(&tx, &entry.model).as_ref(),
            Decimal::ONE,
        );
        tx.execute(
            "INSERT OR IGNORE INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, session_id, provider_type, is_streaming, cost_multiplier, created_at, data_source, input_token_semantics
            ) VALUES (?1, ?2, 'trae', ?3, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0, 200, ?13, ?14, 1, '1', ?15, ?14, ?16)",
            rusqlite::params![
                request_id,
                PROVIDER_ID,
                entry.model,
                usage.input_tokens,
                usage.output_tokens,
                usage.cache_read_tokens,
                usage.cache_creation_tokens,
                amounts[0],
                amounts[1],
                amounts[2],
                amounts[3],
                amounts[4],
                entry.session_id,
                DATA_SOURCE,
                entry.created_at,
                INPUT_TOKEN_SEMANTICS_FRESH,
            ],
        )?;
        Database::apply_session_peak_pricing(&tx, &request_id, &entry.model, None, None)?;
        result.imported += 1;
    }
    update_sync_state_on_conn(&tx, key, modified, size)?;
    tx.commit()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::{generic_array::GenericArray, BlockEncryptMut, KeyIvInit};
    use hmac::{Hmac, Mac};
    use std::io::Write;

    const TEST_KEY: [u8; KEY_SIZE] = [7u8; KEY_SIZE];
    const TEST_SALT: [u8; SALT_SIZE] = [0x33u8; SALT_SIZE];

    fn context_json(
        model: &str,
        prompt: u64,
        completion: u64,
        cache_read: u64,
        cache_write: u64,
    ) -> String {
        serde_json::json!({
            "token_usage": {
                "prompt_tokens": prompt,
                "completion_tokens": completion,
                "total_tokens": prompt + completion,
                "reasoning_tokens": 0,
                "cache_read_input_tokens": cache_read,
                "cache_creation_input_tokens": cache_write
            },
            "persist_user_message_context": {
                "model_info": { "config_name": model }
            }
        })
        .to_string()
    }

    /// 把明文 SQLite 页按 SQLCipher 4 的布局加密（测试用）。
    fn encrypt_sqlcipher(plain: &[u8], key: &[u8; KEY_SIZE], salt: &[u8; SALT_SIZE]) -> Vec<u8> {
        assert_eq!(plain.len() % PAGE_SIZE, 0, "plain must be page aligned");
        let pages = plain.len() / PAGE_SIZE;
        let mut out = vec![0u8; plain.len()];
        let mac_key = derive_mac_key(key, salt);
        for index in 0..pages {
            let pgno = (index + 1) as u64;
            let src = &plain[index * PAGE_SIZE..(index + 1) * PAGE_SIZE];
            let dst = &mut out[index * PAGE_SIZE..(index + 1) * PAGE_SIZE];
            let iv = [0x5Au8; IV_SIZE];
            let (start, end) = if pgno == 1 {
                (SALT_SIZE, PAGE_SIZE - RESERVE_SIZE)
            } else {
                (0, PAGE_SIZE - RESERVE_SIZE)
            };
            if pgno == 1 {
                dst[..SALT_SIZE].copy_from_slice(salt);
            }
            dst[start..end].copy_from_slice(&src[start..end]);
            let mut encryptor = cbc::Encryptor::<aes::Aes256>::new(
                GenericArray::from_slice(key),
                GenericArray::from_slice(&iv),
            );
            for block in dst[start..end].chunks_exact_mut(16) {
                encryptor.encrypt_block_mut(GenericArray::from_mut_slice(block));
            }
            let iv_at = PAGE_SIZE - RESERVE_SIZE;
            dst[iv_at..iv_at + IV_SIZE].copy_from_slice(&iv);
            let mut mac = Hmac::<sha2::Sha512>::new_from_slice(&mac_key).unwrap();
            if pgno == 1 {
                mac.update(&dst[SALT_SIZE..iv_at + IV_SIZE]);
            } else {
                mac.update(&dst[..iv_at + IV_SIZE]);
            }
            mac.update(&(pgno as u32).to_le_bytes());
            dst[PAGE_SIZE - HMAC_SIZE..].copy_from_slice(&mac.finalize().into_bytes());
        }
        out
    }

    fn write_plain_database(path: &Path, rows: &[(&str, &str, i64, Option<String>)]) {
        use std::ffi::{c_char, c_int, c_void};
        extern "C" {
            fn sqlite3_file_control(
                db: *mut rusqlite::ffi::sqlite3,
                z_db_name: *const c_char,
                op: c_int,
                arg: *mut c_void,
            ) -> c_int;
        }
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch("PRAGMA page_size = 4096;").unwrap();
        // 模拟 SQLCipher：每页末尾留 80 字节（IV 16 + HMAC 64），SQLite 的可用页内容
        // 只占前 4016 字节。SQLITE_FCNTL_RESERVE_BYTES = 38。
        let mut reserve: c_int = RESERVE_SIZE as c_int;
        let rc = unsafe {
            sqlite3_file_control(
                conn.handle(),
                b"main\0".as_ptr() as *const c_char,
                38,
                &mut reserve as *mut c_int as *mut c_void,
            )
        };
        assert_eq!(rc, 0, "set reserve bytes failed");
        conn.execute_batch(
            "CREATE TABLE chat_turn (turn_id TEXT PRIMARY KEY, session_id TEXT, created_at INTEGER, context TEXT);
             CREATE TABLE session_project (session_id TEXT, project_id TEXT);
             CREATE TABLE project (project_id TEXT, absolute_path TEXT);",
        )
        .unwrap();
        for (turn_id, session_id, created_at, context) in rows {
            conn.execute(
                "INSERT INTO chat_turn (turn_id, session_id, created_at, context) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![turn_id, session_id, created_at, context],
            )
            .unwrap();
        }
    }

    fn build_encrypted_db(dir: &Path, rows: &[(&str, &str, i64, Option<String>)]) -> PathBuf {
        let plain_path = dir.join("plain.db");
        write_plain_database(&plain_path, rows);
        let plain = fs::read(&plain_path).unwrap();
        let encrypted = encrypt_sqlcipher(&plain, &TEST_KEY, &TEST_SALT);
        let encrypted_path = dir.join("database.db");
        let mut file = fs::File::create(&encrypted_path).unwrap();
        file.write_all(&encrypted).unwrap();
        file.flush().unwrap();
        fs::remove_file(&plain_path).unwrap();
        encrypted_path
    }

    #[test]
    fn trae_usage_imports_turns_from_encrypted_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = build_encrypted_db(
            dir.path(),
            &[
                (
                    "t1",
                    "s1",
                    1_792_764_379,
                    Some(context_json("deepseek-v4.1-flash", 1200, 34, 1000, 100)),
                ),
                ("t2", "s1", 1_792_764_400, None),
                (
                    "t3",
                    "s2",
                    1_792_764_401_000,
                    Some(serde_json::json!({
                        "token_usage": {
                            "prompt_tokens": 500, "completion_tokens": 10,
                            "total_tokens": 510, "cache_read_input_tokens": 600
                        },
                        "persist_user_message_context": { "model_name": "glm-5" }
                    })
                    .to_string()),
                ),
                (
                    "t4",
                    "s2",
                    1_792_764_402,
                    Some(serde_json::json!({
                        "token_usage": { "prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0 }
                    })
                    .to_string()),
                ),
            ],
        );
        let header = read_first_page(&path).unwrap();
        let metadata = fs::metadata(&path).unwrap();
        let modified = metadata_modified_nanos(&metadata);
        let size = metadata.len() as i64;
        let key = cursor_key(&path);

        let db = Database::memory().unwrap();
        let result = import_encrypted_database(
            &db,
            TraeEdition::Cn,
            &path,
            &header,
            &TEST_KEY,
            &key,
            modified,
            size,
        )
        .unwrap();
        assert_eq!(
            (result.imported, result.skipped, result.files_scanned),
            (2, 0, 1)
        );

        let conn = db.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT request_id, provider_id, app_type, model, input_tokens, output_tokens,
                        cache_read_tokens, cache_creation_tokens, session_id, data_source,
                        input_token_semantics, created_at
                 FROM proxy_request_logs WHERE app_type = 'trae' ORDER BY request_id",
            )
            .unwrap();
        let rows: Vec<(
            String,
            String,
            String,
            String,
            i64,
            i64,
            i64,
            i64,
            String,
            String,
            i64,
            i64,
        )> = stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            rows,
            vec![
                (
                    "trae:cn:t1".into(),
                    "_trae_session".into(),
                    "trae".into(),
                    "deepseek-v4.1-flash".into(),
                    100,
                    34,
                    1000,
                    100,
                    "s1".into(),
                    "trae_session".into(),
                    INPUT_TOKEN_SEMANTICS_FRESH,
                    1_792_764_379,
                ),
                (
                    "trae:cn:t3".into(),
                    "_trae_session".into(),
                    "trae".into(),
                    "glm-5".into(),
                    0,
                    10,
                    600,
                    0,
                    "s2".into(),
                    "trae_session".into(),
                    INPUT_TOKEN_SEMANTICS_FRESH,
                    1_792_764_401,
                ),
            ]
        );
        // 游标写进 session_log_sync。
        let offset: i64 = conn
            .query_row(
                "SELECT last_line_offset FROM session_log_sync WHERE file_path = ?1",
                [&key],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(offset, size);
    }

    #[test]
    fn trae_usage_dedups_repeated_imports() {
        let dir = tempfile::tempdir().unwrap();
        let path = build_encrypted_db(
            dir.path(),
            &[(
                "t1",
                "s1",
                1_792_764_379,
                Some(context_json("m", 300, 5, 0, 0)),
            )],
        );
        let header = read_first_page(&path).unwrap();
        let metadata = fs::metadata(&path).unwrap();
        let modified = metadata_modified_nanos(&metadata);
        let size = metadata.len() as i64;
        let key = cursor_key(&path);
        let db = Database::memory().unwrap();
        let first = import_encrypted_database(
            &db,
            TraeEdition::Cn,
            &path,
            &header,
            &TEST_KEY,
            &key,
            modified,
            size,
        )
        .unwrap();
        assert_eq!((first.imported, first.skipped), (1, 0));
        let second = import_encrypted_database(
            &db,
            TraeEdition::Cn,
            &path,
            &header,
            &TEST_KEY,
            &key,
            modified,
            size,
        )
        .unwrap();
        assert_eq!((second.imported, second.skipped), (0, 1));
        let count: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM proxy_request_logs WHERE app_type = 'trae'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn trae_usage_skips_database_when_cursor_is_current() {
        let dir = tempfile::tempdir().unwrap();
        let path = build_encrypted_db(
            dir.path(),
            &[(
                "t1",
                "s1",
                1_792_764_379,
                Some(context_json("m", 300, 5, 0, 0)),
            )],
        );
        let metadata = fs::metadata(&path).unwrap();
        let mut cursors = SyncCursors::new();
        cursors.insert(
            cursor_key(&path),
            crate::services::session_usage::SyncCursor {
                last_modified: metadata_modified_nanos(&metadata),
                last_line_offset: metadata.len() as i64,
                ..Default::default()
            },
        );
        let db = Database::memory().unwrap();
        // 游标命中时在看密钥之前就跳过，不会碰进程内存。
        let result = sync_database(&db, &path, TraeEdition::Cn, &cursors).unwrap();
        assert_eq!(result.files_scanned, 0);
        assert!(result.errors.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_roundtrips_key_cache_blob() {
        let plain = b"trae-v1-key-cache";
        let blob = super::dpapi::protect(plain).unwrap();
        assert_ne!(blob, plain);
        assert_eq!(super::dpapi::unprotect(&blob).unwrap(), plain);
    }

    #[test]
    fn trae_usage_rejects_wrong_key_and_plaintext_is_supported() {
        let dir = tempfile::tempdir().unwrap();
        let path = build_encrypted_db(
            dir.path(),
            &[(
                "t1",
                "s1",
                1_792_764_379,
                Some(context_json("m", 300, 5, 0, 0)),
            )],
        );
        let header = read_first_page(&path).unwrap();
        assert!(verify_page1(&header, &TEST_KEY));
        assert!(!verify_page1(&header, &[8u8; KEY_SIZE]));
        let wrong = import_encrypted_database(
            &Database::memory().unwrap(),
            TraeEdition::Cn,
            &path,
            &header,
            &[8u8; KEY_SIZE],
            "trae:v1:test",
            0,
            4096,
        );
        assert!(wrong.is_err());

        // 明文库直接读。
        let plain_path = dir.path().join("plain.db");
        write_plain_database(
            &plain_path,
            &[(
                "p1",
                "s9",
                1_792_764_379,
                Some(context_json("deepseek-v4.1-flash", 10, 2, 0, 0)),
            )],
        );
        let metadata = fs::metadata(&plain_path).unwrap();
        let cursors = SyncCursors::new();
        let db = Database::memory().unwrap();
        let result = sync_database(&db, &plain_path, TraeEdition::Intl, &cursors).unwrap();
        assert_eq!(result.imported, 1);
        let request_id: String = db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT request_id FROM proxy_request_logs WHERE app_type = 'trae'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(request_id, "trae:intl:p1");
        // 记录游标后再同步一次会跳过。
        let mut rebuilt = SyncCursors::new();
        rebuilt.insert(
            cursor_key(&plain_path),
            crate::services::session_usage::SyncCursor {
                last_modified: metadata_modified_nanos(&metadata),
                last_line_offset: metadata.len() as i64,
                ..Default::default()
            },
        );
        let again = sync_database(&db, &plain_path, TraeEdition::Intl, &rebuilt).unwrap();
        assert_eq!(again.files_scanned, 0);
    }
}
