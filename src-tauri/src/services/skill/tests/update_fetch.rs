use super::*;

fn service_at(remote: &Path, commit: &str) -> SkillService {
    let service = SkillService {
        repo_fixture: Some(remote.to_path_buf()),
        ..SkillService::new()
    };
    service.update_fetch.set_fixture_commit(commit);
    service
}

fn install_repo_skill(db: &Arc<Database>, owner: &str, directory: &str) -> InstalledSkill {
    let mut skill = poisoned_skill(&format!("{owner}/repo:{directory}"), directory);
    skill.repo_owner = Some(owner.to_string());
    skill.repo_name = Some("repo".to_string());
    skill.repo_branch = Some("main".to_string());
    let local = SkillService::get_ssot_dir()
        .expect("ssot dir")
        .join(directory);
    write_skill(&local, directory);
    skill.content_hash = Some(SkillService::compute_dir_hash(&local).expect("local hash"));
    db.save_skill(&skill).expect("seed installed skill");
    skill
}

fn updated_ids(report: &SkillUpdateCheckResult) -> Vec<String> {
    let mut ids: Vec<String> = report
        .updates
        .iter()
        .map(|update| update.id.clone())
        .collect();
    ids.sort();
    ids
}

#[tokio::test]
#[serial_test::serial]
async fn failed_backup_stops_update_before_replacing_any_files_or_metadata() {
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _pi = crate::pi_config::test_support::TestAgentDir::new();
    let db = Arc::new(Database::memory().unwrap());
    let mut skill = install_repo_skill(&db, "org", "demo");
    skill.apps.agy = true;
    db.save_skill(&skill).unwrap();
    let source = SkillService::get_ssot_dir().unwrap().join("demo");
    fs::write(source.join("notes"), "user notes").unwrap();
    SkillService::sync_to_app_dir("demo", &AppType::Agy).unwrap();
    let native = SkillService::get_app_skills_dir(&AppType::Agy)
        .unwrap()
        .join("demo");
    let remote = tempdir().unwrap();
    write_skill(&remote.path().join("demo"), "updated");
    // A regular file blocks creation of the backup directory even as root.
    fs::write(get_app_config_dir().join("skill-backups"), "occupied").unwrap();
    let result = service_at(remote.path(), &"a".repeat(40))
        .update_skill(&db, &skill.id)
        .await;
    assert!(result.is_err());
    for dir in [&source, &native] {
        assert_eq!(fs::read_to_string(dir.join("notes")).unwrap(), "user notes");
    }
    let unchanged = db.get_installed_skill(&skill.id).unwrap().unwrap();
    assert_eq!(unchanged.content_hash, skill.content_hash);
    assert_eq!(unchanged.updated_at, skill.updated_at);
}

#[cfg(unix)]
#[tokio::test]
#[serial_test::serial]
async fn update_backs_up_user_files_and_external_interpreter_link() {
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _pi = crate::pi_config::test_support::TestAgentDir::new();
    let db = Arc::new(Database::memory().unwrap());
    let skill = install_repo_skill(&db, "org", "demo");
    let source = SkillService::get_ssot_dir().unwrap().join("demo");
    let interpreter = home.path().join("python3");
    fs::write(&interpreter, "external").unwrap();
    fs::create_dir_all(source.join(".venv/bin")).unwrap();
    std::os::unix::fs::symlink(&interpreter, source.join(".venv/bin/python")).unwrap();
    fs::write(source.join("notes"), "user notes").unwrap();
    let remote = tempdir().unwrap();
    write_skill(&remote.path().join("demo"), "updated");
    let updated = service_at(remote.path(), &"a".repeat(40))
        .update_skill(&db, &skill.id)
        .await
        .unwrap();
    assert_eq!(updated.name, "updated");
    let backups = SkillService::list_backups().unwrap();
    assert_eq!(backups.len(), 1);
    let saved = Path::new(&backups[0].backup_path).join("skill");
    assert_eq!(
        fs::read_to_string(saved.join("notes")).unwrap(),
        "user notes"
    );
    assert_eq!(
        fs::read_link(saved.join(".venv/bin/python")).unwrap(),
        interpreter
    );
}

#[tokio::test]
#[serial_test::serial]
async fn update_rebuilds_a_missing_directory_but_keeps_an_unrelated_file() {
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _pi = crate::pi_config::test_support::TestAgentDir::new();
    let db = Arc::new(Database::memory().unwrap());
    let skill = install_repo_skill(&db, "org", "demo");
    let source = SkillService::get_ssot_dir().unwrap().join("demo");
    fs::remove_dir_all(&source).unwrap();
    fs::write(&source, "unrelated file").unwrap();
    let remote = tempdir().unwrap();
    write_skill(&remote.path().join("demo"), "updated");
    let service = service_at(remote.path(), &"a".repeat(40));
    assert!(service.update_skill(&db, &skill.id).await.is_err());
    assert_eq!(fs::read_to_string(&source).unwrap(), "unrelated file");
    fs::remove_file(&source).unwrap();
    assert_eq!(
        service.update_skill(&db, &skill.id).await.unwrap().name,
        "updated"
    );
    assert!(source.join("SKILL.md").is_file());
}

