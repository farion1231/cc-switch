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

#[tokio::test]
#[cfg(unix)]
#[serial_test::serial]
async fn update_stops_when_the_current_copy_cannot_be_backed_up() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let _pi_dir = crate::pi_config::test_support::TestAgentDir::new();
    let db = Arc::new(Database::memory().expect("memory db"));
    let alpha = install_repo_skill(&db, "owner", "alpha");
    let local = SkillService::get_ssot_dir().unwrap().join("alpha");
    fs::write(local.join("mine.md"), "user notes").unwrap();
    let broken = local.join("missing.md");
    std::os::unix::fs::symlink(home.path().join("nowhere"), &broken).unwrap();
    let remote = tempdir().expect("remote repo");
    write_skill(&remote.path().join("alpha"), "alpha v2");
    let service = service_at(remote.path(), &"a".repeat(40));

    let error = service
        .update_skill(&db, &alpha.id)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains(&broken.display().to_string()), "{error}");
    assert_eq!(
        fs::read_to_string(local.join("mine.md")).unwrap(),
        "user notes"
    );
    let stored = db.get_installed_skill(&alpha.id).unwrap().unwrap();
    assert_eq!(stored.content_hash, alpha.content_hash);

    // 去掉坏链接后照常更新，用户的文件留在备份里
    fs::remove_file(&broken).unwrap();
    let updated = service.update_skill(&db, &alpha.id).await.unwrap();
    assert_eq!(updated.name, "alpha v2");
    let backups = SkillService::list_backups().unwrap();
    assert_eq!(backups.len(), 1);
    assert!(Path::new(&backups[0].backup_path)
        .join("skill/mine.md")
        .is_file());
}
