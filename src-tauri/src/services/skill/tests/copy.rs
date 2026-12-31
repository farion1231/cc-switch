use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
#[test]
#[serial_test::serial]
fn external_links_survive_copy_uninstall_and_restore_without_copying_targets() {
    use std::os::unix::fs::symlink;

    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _pi = crate::pi_config::test_support::TestAgentDir::new();
    let _method = SyncMethodGuard::set(&_home, SyncMethod::Copy);
    let db = Arc::new(Database::memory().unwrap());
    let mut skill = poisoned_skill("local:demo", "demo");
    skill.apps.claude = true;
    db.save_skill(&skill).unwrap();
    let source = SkillService::get_ssot_dir().unwrap().join("demo");
    let native = SkillService::get_app_skills_dir(&AppType::Claude)
        .unwrap()
        .join("demo");
    write_skill(&native, "outdated");
    write_skill(&source, "demo");
    let manifest = source.join("instructions.md");
    fs::rename(source.join("SKILL.md"), &manifest).unwrap();
    symlink(&manifest, source.join("SKILL.md")).unwrap();
    let interpreter = home.path().join("system-python");
    fs::write(&interpreter, "outside").unwrap();
    let bin = source.join(".venv/bin");
    fs::create_dir_all(&bin).unwrap();
    symlink(&interpreter, bin.join("python3")).unwrap();
    symlink("python3", bin.join("python")).unwrap();
    symlink("../missing", source.join("dangling")).unwrap();
    let check_links = |dir: &Path| {
        assert_eq!(
            fs::read_link(dir.join(".venv/bin/python3")).unwrap(),
            interpreter
        );
        assert_eq!(
            fs::read_link(dir.join(".venv/bin/python")).unwrap(),
            Path::new("python3")
        );
        assert_eq!(
            fs::read_link(dir.join("dangling")).unwrap(),
            Path::new("../missing")
        );
    };
    SkillService::sync_to_app_dir("demo", &AppType::Claude).unwrap();
    check_links(&native);
    let removed = SkillService::uninstall(&db, &skill.id).unwrap();
    assert!(!source.exists() && !native.exists());
    check_links(&PathBuf::from(removed.backup_path.unwrap()).join("skill"));
    let backup = SkillService::list_backups().unwrap().pop().unwrap();
    SkillService::restore_from_backup(&db, &backup.backup_id, &AppType::Claude).unwrap();
    assert_eq!(fs::read_link(source.join("SKILL.md")).unwrap(), manifest);
    check_links(&source);
    check_links(&native);
    assert_eq!(fs::read_to_string(&interpreter).unwrap(), "outside");
}

#[cfg(unix)]
#[test]
#[serial_test::serial]
fn backup_cleanup_keeps_the_new_snapshot_even_with_future_timestamps() {
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let skill = poisoned_skill("local:demo", "demo");
    write_skill(&SkillService::get_ssot_dir().unwrap().join("demo"), "demo");
    let root = SkillService::get_backup_dir().unwrap();
    let unrelated = root.join("notes");
    fs::create_dir(&unrelated).unwrap();
    fs::write(unrelated.join("meta.json"), "{}").unwrap();
    for _ in 0..SKILL_BACKUP_RETAIN_COUNT {
        let dir = SkillService::create_uninstall_backup(&skill)
            .unwrap()
            .unwrap();
        fs::File::open(dir)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(3600))
            .unwrap();
    }
    let latest = SkillService::create_uninstall_backup(&skill)
        .unwrap()
        .unwrap();
    assert!(latest.join("skill/SKILL.md").is_file());
    assert!(SkillService::delete_backup(".").is_err());
    assert!(unrelated.is_dir());
    assert_eq!(
        fs::read_dir(root).unwrap().count(),
        SKILL_BACKUP_RETAIN_COUNT + 1
    );
}

