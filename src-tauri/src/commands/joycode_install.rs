//! 下载并打开 JoyCode 桌面端官方安装器。
//!
//! 桌面端没有可以在终端里执行的安装命令：macOS 发布物是内含 `JoyCode.app.zip`
//! 的「JoyCode Installer.app」，Windows 是 Setup.exe。CC Switch 只负责下载、
//! 校验和解压，并打开官方安装器；真正写入 `/Applications` 仍由安装器完成，
//! 因为它还要处理旧版迁移、IDE 保留等只有官方安装器知道的事情。

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use futures::StreamExt;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

const RELEASE_BASE: &str = "https://aichat.s3.cn-north-1.jdcloud-oss.com/JoyCode-Desktop";
const PROGRESS_EVENT: &str = "joycode-installer-progress";
const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
/// 官方安装器当前约 400 MB；留足余量，同时避免清单被篡改后写满磁盘。
const MAX_INSTALLER_BYTES: u64 = 1_500_000_000;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);

/// 同一时间只允许一个下载；再点一次安装按钮时直接告诉用户正在下载。
static INSTALL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
#[derive(Debug, Deserialize)]
struct ReleaseManifest {
    #[serde(deserialize_with = "release_version")]
    version: Version,
    #[serde(default)]
    installer_url: Option<String>,
    #[serde(default)]
    download_url: Option<String>,
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    #[serde(default)]
    installer_sha256: Option<String>,
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    #[serde(default)]
    setup_sha256: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    #[serde(default)]
    installer_size: Option<u64>,
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    #[serde(default)]
    setup_size: Option<u64>,
    #[serde(default)]
    size: Option<u64>,
}

fn release_version<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Version, D::Error> {
    let raw = String::deserialize(deserializer)?;
    Version::parse(raw.strip_prefix('v').unwrap_or(&raw)).map_err(serde::de::Error::custom)
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallerProgress {
    downloaded: u64,
    total: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstallerLaunch {
    version: Version,
    path: String,
}

fn manifest_url() -> Result<&'static str, String> {
    #[cfg(target_os = "macos")]
    {
        if cfg!(target_arch = "aarch64") {
            return Ok(concat!(
                "https://aichat.s3.cn-north-1.jdcloud-oss.com/JoyCode-Desktop/",
                "latest-darwin-aarch64.json"
            ));
        }
        if cfg!(target_arch = "x86_64") {
            return Ok(concat!(
                "https://aichat.s3.cn-north-1.jdcloud-oss.com/JoyCode-Desktop/",
                "latest-darwin-x86_64.json"
            ));
        }
        Err("JoyCode 桌面端暂不支持当前 macOS 架构".into())
    }
    #[cfg(target_os = "windows")]
    {
        if cfg!(target_arch = "x86_64") {
            return Ok(concat!(
                "https://aichat.s3.cn-north-1.jdcloud-oss.com/JoyCode-Desktop/",
                "latest-windows-x86_64.json"
            ));
        }
        Err("JoyCode 桌面端暂不支持当前 Windows 架构".into())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Err("JoyCode 桌面端自动安装暂不支持当前系统".into())
    }
}

/// 安装包地址、SHA-256 和大小。macOS 用 installer_*，Windows 用 setup_*；
/// 两者的 `sha256` 都是另一份 zip 包的校验值，不能拿来验安装器。
fn installer_artifact(manifest: &ReleaseManifest) -> Result<(String, String, Option<u64>), String> {
    #[cfg(target_os = "macos")]
    let (url, sha, size) = (
        manifest
            .installer_url
            .clone()
            .or_else(|| manifest.download_url.clone()),
        manifest
            .installer_sha256
            .clone()
            .or_else(|| manifest.sha256.clone()),
        manifest.installer_size.or(manifest.size),
    );
    #[cfg(target_os = "windows")]
    let (url, sha, size) = (
        manifest
            .download_url
            .clone()
            .or_else(|| manifest.installer_url.clone()),
        manifest
            .setup_sha256
            .clone()
            .or_else(|| manifest.sha256.clone()),
        manifest.setup_size.or(manifest.size),
    );
    #[cfg(not(any(target_os = "macos", windows)))]
    let (url, sha, size): (Option<String>, Option<String>, Option<u64>) = {
        let _ = manifest;
        (None, None, None)
    };

    let url = url.ok_or("JoyCode 发布清单缺少安装包地址")?;
    let sha = sha.ok_or("JoyCode 发布清单缺少安装包校验值")?;
    if !url
        .strip_prefix(RELEASE_BASE)
        .is_some_and(|rest| rest.starts_with('/'))
    {
        return Err("JoyCode 安装包地址不在官方发布域内".into());
    }
    let sha = sha.trim().to_ascii_lowercase();
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("JoyCode 发布清单的安装包校验值无效".into());
    }
    Ok((url, sha, size))
}

fn installer_file_name(version: &Version) -> String {
    let ext = if cfg!(target_os = "macos") {
        "zip"
    } else {
        "exe"
    };
    format!(
        "JoyCode-Installer-{version}-{}.{}",
        std::env::consts::ARCH,
        ext
    )
}

