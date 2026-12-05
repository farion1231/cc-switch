use super::*;
use crate::desktop_data::{root, RootKind};
use serde_json::json;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use tempfile::TempDir;
impl Store {
    fn root(&self, kind: RootKind) -> &std::path::Path {
        root(&self.roots, kind)
    }
}
struct Fixture {
    temp: TempDir,
    store: Store,
    source: ProfileKey,
    target: ProfileKey,
}
impl Fixture {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let store = Store {
            roots: [temp.path().join("Claude"), temp.path().join("Claude-3p")],
            projects: temp.path().join("projects"),
        };
        let source = ProfileKey {
            root: RootKind::Default,
            account: "account-a".into(),
            org: "org-a".into(),
        };
        let target = ProfileKey {
            root: RootKind::Managed,
            account: "account-b".into(),
            org: "org-b".into(),
        };
        for key in [&source, &target] {
            fs::create_dir_all(
                store
                    .root(key.root)
                    .join("claude-code-sessions")
                    .join(&key.account)
                    .join(&key.org),
            )
            .unwrap();
        }
        Self {
            temp,
            store,
            source,
            target,
        }
    }
    fn dir(&self, key: &ProfileKey) -> PathBuf {
        self.store
            .root(key.root)
            .join("claude-code-sessions")
            .join(&key.account)
            .join(&key.org)
    }
    fn session(&self, id: &str, archived: bool) {
        fs::write(self.dir(&self.source).join(format!("{id}.json")), serde_json::to_vec(&json!({"sessionId":id,"isArchived":archived,"title":"Fictional history","cliSessionId":"cli-current","priorCliSessionIds":["cli-prior"],"preClearCliSessionId":"cli-before-clear","unarchivedCliSessionId":"cli-current"})).unwrap()).unwrap();
    }
    fn write_record(&self, id: &str, value: Value) {
        fs::write(
            self.dir(&self.source).join(format!("{id}.json")),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();
    }
}
#[test]
fn inventory_preserves_profile_and_archive_identity_and_links_every_lineage_id() {
    let f = Fixture::new();
    f.session("local_active", false);
    f.session("local_archived", true);
    f.session("local_deleted", false);
    fs::write(f.dir(&f.source).join("deleted_deleted"), "1").unwrap();
    for project in ["project-a", "project-b"] {
        fs::create_dir_all(f.store.projects.join(project)).unwrap();
    }
    for (project, id) in [
        ("project-a", "cli-current"),
        ("project-a", "cli-before-clear"),
        ("project-b", "cli-before-clear"),
    ] {
        fs::write(
            f.store.projects.join(project).join(format!("{id}.jsonl")),
            "{}\n",
        )
        .unwrap();
    }
    let result = f.store.inventory().unwrap();
    assert_eq!(result.profiles.len(), 2);
    let p = &result.profiles[0];
    assert_eq!(p.sessions.len(), 2);
    assert!(p.sessions.iter().any(|s| s.archived));
    let links = &p.sessions[0].transcripts;
    assert_eq!(links.len(), 3);
    assert!(matches!(&links[0],TranscriptLink::Missing{id} if id=="cli-prior"));
    assert!(matches!(&links[1],TranscriptLink::Ambiguous{id} if id=="cli-before-clear"));
    assert!(matches!(&links[2],TranscriptLink::Available{id,..} if id=="cli-current"));
    assert_eq!(
        serde_json::to_value(&links[2]).unwrap(),
        json!({"kind": "available", "id": "cli-current"})
    );
}

#[test]
fn legacy_archives_and_account_tombstones_control_visibility() {
    let f = Fixture::new();
    f.session("local_archived", false);
    f.session("local_deleted", false);
    fs::write(
        f.dir(&f.source).join("archived-sessions.idx"),
        r#"{"v":1,"archived":["local_archived"]}"#,
    )
    .unwrap();
    let other = f.dir(&f.source).parent().unwrap().join("other-org");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("deleted_deleted"), "1").unwrap();
    let inventory = f.store.inventory().unwrap();
    let profile = inventory
        .profiles
        .iter()
        .find(|p| p.key == f.source)
        .unwrap();
    assert_eq!(profile.sessions.len(), 1);
    assert!(profile.sessions[0].archived);
}