#[test]
#[serial_test::serial]
fn failed_copy_does_not_interrupt_import_or_migration_or_create_a_phantom_row() {
    for mode in ["import", "migration", "snapshot"] {
        let home = tempdir().unwrap();
        let _home = TestHomeGuard::set(home.path());
        let _scope = crate::scope::enable_only_for_test(&[AppType::Claude]);
        let db = Arc::new(Database::memory().unwrap());
        let app = SkillService::get_app_skills_dir(&AppType::Claude).unwrap();
        let ssot = SkillService::get_ssot_dir().unwrap();
        let names = ["a", "b", "c"];
        for name in names {
            write_skill(&app.join(name), name);
        }
        #[cfg(unix)]
        {
            let bin = app.join("c/.venv/bin");
            fs::create_dir_all(&bin).unwrap();
            let python = home.path().join("python3");
            fs::write(&python, "outside").unwrap();
            std::os::unix::fs::symlink(python, bin.join("python3")).unwrap();
        }
        SkillService::create_symlink(&app.join("b"), &app.join("b/cycle")).unwrap();
        if mode == "import" {
            let selections = names.map(|name| ImportSkillSelection {
                directory: name.into(),
                apps: SkillApps::only(&AppType::Claude),
            });
            let error = SkillService::import_from_apps(&db, selections.into()).unwrap_err();
            assert!(error.to_string().contains("Imported 2 Skills"));
            assert!(error.to_string().contains("b:"));
        } else {
            if mode == "snapshot" {
                let rows =
                    names.map(|name| serde_json::json!({"directory": name, "app_type": "claude"}));
                db.set_setting(
                    "skills_ssot_migration_snapshot",
                    &serde_json::to_string(&rows).unwrap(),
                )
                .unwrap();
            }
            assert_eq!(migrate_skills_to_ssot(&db).unwrap(), 2);
        }
        #[cfg(unix)]
        assert_eq!(
            fs::read_link(ssot.join("c/.venv/bin/python3")).unwrap(),
            home.path().join("python3")
        );
        for name in names {
            assert_eq!(ssot.join(name).exists(), name != "b", "{mode}: {name}");
            assert_eq!(
                db.get_installed_skill(&format!("local:{name}"))
                    .unwrap()
                    .is_some(),
                name != "b"
            );
            assert!(app.join(name).join("SKILL.md").is_file());
        }
    }
}

#[cfg(unix)]
#[test]
#[serial_test::serial]
fn imported_directory_aliases_survive_cloud_archive_and_restore() {
    use crate::services::webdav_sync::archive::{restore_skills_zip, zip_skills_ssot};
    use std::os::unix::fs::symlink;

    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _scope = crate::scope::enable_only_for_test(&[AppType::Claude, AppType::Agy]);
    let _pi = crate::pi_config::test_support::TestAgentDir::new();
    let db = Arc::new(Database::memory().unwrap());
    let source = SkillService::get_app_skills_dir(&AppType::Claude)
        .unwrap()
        .join("demo");
    let native = SkillService::get_app_skills_dir(&AppType::Agy)
        .unwrap()
        .join("demo");
    write_skill(&source, "demo");
    fs::create_dir(source.join("assets")).unwrap();
    fs::write(source.join("assets/x.md"), "content").unwrap();
    for alias in ["00-docs", "docs"] {
        symlink("assets", source.join(alias)).unwrap();
    }
    symlink("assets/x.md", source.join("intro.md")).unwrap();
    let selection = ImportSkillSelection {
        directory: "demo".into(),
        apps: SkillApps::only(&AppType::Agy),
    };
    assert_eq!(
        SkillService::import_from_apps(&db, vec![selection])
            .unwrap()
            .len(),
        1
    );
    let ssot = SkillService::get_ssot_dir().unwrap().join("demo");
    assert!(native.join("docs").is_symlink());
    let zip = home.path().join("skills.zip");
    zip_skills_ssot(&zip).unwrap();
    fs::remove_dir_all(&ssot).unwrap();
    restore_skills_zip(&fs::read(&zip).unwrap()).unwrap();
    for dir in ["assets", "00-docs", "docs"] {
        let path = ssot.join(dir).join("x.md");
        assert_eq!(fs::read_to_string(&path).unwrap(), "content", "{path:?}");
    }
    assert!(!ssot.join("docs").is_symlink());
    assert_eq!(
        fs::read_to_string(ssot.join("intro.md")).unwrap(),
        "content"
    );
    // An expanded alias can also have diverged independently of its old target.
    fs::write(ssot.join("docs/x.md"), "changed").unwrap();
    assert!(SkillService::sync_to_app_dir("demo", &AppType::Agy).is_err());
    fs::write(ssot.join("docs/x.md"), "content").unwrap();
    // A real edit after restore must still prevent all destructive operations.
    fs::write(native.join("docs/x.md"), "user edit").unwrap();
    assert!(SkillService::sync_to_app_dir("demo", &AppType::Agy).is_err());
    assert!(SkillService::toggle_app(&db, "local:demo", &AppType::Agy, false).is_err());
    assert!(SkillService::uninstall(&db, "local:demo").is_err());
    assert_eq!(
        fs::read_to_string(native.join("assets/x.md")).unwrap(),
        "user edit"
    );
    fs::write(native.join("assets/x.md"), "content").unwrap();
    SkillService::sync_to_app_dir("demo", &AppType::Agy).unwrap();
    // Each operation must work independently, even before the first resync.
    let reset_native = || {
        SkillService::replace_dir_staged(&source, &native).unwrap();
        assert!(native.join("docs").is_symlink());
    };
    reset_native();
    SkillService::toggle_app(&db, "local:demo", &AppType::Agy, false).unwrap();
    assert!(!native.exists());
    SkillService::toggle_app(&db, "local:demo", &AppType::Agy, true).unwrap();
    reset_native();
    SkillService::uninstall(&db, "local:demo").unwrap();
    assert!(!native.exists() && !ssot.exists());
}

