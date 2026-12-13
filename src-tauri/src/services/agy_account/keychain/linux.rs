use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use secret_service::{
    blocking::{Collection, Item, SecretService},
    EncryptionType, Error,
};

use super::AgyLoginStore;
use crate::error::AppError;

const LOGIN_COLLECTION: &str = "/org/freedesktop/secrets/collection/login";
const CONTENT_TYPE: &str = "text/plain; charset=utf-8";

/// agy 在 WSL 下即使有 Secret Service 也使用 CLI 自己的令牌文件，并跟随 `--gemini_dir`。
pub(super) struct WslToken;

impl WslToken {
    pub(super) fn for_kernel(release: &str) -> Option<Self> {
        release
            .to_ascii_lowercase()
            .contains("microsoft")
            .then_some(Self)
    }

    fn path(&self) -> PathBuf {
        crate::agy_config::agy_dir().join("antigravity-oauth-token")
    }

    // 原子写会跟随软链接，删除却会移除链接本身，统一只接受普通文件。
    fn validate(path: &Path) -> Result<(), AppError> {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() => Ok(()),
            Ok(_) => Err(AppError::io(path, ErrorKind::InvalidInput.into())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(AppError::io(path, e)),
        }
    }
}

impl AgyLoginStore for WslToken {
    fn read(&self) -> Result<Option<String>, AppError> {
        let path = self.path();
        Self::validate(&path)?;
        match fs::read_to_string(&path) {
            Ok(raw) => Ok((!raw.trim().is_empty()).then_some(raw)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(AppError::io(&path, e)),
        }
    }

    fn write(&self, value: &str) -> Result<(), AppError> {
        let path = self.path();
        Self::validate(&path)?;
        crate::config::write_text_file_private(&path, value)
    }

    fn delete(&self) -> Result<(), AppError> {
        let path = self.path();
        Self::validate(&path)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(AppError::io(&path, e)),
        }
    }
}

/// Antigravity CLI（go-keyring）优先用 `login` 集合，Desktop 用 Secret Service 默认集合；
/// 两边指向同一路径时去重为 1 个，不同时按 `[login, default]` 顺序一并处理。
fn candidate_collections<'a>(secrets: &'a SecretService<'a>) -> Result<Vec<Collection<'a>>, Error> {
    let mut collections = Vec::with_capacity(2);
    if let Some(login) = secrets
        .get_all_collections()?
        .into_iter()
        .find(|collection| collection.collection_path.as_str() == LOGIN_COLLECTION)
    {
        collections.push(login);
    }
    match secrets.get_default_collection() {
        Ok(default) => {
            let duplicate = collections.iter().any(|existing| {
                existing.collection_path.as_str() == default.collection_path.as_str()
            });
            if !duplicate {
                collections.push(default);
            }
        }
        Err(_) if !collections.is_empty() => {}
        Err(error) => return Err(error),
    }
    Ok(collections)
}

fn unlock_collection(collection: &Collection<'_>, allow_unlock: bool) -> Result<(), Error> {
    if collection.is_locked()? {
        if !allow_unlock {
            return Err(Error::Locked);
        }
        collection.unlock()?;
    }
    Ok(())
}

fn attributes<'a>(service: &'a str, account: &'a str) -> HashMap<&'a str, &'a str> {
    HashMap::from([("service", service), ("username", account)])
}

fn ensure_unlocked(item: &Item<'_>, allow_unlock: bool) -> Result<(), Error> {
    if item.is_locked()? {
        if !allow_unlock {
            return Err(Error::Locked);
        }
        item.unlock()?;
    }
    Ok(())
}

pub(super) fn read(
    service: &str,
    account: &str,
    allow_unlock: bool,
) -> Result<Option<String>, AppError> {
    let read_secret = || {
        let secrets = SecretService::connect(EncryptionType::Dh)?;
        let collections = candidate_collections(&secrets)?;
        let attrs = attributes(service, account);
        let mut locked = false;
        for collection in collections {
            match unlock_collection(&collection, allow_unlock) {
                Ok(()) => {}
                Err(Error::Locked) => {
                    locked = true;
                    continue;
                }
                Err(error) => return Err(error),
            }
            if let Some(item) = collection.search_items(attrs.clone())?.into_iter().next() {
                ensure_unlocked(&item, allow_unlock)?;
                return item.get_secret().map(Some);
            }
        }
        if locked {
            Err(Error::Locked)
        } else {
            Ok(None)
        }
    };
    read_secret()
        .map_err(|error: Error| secret_service_error("读取", &error))?
        .map(|bytes| {
            String::from_utf8(bytes)
                .map_err(|_| AppError::Config("Antigravity 登录数据不是 UTF-8".into()))
        })
        .transpose()
}

pub(super) fn write(service: &str, account: &str, value: &str) -> Result<(), AppError> {
    let write_secret = || {
        let secrets = SecretService::connect(EncryptionType::Dh)?;
        let collections = candidate_collections(&secrets)?;
        let attrs = attributes(service, account);
        let mut updated = false;
        for collection in &collections {
            unlock_collection(collection, true)?;
            if let Some(item) = collection.search_items(attrs.clone())?.first() {
                ensure_unlocked(item, true)?;
                item.set_secret(value.as_bytes(), CONTENT_TYPE)?;
                updated = true;
            }
        }
        if !updated {
            let label = format!("Password for '{account}' on '{service}'");
            for collection in &collections {
                collection.create_item(
                    &label,
                    attrs.clone(),
                    value.as_bytes(),
                    true,
                    CONTENT_TYPE,
                )?;
            }
        }
        Ok(())
    };
    write_secret().map_err(|error| secret_service_error("写入", &error))
}