#[test]
fn missing_archive_flags_use_the_legacy_index_but_invalid_flags_are_omitted() {
    let f = Fixture::new();
    for id in ["local_active", "local_archived", "local_deleted"] {
        f.write_record(id, json!({"sessionId": id}));
    }
    for (id, flag) in [
        ("local_invalid", json!("false")),
        ("local_null", Value::Null),
    ] {
        f.write_record(id, json!({"sessionId": id, "isArchived": flag}));
    }
    fs::write(
        f.dir(&f.source).join("archived-sessions.idx"),
        r#"{"v":1,"archived":["local_archived"]}"#,
    )
    .unwrap();
    fs::write(f.dir(&f.source).join("deleted_deleted"), "1").unwrap();

    let inventory = f.store.inventory().unwrap();
    let profile = &inventory.profiles[0];
    assert_eq!(profile.sessions.len(), 2);
    assert_eq!(profile.sessions[0].id, "local_active");
    assert!(!profile.sessions[0].archived);
    assert_eq!(profile.sessions[1].id, "local_archived");
    assert!(profile.sessions[1].archived);
    assert_eq!(profile.warnings.len(), 2);
}

#[test]
fn symlinked_projects_roots_work_without_following_child_links() {
    let f = Fixture::new();
    f.session("local_one", false);
    let projects = f.temp.path().join("relocated-projects");
    fs::create_dir_all(projects.join("fictional")).unwrap();
    let transcript = projects.join("fictional/cli-current.jsonl");
    fs::write(&transcript, "{}\n").unwrap();
    symlink(&projects, &f.store.projects).unwrap();

    let outside = f.temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("cli-prior.jsonl"), "{}\n").unwrap();
    symlink(&outside, projects.join("linked-project")).unwrap();
    symlink(
        outside.join("cli-prior.jsonl"),
        projects.join("fictional/cli-before-clear.jsonl"),
    )
    .unwrap();

    let inventory = f.store.inventory().unwrap();
    assert!(inventory.warnings.is_empty());
    let links = &inventory.profiles[0].sessions[0].transcripts;
    assert!(matches!(&links[0], TranscriptLink::Missing { id } if id == "cli-prior"));
    assert!(matches!(&links[1], TranscriptLink::Missing { id } if id == "cli-before-clear"));
    let session = f
        .store
        .open_transcript(&f.source, "local_one", "cli-current")
        .unwrap();
    assert_eq!(
        session.source_path,
        Some(
            transcript
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        )
    );
    assert!(f
        .store
        .open_transcript(&f.source, "local_one", "cli-before-clear")
        .is_err());
}

#[test]
fn project_index_errors_warn_without_hiding_desktop_records() {
    let f = Fixture::new();
    f.session("local_one", false);
    assert!(f.store.inventory().unwrap().warnings.is_empty());
    fs::write(&f.store.projects, "not a directory").unwrap();

    let inventory = f.store.inventory().unwrap();
    assert_eq!(inventory.warnings.len(), 1);
    assert_eq!(inventory.profiles[0].sessions.len(), 1);
    assert!(inventory.profiles[0].sessions[0]
        .transcripts
        .iter()
        .all(|link| matches!(link, TranscriptLink::Missing { .. })));
    assert!(f
        .store
        .open_transcript(&f.source, "local_one", "cli-current")
        .is_err());
}

#[test]
fn bad_record_files_warn_without_hiding_healthy_sessions() {
    let f = Fixture::new();
    f.session("local_healthy", false);
    let dir = f.dir(&f.source);
    let outside = f.temp.path().join("outside.json");
    fs::write(&outside, "outside fixture").unwrap();
    symlink(&outside, dir.join("local_linked.json")).unwrap();
    symlink(
        f.temp.path().join("missing.json"),
        dir.join("local_missing.json"),
    )
    .unwrap();
    fs::hard_link(&outside, dir.join("local_hardlinked.json")).unwrap();
    fs::File::create(dir.join("local_oversized.json"))
        .unwrap()
        .set_len(crate::desktop_session_data::RECORD_LIMIT + 1)
        .unwrap();
    fs::write(dir.join("local_malformed.json"), "{").unwrap();
    fs::write(dir.join("local_invalid.name.json"), "{}").unwrap();

    let inventory = f.store.inventory().unwrap();
    let profile = &inventory.profiles[0];
    assert_eq!(profile.sessions.len(), 1);
    assert_eq!(profile.sessions[0].id, "local_healthy");
    for id in [
        "linked",
        "missing",
        "hardlinked",
        "oversized",
        "malformed",
        "invalid.name",
    ] {
        assert!(profile
            .warnings
            .iter()
            .any(|w| w.contains(&format!("local_{id}"))));
    }
    assert_eq!(fs::read_to_string(outside).unwrap(), "outside fixture");
}