#[cfg(unix)]
#[test]
#[serial_test::serial]
fn external_references_survive_import_copy_and_cloud_restore() {
    use crate::services::webdav_sync::archive::{restore_skills_zip, zip_skills_ssot};
    use std::os::unix::fs::symlink;
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _scope = crate::scope::enable_only_for_test(&[AppType::Agy, AppType::Codex]);
    let _method = SyncMethodGuard::set(&_home, SyncMethod::Copy);
    let db = Arc::new(Database::memory().unwrap());
    let app = SkillService::get_app_skills_dir(&AppType::Agy).unwrap();
    let source = app.join("demo");
    let shared = app.parent().unwrap().join("shared");
    let notes = home.path().join("notes");
    write_skill(&source, "demo");
    fs::create_dir_all(&shared).unwrap();
    fs::create_dir(app.join("_shared")).unwrap();
    fs::create_dir(&notes).unwrap();
    fs::write(shared.join("ref.md"), "ref").unwrap();
    fs::write(app.join("_shared/common.md"), "common").unwrap();
    fs::write(notes.join("n.md"), "note").unwrap();
    fs::write(notes.join(".env"), "private").unwrap();
    symlink("n.md", notes.join("intro.md")).unwrap();
    symlink("../../shared/ref.md", source.join("ref.md")).unwrap();
    symlink("../_shared/common.md", source.join("common.md")).unwrap();
    symlink(&notes, source.join("notes")).unwrap();
    let hidden = home.path().join(".local-only");
    fs::write(&hidden, "local").unwrap();
    symlink(&hidden, source.join("private.txt")).unwrap();
    let selection = ImportSkillSelection {
        directory: "demo".into(),
        apps: SkillApps {
            agy: true,
            codex: true,
            ..Default::default()
        },
    };
    let imported = SkillService::import_from_apps(&db, vec![selection]).unwrap();
    assert_eq!(imported.len(), 1);
    let ssot = SkillService::get_ssot_dir().unwrap().join("demo");
    let native = SkillService::get_app_skills_dir(&AppType::Codex)
        .unwrap()
        .join("demo");
    let check = |dir: &Path| {
        assert!(!dir.join("notes/.env").exists());
        for (name, value) in [
            ("ref.md", "ref"),
            ("common.md", "common"),
            ("notes/n.md", "note"),
            ("notes/intro.md", "note"),
        ] {
            assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), value);
        }
    };
    check(&ssot);
    check(&native);
    assert!(source.join("notes").is_symlink());
    assert!(notes.join(".env").is_file());
    assert_eq!(fs::read_link(ssot.join("private.txt")).unwrap(), hidden);
    let zip = home.path().join("skills.zip");
    zip_skills_ssot(&zip).unwrap();
    fs::remove_dir_all(app).unwrap();
    fs::remove_dir_all(notes).unwrap();
    fs::remove_dir_all(shared).unwrap();
    restore_skills_zip(&fs::read(zip).unwrap()).unwrap();
    check(&ssot);
    assert!(!ssot.join("private.txt").exists());
    assert!(!ssot.join("ref.md").is_symlink() && !ssot.join("notes").is_symlink());
}

