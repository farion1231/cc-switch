//! Grok Build Desktop（Cursor 内核）的 BYOK（自带 API Key）同步。
//!
//! 只有卡片打开了「同步到 Grok Build Desktop」（`meta.grokDesktopSync`）才会走到这里。写三个文件：
//! 1. `~/.grok/build-desktop/byok.json`：地址与 Key。有 Key 时桌面端下次启动会把整份加密成
//!    `{"sealed": "<base64>"}`，直接写明文它也认。
//! 2. `<Cursor 用户目录>/molten/run-modes.json` 的 `userAddedModels`：把卡片的模型加进列表，
//!    换卡或收回时删掉上一次加的那个。
//! 3. `<Cursor 用户目录>/molten/prefs.json` 的 `modelToggles`：把这个模型打开。
//!
//! 桌面端只在启动时读这些文件，所以开着时也能写，重启后生效。不写 `state.vscdb`：新版窗口的
//! BYOK 不读它，而运行中写它会和桌面端抢锁。
//!
//! 不动用户自己的 Key：
//! - 首次写入前要求 `byok.json` 里没有任何 Key / 开关 / 自定义地址。加密的读不出内容，按「有」算。
//!   桌面端把同一个 `openAIBaseUrl` 用在所有 Key 上，所以也不能只改 OpenAI 那一格、留着用户的
//!   Claude Key：那会把它发到中转地址。
//! - 写过之后在旁边留一份状态文件，记我们写的 Key 的 SHA-256（不存明文），之后只改、只清这一份。
//!   文件已被桌面端加密时无从比对，覆盖前先把密文备份到同目录。
//! - 状态文件也记我们加的模型名。本来就在列表里的是用户自己加的，不记也不删。
//! - 新版 Agents Window 还没打开过时不写：它第一次打开会从旧库导入并盖掉我们写的内容。这个窗口
//!   由服务器按账号开放，只启动桌面端不一定会有这些文件。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::config::atomic_write_private;
use crate::error::AppError;
use crate::provider::Provider;
use crate::provider_kind::ProviderKind;
use crate::sync_utils::MutexExt;

const STATE_FILENAME: &str = "cc-switch-byok-state.json";
const BACKUP_FILENAME: &str = "cc-switch-byok-backup.json";

pub(crate) const ERR_NOT_INITIALIZED: &str = "grokbuild.desktop.byok_not_initialized";
pub(crate) const ERR_OWN_KEYS: &str = "grokbuild.desktop.byok_own_keys";
pub(crate) const ERR_UNSUPPORTED: &str = "grokbuild.desktop.byok_unsupported";

/// 主界面和托盘可能同时切换。
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// 要写进桌面端的内容：统一用 OpenAI 兼容那一格。
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct DesktopByok {
    api_key: String,
    base_url: String,
    model: String,
}

impl DesktopByok {
    /// 地址和 Key 都一样（不管模型）。
    pub(crate) fn same_credentials(&self, other: &Self) -> bool {
        self.api_key == other.api_key && self.base_url == other.base_url
    }
}

pub(crate) struct ByokPaths {
    byok: PathBuf,
    run_modes: PathBuf,
    prefs: PathBuf,
    model_catalog: PathBuf,
}

impl ByokPaths {
    pub(crate) fn live() -> Self {
        Self {
            byok: crate::grok_desktop::grok_build_desktop_byok_path(),
            run_modes: crate::grok_desktop::grok_build_desktop_run_modes_path(),
            prefs: crate::grok_desktop::grok_build_desktop_prefs_path(),
            model_catalog: crate::grok_desktop::grok_build_desktop_model_catalog_path(),
        }
    }

    fn state(&self) -> PathBuf {
        self.byok.with_file_name(STATE_FILENAME)
    }

    fn backup(&self) -> PathBuf {
        self.byok.with_file_name(BACKUP_FILENAME)
    }
}

/// 我们上一次写进 `byok.json` 的内容，用来认出那份 Key 是不是我们的。
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ByokState {
    version: u32,
    key_sha256: String,
    base_url: String,
    /// 我们加进 `userAddedModels` 的模型；用户原来就有的不算。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    added_model: Option<String>,
}

impl ByokState {
    fn of(target: &DesktopByok, added_model: Option<String>) -> Self {
        Self {
            version: 1,
            key_sha256: sha256_hex(&target.api_key),
            base_url: target.base_url.clone(),
            added_model,
        }
    }