fn download_dir() -> PathBuf {
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
        .unwrap_or_else(std::env::temp_dir)
}

async fn fetch_manifest(client: &reqwest::Client, url: &str) -> Result<ReleaseManifest, String> {
    let response = client
        .get(url)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("获取 JoyCode 发布信息失败: {e}"))?
        .error_for_status()
        .map_err(|e| format!("获取 JoyCode 发布信息失败: {e}"))?;
    if response
        .content_length()
        .is_some_and(|len| len > MAX_MANIFEST_BYTES as u64)
    {
        return Err("JoyCode 发布信息异常：文件过大".into());
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|e| format!("读取 JoyCode 发布信息失败: {e}"))?;
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err("JoyCode 发布信息异常：文件过大".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("解析 JoyCode 发布信息失败: {e}"))
}

async fn download_installer(
    app: &AppHandle,
    client: &reqwest::Client,
    url: &str,
    path: &Path,
    expected_sha: &str,
    expected_size: Option<u64>,
) -> Result<(), String> {
    let partial = path.with_extension(format!(
        "{}.part",
        path.extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("download")
    ));
    let response = client
        .get(url)
        .timeout(Duration::from_secs(2 * 60 * 60))
        .send()
        .await
        .map_err(|e| format!("下载 JoyCode 安装包失败: {e}"))?
        .error_for_status()
        .map_err(|e| format!("下载 JoyCode 安装包失败: {e}"))?;
    let total = response.content_length().or(expected_size);
    if total.is_some_and(|total| total > MAX_INSTALLER_BYTES) {
        return Err("JoyCode 安装包异常：文件过大".into());
    }
    let mut file = tokio::fs::File::create(&partial)
        .await
        .map_err(|e| format!("创建安装包文件失败: {e}"))?;
    let mut stream = response.bytes_stream();
    let mut hasher = Sha256::new();
    let mut downloaded = 0u64;
    let mut last_emit = Instant::now() - PROGRESS_INTERVAL;

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("下载 JoyCode 安装包失败: {e}"))?;
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("写入安装包失败: {e}"))?;
        hasher.update(&chunk);
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        if downloaded > MAX_INSTALLER_BYTES {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err("JoyCode 安装包异常：文件过大".into());
        }
        if last_emit.elapsed() >= PROGRESS_INTERVAL {
            let _ = app.emit(PROGRESS_EVENT, InstallerProgress { downloaded, total });
            last_emit = Instant::now();
        }
    }
    file.flush()
        .await
        .map_err(|e| format!("写入安装包失败: {e}"))?;
    drop(file);

    let _ = app.emit(PROGRESS_EVENT, InstallerProgress { downloaded, total });
    let actual = format!("{:x}", hasher.finalize());
    if actual != expected_sha {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err("JoyCode 安装包完整性校验失败，请重试".into());
    }
    tokio::fs::rename(&partial, path)
        .await
        .map_err(|e| format!("保存 JoyCode 安装包失败: {e}"))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn cached_installer(version: &Version) -> Option<PathBuf> {
    let installer = dirs::cache_dir()
        .unwrap_or_else(|| crate::config::get_home_dir().join("Library/Caches"))
        .join("cc-switch")
        .join("joycode-installer")
        .join(version.to_string())
        .join("JoyCode Installer.app");
    installer
        .join("Contents/Info.plist")
        .is_file()
        .then_some(installer)
}