#[cfg(unix)]
#[test]
#[serial_test::serial]
fn import_skips_an_invalid_manifest_when_another_app_has_the_skill() {
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _scope = crate::scope::enable_only_for_test(&[AppType::Claude, AppType::Codex]);
    let db = Arc::new(Database::memory().unwrap());
    let invalid = SkillService::get_app_skills_dir(&AppType::Claude)
        .unwrap()
        .join("demo");
    fs::create_dir_all(&invalid).unwrap();
    std::os::unix::fs::symlink("gone.md", invalid.join("SKILL.md")).unwrap();
    let valid = SkillService::get_app_skills_dir(&AppType::Codex)
        .unwrap()
        .join("demo");
    write_skill(&valid, "valid");
    let selection = ImportSkillSelection {
        directory: "demo".into(),
        apps: SkillApps::default(),
    };
    let imported = SkillService::import_from_apps(&db, vec![selection]).unwrap();
    assert_eq!(imported[0].name, "valid");
    assert!(invalid.join("SKILL.md").is_symlink());
}

#[cfg(unix)]
#[test]
#[serial_test::serial]
fn backup_from_app_restores_relative_manifest_after_original_directory_is_gone() {
    use std::os::unix::fs::symlink;
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _pi = crate::pi_config::test_support::TestAgentDir::new();
    let db = Arc::new(Database::memory().unwrap());
    let app = SkillService::get_app_skills_dir(&AppType::Claude).unwrap();
    let original = app.join("demo");
    fs::create_dir_all(&original).unwrap();
    write_skill(&app.join("shared"), "shared");
    symlink("../shared/SKILL.md", original.join("SKILL.md")).unwrap();
    fs::write(original.join("data"), "original").unwrap();
    symlink(original.join("data"), original.join("alias")).unwrap();
    let skill = poisoned_skill("local:demo", "demo");
    let backup = SkillService::create_uninstall_backup(&skill)
        .unwrap()
        .unwrap();
    assert_eq!(
        fs::read_link(backup.join("skill/SKILL.md")).unwrap(),
        Path::new("../shared/SKILL.md")
    );
    fs::remove_dir_all(&original).unwrap();
    let backup_id = backup.file_name().unwrap().to_str().unwrap();
    SkillService::restore_from_backup(&db, backup_id, &AppType::Agy).unwrap();
    let ssot = SkillService::get_ssot_dir().unwrap().join("demo");
    assert!(SkillService::paths_alias(
        &ssot.join("SKILL.md"),
        &app.join("shared/SKILL.md")
    ));
    assert_eq!(fs::read_to_string(ssot.join("alias")).unwrap(), "original");
}

#[cfg(unix)]
#[test]
#[serial_test::serial]
fn storage_migration_rebases_links_before_removing_the_old_root() {
    use std::os::unix::fs::symlink;
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _location = StorageLocationGuard::set(&_home, SkillStorageLocation::CcSwitch);
    let _pi = crate::pi_config::test_support::TestAgentDir::new();
    let db = Arc::new(Database::memory().unwrap());
    let mut skill = poisoned_skill("local:demo", "demo");
    skill.apps.agy = true;
    db.save_skill(&skill).unwrap();
    let ssot = SkillService::get_ssot_dir().unwrap();
    let source = ssot.join("demo");
    write_skill(&source, "demo");
    fs::write(ssot.join("shared.md"), "shared").unwrap();
    fs::create_dir(source.join("docs")).unwrap();
    symlink("../../shared.md", source.join("docs/ref.md")).unwrap();
    symlink(source.join("SKILL.md"), source.join("docs/intro.md")).unwrap();
    SkillService::sync_to_app_dir("demo", &AppType::Agy).unwrap();
    let result = SkillService::migrate_storage(&db, SkillStorageLocation::Unified).unwrap();
    assert_eq!(result.migrated_count, 1);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(!source.exists());
    let migrated = SkillService::get_ssot_dir().unwrap().join("demo");
    let native = SkillService::get_app_skills_dir(&AppType::Agy)
        .unwrap()
        .join("demo");
    for dir in [migrated, native] {
        assert_eq!(
            fs::read_to_string(dir.join("docs/ref.md")).unwrap(),
            "shared"
        );
        assert!(SkillService::paths_alias(
            &dir.join("docs/intro.md"),
            &dir.join("SKILL.md")
        ));
    }
}

