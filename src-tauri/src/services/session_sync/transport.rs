use std::collections::BTreeSet;
use std::time::Duration;

use futures::StreamExt;
use quick_xml::{events::Event, Reader};
use reqwest::{Method, StatusCode};

use crate::services::webdav::{
    auth_from_credentials, build_remote_url, ensure_remote_directories, get_bytes, path_segments,
    webdav_status_error, WebDavAuth,
};
use crate::settings::WebDavSyncSettings;

use super::{
    crypto::{random_salt, SessionKey},
    MAX_ARCHIVE_BYTES,
};

#[cfg(test)]
#[path = "transport_tests.rs"]
mod integration_tests;

const MAX_LIST_BYTES: usize = 2 * 1024 * 1024;
const MAX_REVISIONS: usize = 200;

pub(super) struct SessionStorage {
    settings: WebDavSyncSettings,
    segments: Vec<String>,
    auth: WebDavAuth,
}

pub(super) fn validate_revision(revision: &str) -> Result<(), String> {
    if revision.len() != 64
        || !revision
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err("Invalid session revision".into());
    }
    Ok(())
}

impl SessionStorage {
    pub(super) fn new(settings: WebDavSyncSettings) -> Result<Self, String> {
        let mut segments: Vec<String> = path_segments(&settings.remote_root)
            .map(str::to_string)
            .collect();
        segments.push("sessions-v1".into());
        segments.extend(path_segments(&settings.profile).map(str::to_string));
        if segments
            .iter()
            .any(|s| s == "." || s == ".." || s.contains('\\'))
        {
            return Err("Invalid session storage path".into());
        }
        let auth = auth_from_credentials(&settings.username, &settings.password);
        Ok(Self {
            settings,
            segments,
            auth,
        })
    }

    fn url(&self, name: &str) -> Result<String, String> {
        let mut segments = self.segments.clone();
        if !name.is_empty() {
            segments.push(name.to_string());
        }
        build_remote_url(&self.settings.base_url, &segments).map_err(|e| e.to_string())
    }

    async fn create(&self, name: &str, data: Vec<u8>) -> Result<bool, String> {
        let url = self.url(name)?;
        let mut request = crate::proxy::http_client::no_redirect_for_url(&url)?
            .put(&url)
            .header("If-None-Match", "*")
            .header("Content-Type", "application/octet-stream")
            .timeout(Duration::from_secs(120))
            .body(data);
        if let Some((user, password)) = &self.auth {
            request = request.basic_auth(user, password.as_deref());
        }
        let response = request
            .send()
            .await
            .map_err(|_| "Unable to upload the encrypted session")?;
        if response.status() == StatusCode::PRECONDITION_FAILED {
            return Ok(false);
        }
        if response.status().is_success() {
            return Ok(true);
        }
        Err(webdav_status_error("PUT", response.status(), &url).to_string())
    }

    pub(super) async fn salt(&self) -> Result<Vec<u8>, String> {
        ensure_remote_directories(&self.settings.base_url, &self.segments, &self.auth)
            .await
            .map_err(|e| e.to_string())?;
        let url = self.url("salt")?;
        let existing = get_bytes(&url, &self.auth, 16)
            .await
            .map_err(|e| e.to_string())?;
        let bytes = match existing {
            Some((bytes, _)) => bytes,
            None => {
                self.create("salt", random_salt()?.to_vec()).await?;
                get_bytes(&url, &self.auth, 16)
                    .await
                    .map_err(|e| e.to_string())?
                    .ok_or("Missing session encryption salt")?
                    .0
            }
        };
        if bytes.len() != 16 {
            return Err("Invalid session encryption salt".into());
        }
        // A server that ignores conditional writes must not initialize an
        // encrypted library: concurrent devices could otherwise replace its salt.
        if self.create("salt", bytes.clone()).await? {
            return Err(
                "Session sync requires WebDAV conditional PUT support (If-None-Match)".into(),
            );
        }
        Ok(bytes)
    }

