//! Session objects share the existing WebDAV/S3 transport and credentials.
use super::{listing, Backend, MAX_DEVICES};
use crate::{
    services::{
        s3::{self, S3Credentials},
        webdav,
    },
    settings::{self, S3SyncSettings, WebDavSyncSettings},
};

const MAX_LISTING_BYTES: usize = 1024 * 1024;

pub(super) enum Storage {
    Webdav(WebDavSyncSettings),
    S3(S3SyncSettings),
}

impl Storage {
    pub fn load(backend: Backend) -> Result<Self, String> {
        let storage = match backend {
            Backend::Webdav => Self::Webdav(
                settings::get_webdav_sync_settings().ok_or("Configure WebDAV in Settings first")?,
            ),
            Backend::S3 => {
                Self::S3(settings::get_s3_sync_settings().ok_or("Configure S3 in Settings first")?)
            }
        };
        match &storage {
            Self::Webdav(s) => s.validate(),
            Self::S3(s) => s.validate(),
        }?;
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

    fn s3_credentials(s: &S3SyncSettings) -> S3Credentials {
        S3Credentials {
            access_key_id: s.access_key_id.clone(),
            secret_access_key: s.secret_access_key.clone(),
            region: s.region.clone(),
            bucket: s.bucket.clone(),
            endpoint: s.endpoint.clone(),
        }
    }

    pub async fn get(&self, name: &str, max: usize) -> Result<Option<Vec<u8>>, String> {
        let segments = self.segments(name);
        let result = match self {
            Self::Webdav(s) => {
                webdav::get_bytes(
                    &webdav::build_remote_url(&s.base_url, &segments)?,
                    &webdav::auth_from_credentials(&s.username, &s.password),
                    max,
                )
                .await
            }
            Self::S3(s) => {
                s3::get_object(&Self::s3_credentials(s), &s3::object_path(&segments), max).await
            }
        }?;
        Ok(result.map(|(bytes, _)| bytes))
    }

    pub async fn put(
        &self,
        name: &str,
        bytes: Vec<u8>,
        previous: &mut Vec<String>,
    ) -> Result<(), String> {
        let segments = self.segments(name);
        match self {
            Self::Webdav(s) => {
                let auth = webdav::auth_from_credentials(&s.username, &s.password);
                // Reuse the common parent of consecutive uploads in this batch.
                let directory = &segments[..segments.len() - 1];
                let common = directory
                    .iter()
                    .zip(previous.iter())
                    .take_while(|(a, b)| a == b)
                    .count();
                let base = webdav::build_remote_url(&s.base_url, &directory[..common])?;
                webdav::ensure_remote_directories(&base, &directory[common..], &auth).await?;
                *previous = directory.to_vec();
                webdav::put_bytes(
                    &webdav::build_remote_url(&s.base_url, &segments)?,
                    &auth,
                    bytes,
                    "application/octet-stream",
                )
                .await
            }
            Self::S3(s) => {
                s3::put_object(
                    &Self::s3_credentials(s),
                    &s3::object_path(&segments),
                    bytes,
                    "application/octet-stream",
                )
                .await
            }
        }
        .map_err(Into::into)
    }

    pub async fn indexes(&self) -> Result<Vec<String>, String> {
        // Both the WebDAV collection and the S3 prefix need a trailing slash.
        let mut segments = self.segments("indexes");
        segments.push(String::new());
        let mut names = match self {
            Self::Webdav(s) => {
                let url = webdav::build_remote_url(&s.base_url, &segments)?;
                let auth = webdav::auth_from_credentials(&s.username, &s.password);
                let Some(xml) = webdav::list_directory(&url, &auth, MAX_LISTING_BYTES).await?
                else {
                    return Ok(Vec::new());
                };
                listing::names(&xml, b"href", None, MAX_DEVICES)?
            }
            Self::S3(s) => {
                let prefix = segments.join("/");
                let xml = s3::list_objects(
                    &Self::s3_credentials(s),
                    &prefix,
                    MAX_DEVICES + 1,
                    MAX_LISTING_BYTES,
                )
                .await?;
                listing::names(&xml, b"Key", Some(&prefix), MAX_DEVICES)?
            }
        };
        names.retain(|name| {
            name.strip_suffix(".bin")
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
        });
        Ok(names)
    }
}