#[cfg(unix)]
#[test]
#[serial_test::serial]
fn external_manifest_supports_discovery_import_migration_sync_and_restore() {
    use std::os::unix::fs::symlink;
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _scope = crate::scope::enable_only_for_test(&[AppType::Claude, AppType::Agy]);
    let _pi = crate::pi_config::test_support::TestAgentDir::new();
    let db = Arc::new(Database::memory().unwrap());
    let dotfiles = home.path().join(".dotfiles");
    write_skill(&dotfiles, "dotfiles");
    let manifest = dotfiles.join("SKILL.md");
    let app = SkillService::get_app_skills_dir(&AppType::Claude).unwrap();
    let source = app.join("demo");
    fs::create_dir_all(&source).unwrap();
    symlink(&manifest, source.join("SKILL.md")).unwrap();
    assert_eq!(SkillService::scan_unmanaged(&db).unwrap().len(), 1);
    let selection = ImportSkillSelection {
        directory: "demo".into(),
        apps: SkillApps::default(),
    };
    let imported = SkillService::import_from_apps(&db, vec![selection]).unwrap();
    assert_eq!(imported[0].name, "dotfiles");
    let ssot = SkillService::get_ssot_dir().unwrap().join("demo");
    fs::remove_dir_all(&ssot).unwrap();
    db.set_setting(
        "skills_ssot_migration_snapshot",
        r#"[{"directory":"demo","app_type":"claude"},{"directory":"missing","app_type":"claude"}]"#,
    )
    .unwrap();
    assert_eq!(migrate_skills_to_ssot(&db).unwrap(), 1);
    assert_eq!(
        fs::read(ssot.join("SKILL.md")).unwrap(),
        fs::read(&manifest).unwrap()
    );
    assert!(db.get_installed_skill("local:missing").unwrap().is_none());
    // Also exercise a manually linked manifest in the SSOT itself.
    fs::remove_file(ssot.join("SKILL.md")).unwrap();
    symlink(&manifest, ssot.join("SKILL.md")).unwrap();
    write_skill(&dotfiles, "updated");
    assert_eq!(SkillService::refresh_local_skill_metadata(&db).unwrap(), 1);
    assert_eq!(
        db.get_installed_skill("local:demo").unwrap().unwrap().name,
        "updated"
    );
    SkillService::toggle_app(&db, "local:demo", &AppType::Agy, true).unwrap();
    SkillService::uninstall(&db, "local:demo").unwrap();
    let backup = SkillService::list_backups().unwrap().pop().unwrap();
    SkillService::restore_from_backup(&db, &backup.backup_id, &AppType::Agy).unwrap();
    assert_eq!(fs::read_link(ssot.join("SKILL.md")).unwrap(), manifest);
    assert!(manifest.is_file());
}

#[test]
#[serial_test::serial]
fn cleanup_does_not_delete_unowned_directories_matching_the_naming_scheme() {
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _scope = crate::scope::enable_only_for_test(&[AppType::Agy]);
    let ssot = SkillService::get_ssot_dir().unwrap();
    let app = SkillService::get_app_skills_dir(&AppType::Agy).unwrap();
    let nonce = (SystemTime::now() - Duration::from_secs(48 * 3600))
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let legacy = app.join(format!(".notes.tmp-4194303-{nonce}"));
    let same_slug_different_content = app.join(format!(".shared.tmp-4194303-{nonce}"));
    let edited_tail = app.join(format!(".long.tmp-4194303-{nonce}"));
    let header = "x".repeat(65536);
    write_skill(&ssot.join("long"), &format!("{header}original"));
    write_skill(&edited_tail, &format!("{header}edited"));
    let unmarked = app.join(".cc-switch-copy-4194303-abcdef012345/new");
    write_skill(&ssot.join("shared"), "official skill");
    for path in [&legacy, &same_slug_different_content, &unmarked] {
        write_skill(path, "my notes");
    }
    SkillService::cleanup_stale_skill_copies();
    assert!(legacy.join("SKILL.md").is_file());
    assert!(same_slug_different_content.join("SKILL.md").is_file());
    assert!(edited_tail.join("SKILL.md").is_file());
    assert!(unmarked.join("SKILL.md").is_file());
}