#[tokio::test]
#[serial_test::serial]
async fn unchanged_repo_is_checked_without_downloading_it_again() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));
    let outdated = install_repo_skill(&db, "owner", "alpha");
    install_repo_skill(&db, "owner", "beta");
    let remote = tempdir().expect("remote repo");
    write_skill(&remote.path().join("alpha"), "alpha v2");
    write_skill(&remote.path().join("beta"), "beta");
    let commit = "a".repeat(40);

    let first = service_at(remote.path(), &commit)
        .check_updates_report(&db, None)
        .await
        .expect("first check");
    assert_eq!(updated_ids(&first), vec![outdated.id.clone()]);

    fs::remove_dir_all(remote.path()).expect("make another download impossible");
    let second = service_at(remote.path(), &commit)
        .check_updates_report(&db, None)
        .await
        .expect("second check");
    assert_eq!(second.failures, Vec::new());
    assert_eq!(updated_ids(&second), vec![outdated.id]);
}

#[tokio::test]
#[serial_test::serial]
async fn new_commit_or_new_skill_reads_the_repo_again() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));
    let alpha = install_repo_skill(&db, "owner", "alpha");
    let remote = tempdir().expect("remote repo");
    write_skill(&remote.path().join("alpha"), "alpha");
    write_skill(&remote.path().join("beta"), "beta v2");
    let commit = "a".repeat(40);
    let service = service_at(remote.path(), &commit);

    let report = service.check_updates_report(&db, None).await.unwrap();
    assert_eq!(updated_ids(&report), Vec::<String>::new());

    let beta = install_repo_skill(&db, "owner", "beta");
    let report = service.check_updates_report(&db, None).await.unwrap();
    assert_eq!(updated_ids(&report), vec![beta.id.clone()]);

    write_skill(&remote.path().join("alpha"), "alpha v2");
    service.update_fetch.set_fixture_commit(&"b".repeat(40));
    let report = service.check_updates_report(&db, None).await.unwrap();
    assert_eq!(updated_ids(&report), vec![alpha.id, beta.id]);
}

#[tokio::test]
#[serial_test::serial]
async fn selected_check_reads_only_the_repos_of_the_selected_skills() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let db = Arc::new(Database::memory().expect("memory db"));
    let alpha = install_repo_skill(&db, "owner", "alpha");
    install_repo_skill(&db, "owner", "beta");
    install_repo_skill(&db, "unreadable owner!", "gamma");
    let remote = tempdir().expect("remote repo");
    write_skill(&remote.path().join("alpha"), "alpha v2");
    write_skill(&remote.path().join("beta"), "beta v2");
    let service = service_at(remote.path(), &"a".repeat(40));

    let report = service
        .check_updates_report(&db, Some(std::slice::from_ref(&alpha.id)))
        .await
        .expect("selected check");

    assert_eq!(report.failures, Vec::new());
    assert_eq!(updated_ids(&report), vec![alpha.id]);
}

#[tokio::test]
#[serial_test::serial]
async fn skills_of_one_repo_update_from_the_archive_the_check_downloaded() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let _pi_dir = crate::pi_config::test_support::TestAgentDir::new();
    let db = Arc::new(Database::memory().expect("memory db"));
    let alpha = install_repo_skill(&db, "owner", "alpha");
    let beta = install_repo_skill(&db, "owner", "beta");
    let remote = tempdir().expect("remote repo");
    write_skill(&remote.path().join("alpha"), "alpha v2");
    write_skill(&remote.path().join("beta"), "beta v2");
    let service = service_at(remote.path(), &"a".repeat(40));

    let report = service.check_updates_report(&db, None).await.unwrap();
    assert_eq!(report.updates.len(), 2);
    fs::remove_dir_all(remote.path()).expect("make another download impossible");

    for (skill, updated_name) in [(&alpha, "alpha v2"), (&beta, "beta v2")] {
        let updated = service
            .update_skill(&db, &skill.id)
            .await
            .expect("update from the downloaded archive");
        assert_eq!(updated.name, updated_name);
    }
    let report = service.check_updates_report(&db, None).await.unwrap();
    assert_eq!(updated_ids(&report), Vec::<String>::new());
    assert_eq!(report.failures, Vec::new());
}
