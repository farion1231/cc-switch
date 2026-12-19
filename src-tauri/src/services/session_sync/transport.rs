//! Session objects share the existing WebDAV/S3 transport and credentials.
use super::*;
use crate::services::{
    s3::{self, S3Credentials},
    webdav,
};

pub(super) enum Storage {
    Webdav(crate::settings::WebDavSyncSettings),
    S3(crate::settings::S3SyncSettings),
}
impl Storage {
    pub fn load(backend: Backend) -> Result<Self, String> {
        let storage = match backend {
            Backend::Webdav => Self::Webdav(
                crate::settings::get_webdav_sync_settings()
                    .ok_or("Configure WebDAV in Settings first")?,
            ),
            Backend::S3 => Self::S3(
                crate::settings::get_s3_sync_settings().ok_or("Configure S3 in Settings first")?,
            ),
        };
        match &storage {
            Self::Webdav(s) => s.validate(),
            Self::S3(s) => s.validate(),
        }
        .map_err(|e| e.to_string())?;
        if storage.passphrase().is_empty() {
            return Err(
                "Set the cloud data encryption key in Settings before syncing sessions".into(),
            );
        }
        Ok(storage)
    }
    pub fn passphrase(&self) -> &str {
        match self {
            Self::Webdav(s) => s.encryption_key.trim(),
            Self::S3(s) => s.encryption_key.trim(),
        }
    }
    pub fn identity(&self) -> String {
        let text = match self {
            Self::Webdav(s) => format!(
                "webdav\n{}\n{}\n{}\n{}",
                s.base_url, s.username, s.remote_root, s.profile
            ),
            Self::S3(s) => format!(
                "s3\n{}\n{}\n{}\n{}",
                s.endpoint, s.bucket, s.remote_root, s.profile
            ),
        };
        super::digest(text.as_bytes())
    }
    fn segments(&self, name: &str) -> Vec<String> {
        let (root, profile) = match self {
            Self::Webdav(s) => (&s.remote_root, &s.profile),
            Self::S3(s) => (&s.remote_root, &s.profile),
        };
        webdav::path_segments(root)
            .chain(["sessions", "v1"])
            .chain(webdav::path_segments(profile))
            .chain(webdav::path_segments(name))
            .map(str::to_string)
            .collect()
    }
    fn s3_credentials(s: &crate::settings::S3SyncSettings) -> S3Credentials {
        S3Credentials {
            access_key_id: s.access_key_id.clone(),
            secret_access_key: s.secret_access_key.clone(),
            region: s.region.clone(),
            bucket: s.bucket.clone(),
            endpoint: s.endpoint.clone(),
        }
    }
    pub async fn get(&self, name: &str, max: usize) -> Result<Option<Vec<u8>>, String> {
        let result = match self {
            Self::Webdav(s) => {
                webdav::get_bytes(
                    &webdav::build_remote_url(&s.base_url, &self.segments(name))
                        .map_err(|e| e.to_string())?,
                    &webdav::auth_from_credentials(&s.username, &s.password),
                    max,
                )
                .await
            }
            Self::S3(s) => {
                s3::get_object(
                    &Self::s3_credentials(s),
                    &self.segments(name).join("/"),
                    max,
                )
                .await
            }
        };
        result
            .map(|value| value.map(|(b, _)| b))
            .map_err(|e| e.to_string())
    }
    pub async fn put(&self, name: &str, bytes: Vec<u8>) -> Result<(), String> {
        let segments = self.segments(name);
        match self {
            Self::Webdav(s) => {
                let auth = webdav::auth_from_credentials(&s.username, &s.password);
                webdav::ensure_remote_directories(
                    &s.base_url,
                    &segments[..segments.len() - 1],
                    &auth,
                )
                .await
                .map_err(|e| e.to_string())?;
                webdav::put_bytes(
                    &webdav::build_remote_url(&s.base_url, &segments).map_err(|e| e.to_string())?,
                    &auth,
                    bytes,
                    "application/octet-stream",
                )
                .await
            }
            Self::S3(s) => {
                s3::put_object(
                    &Self::s3_credentials(s),
                    &segments.join("/"),
                    bytes,
                    "application/octet-stream",
                )
                .await
            }
        }
        .map_err(|e| e.to_string())
    }
    pub async fn indexes(&self) -> Result<Vec<String>, String> {
        let segments = self.segments("indexes");
        match self {
            Self::Webdav(s) => {
                webdav::list_file_names(
                    &webdav::build_remote_url(&s.base_url, &segments).map_err(|e| e.to_string())?,
                    &webdav::auth_from_credentials(&s.username, &s.password),
                    MAX_DEVICES,
                )
                .await
            }
            Self::S3(s) => {
                s3::list_file_names(
                    &Self::s3_credentials(s),
                    &format!("{}/", segments.join("/")),
                    MAX_DEVICES,
                )
                .await
            }
        }
        .map_err(|e| e.to_string())
        .map(|names| {
            names
                .into_iter()
                .filter(|name| {
                    name.strip_suffix(".bin")
                        .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
                })
                .collect()
        })
    }
}