#[cfg(unix)]
#[test]
#[serial_test::serial]
fn copy_mode_supports_in_tree_links_on_resync_and_keeps_user_edits() {
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _method = SyncMethodGuard::set(&_home, SyncMethod::Copy);
    let source = SkillService::get_ssot_dir().unwrap().join("demo");
    let native = SkillService::get_app_skills_dir(&AppType::Agy)
        .unwrap()
        .join("demo");
    write_skill(&source, "demo");
    fs::create_dir(source.join("assets")).unwrap();
    fs::write(source.join("assets/example.txt"), "example").unwrap();
    std::os::unix::fs::symlink("assets/example.txt", source.join("example.txt")).unwrap();
    std::os::unix::fs::symlink(source.join("assets/example.txt"), source.join("abs.txt")).unwrap();
    std::os::unix::fs::symlink("assets", source.join("docs")).unwrap();
    for _ in 0..2 {
        SkillService::sync_to_app_dir("demo", &AppType::Agy).unwrap();
        for file in ["example.txt", "abs.txt", "docs/example.txt"] {
            assert_eq!(fs::read_to_string(native.join(file)).unwrap(), "example");
        }
        assert!(fs::read_link(native.join("abs.txt")).unwrap().is_relative());
    }
    fs::write(native.join("example.txt"), "user edit").unwrap();
    assert!(SkillService::sync_to_app_dir("demo", &AppType::Agy).is_err());
    assert_eq!(
        fs::read_to_string(native.join("example.txt")).unwrap(),
        "user edit"
    );
    assert_eq!(
        fs::read_to_string(source.join("assets/example.txt")).unwrap(),
        "example"
    );

    // 跳出 Skill 根目录再绕回的相对链接必须被拒绝。
    let bounce_dest = home.path().join("bounce-copy");
    std::os::unix::fs::symlink("../demo/assets/example.txt", source.join("bounce.txt")).unwrap();
    assert!(SkillService::copy_dir_recursive(&source, &bounce_dest).is_err());
    assert!(!bounce_dest.exists());
}

#[test]
#[serial_test::serial]
fn zip_install_does_not_replace_an_unregistered_directory() {
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().unwrap());
    let existing = SkillService::get_ssot_dir().unwrap().join("demo");
    fs::create_dir_all(&existing).unwrap();
    fs::write(existing.join("notes"), "my notes").unwrap();
    let zip = home.path().join("demo.zip");
    fs::write(&zip, build_skills_zip(&["demo"])).unwrap();
    let result = SkillService::install_from_zip(&db, &zip, &AppType::Claude);
    assert_eq!(
        fs::read_to_string(existing.join("notes")).unwrap(),
        "my notes"
    );
    assert!(result.is_err());
}

#[test]
#[serial_test::serial]
fn zip_install_skips_duplicate_install_names_within_same_archive() {
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().unwrap());
    let zip = home.path().join("dup.zip");
    fs::write(&zip, build_skills_zip(&["a/demo", "b/Demo"])).unwrap();

    let result = SkillService::install_from_zip(&db, &zip, &AppType::Claude).unwrap();
    assert_eq!(result.installed.len(), 1);
    assert_eq!(result.installed[0].directory, "demo");
    assert_eq!(
        result.skipped,
        vec![ZipSkippedSkill {
            directory: "Demo".to_string(),
            existing_id: "local:demo".to_string(),
            existing_name: "a/demo".to_string(),
        }]
    );
}

#[test]
#[serial_test::serial]
fn startup_cleans_interrupted_copy_but_keeps_the_only_rollback_copy() {
    const CHILD: &str = "CC_SWITCH_TEST_INTERRUPTED_SKILL_COPY";
    if let Some(app) = std::env::var_os(CHILD) {
        let partial = copy_staging::create(Path::new(&app)).unwrap();
        let rollback = copy_staging::create(Path::new(&app)).unwrap();
        write_skill(&partial.path().join("new"), "partial");
        write_skill(&rollback.path().join("old"), "recover");
        // 模拟更新重启：直接退出，不运行两个 TempDir 的析构函数。
        std::process::exit(0);
    }
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _scope = crate::scope::enable_only_for_test(&[AppType::Agy]);
    let app = SkillService::get_app_skills_dir(&AppType::Agy).unwrap();
    fs::create_dir_all(&app).unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("startup_cleans_interrupted_copy_but_keeps_the_only_rollback_copy")
        .env(CHILD, &app)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(fs::read_dir(&app).unwrap().count(), 2);
    {
        let _disabled = crate::scope::disable_features_for_test(&[Feature::Skills]);
        SkillService::cleanup_stale_skill_copies();
        assert_eq!(fs::read_dir(&app).unwrap().count(), 2);
    }
    let active = copy_staging::create(&app).unwrap();
    write_skill(&active.path().join("new"), "active");
    SkillService::cleanup_stale_skill_copies();
    assert!(active.path().join("new/SKILL.md").is_file());
    active.close().unwrap();
    let remaining: Vec<_> = fs::read_dir(&app).unwrap().collect();
    assert_eq!(remaining.len(), 1);
    assert!(remaining[0]
        .as_ref()
        .unwrap()
        .path()
        .join("old/SKILL.md")
        .is_file());
}