    fn owns_key(&self, key: &str) -> bool {
        self.key_sha256 == sha256_hex(key)
    }

    fn records(&self, target: &DesktopByok) -> bool {
        self.owns_key(&target.api_key) && self.base_url == target.base_url
    }
}

enum ByokFile {
    Plain(Map<String, Value>),
    Sealed(String),
}

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn not_initialized() -> AppError {
    AppError::localized(
        ERR_NOT_INITIALIZED,
        "没有找到新版 Agents Window 的数据。先在 Grok Build Desktop 打开一次这个窗口，再重新保存这张卡",
        "The new Agents Window has no data yet. Open it once in Grok Build Desktop, then save this provider again",
    )
}

fn own_keys() -> AppError {
    AppError::localized(
        ERR_OWN_KEYS,
        "Grok Build Desktop 里已有你自己设置的 API Key，没有改动。要用这张卡，先在桌面端里清空它们",
        "Grok Build Desktop already has API keys you set yourself, so nothing was changed. Clear them there to use this provider",
    )
}

fn unsupported(zh: &str, en: &str) -> AppError {
    AppError::localized(ERR_UNSUPPORTED, zh, en)
}

fn read_optional(path: &Path) -> Result<Option<String>, AppError> {
    match std::fs::read_to_string(path) {
        Ok(raw) => Ok(Some(raw)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(AppError::io(path, e)),
    }
}

/// 解析失败就停，绝不从空文档重写。
fn parse_object(path: &Path, raw: &str) -> Result<Map<String, Value>, AppError> {
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(AppError::Config(format!(
            "{} 不是 JSON 对象",
            path.display()
        ))),
        Err(e) => Err(AppError::Config(format!(
            "解析 {} 失败: {e}",
            path.display()
        ))),
    }
}

fn to_bytes(value: &impl Serialize) -> Result<Vec<u8>, AppError> {
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| AppError::Config(format!("序列化 Grok Build Desktop 配置失败: {e}")))?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn read_byok(paths: &ByokPaths) -> Result<Option<ByokFile>, AppError> {
    let Some(raw) = read_optional(&paths.byok)? else {
        return Ok(None);
    };
    let map = parse_object(&paths.byok, &raw)?;
    Ok(Some(if map.get("sealed").is_some_and(Value::is_string) {
        ByokFile::Sealed(raw)
    } else {
        ByokFile::Plain(map)
    }))
}

fn read_state(paths: &ByokPaths) -> Result<Option<ByokState>, AppError> {
    let path = paths.state();
    let Some(raw) = read_optional(&path)? else {
        return Ok(None);
    };
    match serde_json::from_str(&raw) {
        Ok(state) => Ok(Some(state)),
        Err(e) => {
            // 认不出是不是我们写的，就当不是
            log::warn!("{} 读不出来，忽略: {e}", path.display());
            Ok(None)
        }
    }
}

fn remove_state(paths: &ByokPaths) -> Result<(), AppError> {
    let path = paths.state();
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(AppError::io(&path, e)),
        _ => Ok(()),
    }
}

fn text<'a>(map: &'a Map<String, Value>, key: &str) -> &'a str {
    map.get(key).and_then(Value::as_str).unwrap_or("").trim()
}