    pub(super) async fn verify_key(&self, key: &SessionKey) -> Result<(), String> {
        const CHECK: &[u8] = b"cc-switch/session-sync/key-check/v1";
        self.create("key-check", key.seal(CHECK)?).await?;
        let bytes = get_bytes(&self.url("key-check")?, &self.auth, 256)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("Missing session encryption key check")?
            .0;
        if key.open(&bytes)? != CHECK {
            return Err("Invalid session encryption key check".into());
        }
        Ok(())
    }

    pub(super) async fn put(&self, revision: &str, bytes: Vec<u8>) -> Result<(), String> {
        validate_revision(revision)?;
        self.create(&format!("{revision}.bin"), bytes)
            .await
            .map(|_| ())
    }

    pub(super) async fn get(&self, revision: &str) -> Result<Vec<u8>, String> {
        validate_revision(revision)?;
        get_bytes(
            &self.url(&format!("{revision}.bin"))?,
            &self.auth,
            MAX_ARCHIVE_BYTES + 64,
        )
        .await
        .map_err(|e| e.to_string())?
        .map(|(bytes, _)| bytes)
        .ok_or_else(|| "Remote session revision is no longer available".into())
    }

    pub(super) async fn revisions(&self) -> Result<Vec<String>, String> {
        let url = format!("{}/", self.url("")?.trim_end_matches('/'));
        let mut request = crate::proxy::http_client::no_redirect_for_url(&url)?
            .request(Method::from_bytes(b"PROPFIND").unwrap(), &url)
            .header("Depth", "1").header("Content-Type", "application/xml")
            .timeout(Duration::from_secs(60))
            .body(r#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/></d:prop></d:propfind>"#);
        if let Some((user, password)) = &self.auth {
            request = request.basic_auth(user, password.as_deref());
        }
        let response = request
            .send()
            .await
            .map_err(|_| "Unable to list remote sessions")?;
        if !response.status().is_success() {
            return Err(webdav_status_error("PROPFIND", response.status(), &url).to_string());
        }
        if response
            .content_length()
            .is_some_and(|len| len > MAX_LIST_BYTES as u64)
        {
            return Err("Remote session listing is too large".into());
        }
        let mut stream = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| "Unable to read remote session listing")?;
            if bytes.len() + chunk.len() > MAX_LIST_BYTES {
                return Err("Remote session listing is too large".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        parse_revisions(&bytes)
    }
}

fn parse_revisions(bytes: &[u8]) -> Result<Vec<String>, String> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(true);
    let mut in_href = false;
    let mut revisions = BTreeSet::new();
    loop {
        match reader
            .read_event()
            .map_err(|_| "Invalid WebDAV session listing")?
        {
            Event::Start(tag) if tag.local_name().as_ref() == b"href" => in_href = true,
            Event::End(tag) if tag.local_name().as_ref() == b"href" => in_href = false,
            Event::Text(text) if in_href => {
                let href = text.decode().map_err(|_| "Invalid WebDAV session path")?;
                if let Some(revision) = href.rsplit('/').next().and_then(|s| s.strip_suffix(".bin"))
                {
                    if validate_revision(revision).is_ok() {
                        revisions.insert(revision.to_string());
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if revisions.len() > MAX_REVISIONS {
        return Err(
            "This session library exceeds the 200-revision limit. Use another WebDAV profile"
                .into(),
        );
    }
    Ok(revisions.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_only_valid_immutable_revisions_and_deduplicates() {
        let revision = "a".repeat(64);
        let xml = format!(
            r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/sync/{revision}.bin</d:href></d:response><d:response><d:href>/sync/salt</d:href></d:response><d:response><d:href>/sync/{revision}.bin</d:href></d:response><d:response><d:href>/sync/../bad.bin</d:href></d:response></d:multistatus>"#
        );
        assert_eq!(parse_revisions(xml.as_bytes()).unwrap(), vec![revision]);
        for invalid in ["../x", "", &"A".repeat(64), &"a".repeat(65)] {
            assert!(validate_revision(invalid).is_err());
        }
    }
}