pub(super) fn delete(service: &str, account: &str) -> Result<(), AppError> {
    let delete_secret = || {
        let secrets = SecretService::connect(EncryptionType::Dh)?;
        let collections = candidate_collections(&secrets)?;
        let attrs = attributes(service, account);
        for collection in &collections {
            unlock_collection(collection, true)?;
            for item in collection.search_items(attrs.clone())? {
                item.delete()?;
            }
        }
        Ok(())
    };
    delete_secret().map_err(|error| secret_service_error("清除", &error))
}

fn secret_service_error(operation: &str, error: &Error) -> AppError {
    AppError::Config(format!(
        "{operation} Antigravity 登录失败（Linux Secret Service）：{error}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[serial_test::serial]
    fn wsl_login_uses_the_cli_token_instead_of_secret_service() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let home = crate::test_support::TestHome::new();
        assert!(WslToken::for_kernel("6.8.0-45-generic").is_none());
        let login = super::super::SystemKeychain {
            wsl_token: WslToken::for_kernel("6.18.58.1-microsoft-standard-WSL2\n"),
            ..super::super::SystemKeychain::agy()
        };
        assert!(login.wsl_token.is_some());
        let path = home
            .path()
            .join(".gemini/antigravity-cli/antigravity-oauth-token");
        assert!(login.read_for_switch().unwrap().is_none());

        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "").unwrap();
        assert!(login.read().unwrap().is_none());
        assert!(login.read_for_switch().unwrap().is_none());
        fs::write(&path, "  \n\t\r\n ").unwrap();
        assert!(login.read().unwrap().is_none());

        let token = r#"{"token":{"refresh_token":"fixture"}}"#;
        login.write(token).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), token);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(login.read().unwrap().as_deref(), Some(token));
        login.delete().unwrap();
        assert!(!path.exists());
        login.delete().unwrap();

        symlink(home.path().join(".gemini/oauth_creds.json"), &path).unwrap();
        assert!(login.read().is_err());
        assert!(login.write(token).is_err());
        assert!(login.delete().is_err());
        assert!(fs::symlink_metadata(&path).is_ok());
    }

    #[test]
    #[serial_test::serial]
    fn wsl_login_follows_custom_agy_config_dir_dynamically() {
        let home = crate::test_support::TestHome::new();
        // 先实例化再改设置，验证运行时修改 agy_config_dir 立即生效。
        let login = super::super::SystemKeychain::wsl_for_test();

        let default_path = home
            .path()
            .join(".gemini/antigravity-cli/antigravity-oauth-token");
        let default_token = r#"{"token":{"refresh_token":"default-home"}}"#;
        login.write(default_token).unwrap();
        assert_eq!(fs::read_to_string(&default_path).unwrap(), default_token);

        let custom_root = home.path().join("custom root");
        let mut settings = crate::settings::get_settings();
        settings.agy_config_dir = Some(
            custom_root
                .join("antigravity-cli")
                .to_string_lossy()
                .into_owned(),
        );
        crate::settings::update_settings(settings).unwrap();

        let custom_path = custom_root.join("antigravity-cli/antigravity-oauth-token");
        assert!(login.read().unwrap().is_none());
        let custom_token = r#"{"token":{"refresh_token":"custom-dir"}}"#;
        login.write(custom_token).unwrap();
        assert_eq!(fs::read_to_string(&custom_path).unwrap(), custom_token);
        assert_eq!(login.read().unwrap().as_deref(), Some(custom_token));
        assert_eq!(fs::read_to_string(&default_path).unwrap(), default_token);

        login.delete().unwrap();
        assert!(!custom_path.exists());
        assert_eq!(fs::read_to_string(&default_path).unwrap(), default_token);
    }

    #[test]
    #[ignore = "requires an unlocked desktop Secret Service"]
    fn linux_secret_service_round_trip() {
        let service = format!("cc-switch-agy-selftest-{}", uuid::Uuid::new_v4());
        let account = "probe";
        let first = r#"{"test":"one"}"#;
        let second = r#"{"test":"two"}"#;
        let result = (|| {
            let missing = read(&service, account, false)?;
            write(&service, account, first)?;
            let created = read(&service, account, false)?;
            write(&service, account, second)?;
            let updated = read(&service, account, true)?;
            Ok::<_, AppError>((missing, created, updated))
        })();

        let secrets = SecretService::connect(EncryptionType::Dh).unwrap();
        for collection in candidate_collections(&secrets).unwrap() {
            unlock_collection(&collection, true).unwrap();
            for item in collection
                .search_items(attributes(&service, account))
                .unwrap()
            {
                item.delete().unwrap();
            }
        }
        let (missing, created, updated) = result.unwrap();
        assert!(missing.is_none());
        assert_eq!(created.as_deref(), Some(first));
        assert_eq!(updated.as_deref(), Some(second));
    }
}