#[cfg(target_os = "macos")]
fn launch_installer(installer: &Path) -> Result<(), String> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg(installer)
        .status()
        .map_err(|e| format!("打开 JoyCode 安装器失败: {e}"))?;
    if !status.success() {
        return Err("打开 JoyCode 安装器失败".into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn open_installer(path: &Path, version: &Version) -> Result<PathBuf, String> {
    let cache = dirs::cache_dir()
        .unwrap_or_else(|| crate::config::get_home_dir().join("Library/Caches"))
        .join("cc-switch")
        .join("joycode-installer")
        .join(version.to_string());
    let installer = cache.join("JoyCode Installer.app");
    // 同一版本的安装器已经解压过就直接复用，避免删除一个仍在运行的安装器窗口。
    if !installer.join("Contents/Info.plist").is_file() {
        let _ = std::fs::remove_dir_all(&cache);
        std::fs::create_dir_all(&cache).map_err(|e| format!("创建安装器目录失败: {e}"))?;

        let status = std::process::Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(path)
            .arg(&cache)
            .status()
            .map_err(|e| format!("解压 JoyCode 安装器失败: {e}"))?;
        if !status.success() {
            return Err("解压 JoyCode 安装器失败".into());
        }
    }

    if !installer.is_dir() {
        return Err("JoyCode 安装包中没有找到安装器".into());
    }
    launch_installer(&installer)?;
    // 安装器自身已包含 JoyCode.app.zip，下载的 400 MB 外层压缩包不再需要。
    if let Err(error) = std::fs::remove_file(path) {
        log::warn!("清理 JoyCode 安装包失败: {error}");
    }
    Ok(installer)
}

#[cfg(target_os = "windows")]
fn open_installer(path: &Path, _version: &Version) -> Result<PathBuf, String> {
    // Setup.exe 自己会请求管理员权限；用 start 让它脱离 CC Switch 的进程树。
    let status = std::process::Command::new("cmd")
        .args(["/C", "start", ""])
        .arg(path)
        .status()
        .map_err(|e| format!("打开 JoyCode 安装器失败: {e}"))?;
    if !status.success() {
        return Err("打开 JoyCode 安装器失败".into());
    }
    Ok(path.to_path_buf())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn open_installer(_path: &Path, _version: &Version) -> Result<PathBuf, String> {
    Err("JoyCode 桌面端自动安装暂不支持当前系统".into())
}

/// 下载 JoyCode 桌面端官方安装器并打开它。
///
/// 返回时只代表安装器已启动，不代表用户已经完成安装；前端可重新探测
/// `is_desktop_app_installed` 或等窗口重新获得焦点后再刷新。
#[tauri::command]
pub(crate) async fn install_joycode_desktop(app: AppHandle) -> Result<InstallerLaunch, String> {
    let _guard = INSTALL_LOCK
        .try_lock()
        .map_err(|_| "正在下载 JoyCode 安装包，请稍候".to_string())?;

    if crate::desktop_app::is_installed("JoyCode") {
        return Err("JoyCode 已经安装".into());
    }

    let manifest_url = manifest_url()?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("初始化下载失败: {e}"))?;
    let manifest = fetch_manifest(&client, manifest_url).await?;
    #[cfg(target_os = "macos")]
    if let Some(installer) = cached_installer(&manifest.version) {
        let path = installer.clone();
        tokio::task::spawn_blocking(move || launch_installer(&path))
            .await
            .map_err(|e| format!("打开 JoyCode 安装器失败: {e}"))??;
        return Ok(InstallerLaunch {
            version: manifest.version,
            path: installer.to_string_lossy().into_owned(),
        });
    }
    let (url, sha, size) = installer_artifact(&manifest)?;

    let dir = download_dir();
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("创建下载目录失败: {e}"))?;
    let path = dir.join(installer_file_name(&manifest.version));
    download_installer(&app, &client, &url, &path, &sha, size).await?;

    let version = manifest.version.clone();
    let installer = tokio::task::spawn_blocking(move || open_installer(&path, &version))
        .await
        .map_err(|e| format!("打开 JoyCode 安装器失败: {e}"))??;
    Ok(InstallerLaunch {
        version: manifest.version,
        path: installer.to_string_lossy().into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installer_file_name_is_platform_specific_and_safe() {
        let manifest: ReleaseManifest = serde_json::from_str(r#"{"version":"v0.8.12"}"#).unwrap();
        let name = installer_file_name(&manifest.version);
        assert!(name.starts_with("JoyCode-Installer-0.8.12-"));
        assert!(name.ends_with(if cfg!(target_os = "macos") {
            ".zip"
        } else {
            ".exe"
        }));
    }

    #[test]
    fn joycode_manifest_requires_a_release_version() {
        let parse = |version| {
            serde_json::from_value::<ReleaseManifest>(serde_json::json!({ "version": version }))
        };
        for raw in ["0.8.12", "v0.8.12-rc.1+build.7"] {
            let version = parse(raw).unwrap().version;
            assert_eq!(version.to_string(), raw.trim_start_matches('v'));
        }
        for raw in [
            "",
            ".",
            "..",
            "/tmp",
            "v1.0.0/name",
            r"1.0.0\name",
            "1.0.0+..",
        ] {
            assert!(parse(raw).is_err(), "{raw}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn artifact_rejects_non_official_hosts() {
        let manifest = ReleaseManifest {
            version: Version::new(9, 9, 9),
            installer_url: Some("https://evil.example.com/JoyCode-Installer.zip".into()),
            download_url: None,
            installer_sha256: Some("a".repeat(64)),
            setup_sha256: None,
            sha256: Some("b".repeat(64)),
            installer_size: None,
            setup_size: None,
            size: None,
        };
        assert!(installer_artifact(&manifest).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn artifact_uses_the_installer_checksum_not_the_package_checksum() {
        let manifest = ReleaseManifest {
            version: Version::new(9, 9, 9),
            installer_url: Some(format!(
                "{RELEASE_BASE}/v9.9.9/darwin-aarch64/JoyCode-Installer-darwin-arm64.zip"
            )),
            download_url: None,
            installer_sha256: Some("a".repeat(64)),
            setup_sha256: None,
            sha256: Some("b".repeat(64)),
            installer_size: Some(123),
            setup_size: None,
            size: Some(456),
        };
        let (_, sha, size) = installer_artifact(&manifest).unwrap();
        assert_eq!(sha, "a".repeat(64));
        assert_eq!(size, Some(123));
    }
}