fn flag(map: &Map<String, Value>, key: &str) -> bool {
    map.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// 明文 `byok.json` 里 OpenAI 那一格是不是我们写的。
fn holds_our_key(map: &Map<String, Value>, state: Option<&ByokState>) -> bool {
    let key = text(map, "openAIKey");
    !key.is_empty() && state.is_some_and(|state| state.owns_key(key))
}

/// 除了我们写的那一份，明文里还有没有用户自己的设置。
fn has_own_settings(map: &Map<String, Value>, state: Option<&ByokState>) -> bool {
    let other_keys = [
        "claudeKey",
        "googleKey",
        "azureApiKey",
        "bedrockAccessKey",
        "bedrockSecretKey",
    ]
    .iter()
    .any(|key| !text(map, key).is_empty());
    let other_flags = ["useClaudeKey", "useGoogleKey", "useAzure", "useBedrock"]
        .iter()
        .any(|key| flag(map, key));
    let own_openai = !holds_our_key(map, state)
        && (!text(map, "openAIKey").is_empty()
            || !text(map, "openAIBaseUrl").is_empty()
            || flag(map, "useOpenAIKey"));
    other_keys || other_flags || own_openai
}

/// 从供应商算出要写进桌面端的内容；桌面端用不了的卡返回 [`ERR_UNSUPPORTED`]。
pub(crate) fn from_provider(provider: &Provider) -> Result<DesktopByok, AppError> {
    if ProviderKind::declared(provider).is_some() {
        return Err(unsupported(
            "这张卡用账号登录，没有 API Key 可以同步到 Grok Build Desktop",
            "This provider signs in with an account, so there is no API key to sync to Grok Build Desktop",
        ));
    }
    let meta = provider.meta.as_ref();
    if meta.and_then(|meta| meta.is_full_url).unwrap_or(false) {
        return Err(unsupported(
            "这张卡填的是完整请求地址，Grok Build Desktop 用不了",
            "This provider uses a full request URL, which Grok Build Desktop can't use",
        ));
    }
    let config = provider
        .settings_config
        .get("config")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let (Some(model), Some((base_url, api_key))) = (
        crate::grok_config::extract_model_config(config),
        crate::grok_config::extract_credentials(config),
    ) else {
        return Err(unsupported(
            "这张卡没有可用的地址和 API Key，不能同步到 Grok Build Desktop",
            "This provider has no usable URL and API key to sync to Grok Build Desktop",
        ));
    };
    // 桌面端的请求先到 Grok Build 的服务器，再由它转发到这个地址
    if crate::proxy::http_client::is_loopback_url(&base_url) {
        return Err(unsupported(
            "这张卡用的是本机地址，Grok Build 的服务器访问不到，桌面端用不了",
            "This provider uses a local address, which Grok Build's servers can't reach",
        ));
    }
    let format = meta
        .and_then(|meta| meta.api_format.as_deref())
        .unwrap_or(&model.api_backend);
    if matches!(format, "anthropic" | "messages" | "gemini_native") {
        return Err(unsupported(
            "Grok Build Desktop 只能用 OpenAI 格式的接口，这张卡不是",
            "Grok Build Desktop only works with OpenAI-format APIs, and this provider isn't one",
        ));
    }
    // 桌面端按模型名挑 Key：这两类不会走 OpenAI 那一格
    if model.model.starts_with("claude-") || model.model.starts_with("gemini-") {
        return Err(unsupported(
            "Grok Build Desktop 不会把 claude- 或 gemini- 开头的模型发到这个地址",
            "Grok Build Desktop won't send models starting with claude- or gemini- to this URL",
        ));
    }
    Ok(DesktopByok {
        api_key: api_key.trim().to_string(),
        base_url: base_url.trim().to_string(),
        model: model.model,
    })
}

/// 把模型加进 `run-modes.json`，并删掉上一次加的 `ours`；不用改返回 `None`。
/// 第二个返回值是这个模型算不算我们加的：原来就在列表里的不算。
fn run_modes_with_model(
    paths: &ByokPaths,
    model: &str,
    ours: Option<&str>,
) -> Result<(Option<Vec<u8>>, bool), AppError> {
    let raw = read_optional(&paths.run_modes)?.ok_or_else(not_initialized)?;
    let mut root = parse_object(&paths.run_modes, &raw)?;
    let models = root
        .entry("userAddedModels")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| {
            AppError::Config(format!(
                "{} 的 userAddedModels 不是数组",
                paths.run_modes.display()
            ))
        })?;
    let before = models.len();
    if let Some(ours) = ours.filter(|ours| *ours != model) {
        models.retain(|item| item.as_str() != Some(ours));
    }
    let removed = models.len() != before;
    if models.iter().any(|item| item.as_str() == Some(model)) {
        let bytes = if removed {
            Some(to_bytes(&root)?)
        } else {
            None
        };
        return Ok((bytes, ours == Some(model)));
    }
    models.push(json!(model));
    // 还排着队的旧库导入会把整个列表换掉。`glassSeen` 不动：它记的是旧窗口见过的列表，
    // 加进去桌面端会以为这个模型是在旧窗口里删掉的。
    if let Some(Value::Array(pending)) = root.get_mut("importPending") {
        pending.retain(|item| item.as_str() != Some("userAddedModels"));
    }
    Ok((Some(to_bytes(&root)?), true))
}