#[test]
fn non_directory_account_entries_do_not_hide_sessions_or_tombstones() {
    let f = Fixture::new();
    f.session("local_healthy", false);
    f.session("local_deleted", false);
    let dir = f.dir(&f.source);
    let account = dir.parent().unwrap();
    fs::write(account.join("README"), "not an organization").unwrap();
    let other = account.join("other-org");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("deleted_deleted"), "1").unwrap();

    let inventory = f.store.inventory().unwrap();
    let profile = inventory
        .profiles
        .iter()
        .find(|p| p.key == f.source)
        .unwrap();
    assert_eq!(profile.sessions.len(), 1);
    assert_eq!(profile.sessions[0].id, "local_healthy");
    assert!(profile.warnings.iter().any(|w| w.contains("README")));
}

#[test]
fn unreadable_tombstone_directories_still_hide_unverified_history() {
    let f = Fixture::new();
    f.session("local_deleted", false);
    let other = f.dir(&f.source).parent().unwrap().join("other-org");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("deleted_deleted"), "1").unwrap();
    let permissions = fs::metadata(&other).unwrap().permissions();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o0)).unwrap();
    let inventory = f.store.inventory();
    fs::set_permissions(&other, permissions).unwrap();

    let inventory = inventory.unwrap();
    let profile = inventory
        .profiles
        .iter()
        .find(|p| p.key == f.source)
        .unwrap();
    assert!(profile.sessions.is_empty());
    assert!(!profile.warnings.is_empty());
}

#[test]
fn empty_transcript_metadata_is_absent() {
    let f = Fixture::new();
    fs::create_dir_all(f.store.projects.join("fictional")).unwrap();
    fs::write(f.store.projects.join("fictional/cli-current.jsonl"), "{}\n").unwrap();
    for (title, cwd) in [("", ""), ("Fictional history", "/fictional/project")] {
        f.write_record(
            "local_one",
            json!({
                "sessionId": "local_one", "cliSessionId": "cli-current", "title": title, "cwd": cwd
            }),
        );
        let session = f
            .store
            .open_transcript(&f.source, "local_one", "cli-current")
            .unwrap();
        assert_eq!(
            session.title.as_deref(),
            (!title.is_empty()).then_some(title)
        );
        assert_eq!(
            session.project_dir.as_deref(),
            (!cwd.is_empty()).then_some(cwd)
        );
    }
}
#[test]
fn linked_transcripts_require_an_undeleted_owner_and_have_no_resume_command() {
    let f = Fixture::new();
    f.session("local_one", false);
    fs::create_dir_all(f.store.projects.join("fictional")).unwrap();
    fs::write(f.store.projects.join("fictional/cli-current.jsonl"), "{}\n").unwrap();
    let session = f
        .store
        .open_transcript(&f.source, "local_one", "cli-current")
        .unwrap();
    assert!(session.resume_command.is_none());
    assert!(f
        .store
        .open_transcript(&f.target, "local_one", "cli-current")
        .is_err());
    fs::write(f.dir(&f.source).join("deleted_cli-current"), "1").unwrap();
    assert!(f
        .store
        .open_transcript(&f.source, "local_one", "cli-current")
        .is_err());
}
#[test]
fn malformed_state_and_linked_records_are_not_exposed() {
    let f = Fixture::new();
    f.session("local_one", false);
    fs::write(
        f.dir(&f.source).join("archived-sessions.idx"),
        r#"{"v":9,"archived":[]}"#,
    )
    .unwrap();
    let result = f.store.inventory().unwrap();
    assert!(result.profiles[0].sessions.is_empty());
    assert!(!result.profiles[0].warnings.is_empty());
    fs::remove_file(f.dir(&f.source).join("archived-sessions.idx")).unwrap();
    fs::remove_file(f.dir(&f.source).join("local_one.json")).unwrap();
    let outside = f.temp.path().join("outside.json");
    fs::write(&outside, "private fixture").unwrap();
    symlink(&outside, f.dir(&f.source).join("local_one.json")).unwrap();
    assert!(f.store.inventory().unwrap().profiles[0].sessions.is_empty());
    assert_eq!(fs::read_to_string(outside).unwrap(), "private fixture");
}