#[test]
#[serial_test::serial]
fn resync_reclaims_only_abandoned_skill_copies() {
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _scope = crate::scope::enable_only_for_test(&[AppType::Agy]);
    let db = Arc::new(Database::memory().unwrap());
    let app = SkillService::get_app_skills_dir(&AppType::Agy).unwrap();
    let disabled = SkillService::get_app_skills_dir(&AppType::Claude).unwrap();
    #[cfg(windows)]
    let mut child = std::process::Command::new("cmd")
        .args(["/C", "exit 0"])
        .spawn()
        .unwrap();
    #[cfg(not(windows))]
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let dead = child.id();
    child.wait().unwrap();
    let live = std::process::id();
    let now = UNIX_EPOCH.elapsed().unwrap();
    let nonce = (now - Duration::from_secs(48 * 3600)).as_nanos();
    let ssot = SkillService::get_ssot_dir().unwrap();
    let ssot_skill = ssot.join("demo.v2");
    write_skill(&ssot_skill, "demo v2");
    fs::write(ssot_skill.join("partial"), b"interrupted-full-content").unwrap();
    let name = format!(".demo.v2.tmp-{dead}-{nonce}");
    let orphan = app.join(&name);
    fs::create_dir_all(&orphan).unwrap();
    fs::write(orphan.join("partial"), b"interrupted").unwrap();
    let recent = app.join(format!(".demo.v2.tmp-{dead}-{}", now.as_nanos()));
    fs::create_dir_all(&recent).unwrap();
    fs::write(recent.join("partial"), b"interrupted").unwrap();
    let keep = [
        disabled.join(&name),
        app.join(format!(".demo.tmp-{live}-{nonce}")),
        app.join(format!("demo.tmp-{dead}-{nonce}")),
        app.join(format!(".demo.tmp-{dead}-{nonce}.bak")),
        app.join(format!(".demo.tmp-{dead}-123")),
        app.join(format!(".demo.tmp-0-{nonce}")),
        app.join(format!(".tmp-{dead}-{nonce}")),
        app.join(format!(".user files.tmp-{dead}-{nonce}")),
        app.join("demo"),
    ];
    for dir in &keep {
        write_skill(dir, "keep");
    }
    let file = app.join(format!(".file.tmp-{dead}-{nonce}"));
    fs::write(&file, "keep").unwrap();
    let link = app.join(format!(".link.tmp-{dead}-{nonce}"));
    SkillService::create_symlink(&app.join("demo"), &link).unwrap();

    let result = SkillService::resync_all_apps(&db);
    assert!(result.iter().all(|outcome| outcome.ok));
    assert!(!orphan.exists(), "orphan survived resync: {orphan:?}");
    assert!(recent.join("partial").exists());
    for dir in keep {
        assert!(dir.join("SKILL.md").is_file(), "removed {dir:?}");
    }
    assert!(file.is_file());
    assert!(SkillService::is_symlink(&link));
}