/// 从 `run-modes.json` 删掉我们加的模型，返回有没有改动。
fn remove_model(paths: &ByokPaths, model: &str) -> Result<bool, AppError> {
    let Some(raw) = read_optional(&paths.run_modes)? else {
        return Ok(false);
    };
    let mut root = parse_object(&paths.run_modes, &raw)?;
    let Some(Value::Array(models)) = root.get_mut("userAddedModels") else {
        return Ok(false);
    };
    let before = models.len();
    models.retain(|item| item.as_str() != Some(model));
    if models.len() == before {
        return Ok(false);
    }
    atomic_write_private(&paths.run_modes, &to_bytes(&root)?)?;
    Ok(true)
}

/// 模型目录是缓存，删掉后桌面端启动时重新拉。
fn clear_model_catalog(paths: &ByokPaths) {
    if let Err(e) = std::fs::remove_file(&paths.model_catalog) {
        if e.kind() != std::io::ErrorKind::NotFound {
            log::warn!("清理 {} 失败: {e}", paths.model_catalog.display());
        }
    }
}

/// 在 `prefs.json` 里打开这个模型；文件还没有、或已经打开返回 `None`。
fn prefs_with_model(paths: &ByokPaths, model: &str) -> Result<Option<Vec<u8>>, AppError> {
    let Some(raw) = read_optional(&paths.prefs)? else {
        return Ok(None);
    };
    let mut root = parse_object(&paths.prefs, &raw)?;
    let toggles = root
        .entry("modelToggles")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| {
            AppError::Config(format!(
                "{} 的 modelToggles 不是对象",
                paths.prefs.display()
            ))
        })?;
    if toggles.get(model) == Some(&json!(true)) {
        return Ok(None);
    }
    toggles.insert(model.to_string(), json!(true));
    to_bytes(&root).map(Some)
}

/// 写 `byok.json` 和状态文件；状态没写成就还原，免得下次把自己写的当成用户的。
fn write_byok(
    paths: &ByokPaths,
    map: &Map<String, Value>,
    state: &ByokState,
) -> Result<(), AppError> {
    let previous = std::fs::read(&paths.byok).map_err(|e| AppError::io(&paths.byok, e))?;
    atomic_write_private(&paths.byok, &to_bytes(map)?)?;
    let written = to_bytes(state).and_then(|bytes| atomic_write_private(&paths.state(), &bytes));
    if let Err(err) = written {
        atomic_write_private(&paths.byok, &previous)?;
        return Err(err);
    }
    Ok(())
}

/// 我们上一次写进桌面端的是不是这一份。
pub(crate) fn last_written(target: &DesktopByok, paths: &ByokPaths) -> Result<bool, AppError> {
    let _guard = WRITE_LOCK.lock_recover();
    Ok(read_state(paths)?.is_some_and(|state| state.records(target)))
}

/// 写入桌面端，返回有没有改动文件。所有检查都在写第一个文件之前做完。
pub(crate) fn apply(target: &DesktopByok, paths: &ByokPaths) -> Result<bool, AppError> {
    let _guard = WRITE_LOCK.lock_recover();
    let state = read_state(paths)?;
    let file = read_byok(paths)?.ok_or_else(not_initialized)?;
    let same_target = state.as_ref().is_some_and(|state| state.records(target));
    let byok = match file {
        ByokFile::Sealed(_) if state.is_none() => return Err(own_keys()),
        // 上次写的就是这一份：加密后读不出来，不必为它再覆盖一次
        ByokFile::Sealed(_) if same_target => None,
        ByokFile::Sealed(raw) => Some((Map::new(), Some(raw))),
        ByokFile::Plain(map) => {
            if has_own_settings(&map, state.as_ref()) {
                return Err(own_keys());
            }
            if flag(&map, "seedPending") || !flag(&map, "secretsImported") {
                return Err(not_initialized());
            }
            let unchanged = same_target
                && holds_our_key(&map, state.as_ref())
                && flag(&map, "useOpenAIKey")
                && text(&map, "openAIBaseUrl") == target.base_url;
            (!unchanged).then_some((map, None))
        }
    };
    let recorded = state
        .as_ref()
        .and_then(|state| state.added_model.as_deref());
    let (run_modes, ours) = run_modes_with_model(paths, &target.model, recorded)?;
    let next_state = ByokState::of(target, ours.then(|| target.model.clone()));
    let prefs = prefs_with_model(paths, &target.model)?;
    let changed = byok.is_some() || run_modes.is_some() || prefs.is_some();

    if let Some((mut map, sealed)) = byok {
        if let Some(raw) = sealed {
            atomic_write_private(&paths.backup(), raw.as_bytes())?;
        }
        map.insert("openAIKey".into(), json!(target.api_key));
        map.insert("openAIBaseUrl".into(), json!(target.base_url));
        map.insert("useOpenAIKey".into(), json!(true));
        map.insert("secretsImported".into(), json!(true));
        write_byok(paths, &map, &next_state)?;
    } else if recorded != next_state.added_model.as_deref() {
        atomic_write_private(&paths.state(), &to_bytes(&next_state)?)?;
    }
    if let Some(bytes) = run_modes {
        atomic_write_private(&paths.run_modes, &bytes)?;
    }
    if let Some(bytes) = prefs {
        atomic_write_private(&paths.prefs, &bytes)?;
    }
    if changed {
        clear_model_catalog(paths);
    }
    Ok(changed)
}

