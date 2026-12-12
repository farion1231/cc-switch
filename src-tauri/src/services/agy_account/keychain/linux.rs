use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

use secret_service::{
    blocking::{Collection, Item, SecretService},
    EncryptionType, Error,
};

use super::AgyLoginStore;
use crate::error::AppError;

const LOGIN_COLLECTION: &str = "/org/freedesktop/secrets/collection/login";
const CONTENT_TYPE: &str = "text/plain; charset=utf-8";

/// agy 1.5 在 WSL 下直接用 CLI 的登录文件，即使 D-Bus 上有可用的钥匙串。
fn is_wsl(release: &str) -> bool {
    release.to_ascii_lowercase().contains("microsoft")
}

fn service_absent(error: &Error) -> bool {
    match error {
        Error::Unavailable => true,
        Error::Zbus(zbus::Error::MethodError(name, ..)) => matches!(
            name.as_str(),
            "org.freedesktop.DBus.Error.ServiceUnknown"
                | "org.freedesktop.DBus.Error.NameHasNoOwner"
        ),
        Error::ZbusFdo(
            zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_),
        ) => true,
        _ => false,
    }
}

/// 仅在 agy 选择文件模式时返回 None。空条目、锁定、拒绝授权和已连接后的
/// 读写失败都不能让旧文件里的账号重新生效。
fn connect(operation: &str) -> Result<Option<SecretService<'static>>, AppError> {
    if fs::read_to_string("/proc/sys/kernel/osrelease").is_ok_and(|release| is_wsl(&release)) {
        return Ok(None);
    }
    match SecretService::connect(EncryptionType::Dh) {
        Ok(secrets) => Ok(Some(secrets)),
        Err(error) if service_absent(&error) => Ok(None),
        Err(error) => Err(secret_service_error(operation, &error)),
    }
}

/// 与 Desktop 的 jetski-standalone-oauth-token 以及 Gemini CLI 的 oauth_creds.json 无关。
struct CliTokenFile(PathBuf);

impl CliTokenFile {
    fn current() -> Result<Self, AppError> {
        let path = crate::agy_config::agy_dir().join("antigravity-oauth-token");
        // 私有原子写会跟随软链接，而 remove_file 会删除链接本身，拒绝这种不一致。
        match fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_file() => {
                return Err(AppError::localized(
                    "agy.account.invalid_token_file",
                    "Antigravity CLI 登录凭据不是普通文件",
                    "The Antigravity CLI sign-in must be stored in a regular file.",
                ));
            }
            Err(error) if error.kind() != ErrorKind::NotFound => {
                return Err(AppError::io(&path, error))
            }
            _ => {}
        }
        Ok(Self(path))
    }
}

impl AgyLoginStore for CliTokenFile {
    fn read(&self) -> Result<Option<String>, AppError> {
        match fs::read_to_string(&self.0) {
            Ok(raw) => Ok(Some(raw)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(AppError::io(&self.0, error)),
        }
    }

    fn write(&self, value: &str) -> Result<(), AppError> {
        crate::config::write_text_file_private(&self.0, value)
    }

    fn delete(&self) -> Result<(), AppError> {
        match fs::remove_file(&self.0) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(AppError::io(&self.0, error)),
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
    let Some(secrets) = connect("读取")? else {
        return CliTokenFile::current()?.read();
    };
    read_secret(&secrets, service, account, allow_unlock)
}

fn read_secret(
    secrets: &SecretService<'_>,
    service: &str,
    account: &str,
    allow_unlock: bool,
) -> Result<Option<String>, AppError> {
    let read_bytes = || {
        let collections = candidate_collections(secrets)?;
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
    read_bytes()
        .map_err(|error: Error| secret_service_error("读取", &error))?
        .map(|bytes| {
            String::from_utf8(bytes)
                .map_err(|_| AppError::Config("Antigravity 登录数据不是 UTF-8".into()))
        })
        .transpose()
}

pub(super) fn write(service: &str, account: &str, value: &str) -> Result<(), AppError> {
    let Some(secrets) = connect("写入")? else {
        return CliTokenFile::current()?.write(value);
    };
    write_secret(&secrets, service, account, value)
}

fn write_secret(
    secrets: &SecretService<'_>,
    service: &str,
    account: &str,
    value: &str,
) -> Result<(), AppError> {
    let upsert = || {
        let collections = candidate_collections(secrets)?;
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
    upsert().map_err(|error| secret_service_error("写入", &error))
}

pub(super) fn delete(service: &str, account: &str) -> Result<(), AppError> {
    let Some(secrets) = connect("清除")? else {
        return CliTokenFile::current()?.delete();
    };
    let delete_secret = || {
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
    fn wsl_and_missing_service_are_distinct_from_keyring_failures() {
        assert!(is_wsl("6.18.58.1-microsoft-standard-WSL2\n"));
        assert!(is_wsl("4.4.0-19041-Microsoft"));
        assert!(!is_wsl("6.8.0-45-generic"));
        assert!(service_absent(&Error::Unavailable));
        assert!(service_absent(&Error::ZbusFdo(
            zbus::fdo::Error::ServiceUnknown(String::new())
        )));
        for error in [
            Error::Locked,
            Error::Prompt,
            Error::NoResult,
            Error::ZbusFdo(zbus::fdo::Error::AccessDenied(String::new())),
            Error::ZbusFdo(zbus::fdo::Error::Timeout(String::new())),
        ] {
            assert!(!service_absent(&error));
        }
    }

    #[test]
    #[serial_test::serial]
    fn cli_token_file_is_private_and_does_not_follow_links() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let home = crate::test_support::TestHome::new();
        let file = CliTokenFile::current().unwrap();
        let path = home
            .path()
            .join(".gemini/antigravity-cli/antigravity-oauth-token");
        assert_eq!(file.0, path);
        assert!(file.read().unwrap().is_none());
        file.delete().unwrap();
        file.write("first").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        file.write("second").unwrap();
        assert_eq!(file.read().unwrap().as_deref(), Some("second"));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        file.delete().unwrap();
        symlink(home.path().join(".gemini/oauth_creds.json"), path).unwrap();
        assert!(CliTokenFile::current().is_err());
    }

    #[test]
    #[ignore = "requires an unlocked desktop Secret Service"]
    fn linux_secret_service_round_trip() {
        let service = format!("cc-switch-agy-selftest-{}", uuid::Uuid::new_v4());
        let account = "probe";
        let first = r#"{"test":"one"}"#;
        let second = r#"{"test":"two"}"#;
        let secrets = SecretService::connect(EncryptionType::Dh).unwrap();
        let result = (|| {
            let missing = read_secret(&secrets, &service, account, false)?;
            write_secret(&secrets, &service, account, first)?;
            let created = read_secret(&secrets, &service, account, false)?;
            write_secret(&secrets, &service, account, second)?;
            let updated = read_secret(&secrets, &service, account, true)?;
            Ok::<_, AppError>((missing, created, updated))
        })();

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