#[test]
fn copy_preserves_external_directory_links_and_rejects_cycles_before_replacement() {
    let root = tempdir().unwrap();
    let source = root.path().join("source");
    let external = root.path().join("external");
    let dest = root.path().join("app/demo");
    write_skill(&source, "new");
    write_skill(&external, "outside");
    write_skill(&dest, "old");
    fs::create_dir(source.join("nested")).unwrap();
    SkillService::create_symlink(&external, &source.join("nested/link")).unwrap();

    SkillService::replace_dir_staged(&source, &dest).unwrap();
    assert!(SkillService::is_symlink(&dest.join("nested/link")));
    assert!(SkillService::paths_alias(
        &external,
        &dest.join("nested/link")
    ));
    let old = fs::read(dest.join("SKILL.md")).unwrap();
    write_skill(&source, "next");
    SkillService::create_symlink(&source, &source.join("nested/cycle")).unwrap();
    assert!(SkillService::replace_dir_staged(&source, &dest).is_err());
    assert_eq!(fs::read(dest.join("SKILL.md")).unwrap(), old);
    assert_eq!(fs::read_dir(dest.parent().unwrap()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn local_copy_preserves_external_file_link_but_archive_extraction_rejects_it() {
    let root = tempdir().unwrap();
    let source = root.path().join("source");
    write_skill(&source, "demo");
    fs::write(root.path().join("outside"), "outside").unwrap();
    std::os::unix::fs::symlink("../outside", source.join("link")).unwrap();
    let plain = root.path().join("app/plain");
    let snapshot = root.path().join("backup/snapshot");
    let budgeted = root.path().join("budgeted");
    SkillService::copy_dir_recursive(&source, &plain).unwrap();
    SkillService::copy_dir_snapshot(&source, &snapshot).unwrap();
    let archive = SkillService::copy_dir_within_budget(&source, &budgeted, &mut 0);
    assert!(fs::read_link(plain.join("link")).unwrap().is_absolute());
    assert_eq!(fs::read_to_string(plain.join("link")).unwrap(), "outside");
    assert_eq!(
        fs::read_link(snapshot.join("link")).unwrap(),
        Path::new("../outside")
    );
    assert!(archive.is_err());
    assert!(!budgeted.join("link").exists());
}

#[test]
fn hashing_never_descends_into_a_link_cycle() {
    let root = tempdir().unwrap();
    let source = root.path().join("source");
    write_skill(&source, "demo");
    let before = SkillService::compute_dir_hash(&source).unwrap();
    SkillService::create_symlink(&source, &source.join("cycle")).unwrap();
    assert_eq!(SkillService::compute_dir_hash(&source).unwrap(), before);
    let dest = root.path().join("copy");
    let error = SkillService::copy_dir_recursive(&source, &dest).unwrap_err();
    assert!(error.to_string().contains("cycle"));
    assert!(!dest.exists());
}

#[test]
fn recursive_skill_discovery_does_not_enter_directory_links() {
    let root = tempdir().unwrap();
    let source = root.path().join("repo");
    let external = root.path().join("external");
    let local = source.join("local");
    write_skill(&external, "external");
    write_skill(&local, "local");
    SkillService::create_symlink(&external, &source.join("alias")).unwrap();
    write_skill(&external.join("nested"), "nested");
    #[cfg(unix)]
    std::os::unix::fs::symlink(external.join("SKILL.md"), source.join("SKILL.md")).unwrap();
    assert!(SkillService::find_skill_dir_by_name(&source, "alias").is_none());
    assert!(SkillService::resolve_skill_source_dir(&source, "alias/nested").is_none());
    assert_eq!(SkillService::scan_skills_in_dir(&source).unwrap(), [local]);
    let mut skills = Vec::new();
    SkillService::new()
        .scan_dir_recursive(&source, &source, &repo("org", "repo", true), &mut skills)
        .unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].directory, "local");
}

#[cfg(unix)]
#[test]
#[serial_test::serial]
fn resync_keeps_a_disabled_apps_external_link_even_when_contents_match() {
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _scope = crate::scope::enable_only_for_test(&[AppType::Claude]);
    let db = Arc::new(Database::memory().unwrap());
    let mut skill = poisoned_skill("local:demo", "demo");
    skill.apps.claude = false;
    db.save_skill(&skill).unwrap();
    let source = SkillService::get_ssot_dir().unwrap().join("demo");
    let native = SkillService::get_app_skills_dir(&AppType::Claude)
        .unwrap()
        .join("demo");
    let dotfiles = home.path().join("dotfiles");
    write_skill(&source, "demo");
    write_skill(&dotfiles, "demo");
    fs::create_dir_all(&native).unwrap();
    std::os::unix::fs::symlink(dotfiles.join("SKILL.md"), native.join("SKILL.md")).unwrap();
    SkillService::sync_to_app(&db, &AppType::Claude).unwrap();
    assert!(native.join("SKILL.md").is_symlink());
    for app in [AppType::Pi, AppType::Omp] {
        assert!(
            SkillService::inspect_pi_skill_destination(&source, &native, "demo", &app).is_err()
        );
    }
}