/// 收回我们写的 Key 和加的模型，让桌面端回到官方订阅；没写过、或用户已经换成自己的就不动。
/// 返回有没有改动文件。
pub(crate) fn release(paths: &ByokPaths) -> Result<bool, AppError> {
    let _guard = WRITE_LOCK.lock_recover();
    let Some(state) = read_state(paths)? else {
        return Ok(false);
    };
    let file = read_byok(paths)?;
    // 用户换成了自己的 Key：他可能正用它跑这个模型，列表也不动
    let own_key = matches!(&file, Some(ByokFile::Plain(map))
        if !text(map, "openAIKey").is_empty() && !holds_our_key(map, Some(&state)));
    let cleared = match file {
        Some(ByokFile::Sealed(raw)) => {
            atomic_write_private(&paths.backup(), raw.as_bytes())?;
            Some(Map::new())
        }
        Some(ByokFile::Plain(map)) if holds_our_key(&map, Some(&state)) => Some(map),
        _ => None,
    };
    let mut changed = cleared.is_some();
    if let Some(mut map) = cleared {
        map.insert("openAIKey".into(), json!(""));
        map.insert("openAIBaseUrl".into(), Value::Null);
        map.insert("useOpenAIKey".into(), json!(false));
        map.insert("secretsImported".into(), json!(true));
        atomic_write_private(&paths.byok, &to_bytes(&map)?)?;
    }
    if let Some(model) = state.added_model.as_deref().filter(|_| !own_key) {
        // Key 已经收回，多留一个模型名不算失败
        match remove_model(paths, model) {
            Ok(true) => {
                clear_model_catalog(paths);
                changed = true;
            }
            Ok(false) => {}
            Err(e) => log::warn!("没能从 Grok Build Desktop 删掉模型 {model}: {e}"),
        }
    }
    remove_state(paths)?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY_BYOK: &str = r#"{"openAIKey":"","claudeKey":"","googleKey":"","useOpenAIKey":false,"openAIBaseUrl":null,"useAzure":false,"useBedrock":false,"secretsImported":true,"futureField":7}"#;

    /// 桌面端启动过一次、没设过任何 Key 的样子。
    fn desktop(byok: Option<&str>) -> (tempfile::TempDir, ByokPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ByokPaths {
            byok: dir.path().join("byok.json"),
            run_modes: dir.path().join("run-modes.json"),
            prefs: dir.path().join("prefs.json"),
            model_catalog: dir.path().join("model-catalog.json"),
        };
        if let Some(byok) = byok {
            std::fs::write(&paths.byok, byok).unwrap();
        }
        std::fs::write(
            &paths.run_modes,
            r#"{"userAddedModels":["mine"],"glassSeen":{"userAddedModels":["mine"]},"importPending":["userAddedModels","other"],"mode":"agent"}"#,
        )
        .unwrap();
        std::fs::write(
            &paths.prefs,
            r#"{"modelToggles":{"mine":false},"theme":"dark"}"#,
        )
        .unwrap();
        std::fs::write(&paths.model_catalog, "{}").unwrap();
        (dir, paths)
    }

    fn target(key: &str) -> DesktopByok {
        DesktopByok {
            api_key: key.into(),
            base_url: "https://relay.test/v1".into(),
            model: "grok-4.7".into(),
        }
    }

    fn json_at(path: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn models_at(paths: &ByokPaths) -> Value {
        json_at(&paths.run_modes)["userAddedModels"].clone()
    }

    fn code(err: &AppError) -> &'static str {
        match err {
            AppError::Localized { key, .. } => key,
            _ => "",
        }
    }

    fn provider(model: &str, backend: &str, meta: Value) -> Provider {
        let mut provider = Provider::with_id(
            "relay".into(),
            "Relay".into(),
            json!({"config": format!(
                "[models]\ndefault = \"p\"\n\n[model.p]\nmodel = \"{model}\"\nbase_url = \"https://relay.test/v1\"\nname = \"Relay\"\napi_key = \"sk-relay\"\napi_backend = \"{backend}\"\ncontext_window = 500000\n"
            )}),
            None,
        );
        provider.meta = Some(serde_json::from_value(meta).unwrap());
        provider
    }

    #[test]
    fn writes_the_key_and_model_and_keeps_everything_else() {
        let (_dir, paths) = desktop(Some(EMPTY_BYOK));
        assert!(apply(&target("sk-a"), &paths).unwrap());

        let byok = json_at(&paths.byok);
        assert_eq!(byok["openAIKey"], "sk-a");
        assert_eq!(byok["openAIBaseUrl"], "https://relay.test/v1");
        assert_eq!(byok["useOpenAIKey"], true);
        assert_eq!(byok["futureField"], 7);
        let run_modes = json_at(&paths.run_modes);
        assert_eq!(run_modes["userAddedModels"], json!(["mine", "grok-4.7"]));
        assert_eq!(run_modes["glassSeen"]["userAddedModels"], json!(["mine"]));
        assert_eq!(run_modes["importPending"], json!(["other"]));
        assert_eq!(run_modes["mode"], "agent");
        let prefs = json_at(&paths.prefs);
        assert_eq!(
            prefs["modelToggles"],
            json!({"mine": false, "grok-4.7": true})
        );
        assert_eq!(prefs["theme"], "dark");
        assert!(!paths.model_catalog.exists());

        // 状态文件只存摘要，不存 Key
        let state = std::fs::read_to_string(paths.state()).unwrap();
        assert!(!state.contains("sk-a"));

        // 再切到同一张卡：什么都不用写
        assert!(!apply(&target("sk-a"), &paths).unwrap());
        // 换一张卡：换掉自己写的 Key
        assert!(apply(&target("sk-b"), &paths).unwrap());
        assert_eq!(json_at(&paths.byok)["openAIKey"], "sk-b");
    }

    #[test]
    fn leaves_every_file_alone_when_the_user_has_their_own_settings() {
        let own = [
            r#"{"sealed":"b64"}"#,
            r#"{"openAIKey":"sk-mine","useOpenAIKey":false,"secretsImported":true}"#,
            r#"{"openAIKey":"","claudeKey":"sk-ant-mine","secretsImported":true}"#,
            r#"{"openAIKey":"","googleKey":"g-mine","secretsImported":true}"#,
            r#"{"openAIKey":"","azureApiKey":"az","useAzure":true,"secretsImported":true}"#,
            r#"{"openAIKey":"","useBedrock":true,"secretsImported":true}"#,
            r#"{"openAIKey":"","openAIBaseUrl":"https://mine.test","secretsImported":true}"#,
        ];
        for byok in own {
            let (_dir, paths) = desktop(Some(byok));
            let run_modes = std::fs::read(&paths.run_modes).unwrap();
            let err = apply(&target("sk-a"), &paths).expect_err(byok);
            assert_eq!(code(&err), ERR_OWN_KEYS, "{byok}");
            assert_eq!(std::fs::read_to_string(&paths.byok).unwrap(), byok);
            assert_eq!(std::fs::read(&paths.run_modes).unwrap(), run_modes);
            assert!(!paths.state().exists());
            // 没写过就没有东西可收回
            assert!(!release(&paths).unwrap());
            assert_eq!(std::fs::read_to_string(&paths.byok).unwrap(), byok);
        }
    }

    #[test]
    fn a_key_added_after_our_write_blocks_the_next_switch() {
        let (_dir, paths) = desktop(Some(EMPTY_BYOK));
        apply(&target("sk-a"), &paths).unwrap();
        let mut byok = json_at(&paths.byok);
        byok["claudeKey"] = json!("sk-ant-mine");
        std::fs::write(&paths.byok, byok.to_string()).unwrap();

        let err = apply(&target("sk-b"), &paths).unwrap_err();
        assert_eq!(code(&err), ERR_OWN_KEYS);
        assert_eq!(json_at(&paths.byok)["openAIKey"], "sk-a");

        // 收回时只清我们那一格
        assert!(release(&paths).unwrap());
        let byok = json_at(&paths.byok);
        assert_eq!(byok["openAIKey"], "");
        assert_eq!(byok["claudeKey"], "sk-ant-mine");
        assert!(!paths.state().exists());
    }

    #[test]
    fn refuses_to_write_before_the_first_launch_or_over_broken_files() {
        for byok in [
            None,
            Some(r#"{"openAIKey":"","secretsImported":false}"#),
            Some(r#"{"openAIKey":"","secretsImported":true,"seedPending":true}"#),
        ] {
            let (_dir, paths) = desktop(byok);
            let err = apply(&target("sk-a"), &paths).unwrap_err();
            assert_eq!(code(&err), ERR_NOT_INITIALIZED, "{byok:?}");
            assert_eq!(read_optional(&paths.byok).unwrap().as_deref(), byok);
        }

        let (_dir, paths) = desktop(Some(EMPTY_BYOK));
        std::fs::remove_file(&paths.run_modes).unwrap();
        let err = apply(&target("sk-a"), &paths).unwrap_err();
        assert_eq!(code(&err), ERR_NOT_INITIALIZED);
        assert_eq!(std::fs::read_to_string(&paths.byok).unwrap(), EMPTY_BYOK);

        let broken: [fn(&ByokPaths) -> &PathBuf; 3] = [|p| &p.byok, |p| &p.run_modes, |p| &p.prefs];
        for file in broken {
            let (_dir, paths) = desktop(Some(EMPTY_BYOK));
            std::fs::write(file(&paths), "{oops").unwrap();
            assert!(apply(&target("sk-a"), &paths).is_err());
            assert_eq!(std::fs::read_to_string(file(&paths)).unwrap(), "{oops");
            assert!(!paths.state().exists());
        }
    }

    #[test]
    fn a_file_the_desktop_encrypted_is_backed_up_before_it_is_replaced() {
        let (_dir, paths) = desktop(Some(EMPTY_BYOK));
        apply(&target("sk-a"), &paths).unwrap();
        std::fs::write(&paths.byok, r#"{"sealed":"first"}"#).unwrap();

        // 同一张卡：加密的就是我们写的那份，不动
        assert!(!apply(&target("sk-a"), &paths).unwrap());
        assert_eq!(json_at(&paths.byok)["sealed"], "first");

        assert!(apply(&target("sk-b"), &paths).unwrap());
        assert_eq!(json_at(&paths.byok)["openAIKey"], "sk-b");
        assert_eq!(json_at(&paths.backup())["sealed"], "first");

        std::fs::write(&paths.byok, r#"{"sealed":"second"}"#).unwrap();
        assert!(release(&paths).unwrap());
        let byok = json_at(&paths.byok);
        assert_eq!(byok["openAIKey"], "");
        assert_eq!(byok["useOpenAIKey"], false);
        assert_eq!(json_at(&paths.backup())["sealed"], "second");
        assert!(!paths.state().exists());
    }

    #[test]
    fn release_keeps_a_key_the_user_replaced() {
        let (_dir, paths) = desktop(Some(EMPTY_BYOK));
        apply(&target("sk-a"), &paths).unwrap();
        let mut byok = json_at(&paths.byok);
        byok["openAIKey"] = json!("sk-mine");
        std::fs::write(&paths.byok, byok.to_string()).unwrap();

        assert!(!release(&paths).unwrap());
        assert_eq!(json_at(&paths.byok)["openAIKey"], "sk-mine");
        assert_eq!(models_at(&paths), json!(["mine", "grok-4.7"]));
        assert!(!paths.state().exists());
    }

    #[test]
    fn switching_and_releasing_remove_only_the_model_we_added() {
        let with_model = |key: &str, model: &str| DesktopByok {
            model: model.into(),
            ..target(key)
        };
        let (_dir, paths) = desktop(Some(EMPTY_BYOK));
        apply(&with_model("sk-a", "deepseek-flash"), &paths).unwrap();
        // 换一家：上一家的模型换掉
        apply(&with_model("sk-b", "k3.1-pro"), &paths).unwrap();
        assert_eq!(models_at(&paths), json!(["mine", "k3.1-pro"]));
        // 同一个 Key 换模型，而且 Key 已被桌面端加密：也要换掉
        std::fs::write(&paths.byok, r#"{"sealed":"b64"}"#).unwrap();
        assert!(apply(&with_model("sk-b", "glm-5.3-flash"), &paths).unwrap());
        assert_eq!(models_at(&paths), json!(["mine", "glm-5.3-flash"]));
        assert_eq!(json_at(&paths.byok)["sealed"], "b64");
        assert!(!apply(&with_model("sk-b", "glm-5.3-flash"), &paths).unwrap());
        // 用户自己加过的模型：用它，但不算我们的
        apply(&with_model("sk-b", "mine"), &paths).unwrap();
        assert_eq!(models_at(&paths), json!(["mine"]));
        assert!(release(&paths).unwrap());
        assert_eq!(models_at(&paths), json!(["mine"]));

        apply(&with_model("sk-a", "deepseek-flash"), &paths).unwrap();
        std::fs::write(&paths.model_catalog, "{}").unwrap();
        assert!(release(&paths).unwrap());
        assert_eq!(models_at(&paths), json!(["mine"]));
        assert!(!paths.model_catalog.exists());
    }

    #[test]
    fn a_broken_model_list_does_not_keep_the_key_in_the_desktop() {
        let (_dir, paths) = desktop(Some(EMPTY_BYOK));
        apply(&target("sk-a"), &paths).unwrap();
        std::fs::write(&paths.run_modes, "{oops").unwrap();
        assert!(release(&paths).unwrap());
        assert_eq!(json_at(&paths.byok)["openAIKey"], "");
        assert_eq!(std::fs::read_to_string(&paths.run_modes).unwrap(), "{oops");
        assert!(!paths.state().exists());
    }

    #[test]
    fn a_failed_state_write_restores_the_original_file() {
        let (_dir, paths) = desktop(Some(EMPTY_BYOK));
        // 状态文件的位置被目录占着，写不进去
        std::fs::create_dir(paths.state()).unwrap();
        let map = json!({"openAIKey": "sk-a"}).as_object().unwrap().clone();
        assert!(write_byok(&paths, &map, &ByokState::of(&target("sk-a"), None)).is_err());
        assert_eq!(std::fs::read_to_string(&paths.byok).unwrap(), EMPTY_BYOK);
    }

    #[test]
    fn only_openai_format_cards_with_a_key_can_be_synced() {
        let synced = from_provider(&provider(
            "grok-4.7",
            "responses",
            json!({"apiFormat": "openai_chat"}),
        ))
        .ok()
        .unwrap();
        assert!(synced == target("sk-relay"));

        for (model, backend, meta) in [
            ("claude-sonnet-5-6", "responses", json!({})),
            ("gemini-3.5-pro", "responses", json!({})),
            ("grok-4.7", "messages", json!({})),
            ("grok-4.7", "responses", json!({"apiFormat": "anthropic"})),
            (
                "grok-4.7",
                "responses",
                json!({"apiFormat": "gemini_native"}),
            ),
            ("grok-4.7", "responses", json!({"isFullUrl": true})),
            (
                "grok-4.7",
                "responses",
                json!({"providerType": "codex_oauth"}),
            ),
        ] {
            let err = from_provider(&provider(model, backend, meta.clone()))
                .err()
                .expect("unsupported");
            assert_eq!(code(&err), ERR_UNSUPPORTED, "{model} {backend} {meta}");
        }
        let mut local = provider("grok-4.7", "responses", json!({}));
        let config = local.settings_config["config"].as_str().unwrap();
        local.settings_config =
            json!({"config": config.replace("https://relay.test", "http://127.0.0.1:8080")});
        assert_eq!(code(&from_provider(&local).err().unwrap()), ERR_UNSUPPORTED);
        let empty = Provider::with_id("x".into(), "X".into(), json!({"config": ""}), None);
        assert_eq!(code(&from_provider(&empty).err().unwrap()), ERR_UNSUPPORTED);
    }
}
