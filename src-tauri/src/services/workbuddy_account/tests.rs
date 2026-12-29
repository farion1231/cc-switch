use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;

use super::*;

/// 全部落在临时目录里：CC Switch 数据目录、假的 auth 目录、假的国内版与国际版数据目录。
struct Fixture {
    _dir: tempfile::TempDir,
    data_dir: PathBuf,
    paths: WorkBuddyEditionPaths,
    ai_paths: WorkBuddyEditionPaths,
    running: Arc<AtomicBool>,
    ai_running: Arc<AtomicBool>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("cc-switch");
        let legacy_auth_dir = dir.path().join("CodeBuddyExtension/Data/Public/auth");
        let paths = WorkBuddyEditionPaths::in_dirs(
            WorkBuddyEdition::Cn,
            legacy_auth_dir.clone(),
            dir.path().join(".workbuddy"),
        );
        let ai_paths = WorkBuddyEditionPaths::in_dirs(
            WorkBuddyEdition::Global,
            legacy_auth_dir,
            dir.path().join(".workbuddy-ai"),
        );
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&paths.auth_dir).unwrap();
        std::fs::create_dir_all(&ai_paths.auth_dir).unwrap();
        // 默认按 WorkBuddy 5.13 起的布局（凭据在 `<data_dir>/auth`）
        std::fs::write(
            paths
                .auth_dir
                .join(WorkBuddyEdition::Cn.migrated_marker_filename()),
            "{}",
        )
        .unwrap();
        std::fs::write(
            ai_paths
                .auth_dir
                .join(WorkBuddyEdition::Global.migrated_marker_filename()),
            "{}",
        )
        .unwrap();
        std::fs::create_dir_all(paths.keyblob.parent().unwrap()).unwrap();
        Self {
            _dir: dir,
            data_dir,
            paths,
            ai_paths,
            running: Arc::new(AtomicBool::new(false)),
            ai_running: Arc::new(AtomicBool::new(false)),
        }
    }

    fn manager(&self) -> WorkBuddyAccountManager {
        self.manager_with_installed(Arc::new(|_| true))
    }

    fn manager_with_installed(&self, installed: InstalledCheck) -> WorkBuddyAccountManager {
        let cn_running = Arc::clone(&self.running);
        let ai_running = Arc::clone(&self.ai_running);
        WorkBuddyAccountManager::with_checks(
            self.data_dir.clone(),
            WorkBuddyPaths {
                cn: self.paths.clone(),
                ai: self.ai_paths.clone(),
            },
            Arc::new(move |edition| match edition {
                WorkBuddyEdition::Cn => cn_running.load(Ordering::SeqCst),
                WorkBuddyEdition::Global => ai_running.load(Ordering::SeqCst),
            }),
            installed,
        )
    }

    /// 模拟 WorkBuddy（国内版）登着 `uid`：写 `.info`、观测文件和 keyblob。
    fn sign_in(&self, uid: &str, generation: u32) {
        let auth_dir = self.paths.active_auth_dir();
        std::fs::create_dir_all(&auth_dir).unwrap();
        std::fs::write(
            auth_dir.join(WorkBuddyEdition::Cn.info_filename()),
            info_doc(uid, generation),
        )
        .unwrap();
        for entry in std::fs::read_dir(&auth_dir).unwrap().flatten() {
            if self
                .paths
                .is_observation_name(&entry.file_name().to_string_lossy())
            {
                std::fs::remove_file(entry.path()).unwrap();
            }
        }
        std::fs::write(
            auth_dir.join("workbuddy-desktop.info.abcdef0123456789.observation.json"),
            format!("{{\"owner\":\"{uid}\",\"generation\":{generation}}}"),
        )
        .unwrap();
        std::fs::write(&self.paths.keyblob, format!("keyblob-{uid}-{generation}")).unwrap();
        let _ = std::fs::remove_file(auth_dir.join(WorkBuddyEdition::Cn.logout_marker_filename()));
    }

    /// 模拟 WorkBuddy AI（国际版）登着 `uid`：写 `workbuddy-desktop-ai.info`、观测文件和 `~/.workbuddy-ai/keyblob`。
    fn sign_in_ai(&self, uid: &str, generation: u32) {
        let auth_dir = self.ai_paths.active_auth_dir();
        std::fs::create_dir_all(&auth_dir).unwrap();
        std::fs::create_dir_all(self.ai_paths.keyblob.parent().unwrap()).unwrap();
        std::fs::write(
            auth_dir.join(WorkBuddyEdition::Global.info_filename()),
            info_doc(uid, generation),
        )
        .unwrap();
        for entry in std::fs::read_dir(&auth_dir).unwrap().flatten() {
            if self
                .ai_paths
                .is_observation_name(&entry.file_name().to_string_lossy())
            {
                std::fs::remove_file(entry.path()).unwrap();
            }
        }
        std::fs::write(
            auth_dir.join("workbuddy-desktop-ai.info.1234567890abcdef.observation.json"),
            format!("{{\"owner\":\"{uid}\",\"edition\":\"ai\",\"generation\":{generation}}}"),
        )
        .unwrap();
        std::fs::write(
            &self.ai_paths.keyblob,
            format!("ai-keyblob-{uid}-{generation}"),
        )
        .unwrap();
        let _ =
            std::fs::remove_file(auth_dir.join(WorkBuddyEdition::Global.logout_marker_filename()));
    }

    /// 模拟 WorkBuddy（国内版）写的明文登录画像（`account-snapshot.json`）。
    fn write_profile(&self, uid: &str, nickname: &str, edition: &str) {
        std::fs::create_dir_all(self.paths.profile_snapshot.parent().unwrap()).unwrap();
        std::fs::write(
            &self.paths.profile_snapshot,
            serde_json::to_vec(&json!({
                "primary": {
                    "version": 1,
                    "uid": uid,
                    "nickname": nickname,
                    "type": "personal",
                    "editionType": edition,
                }
            }))
            .unwrap(),
        )
        .unwrap();
    }

    /// 模拟 WorkBuddy AI（国际版）写的明文登录画像（`~/.workbuddy-ai/storage/skeleton/account-snapshot.json`）。
    fn write_profile_ai(&self, uid: &str, nickname: &str, edition: &str) {
        std::fs::create_dir_all(self.ai_paths.profile_snapshot.parent().unwrap()).unwrap();
        std::fs::write(
            &self.ai_paths.profile_snapshot,
            serde_json::to_vec(&json!({
                "primary": {
                    "version": 1,
                    "uid": uid,
                    "nickname": nickname,
                    "type": "personal",
                    "editionType": edition,
                }
            }))
            .unwrap(),
        )
        .unwrap();
    }

    fn info(&self) -> String {
        std::fs::read_to_string(self.paths.info()).unwrap()
    }

    fn keyblob(&self) -> String {
        std::fs::read_to_string(&self.paths.keyblob).unwrap()
    }

    fn observation(&self) -> String {
        std::fs::read_to_string(
            self.paths
                .active_auth_dir()
                .join("workbuddy-desktop.info.abcdef0123456789.observation.json"),
        )
        .unwrap()
    }

    fn ai_info(&self) -> String {
        std::fs::read_to_string(self.ai_paths.info()).unwrap()
    }

    fn ai_keyblob(&self) -> String {
        std::fs::read_to_string(&self.ai_paths.keyblob).unwrap()
    }

    fn ai_observation(&self) -> String {
        std::fs::read_to_string(
            self.ai_paths
                .active_auth_dir()
                .join("workbuddy-desktop-ai.info.1234567890abcdef.observation.json"),
        )
        .unwrap()
    }
}

fn envelope() -> Value {
    json!({"$wbEncrypted": 1, "envelope": "opaque"})
}

fn info_doc(uid: &str, generation: u32) -> String {
    serde_json::to_string_pretty(&json!({
        "account": {
            "uid": uid,
            "type": "personal",
            "nickname": envelope(),
            "phoneNumber": envelope(),
        },
        "auth": {
            "accessToken": envelope(),
            "refreshToken": envelope(),
            "expiresAt": 4_102_444_800_000_i64 + i64::from(generation),
            "refreshExpiresAt": 4_102_444_800_000_i64,
        },
        "accounts": [],
        "allAccounts": [],
    }))
    .unwrap()
}

#[test]
fn reads_only_plaintext_identity_fields() {
    let doc: Value = serde_json::from_str(&info_doc("u-1", 0)).unwrap();
    let parsed = identity(&doc).unwrap();
    assert_eq!(parsed.id, "u-1");
    assert_eq!(parsed.kind.as_deref(), Some("personal"));
    // 昵称是加密信封，读不出来就当没有，界面显示 uid
    assert_eq!(parsed.nickname, None);
    assert_eq!(parsed.refresh_expires_at, Some(4_102_444_800));

    let encrypted_uid = json!({"account": {"uid": envelope()}});
    assert!(identity(&encrypted_uid).is_none());
    let uin_only = json!({"account": {"uid": envelope(), "uin": 12345}});
    assert_eq!(identity(&uin_only).unwrap().id, "uin:12345");
    assert_eq!(
        plain_timestamp(Some(&json!(1_700_000_000))),
        Some(1_700_000_000)
    );
    assert_eq!(
        plain_timestamp(Some(&json!("1700000000000"))),
        Some(1_700_000_000)
    );
}

#[test]
fn fills_nickname_and_plan_from_the_plaintext_profile() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    fixture.sign_in("u-1", 0);
    // 画像匹配当前登录：昵称和版型补进来
    fixture.write_profile("u-1", "Ada", "pro");

    let account = manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap()
        .account;
    assert_eq!(account.label(), "Ada");
    assert_eq!(account.plan.as_deref(), Some("pro"));

    // 切到一个画像对不上的号：u-1 的昵称/版型作为缓存保留，不被清掉
    fixture.sign_in("u-2", 0);
    fixture.write_profile("u-2", "Bob", "free");
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    let status = manager.status_for(WorkBuddyEdition::Cn).unwrap();
    let u1 = status.accounts.iter().find(|a| a.id == "u-1").unwrap();
    assert_eq!(u1.nickname.as_deref(), Some("Ada"));
    assert_eq!(u1.plan.as_deref(), Some("pro"));
    let u2 = status.accounts.iter().find(|a| a.id == "u-2").unwrap();
    assert_eq!(u2.label(), "Bob");
    assert_eq!(u2.plan.as_deref(), Some("free"));

    // 画像 uid 对不上当前登录时忽略（不会把别人的昵称安到当前号上）
    fixture.write_profile("someone-else", "Eve", "team");
    let again = manager.status_for(WorkBuddyEdition::Cn).unwrap();
    let u2 = again.accounts.iter().find(|a| a.id == "u-2").unwrap();
    assert_eq!(u2.label(), "Bob");
}

#[test]
fn observation_names_are_scoped_to_workbuddy_desktop() {
    assert!(is_observation_name(
        "workbuddy-desktop.info.5d63bdd69323e571.observation.json"
    ));
    assert!(!is_observation_name(
        "workbuddy-desktop-ai.info.4e3ccffb96908f46.observation.json"
    ));
    assert!(!is_observation_name(
        "workbuddy-desktop.info.observation.json"
    ));
    assert!(!is_observation_name(
        "workbuddy-desktop.info.../x.observation.json"
    ));
}

#[test]
fn detects_workbuddy_processes_but_not_look_alikes() {
    assert!(is_workbuddy_process(
        "/Applications/WorkBuddy.app/Contents/MacOS/Electron"
    ));
    assert!(is_workbuddy_process(
        "/Applications/WorkBuddy.app/Contents/Frameworks/WorkBuddy Helper.app/Contents/MacOS/WorkBuddy Helper"
    ));
    assert!(is_workbuddy_process("/opt/WorkBuddy/workbuddy"));
    assert!(!is_workbuddy_process(
        "/tmp/target/bundle/macos/CC Switch Dev WorkBuddy.app/Contents/MacOS/cc-switch"
    ));
    assert!(!is_workbuddy_process(
        "/Applications/CodeBuddy.app/Contents/MacOS/Electron"
    ));
}

#[test]
fn detects_workbuddy_in_tasklist_rows_under_both_names() {
    let row = |name: &str| format!("\"{name}\",\"4321\",\"Console\",\"1\",\"182,340 K\"");
    assert!(is_workbuddy_tasklist_row(
        &row("WorkBuddy.exe"),
        WorkBuddyEdition::Cn
    ));
    assert!(is_workbuddy_tasklist_row(
        &row("WorkBuddy-app.exe"),
        WorkBuddyEdition::Cn
    ));
    assert!(is_workbuddy_tasklist_row(
        &row("workbuddy-app.exe"),
        WorkBuddyEdition::Cn
    ));
    // 国际版是另一个客户端，用另一套目录
    assert!(!is_workbuddy_tasklist_row(
        &row("WorkBuddyAI.exe"),
        WorkBuddyEdition::Cn
    ));
    assert!(is_workbuddy_tasklist_row(
        &row("WorkBuddyAI.exe"),
        WorkBuddyEdition::Global
    ));
    assert!(!is_workbuddy_tasklist_row(
        &row("Uninstall WorkBuddy.exe"),
        WorkBuddyEdition::Cn
    ));
    assert!(!is_workbuddy_tasklist_row(
        &row("CodeBuddy.exe"),
        WorkBuddyEdition::Cn
    ));
    assert!(!is_workbuddy_tasklist_row("", WorkBuddyEdition::Cn));
}

#[test]
fn import_requires_a_signed_in_workbuddy() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    assert!(manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .is_err());

    fixture.sign_in("u-1", 0);
    std::fs::write(fixture.paths.logout_marker(), "2026-01-01T00:00:00.000Z").unwrap();
    assert!(
        manager
            .import_current_edition(WorkBuddyEdition::Cn)
            .is_err(),
        "登出标记在时视为没登录"
    );
    assert!(!manager.live_state_for(WorkBuddyEdition::Cn).signed_in);
}

#[test]
fn imports_the_current_account_with_its_whole_bundle() {
    let fixture = Fixture::new();
    fixture.sign_in("u-1", 0);
    let manager = fixture.manager();

    let outcome = manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    assert!(outcome.created);
    assert_eq!(outcome.account.label(), "u-1");
    assert!(!outcome.account.expired);
    let again = manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    assert!(!again.created);

    let status = manager.status_for(WorkBuddyEdition::Cn).unwrap();
    assert_eq!(status.accounts.len(), 1);
    assert_eq!(status.current_account_id.as_deref(), Some("u-1"));

    // 账号表 0600、能重新加载
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let store_path = fixture.data_dir.join(STORE_FILENAME);
        let mode = std::fs::metadata(&store_path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let reloaded = fixture.manager();
    let data = reloaded.lock().accounts.get("u-1").cloned().unwrap();
    assert_eq!(
        decode(&data.bundle.info).unwrap(),
        info_doc("u-1", 0).as_bytes()
    );
    assert_eq!(data.bundle.observations.len(), 1);
    assert_eq!(
        decode(data.bundle.keyblob.as_deref().unwrap()).unwrap(),
        b"keyblob-u-1-0"
    );
}

#[test]
fn status_reports_an_uncollected_login_and_keeps_collected_ones_fresh() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    fixture.sign_in("u-1", 0);

    // 没有手动收录：查看状态不收录，只提示当前登着一个没收录的号
    let status = manager.status_for(WorkBuddyEdition::Cn).unwrap();
    assert!(status.accounts.is_empty());
    assert_eq!(status.current_account_id, None);
    let live = manager.live_state_for(WorkBuddyEdition::Cn);
    assert!(!live.imported);
    assert_eq!(live.uncollected_login.as_deref(), Some("u-1"));
    assert!(
        !fixture.data_dir.join(STORE_FILENAME).exists(),
        "查看不写账号表"
    );

    // 用户点「收录」后才进来
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    let status = manager.status_for(WorkBuddyEdition::Cn).unwrap();
    assert_eq!(status.accounts.len(), 1);
    assert_eq!(status.current_account_id.as_deref(), Some("u-1"));
    assert_eq!(
        manager
            .live_state_for(WorkBuddyEdition::Cn)
            .uncollected_login,
        None
    );

    // WorkBuddy 刷新 token（换了 keyblob/.info 的字节）后，再读 status 把快照更新成最新
    fixture.sign_in("u-1", 5);
    manager.status_for(WorkBuddyEdition::Cn).unwrap();
    let reloaded = fixture.manager();
    let data = reloaded.lock().accounts.get("u-1").cloned().unwrap();
    assert_eq!(
        decode(&data.bundle.info).unwrap(),
        info_doc("u-1", 5).as_bytes()
    );
    assert_eq!(
        decode(data.bundle.keyblob.as_deref().unwrap()).unwrap(),
        b"keyblob-u-1-5"
    );
}

#[test]
fn removed_account_is_not_auto_absorbed_until_re_imported() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    fixture.sign_in("u-1", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();

    // 删掉后，即便 WorkBuddy 还登着它，自动收录也不把它加回来
    manager.remove("u-1").unwrap();
    let status = manager.status_for(WorkBuddyEdition::Cn).unwrap();
    assert!(status.accounts.is_empty());
    assert_eq!(status.current_account_id, None);

    // 「删除」标记要持久化：重开 manager 仍然不自动加回来
    let reopened = fixture.manager();
    assert!(reopened
        .status_for(WorkBuddyEdition::Cn)
        .unwrap()
        .accounts
        .is_empty());

    // 手动「收录当前登录」是明确意愿，解除标记后又能自动保持
    reopened
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    assert_eq!(
        reopened
            .status_for(WorkBuddyEdition::Cn)
            .unwrap()
            .current_account_id
            .as_deref(),
        Some("u-1")
    );
}

#[test]
fn switching_away_recaptures_even_a_removed_live_login() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    fixture.sign_in("u-1", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    fixture.sign_in("u-2", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();

    // 用户删掉了当前登着的 u-2，但它仍是 WorkBuddy 的 live 登录
    manager.remove("u-2").unwrap();
    assert!(!manager
        .status_for(WorkBuddyEdition::Cn)
        .unwrap()
        .accounts
        .iter()
        .any(|account| account.id == "u-2"));

    // 切到 u-1 时要把被删却仍在用的 u-2 收回来，免得这份登录丢掉
    manager.switch_to("u-1").unwrap();
    assert!(manager
        .status_for(WorkBuddyEdition::Cn)
        .unwrap()
        .accounts
        .iter()
        .any(|account| account.id == "u-2"));
    manager.switch_to("u-2").unwrap();
    assert_eq!(fixture.info(), info_doc("u-2", 0));
}

#[test]
fn unrecognized_login_is_stashed_not_imported() {
    let fixture = Fixture::new();
    std::fs::write(
        fixture.paths.info(),
        serde_json::to_vec(&json!({"account": {"uid": envelope()}})).unwrap(),
    )
    .unwrap();
    let manager = fixture.manager();
    assert!(manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .is_err());
    assert!(fixture
        .data_dir
        .join(WorkBuddyEdition::Cn.stash_filename())
        .exists());
    assert!(manager
        .status_for(WorkBuddyEdition::Cn)
        .unwrap()
        .accounts
        .is_empty());
    let live = manager.live_state_for(WorkBuddyEdition::Cn);
    assert!(live.signed_in && !live.recognized);
}

#[test]
fn switch_captures_current_then_restores_target_group() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    fixture.sign_in("u-1", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    fixture.sign_in("u-2", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();

    // WorkBuddy 刷新过 u-2 的 token、轮换了 keyblob
    fixture.sign_in("u-2", 7);

    manager.switch_to("u-1").unwrap();
    assert_eq!(fixture.info(), info_doc("u-1", 0));
    assert_eq!(fixture.keyblob(), "keyblob-u-1-0");
    assert!(fixture.observation().contains("u-1"));
    assert_eq!(
        manager
            .status_for(WorkBuddyEdition::Cn)
            .unwrap()
            .current_account_id
            .as_deref(),
        Some("u-1")
    );

    // 切回 u-2 时用的是切走前收回的最新那组
    manager.switch_to("u-2").unwrap();
    assert_eq!(fixture.info(), info_doc("u-2", 7));
    assert_eq!(fixture.keyblob(), "keyblob-u-2-7");
}

/// WorkBuddy 5.13 首启把凭据复制进 `~/.workbuddy/auth` 并留下迁移标记，旧目录剩下一份不再读的
/// 旧登录（#10428）。切换要写新目录，旧目录不动；迁移标记和设备报告也不动。
#[test]
fn switch_writes_the_relocated_auth_dir_once_workbuddy_migrated() {
    let fixture = Fixture::new();
    let legacy = &fixture.paths.legacy_auth_dir;
    let current = &fixture.paths.auth_dir;
    let info_name = WorkBuddyEdition::Cn.info_filename();
    let migrated_name = WorkBuddyEdition::Cn.migrated_marker_filename();
    std::fs::remove_file(current.join(migrated_name)).unwrap();
    // 两边都还没有登录：认旧目录（写进新目录会一直遮住 5.12 之后在旧目录里的登录）
    assert_eq!(&fixture.paths.active_auth_dir(), legacy);
    std::fs::create_dir_all(legacy).unwrap();
    std::fs::write(legacy.join(info_name), info_doc("u-old", 0)).unwrap();
    // 新目录还没有任何东西时，认旧目录（没升级的 WorkBuddy）
    assert_eq!(&fixture.paths.active_auth_dir(), legacy);

    std::fs::write(current.join(migrated_name), "{}").unwrap();
    std::fs::write(current.join("workbuddy-desktop.device-report"), "device").unwrap();
    assert_eq!(&fixture.paths.active_auth_dir(), current);

    let manager = fixture.manager();
    fixture.sign_in("u-1", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    fixture.sign_in("u-2", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    assert_eq!(
        manager
            .status_for(WorkBuddyEdition::Cn)
            .unwrap()
            .current_account_id
            .as_deref(),
        Some("u-2")
    );

    manager.switch_to("u-1").unwrap();
    assert_eq!(
        std::fs::read_to_string(current.join(info_name)).unwrap(),
        info_doc("u-1", 0)
    );
    assert!(fixture.observation().contains("u-1"));
    assert_eq!(
        std::fs::read_to_string(legacy.join(info_name)).unwrap(),
        info_doc("u-old", 0)
    );
    assert!(current.join(migrated_name).exists());
    assert_eq!(
        std::fs::read_to_string(current.join("workbuddy-desktop.device-report")).unwrap(),
        "device"
    );
    assert_eq!(
        manager
            .status_for(WorkBuddyEdition::Cn)
            .unwrap()
            .current_account_id
            .as_deref(),
        Some("u-1")
    );
}

/// WorkBuddy 5.12 及以前只用旧目录：照旧在那里收录、切换，不凭空建新目录。
#[test]
fn switch_keeps_using_the_legacy_auth_dir_before_the_migration() {
    let fixture = Fixture::new();
    let legacy = fixture.paths.legacy_auth_dir.clone();
    let info_name = WorkBuddyEdition::Cn.info_filename();
    let logout_name = WorkBuddyEdition::Cn.logout_marker_filename();
    std::fs::remove_dir_all(&fixture.paths.auth_dir).unwrap();
    std::fs::create_dir_all(&legacy).unwrap();
    let sign_in_legacy = |uid: &str| {
        std::fs::write(legacy.join(info_name), info_doc(uid, 0)).unwrap();
        std::fs::write(&fixture.paths.keyblob, format!("keyblob-{uid}")).unwrap();
    };
    let manager = fixture.manager();
    sign_in_legacy("u-1");
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    sign_in_legacy("u-2");
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();

    manager.switch_to("u-1").unwrap();
    assert_eq!(
        std::fs::read_to_string(legacy.join(info_name)).unwrap(),
        info_doc("u-1", 0)
    );
    assert_eq!(fixture.keyblob(), "keyblob-u-1");
    assert!(!fixture.paths.auth_dir.exists());

    // 旧目录登出后也还认它（标记在旧目录里）
    manager
        .prepare_new_login_edition(WorkBuddyEdition::Cn)
        .unwrap();
    assert!(legacy.join(logout_name).exists());
    assert_eq!(fixture.paths.active_auth_dir(), legacy);
    assert!(!fixture.paths.auth_dir.exists());
}

/// 国内版已迁到 5.13 新目录而国际版仍在 5.12 旧目录时，各自独立读写且互不串目录。
#[test]
fn cn_migrated_and_ai_legacy_auth_dirs_stay_isolated() {
    let fx = Fixture::new();
    let legacy = fx.paths.legacy_auth_dir.clone();
    // 国际版尚未迁移：删掉 `~/.workbuddy-ai/auth`
    std::fs::remove_dir_all(&fx.ai_paths.auth_dir).unwrap();
    assert_eq!(fx.paths.active_auth_dir(), fx.paths.auth_dir);
    assert_eq!(fx.ai_paths.active_auth_dir(), legacy);

    let manager = fx.manager();
    fx.sign_in("cn-1", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    fx.sign_in("cn-2", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();

    fx.sign_in_ai("ai-1", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Global)
        .unwrap();
    fx.sign_in_ai("ai-2", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Global)
        .unwrap();

    // 国内版切号只写 `~/.workbuddy/auth`，不动旧目录里的国际版凭据，也不凭空建国际版新目录
    manager
        .switch_to_in_edition("cn-1", WorkBuddyEdition::Cn)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(fx.paths.auth_dir.join(WorkBuddyEdition::Cn.info_filename()))
            .unwrap(),
        info_doc("cn-1", 0)
    );
    assert_eq!(
        std::fs::read_to_string(legacy.join(WorkBuddyEdition::Global.info_filename())).unwrap(),
        info_doc("ai-2", 0)
    );
    assert!(!fx.ai_paths.auth_dir.exists());

    // 国际版切号只写旧目录里的 `workbuddy-desktop-ai.info`，不动国内版新目录，也不凭空建国际版新目录
    manager
        .switch_to_in_edition("ai:ai-1", WorkBuddyEdition::Global)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(legacy.join(WorkBuddyEdition::Global.info_filename())).unwrap(),
        info_doc("ai-1", 0)
    );
    assert_eq!(
        std::fs::read_to_string(fx.paths.auth_dir.join(WorkBuddyEdition::Cn.info_filename()))
            .unwrap(),
        info_doc("cn-1", 0)
    );
    assert!(!fx.ai_paths.auth_dir.exists());

    // 国际版出现迁移标记后，`active_auth_dir` 切到 `~/.workbuddy-ai/auth` 且保留旧目录不动
    std::fs::write(
        legacy.join(WorkBuddyEdition::Global.info_filename()),
        info_doc("ai-old", 0),
    )
    .unwrap();
    std::fs::create_dir_all(&fx.ai_paths.auth_dir).unwrap();
    std::fs::write(
        fx.ai_paths
            .auth_dir
            .join(WorkBuddyEdition::Global.migrated_marker_filename()),
        "{}",
    )
    .unwrap();
    assert_eq!(fx.ai_paths.active_auth_dir(), fx.ai_paths.auth_dir);
    fx.sign_in_ai("ai-3", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Global)
        .unwrap();
    manager
        .switch_to_in_edition("ai:ai-1", WorkBuddyEdition::Global)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(
            fx.ai_paths
                .auth_dir
                .join(WorkBuddyEdition::Global.info_filename())
        )
        .unwrap(),
        info_doc("ai-1", 0)
    );
    assert_eq!(
        std::fs::read_to_string(legacy.join(WorkBuddyEdition::Global.info_filename())).unwrap(),
        info_doc("ai-old", 0)
    );
}

#[test]
fn switch_clears_the_logout_marker() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    fixture.sign_in("u-1", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    manager
        .prepare_new_login_edition(WorkBuddyEdition::Cn)
        .unwrap();
    assert!(fixture.paths.logout_marker().exists());
    // `.info` 原样留着，只是 WorkBuddy 会无视它
    assert_eq!(fixture.info(), info_doc("u-1", 0));
    assert_eq!(
        manager
            .status_for(WorkBuddyEdition::Cn)
            .unwrap()
            .current_account_id,
        None
    );

    manager.switch_to("u-1").unwrap();
    assert!(!fixture.paths.logout_marker().exists());
    assert_eq!(
        manager
            .status_for(WorkBuddyEdition::Cn)
            .unwrap()
            .current_account_id
            .as_deref(),
        Some("u-1")
    );
}

#[test]
fn switch_refuses_while_workbuddy_runs_or_holds_the_lock() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    fixture.sign_in("u-1", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    fixture.sign_in("u-2", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();

    fixture.running.store(true, Ordering::SeqCst);
    assert!(manager.switch_to("u-1").is_err());
    assert!(manager
        .prepare_new_login_edition(WorkBuddyEdition::Cn)
        .is_err());
    assert_eq!(fixture.info(), info_doc("u-2", 0), "运行中不能写任何文件");
    fixture.running.store(false, Ordering::SeqCst);

    std::fs::create_dir_all(fixture.paths.lock_dir()).unwrap();
    assert!(manager.switch_to("u-1").is_err());
    std::fs::remove_dir(fixture.paths.lock_dir()).unwrap();

    manager.switch_to("u-1").unwrap();
}

#[test]
fn switching_away_from_an_unknown_login_keeps_it() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    fixture.sign_in("u-1", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    // 用户在 WorkBuddy 里登了一个还没收录的号
    fixture.sign_in("u-9", 0);

    manager.switch_to("u-1").unwrap();
    let status = manager.status_for(WorkBuddyEdition::Cn).unwrap();
    assert!(status.accounts.iter().any(|account| account.id == "u-9"));
    manager.switch_to("u-9").unwrap();
    assert_eq!(fixture.info(), info_doc("u-9", 0));
}

#[test]
fn expired_accounts_cannot_be_switched_to() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    let doc = json!({
        "account": {"uid": "old"},
        "auth": {"refreshExpiresAt": 1_000_000_000_000_i64},
    });
    std::fs::write(fixture.paths.info(), serde_json::to_vec(&doc).unwrap()).unwrap();
    assert!(
        manager
            .import_current_edition(WorkBuddyEdition::Cn)
            .unwrap()
            .account
            .expired
    );
    fixture.sign_in("u-1", 0);
    assert!(manager.switch_to("old").is_err());
    assert_eq!(fixture.info(), info_doc("u-1", 0));
}

#[test]
fn removing_only_drops_cc_switch_copies() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    fixture.sign_in("u-1", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    manager.remove("u-1").unwrap();
    assert!(manager.remove("u-1").is_err());
    assert_eq!(fixture.info(), info_doc("u-1", 0));
    assert!(!fixture.paths.logout_marker().exists());
    assert_eq!(fixture.keyblob(), "keyblob-u-1-0");
}

#[test]
fn restore_rejects_tampered_observation_names() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    let bundle = Bundle {
        info: STANDARD.encode(b"{}"),
        observations: BTreeMap::from([(
            "../../escape.observation.json".to_string(),
            STANDARD.encode(b"x"),
        )]),
        keyblob: None,
    };
    assert!(manager.restore_for(WorkBuddyEdition::Cn, &bundle).is_err());
    assert!(!fixture.paths.info().exists());
    // 跨版本观测文件名也必须被拒绝（防止国际版观测文件写进国内版，或反之）
    let cross_edition = Bundle {
        info: STANDARD.encode(b"{}"),
        observations: BTreeMap::from([(
            "workbuddy-desktop-ai.info.abcdef0123456789.observation.json".to_string(),
            STANDARD.encode(b"x"),
        )]),
        keyblob: None,
    };
    assert!(manager
        .restore_for(WorkBuddyEdition::Cn, &cross_edition)
        .is_err());
    assert!(!fixture.paths.info().exists());
}

// ---------- 额度（WBIPC） ----------

#[test]
fn parses_the_resource_summary_like_workbuddy_does() {
    let body = json!({
        "code": 0,
        "msg": "",
        "data": {
            "Packages": [
                {"CycleTotalCapacity": "1000", "CycleRemainCapacity": "250.5", "CycleUsedCapacity": "749.5"},
                {"CycleTotalCapacity": 500, "CycleRemainCapacity": 500, "CycleUsedCapacity": "0"},
                {"CycleTotalCapacity": "-3", "CycleRemainCapacity": "NaN", "CycleUsedCapacity": null},
            ],
            "SubscriptionPackageName": " 体验版 ",
            "IsPaidUser": false,
        }
    });
    let snapshot = quota::parse_summary(&serde_json::to_vec(&body).unwrap(), 42).expect("parses");
    assert_eq!(
        snapshot,
        WorkBuddyQuotaSnapshot {
            plan_name: Some("体验版".into()),
            is_paid: false,
            total: 1500.0,
            remaining: 750.5,
            used: 749.5,
            unlimited: false,
            queried_at: 42,
            expiries: None,
        }
    );

    let refused = json!({"code": 11001, "msg": "invalid", "data": null});
    assert!(matches!(
        quota::parse_summary(&serde_json::to_vec(&refused).unwrap(), 0),
        Err(quota::FetchError::Failed(_))
    ));
}

/// 字段形态取自 #9694 里企业账号经 WBIPC 查到的回包。
#[test]
fn parses_the_enterprise_usage_like_workbuddy_does() {
    let now = 1_795_000_000_000; // 2026-11-18
    let body = json!({
        "code": 0,
        "data": {
            "credit": 6542.27,
            "limitNum": 8000,
            "cycleStartTime": "2026-10-27 00:00:00",
            "cycleEndTime": "2026-11-26 23:59:59",
            "cycleResetTime": "2026-11-27 00:00:00",
        }
    });
    let snapshot =
        quota::parse_enterprise_usage(&serde_json::to_vec(&body).unwrap(), now).expect("parses");
    assert!(snapshot.is_paid && !snapshot.unlimited);
    assert_eq!(snapshot.plan_name, None);
    assert_eq!(snapshot.total, 8000.0);
    assert_eq!(snapshot.used, 6542.27);
    assert!((snapshot.remaining - 1457.73).abs() < 1e-9);
    // 剩下的限额到本周期结束（北京时间 11-26 23:59:59）作废
    assert_eq!(
        snapshot.expiries,
        Some(vec![quota::WorkBuddyCreditExpiry {
            credits: snapshot.remaining,
            expires_at: Some(1_795_708_799_000),
        }])
    );

    // 另一种拼法；超额时剩余记 0，没有可到期的
    let snake = json!({"code": 0, "data": {"limit_num": "100", "used_num": 130}});
    let over =
        quota::parse_enterprise_usage(&serde_json::to_vec(&snake).unwrap(), now).expect("parses");
    assert_eq!((over.total, over.remaining, over.used), (100.0, 0.0, 130.0));
    assert_eq!(over.expiries, Some(vec![]));

    // 不限额
    let unlimited = json!({"code": 0, "data": {"limitNum": -1, "credit": 12.5}});
    let unlimited =
        quota::parse_enterprise_usage(&serde_json::to_vec(&unlimited).unwrap(), now).unwrap();
    assert!(unlimited.unlimited);
    assert_eq!(unlimited.used, 12.5);
    assert_eq!(unlimited.expiries, Some(vec![]));

    // 没给限额不能当 0 显示成「已用完」
    let missing = json!({"code": 0, "data": {"credit": 1}});
    assert!(matches!(
        quota::parse_enterprise_usage(&serde_json::to_vec(&missing).unwrap(), now),
        Err(quota::FetchError::Failed(_))
    ));
}

/// 字段形态取自 11-12 对真实账号（体验版 + 拉新权益包）抓到的套餐明细。
#[test]
fn parses_package_expiries_like_workbuddy_does() {
    let now = 1_794_471_860_000; // 2026-11-12
    let free = json!({
        "code": 0,
        "data": {
            "TotalCount": 4,
            "Accounts": [
                {
                    // 拉新权益包：资源到期 = 周期结束（12-12 11:43:24 北京时间）
                    "ResourceId": "r-bonus",
                    "PackageCode": "TCACA_code_030_BjSt89qTvr",
                    "CapacityType": 1,
                    "CycleEndTime": "2026-12-12 11:43:24",
                    "DeductionEndTime": 1_797_047_004_000_i64,
                    "ExpiredTime": "",
                    "CapacitySizePrecise": "",
                    "CycleCapacityRemainPrecise": "1500",
                    "CycleCapacityRemain": 1500,
                },
                {
                    // 体验版：资源占位到 2035 年，但本月没用完的月底作废
                    "ResourceId": "r-monthly",
                    "PackageCode": "TCACA_code_008_cfWoLwvjU4",
                    "CapacityType": 4,
                    "CycleEndTime": "2026-11-30 23:59:59",
                    "DeductionEndTime": 2_054_864_603_000_i64,
                    "ExpiredTime": "",
                    "CycleCapacityRemainPrecise": "496.52",
                    "CycleCapacityRemain": 496,
                },
                {
                    // 按天切片的资源：今晚就到期，不进列表
                    "ResourceId": "r-slice",
                    "PackageCode": "TCACA_code_008_cfWoLwvjU4",
                    "CapacityType": 4,
                    "SlicePeriodUsageDetails": [{"SlicePeriodCapacityRemainPrecise": "20"}],
                    "CycleEndTime": "2026-11-12 23:59:59",
                    "CycleCapacityRemainPrecise": "20",
                },
                {
                    // 用完的不提醒
                    "ResourceId": "r-used-up",
                    "PackageCode": "TCACA_code_008_cfWoLwvjU4",
                    "CycleEndTime": "2026-11-20 00:00:00",
                    "CycleCapacityRemainPrecise": "0",
                },
            ],
        }
    });
    let paid = json!({
        "code": 0,
        "data": {
            "Accounts": [
                {
                    // 一次性积分包：剩余看总容量那组字段；只有 ExpiredTime，且远在十年后 → 不会过期
                    "ResourceId": "r-pack",
                    "PackageCode": "TCACA_code_009_0XmEQc2xOf",
                    "CapacitySizePrecise": "300",
                    "CapacityRemainPrecise": "120.5",
                    "CycleCapacityRemainPrecise": "999",
                    "ExpiredTime": "2049-12-31 23:59:59",
                },
                // 两个接口都回了同一个资源：只算一次
                {
                    "ResourceId": "r-bonus",
                    "PackageCode": "TCACA_code_030_BjSt89qTvr",
                    "CycleCapacityRemainPrecise": "1500",
                    "CycleEndTime": "2026-12-12 11:43:24",
                },
            ],
        }
    });
    let bodies = [
        serde_json::to_vec(&free).unwrap(),
        serde_json::to_vec(&paid).unwrap(),
    ];
    let summary = serde_json::to_vec(&json!({
        "code": 0,
        "data": {"Packages": [
            {"PackageCode": "TCACA_code_030_BjSt89qTvr"},
            {"PackageCode": "TCACA_code_008_cfWoLwvjU4"},
            {"PackageCode": "TCACA_code_009_0XmEQc2xOf"},
        ]}
    }))
    .unwrap();
    let expiries = quota::parse_package_expiries(&bodies, &summary, now).expect("parses");
    let expiry = |credits, expires_at| quota::WorkBuddyCreditExpiry {
        credits,
        expires_at,
    };
    assert_eq!(
        expiries,
        vec![
            // 2026-11-30 23:59:59 +08:00
            expiry(496.52, Some(1_796_054_399_000)),
            expiry(1500.0, Some(1_797_047_004_000)),
            expiry(120.5, None),
        ]
    );

    let refused = json!({"code": 11001, "data": null});
    assert!(quota::parse_package_expiries(
        &[serde_json::to_vec(&refused).unwrap()],
        &summary,
        now
    )
    .is_err());
}

/// 已知答案：和 WorkBuddy 自带的 `workbuddy_ipc` 客户端算法逐字节一致（同一算法对真实 WorkBuddy 握手通过）。
#[test]
fn wbipc_handshake_proofs_match_workbuddy() {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use hmac::Mac as _;
    let proof = |server| {
        URL_SAFE_NO_PAD.encode(
            quota::proof_mac("kat-ticket", server, "/tmp/wbipc/b-1.sock", "cn", "sn")
                .finalize()
                .into_bytes(),
        )
    };
    assert_eq!(proof(true), "sILCVa9XnCRcCgWrcPty_T1RVIw0TmYoWGVHAG8z0z8");
    assert_eq!(proof(false), "RkKbgsulra7aFlNdWWSUW-q-dfOf4maFzdlBN1z5nt0");
    assert_eq!(quota::ticket_id("kat-ticket"), "a5c716b74d187c0e");
}

#[test]
fn quota_cache_survives_re_captures_of_the_login() {
    let fx = Fixture::new();
    fx.sign_in("u-1", 1);
    let manager = fx.manager();
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    let snapshot = WorkBuddyQuotaSnapshot {
        plan_name: Some("体验版".into()),
        is_paid: false,
        total: 10.0,
        remaining: 4.0,
        used: 6.0,
        unlimited: false,
        queried_at: 1,
        expiries: Some(vec![quota::WorkBuddyCreditExpiry {
            credits: 4.0,
            expires_at: Some(2),
        }]),
    };
    assert!(manager.save_quota("u-1", snapshot.clone()).unwrap());
    // WorkBuddy 刷新了 token：重新收回副本时额度缓存不能丢
    fx.sign_in("u-1", 2);
    manager.status_for(WorkBuddyEdition::Cn).unwrap();
    let reloaded = fx.manager();
    assert_eq!(
        reloaded.quota_context("u-1").unwrap().cached,
        Some(snapshot)
    );
}

#[cfg(unix)]
mod wbipc {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    pub struct FakeBroker {
        /// 收到的帧（按顺序）
        pub frames: Arc<Mutex<Vec<Value>>>,
        pub task: tokio::task::JoinHandle<()>,
    }

    /// 起一个按 WorkBuddy 协议握手的假 broker，并写好发现文件。`server_ticket` 和发现文件里的
    /// ticket 不同时，它就证明不了自己。
    /// `routes` 是各接口路径的回包；没列的路径回 404。
    pub fn start(
        fx: &Fixture,
        ticket: &str,
        server_ticket: &str,
        routes: Vec<(&'static str, Value)>,
    ) -> FakeBroker {
        let socket = fx.data_dir.join("b-test.sock");
        let endpoint = socket.to_string_lossy().to_string();
        std::fs::create_dir_all(fx.paths.wbipc_discovery.parent().unwrap()).unwrap();
        std::fs::write(
            &fx.paths.wbipc_discovery,
            serde_json::to_vec(&json!({"endpoint": endpoint, "ticket": ticket})).unwrap(),
        )
        .unwrap();
        let listener = UnixListener::bind(&socket).unwrap();
        let frames = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&frames);
        let server_ticket = server_ticket.to_string();
        let task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read_half, mut writer) = tokio::io::split(stream);
            let mut lines = BufReader::new(read_half).lines();
            let mut client_nonce = String::new();
            let server_nonce = "server-nonce".to_string();
            while let Ok(Some(line)) = lines.next_line().await {
                let frame: Value = serde_json::from_str(&line).unwrap();
                seen.lock().unwrap().push(frame.clone());
                let reply = match frame.get("type").and_then(Value::as_str) {
                    Some("session_hello") => {
                        client_nonce = frame["client_nonce"].as_str().unwrap().to_string();
                        let proof = URL_SAFE.encode(
                            quota::proof_mac(
                                &server_ticket,
                                true,
                                &endpoint,
                                &client_nonce,
                                &server_nonce,
                            )
                            .finalize()
                            .into_bytes(),
                        );
                        json!({
                            "type": "session_challenge",
                            "protocol": 1,
                            "server_nonce": server_nonce,
                            "server_proof": proof,
                        })
                    }
                    Some("session_prove") => {
                        let expected = URL_SAFE.encode(
                            quota::proof_mac(
                                &server_ticket,
                                false,
                                &endpoint,
                                &client_nonce,
                                &server_nonce,
                            )
                            .finalize()
                            .into_bytes(),
                        );
                        assert_eq!(frame["client_proof"], json!(expected));
                        json!({"type": "session_hello_ack", "pipes": ["wb.request"]})
                    }
                    _ => match frame["method"].as_str() {
                        Some("broker/GetPipe") => json!({
                            "jsonrpc": "2.0",
                            "id": frame["id"],
                            "result": {"channel": "c:wb.request", "methods": ["http.fetch"]},
                        }),
                        Some("c:wb.request/http.fetch") => {
                            let path = frame["params"]["path"].as_str().unwrap();
                            let body = routes.iter().find(|(route, _)| *route == path);
                            json!({
                                "jsonrpc": "2.0",
                                "id": frame["id"],
                                "result": {
                                    "status": if body.is_some() { 200 } else { 404 },
                                    "headers": {"content-type": "application/json"},
                                    "body_b64": STANDARD.encode(
                                        serde_json::to_vec(&body.map(|(_, body)| body)).unwrap()
                                    ),
                                },
                            })
                        }
                        _ => continue,
                    },
                };
                let mut out = serde_json::to_vec(&reply).unwrap();
                out.push(b'\n');
                writer.write_all(&out).await.unwrap();
            }
        });
        FakeBroker { frames, task }
    }

    const URL_SAFE: base64::engine::GeneralPurpose =
        base64::engine::general_purpose::URL_SAFE_NO_PAD;

    use hmac::Mac as _;

    fn summary() -> Value {
        json!({
            "code": 0,
            "data": {
                "Packages": [{
                    "PackageCode": "TCACA_code_008_cfWoLwvjU4",
                    "CycleTotalCapacity": "100",
                    "CycleRemainCapacity": "40",
                    "CycleUsedCapacity": "60",
                }],
                "SubscriptionPackageName": "体验版",
                "IsPaidUser": false,
            }
        })
    }

    fn free_packages() -> Value {
        json!({
            "code": 0,
            "data": {"Accounts": [
                {
                    "ResourceId": "r-1",
                    "PackageCode": "TCACA_code_008_cfWoLwvjU4",
                    "CycleEndTime": "2026-11-30 23:59:59",
                    "DeductionEndTime": 2_054_864_603_000_i64,
                    "CycleCapacityRemainPrecise": "40",
                },
                {
                    // 汇总里没有的旧套餐残留，不该出现在到期列表
                    "ResourceId": "r-old",
                    "PackageCode": "TCACA_code_030_BjSt89qTvr",
                    "CycleEndTime": "2026-12-31 23:59:59",
                    "DeductionEndTime": 2_054_864_603_000_i64,
                    "CycleCapacityRemainPrecise": "500",
                },
            ]}
        })
    }

    #[tokio::test]
    async fn queries_the_current_account_through_wbipc_and_caches_it() {
        let fx = Fixture::new();
        fx.sign_in("u-1", 1);
        fx.running.store(true, Ordering::SeqCst);
        let manager = Arc::new(fx.manager());
        manager
            .import_current_edition(WorkBuddyEdition::Cn)
            .unwrap();
        let broker = start(
            &fx,
            "the-ticket",
            "the-ticket",
            vec![
                (quota::SUMMARY_PATH, summary()),
                (quota::FREE_PACKAGES_PATH, free_packages()),
            ],
        );

        let quota = account_quota(Arc::clone(&manager), "u-1".into(), false)
            .await
            .unwrap();
        assert!(quota.current);
        assert_eq!(quota.unavailable, None);
        let snapshot = quota.snapshot.expect("fresh snapshot");
        assert_eq!(snapshot.plan_name.as_deref(), Some("体验版"));
        assert_eq!(
            (snapshot.total, snapshot.remaining, snapshot.used),
            (100.0, 40.0, 60.0)
        );
        assert_eq!(
            snapshot.expiries,
            Some(vec![quota::WorkBuddyCreditExpiry {
                credits: 40.0,
                expires_at: Some(1_796_054_399_000),
            }])
        );
        broker.task.await.unwrap();

        let frames = broker.frames.lock().unwrap().clone();
        // ticket 本身从不上线，只发 sha256 前缀
        assert!(frames
            .iter()
            .all(|frame| !frame.to_string().contains("the-ticket")));
        assert_eq!(
            frames[0]["ticket_id"],
            json!(quota::ticket_id("the-ticket"))
        );
        // 两次只读查询：空 body 的额度汇总，再查汇总里出现的免费套餐的明细；
        // 没有付费套餐就不查 paid（同 WorkBuddy）
        let fetches: Vec<&Value> = frames
            .iter()
            .filter(|frame| frame["method"] == json!("c:wb.request/http.fetch"))
            .collect();
        assert_eq!(fetches.len(), 2);
        assert!(fetches
            .iter()
            .all(|fetch| fetch["params"]["method"] == json!("POST")));
        assert_eq!(fetches[0]["params"]["path"], json!(quota::SUMMARY_PATH));
        assert_eq!(
            fetches[0]["params"]["body_b64"],
            json!(STANDARD.encode("{}"))
        );
        assert_eq!(
            fetches[1]["params"]["path"],
            json!(quota::FREE_PACKAGES_PATH)
        );
        let body: Value = serde_json::from_slice(
            &STANDARD
                .decode(fetches[1]["params"]["body_b64"].as_str().unwrap())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body["PackageCodes"], json!(quota::FREE_PACKAGE_CODES));
        assert_eq!(body["Status"], json!([0, 3]));
        assert_eq!(body["PageSize"], json!(200));
        assert!(body["SlicePeriodStartTime"]
            .as_str()
            .unwrap()
            .ends_with(" 00:00:00"));

        // WorkBuddy 退出后：缓存还在，强制刷新说明是因为没在运行
        fx.running.store(false, Ordering::SeqCst);
        let reloaded = Arc::new(fx.manager());
        let cached = account_quota(Arc::clone(&reloaded), "u-1".into(), true)
            .await
            .unwrap();
        assert_eq!(cached.unavailable, Some(QuotaUnavailable::NotRunning));
        assert_eq!(cached.snapshot, Some(snapshot.clone()));
        // 不强制时 5 分钟内直接用缓存
        let within_ttl = account_quota(reloaded, "u-1".into(), false).await.unwrap();
        assert_eq!(within_ttl.unavailable, None);
        assert_eq!(within_ttl.snapshot, Some(snapshot));
    }

    #[tokio::test]
    async fn enterprise_accounts_query_the_enterprise_usage_only() {
        let fx = Fixture::new();
        let mut doc: Value = serde_json::from_str(&info_doc("u-1", 1)).unwrap();
        fx.sign_in("u-1", 1);
        doc["account"]["enterpriseId"] = json!("ent-9");
        std::fs::write(fx.paths.info(), doc.to_string()).unwrap();
        fx.running.store(true, Ordering::SeqCst);
        let manager = Arc::new(fx.manager());
        manager
            .import_current_edition(WorkBuddyEdition::Cn)
            .unwrap();
        let broker = start(
            &fx,
            "the-ticket",
            "the-ticket",
            vec![
                // 企业号在个人接口下是空的：要是还查它就会显示成 0
                (
                    quota::SUMMARY_PATH,
                    json!({"code": 0, "data": {"Packages": [], "IsPaidUser": false}}),
                ),
                (
                    quota::ENTERPRISE_USAGE_PATH,
                    json!({"code": 0, "data": {"credit": 483.6, "limitNum": 20000}}),
                ),
            ],
        );

        let quota = account_quota(manager, "u-1".into(), true).await.unwrap();
        assert_eq!(quota.unavailable, None);
        let snapshot = quota.snapshot.expect("fresh snapshot");
        assert_eq!((snapshot.total, snapshot.used), (20000.0, 483.6));
        assert_eq!(snapshot.remaining, 20000.0 - 483.6);
        broker.task.await.unwrap();

        // 只发了一次查询：空 body 的企业限额，不带 WBIPC 不放行的头
        let frames = broker.frames.lock().unwrap().clone();
        let fetches: Vec<&Value> = frames
            .iter()
            .filter(|frame| frame["method"] == json!("c:wb.request/http.fetch"))
            .collect();
        assert_eq!(fetches.len(), 1);
        assert_eq!(
            fetches[0]["params"]["path"],
            json!(quota::ENTERPRISE_USAGE_PATH)
        );
        assert_eq!(
            fetches[0]["params"]["body_b64"],
            json!(STANDARD.encode("{}"))
        );
        let headers = fetches[0]["params"]["headers"].as_object().unwrap();
        assert!(headers
            .keys()
            .all(|name| name == "content-type" || name == "accept"));
    }

    #[tokio::test]
    async fn refuses_an_endpoint_that_cannot_prove_the_ticket() {
        let fx = Fixture::new();
        fx.sign_in("u-1", 1);
        fx.running.store(true, Ordering::SeqCst);
        let manager = Arc::new(fx.manager());
        manager
            .import_current_edition(WorkBuddyEdition::Cn)
            .unwrap();
        let broker = start(
            &fx,
            "the-ticket",
            "someone-else",
            vec![(quota::SUMMARY_PATH, summary())],
        );

        let quota = account_quota(manager, "u-1".into(), true).await.unwrap();
        assert_eq!(quota.unavailable, Some(QuotaUnavailable::Failed));
        assert!(quota.snapshot.is_none());
        broker.task.await.unwrap();
        // 对面证明不了自己：只发了 hello，没有 prove，更没有请求
        let frames = broker.frames.lock().unwrap().clone();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["type"], json!("session_hello"));
    }

    #[tokio::test]
    async fn keeps_the_totals_when_package_details_fail() {
        let fx = Fixture::new();
        fx.sign_in("u-1", 1);
        fx.running.store(true, Ordering::SeqCst);
        let manager = Arc::new(fx.manager());
        manager
            .import_current_edition(WorkBuddyEdition::Cn)
            .unwrap();
        // 明细接口没配：回 404
        let broker = start(
            &fx,
            "the-ticket",
            "the-ticket",
            vec![(quota::SUMMARY_PATH, summary())],
        );

        let quota = account_quota(manager, "u-1".into(), true).await.unwrap();
        assert_eq!(quota.unavailable, None);
        let snapshot = quota.snapshot.expect("totals still fresh");
        assert_eq!(snapshot.remaining, 40.0);
        assert_eq!(snapshot.expiries, None);
        broker.task.await.unwrap();
    }
}

#[tokio::test]
async fn other_accounts_only_get_their_cached_quota() {
    let fx = Fixture::new();
    fx.running.store(true, Ordering::SeqCst);
    fx.sign_in("u-1", 1);
    let manager = Arc::new(fx.manager());
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    fx.sign_in("u-2", 1);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    // 没有发现文件：要是去连了也只会是 not_running，这里应当根本不查
    let quota = account_quota(Arc::clone(&manager), "u-1".into(), true)
        .await
        .unwrap();
    assert!(!quota.current);
    assert_eq!(quota.unavailable, Some(QuotaUnavailable::NotCurrent));
    assert!(quota.snapshot.is_none());
    assert!(account_quota(manager, "missing".into(), false)
        .await
        .is_err());
}

#[tokio::test]
async fn current_account_without_running_workbuddy_reports_not_running() {
    let fx = Fixture::new();
    fx.sign_in("u-1", 1);
    let manager = Arc::new(fx.manager());
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    let quota = account_quota(manager, "u-1".into(), false).await.unwrap();
    assert!(quota.current);
    assert_eq!(quota.unavailable, Some(QuotaUnavailable::NotRunning));
    assert!(quota.snapshot.is_none());
}

// ---------- 重新登录 ----------

#[test]
fn reauth_back_into_the_same_account_replaces_its_expired_snapshot() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    fixture.write_profile("u-1", "Alice", "pro");
    let expired = json!({
        "account": {"uid": "u-1", "type": "personal"},
        "auth": {"refreshExpiresAt": 1_000_000_000_000_i64},
    });
    std::fs::write(fixture.paths.info(), serde_json::to_vec(&expired).unwrap()).unwrap();
    let before = manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap()
        .account;
    assert!(before.expired);
    assert!(manager.prepare_reauth("missing").is_err());

    manager.prepare_reauth("u-1").unwrap();
    // 走「登录另一个账号」：只在本机写登出标记，`.info` 原样留着
    assert!(fixture.paths.logout_marker().exists());
    assert_eq!(manager.live_state_for(WorkBuddyEdition::Cn).reauth, None);

    // 用户在 WorkBuddy 里重新登录了同一个号；画像暂时读不到时也保留原来的昵称
    std::fs::remove_file(&fixture.paths.profile_snapshot).unwrap();
    fixture.sign_in("u-1", 3);
    let live = manager.live_state_for(WorkBuddyEdition::Cn);
    let id = live
        .reauth
        .as_ref()
        .map(|outcome| outcome.id)
        .unwrap_or_default();
    assert_eq!(
        live.reauth,
        Some(WorkBuddyReauthOutcome {
            id,
            edition: WorkBuddyEdition::Cn,
            target_id: "u-1".into(),
            target_login: "Alice".into(),
            account_id: "u-1".into(),
            login: "Alice".into(),
            same_account: true,
            created: false,
        })
    );
    assert!(live.imported);
    // 结果留一会儿：别处先读到了也不会把它吞掉，界面按 id 只提示一次
    assert_eq!(
        manager
            .live_state_for(WorkBuddyEdition::Cn)
            .reauth
            .map(|outcome| outcome.id),
        Some(id)
    );

    let status = manager.status_for(WorkBuddyEdition::Cn).unwrap();
    assert_eq!(status.accounts.len(), 1);
    let after = &status.accounts[0];
    assert_eq!(after.id, "u-1");
    assert_eq!(after.nickname.as_deref(), Some("Alice"));
    assert_eq!(after.added_at, before.added_at);
    assert!(!after.expired);
    let store = manager.lock();
    let saved = &store.accounts["u-1"];
    assert_eq!(saved.bundle.info, STANDARD.encode(info_doc("u-1", 3)));
    assert!(store.dismissed.is_empty());
}

#[test]
fn reauth_into_another_account_adds_it_and_keeps_the_target() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    fixture.sign_in("u-1", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();

    manager.prepare_reauth("u-1").unwrap();
    fixture.sign_in("u-3", 0);
    // 自动收录（状态刷新）先收下了新登录，结果仍然报给界面
    let status = manager.status_for(WorkBuddyEdition::Cn).unwrap();
    assert_eq!(status.current_account_id.as_deref(), Some("u-3"));
    assert_eq!(status.accounts.len(), 2);
    let outcome = manager.live_state_for(WorkBuddyEdition::Cn).reauth.unwrap();
    assert!(!outcome.same_account);
    assert!(outcome.created);
    assert_eq!(outcome.target_id, "u-1");
    assert_eq!(outcome.account_id, "u-3");
    // 原账号的快照不动
    let store = manager.lock();
    assert_eq!(
        store.accounts["u-1"].bundle.info,
        STANDARD.encode(info_doc("u-1", 0))
    );
}

#[test]
fn reauth_while_workbuddy_runs_waits_for_a_login_inside_workbuddy() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    fixture.sign_in("u-1", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    fixture.sign_in("u-2", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();

    fixture.running.store(true, Ordering::SeqCst);
    assert!(manager.prepare_reauth("u-1").is_err());
    assert!(
        !fixture.paths.logout_marker().exists(),
        "运行中不写登出标记"
    );
    // 当前那个号自己刷新 token 不算新登录
    fixture.sign_in("u-2", 1);
    assert_eq!(manager.live_state_for(WorkBuddyEdition::Cn).reauth, None);

    // 用户在 WorkBuddy 里退出、重新登录目标账号
    fixture.sign_in("u-1", 4);
    let outcome = manager.live_state_for(WorkBuddyEdition::Cn).reauth.unwrap();
    assert!(outcome.same_account);
    assert_eq!(
        manager.lock().accounts["u-1"].bundle.info,
        STANDARD.encode(info_doc("u-1", 4))
    );
}

#[test]
fn signing_in_another_account_collects_the_new_login() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    fixture.sign_in("u-1", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();

    manager
        .prepare_new_login_edition(WorkBuddyEdition::Cn)
        .unwrap();
    // 登录页上还没登：等着，原来的号自己刷新 token 也不算新登录
    // （WorkBuddy 登录后自己会清掉登出标记）
    fixture.sign_in("u-1", 3);
    let _ = std::fs::remove_file(fixture.paths.logout_marker());
    assert_eq!(
        manager
            .status_for(WorkBuddyEdition::Cn)
            .unwrap()
            .accounts
            .len(),
        1
    );

    // 用户在 WorkBuddy 里登了另一个号：这是用户自己点的加号流程，照常收录
    fixture.sign_in("u-2", 0);
    let live = manager.live_state_for(WorkBuddyEdition::Cn);
    assert!(live.imported);
    assert_eq!(live.uncollected_login, None);
    assert_eq!(live.reauth, None, "不是重新登录，不报重新登录的结果");
    let status = manager.status_for(WorkBuddyEdition::Cn).unwrap();
    assert_eq!(status.accounts.len(), 2);
    assert_eq!(status.current_account_id.as_deref(), Some("u-2"));

    // 只收这一次：之后再换的号回到「提示后手动收录」
    fixture.sign_in("u-3", 0);
    let status = manager.status_for(WorkBuddyEdition::Cn).unwrap();
    assert_eq!(status.accounts.len(), 2);
    assert_eq!(
        manager
            .live_state_for(WorkBuddyEdition::Cn)
            .uncollected_login
            .as_deref(),
        Some("u-3")
    );
}

#[test]
fn plain_new_login_and_removal_cancel_a_pending_reauth() {
    let fixture = Fixture::new();
    let manager = fixture.manager();
    fixture.sign_in("u-1", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();

    manager.prepare_reauth("u-1").unwrap();
    manager
        .prepare_new_login_edition(WorkBuddyEdition::Cn)
        .unwrap();
    fixture.sign_in("u-3", 0);
    assert_eq!(manager.live_state_for(WorkBuddyEdition::Cn).reauth, None);

    manager.prepare_reauth("u-1").unwrap();
    manager.remove("u-1").unwrap();
    fixture.sign_in("u-4", 0);
    assert_eq!(manager.live_state_for(WorkBuddyEdition::Cn).reauth, None);
}

#[test]
fn user_data_dir_follows_the_signed_in_account() {
    let fixture = Fixture::new();
    let root = fixture.data_dir.join("workbuddy");
    // 没登录：数据目录本身
    assert_eq!(user_data_dir_in(&fixture.paths, &root), root);

    fixture.sign_in("u-1", 0);
    assert_eq!(
        user_data_dir_in(&fixture.paths, &root),
        root.join("user-u-1-personal")
    );

    // 企业账号按 enterpriseId 分目录
    let mut doc: Value = serde_json::from_str(&info_doc("u-2", 0)).unwrap();
    doc["account"]["enterpriseId"] = json!("ent-9");
    std::fs::write(fixture.paths.info(), doc.to_string()).unwrap();
    assert_eq!(
        user_data_dir_in(&fixture.paths, &root),
        root.join("user-u-2-ent-9")
    );

    // 登出标记在时 WorkBuddy 当没登录
    std::fs::write(fixture.paths.logout_marker(), "{}").unwrap();
    assert_eq!(user_data_dir_in(&fixture.paths, &root), root);
}

#[test]
fn user_data_dir_falls_back_when_the_account_is_unreadable() {
    let fixture = Fixture::new();
    let root = fixture.data_dir.join("workbuddy");
    for account in [
        json!({"uid": envelope()}),
        json!({"uid": "../escape"}),
        json!({"uid": "a/b"}),
    ] {
        std::fs::write(
            fixture.paths.info(),
            json!({ "account": account }).to_string(),
        )
        .unwrap();
        assert_eq!(user_data_dir_in(&fixture.paths, &root), root);
    }
    std::fs::write(fixture.paths.info(), "not json").unwrap();
    assert_eq!(user_data_dir_in(&fixture.paths, &root), root);
}

/// An account file that can't be read (a hand-edit typo, a newer format after a
/// downgrade) holds the only copies of the other accounts' logins. Collecting the
/// live login saves; that save must not destroy the old file.
#[test]
fn an_unreadable_account_file_is_kept_instead_of_overwritten() {
    let fx = Fixture::new();
    fx.sign_in("u-1", 0);
    fx.manager()
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    fx.sign_in("u-2", 0);
    fx.manager()
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    let store_path = fx.data_dir.join(STORE_FILENAME);
    let mut unreadable = std::fs::read(&store_path).unwrap();
    unreadable.extend_from_slice(b"\n}");
    std::fs::write(&store_path, &unreadable).unwrap();

    let manager = fx.manager();
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    let status = manager.status_for(WorkBuddyEdition::Cn).unwrap();

    assert_eq!(status.current_account_id.as_deref(), Some("u-2"));
    assert!(
        crate::test_support::dir_holds_file_with(&fx.data_dir, &unreadable),
        "the unreadable account file was overwritten"
    );
}

#[test]
fn workbuddy_ai_accounts_import_switch_and_prepare_logout_marker() {
    let fx = Fixture::new();
    // 删掉预先建好的 .workbuddy 目录，模拟只装了 WorkBuddy AI 的机器
    std::fs::remove_dir_all(fx.paths.keyblob.parent().unwrap()).unwrap();

    fx.sign_in_ai("u-ai-1", 0);
    fx.write_profile_ai("u-ai-1", "Alice AI", "pro");
    let manager = fx.manager();

    let live = manager.live_state_for(WorkBuddyEdition::Global);
    assert_eq!(live.edition, WorkBuddyEdition::Global);
    assert!(live.signed_in && live.recognized && !live.imported);

    let first = manager
        .import_current_edition(WorkBuddyEdition::Global)
        .unwrap();
    assert!(first.created);
    assert_eq!(first.account.id, "ai:u-ai-1");
    assert_eq!(first.account.edition, WorkBuddyEdition::Global);
    assert_eq!(first.account.label(), "Alice AI");
    assert_eq!(first.account.plan.as_deref(), Some("pro"));

    // 准备登录另一个账号应把登出标记写到 workbuddy-desktop-ai.info.logged-out，绝不碰国内版
    manager
        .prepare_new_login_edition(WorkBuddyEdition::Global)
        .unwrap();
    assert!(fx.ai_paths.logout_marker().exists());
    assert!(!fx.paths.logout_marker().exists());

    // 登进第二个 AI 账号并收录
    fx.sign_in_ai("u-ai-2", 0);
    fx.write_profile_ai("u-ai-2", "Bob AI", "free");
    let second = manager
        .import_current_edition(WorkBuddyEdition::Global)
        .unwrap();
    assert!(second.created);
    assert_eq!(second.account.id, "ai:u-ai-2");

    // 切回第一个 AI 账号：只写回 AI 的 .info、观测文件和 ~/.workbuddy-ai/keyblob
    manager
        .switch_to_in_edition("ai:u-ai-1", WorkBuddyEdition::Global)
        .unwrap();
    assert_eq!(fx.ai_info(), info_doc("u-ai-1", 0));
    assert_eq!(fx.ai_keyblob(), "ai-keyblob-u-ai-1-0");
    assert!(fx.ai_observation().contains("u-ai-1"));
    assert!(!fx.paths.info().exists());
    assert!(!fx.paths.keyblob.exists());
}

#[test]
fn dual_editions_coexist_and_never_cross_contaminate() {
    let fx = Fixture::new();
    let manager = fx.manager();

    // 国内版和国际版同时登录，甚至使用相同原始 uid
    fx.sign_in("same-uid", 1);
    fx.write_profile("same-uid", "国内号", "pro");
    fx.sign_in_ai("same-uid", 2);
    fx.write_profile_ai("same-uid", "国际号", "free");

    // 两版都只提示未收录登录，轮询不会把任一版本自动收进账号表。
    assert!(manager
        .status_for(WorkBuddyEdition::Cn)
        .unwrap()
        .accounts
        .is_empty());
    assert!(manager
        .status_for(WorkBuddyEdition::Global)
        .unwrap()
        .accounts
        .is_empty());
    assert_eq!(
        manager
            .live_state_for(WorkBuddyEdition::Cn)
            .uncollected_login
            .as_deref(),
        Some("国内号")
    );
    assert_eq!(
        manager
            .live_state_for(WorkBuddyEdition::Global)
            .uncollected_login
            .as_deref(),
        Some("国际号")
    );
    assert!(!fx.data_dir.join(STORE_FILENAME).exists());
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    assert_eq!(
        manager
            .status_for(WorkBuddyEdition::Cn)
            .unwrap()
            .accounts
            .len(),
        1
    );
    assert!(manager
        .status_for(WorkBuddyEdition::Global)
        .unwrap()
        .accounts
        .is_empty());
    assert!(manager.live_state_for(WorkBuddyEdition::Cn).imported);
    assert!(!manager.live_state_for(WorkBuddyEdition::Global).imported);

    manager
        .import_current_edition(WorkBuddyEdition::Global)
        .unwrap();
    let cn_status = manager.status_for(WorkBuddyEdition::Cn).unwrap();
    let ai_status = manager.status_for(WorkBuddyEdition::Global).unwrap();
    assert_eq!(cn_status.accounts.len(), 1);
    assert_eq!(cn_status.current_account_id.as_deref(), Some("same-uid"));
    assert_eq!(ai_status.accounts.len(), 1);
    assert_eq!(ai_status.current_account_id.as_deref(), Some("ai:same-uid"));

    // 跨版本切换必须被拒绝
    assert!(manager
        .switch_to_in_edition("same-uid", WorkBuddyEdition::Global)
        .is_err());
    assert!(manager
        .switch_to_in_edition("ai:same-uid", WorkBuddyEdition::Cn)
        .is_err());

    // 再各收录一个备用号
    fx.sign_in("cn-2", 0);
    fx.sign_in_ai("ai-2", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    manager
        .import_current_edition(WorkBuddyEdition::Global)
        .unwrap();
    assert_eq!(
        manager
            .status_for(WorkBuddyEdition::Cn)
            .unwrap()
            .accounts
            .len(),
        2
    );
    assert_eq!(
        manager
            .status_for(WorkBuddyEdition::Global)
            .unwrap()
            .accounts
            .len(),
        2
    );

    // 当国际版正在运行、国内版已退出时：切国内版应成功，且不触碰国际版任何文件
    fx.running.store(false, Ordering::SeqCst);
    fx.ai_running.store(true, Ordering::SeqCst);
    manager
        .switch_to_in_edition("same-uid", WorkBuddyEdition::Cn)
        .unwrap();
    assert_eq!(fx.info(), info_doc("same-uid", 1));
    assert_eq!(fx.keyblob(), "keyblob-same-uid-1");
    assert_eq!(fx.ai_info(), info_doc("ai-2", 0));
    assert_eq!(fx.ai_keyblob(), "ai-keyblob-ai-2-0");

    // 此时切国际版应被拦下（国际版正在运行）
    let err = manager
        .switch_to_in_edition("ai:same-uid", WorkBuddyEdition::Global)
        .unwrap_err()
        .to_string();
    assert!(err.contains("WorkBuddy AI"));

    // 关闭国际版、打开国内版：切国际版应成功，且国内版文件完全不动
    fx.running.store(true, Ordering::SeqCst);
    fx.ai_running.store(false, Ordering::SeqCst);
    manager
        .switch_to_in_edition("ai:same-uid", WorkBuddyEdition::Global)
        .unwrap();
    assert_eq!(fx.ai_info(), info_doc("same-uid", 2));
    assert_eq!(fx.ai_keyblob(), "ai-keyblob-same-uid-2");
    assert_eq!(fx.info(), info_doc("same-uid", 1));
    assert_eq!(fx.keyblob(), "keyblob-same-uid-1");

    // 检查锁目录也按版本隔离
    fx.ai_running.store(false, Ordering::SeqCst);
    std::fs::create_dir_all(fx.paths.lock_dir()).unwrap();
    // 国内版锁目录不影响国际版切换
    manager
        .switch_to_in_edition("ai:ai-2", WorkBuddyEdition::Global)
        .unwrap();
    assert_eq!(fx.ai_info(), info_doc("ai-2", 0));
    std::fs::remove_dir(fx.paths.lock_dir()).unwrap();
}

#[test]
fn a_requested_new_login_only_collects_the_requested_edition_once() {
    for edition in WorkBuddyEdition::ALL {
        let other = match edition {
            WorkBuddyEdition::Cn => WorkBuddyEdition::Global,
            WorkBuddyEdition::Global => WorkBuddyEdition::Cn,
        };
        let fx = Fixture::new();
        let manager = fx.manager();
        fx.sign_in("cn-old", 0);
        fx.sign_in_ai("ai-old", 0);
        manager
            .import_current_edition(WorkBuddyEdition::Cn)
            .unwrap();
        manager
            .import_current_edition(WorkBuddyEdition::Global)
            .unwrap();
        manager.prepare_new_login_edition(edition).unwrap();

        // 另一版独立换号不能完成这次登录，也不能自动收录。
        match edition {
            WorkBuddyEdition::Cn => fx.sign_in_ai("unrequested", 1),
            WorkBuddyEdition::Global => fx.sign_in("unrequested", 1),
        }
        assert_eq!(manager.status_for(edition).unwrap().accounts.len(), 1);
        assert_eq!(manager.status_for(other).unwrap().accounts.len(), 1);
        assert!(manager.reauth.lock_recover().is_some());

        match edition {
            WorkBuddyEdition::Cn => fx.sign_in("requested", 1),
            WorkBuddyEdition::Global => fx.sign_in_ai("requested", 1),
        }
        assert_eq!(manager.live_state_for(edition).reauth, None);
        let status = manager.status_for(edition).unwrap();
        assert_eq!(status.accounts.len(), 2);
        assert!(status
            .accounts
            .iter()
            .any(|account| account.edition == edition && account.label() == "requested"));
        assert!(!manager
            .status_for(other)
            .unwrap()
            .accounts
            .iter()
            .any(|account| account.label() == "unrequested"));
        assert!(manager.reauth.lock_recover().is_none());

        // 主动登录流程只收录一次，后续切换回到手动收录。
        match edition {
            WorkBuddyEdition::Cn => fx.sign_in("later", 2),
            WorkBuddyEdition::Global => fx.sign_in_ai("later", 2),
        }
        assert_eq!(manager.status_for(edition).unwrap().accounts.len(), 2);
    }
}

#[test]
fn reauth_outcome_is_scoped_to_its_own_edition() {
    let fx = Fixture::new();
    let manager = fx.manager();
    fx.sign_in("cn-1", 0);
    fx.sign_in_ai("ai-1", 0);
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    manager
        .import_current_edition(WorkBuddyEdition::Global)
        .unwrap();

    manager.prepare_reauth("ai:ai-1").unwrap();
    fx.sign_in_ai("ai-1", 5);

    assert_eq!(manager.live_state_for(WorkBuddyEdition::Cn).reauth, None);
    let ai_reauth = manager
        .live_state_for(WorkBuddyEdition::Global)
        .reauth
        .expect("reauth outcome should be visible on Global edition");
    assert_eq!(ai_reauth.edition, WorkBuddyEdition::Global);
    assert!(ai_reauth.same_account);
}

#[test]
fn legacy_store_without_edition_field_defaults_to_cn() {
    let fx = Fixture::new();
    let legacy = json!({
        "version": 1,
        "accounts": {
            "u-legacy": {
                "id": "u-legacy",
                "kind": "personal",
                "nickname": "Legacy",
                "bundle": {
                    "info": STANDARD.encode(info_doc("u-legacy", 0).as_bytes()),
                    "observations": {},
                    "keyblob": STANDARD.encode(b"kb-legacy")
                },
                "added_at": 1700000000,
                "captured_at": 1700000000
            }
        }
    });
    std::fs::write(
        fx.data_dir.join(STORE_FILENAME),
        serde_json::to_vec_pretty(&legacy).unwrap(),
    )
    .unwrap();

    let manager = fx.manager();
    let cn_status = manager.status_for(WorkBuddyEdition::Cn).unwrap();
    assert_eq!(cn_status.accounts.len(), 1);
    assert_eq!(cn_status.accounts[0].id, "u-legacy");
    assert_eq!(cn_status.accounts[0].edition, WorkBuddyEdition::Cn);
    assert!(manager
        .status_for(WorkBuddyEdition::Global)
        .unwrap()
        .accounts
        .is_empty());
}

#[test]
fn live_state_is_scoped_per_edition_and_reports_installed_separately() {
    let fx = Fixture::new();
    std::fs::create_dir_all(fx.paths.keyblob.parent().unwrap().join("logs")).unwrap();
    let manager =
        fx.manager_with_installed(Arc::new(|edition| edition == WorkBuddyEdition::Global));
    let cn_state = manager.live_state_for(WorkBuddyEdition::Cn);
    assert_eq!(cn_state.edition, WorkBuddyEdition::Cn);
    assert!(!cn_state.installed);

    let ai_state = manager.live_state_for(WorkBuddyEdition::Global);
    assert_eq!(ai_state.edition, WorkBuddyEdition::Global);
    assert!(ai_state.installed);

    assert!(
        !fx.manager_with_installed(Arc::new(|_| false))
            .live_state_for(WorkBuddyEdition::Global)
            .installed
    );
}

#[test]
fn uninstalled_edition_ignores_leftover_credentials_after_account_removal() {
    let fx = Fixture::new();
    let installed_flag = Arc::new(AtomicBool::new(true));
    let manager = {
        let installed = Arc::clone(&installed_flag);
        fx.manager_with_installed(Arc::new(move |edition| {
            edition == WorkBuddyEdition::Cn && installed.load(Ordering::SeqCst)
        }))
    };

    // 先前登录并收录，随后在 CC Switch 中移除账号
    fx.sign_in("u-1", 0);
    fx.write_profile("u-1", "Alice", "pro");
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    manager.remove("u-1").unwrap();

    // 卸载前客户端仍在，仍会提示当前登录未收录
    let while_installed = manager.live_state_for(WorkBuddyEdition::Cn);
    assert!(while_installed.installed);
    assert!(while_installed.signed_in);
    assert_eq!(while_installed.uncollected_login.as_deref(), Some("Alice"));

    // 卸载客户端（磁盘仍残留 .info / keyblob / 画像）：不得再显示登录状态提示
    installed_flag.store(false, Ordering::SeqCst);
    let after_uninstall = manager.live_state_for(WorkBuddyEdition::Cn);
    assert!(!after_uninstall.installed);
    assert!(!after_uninstall.running);
    assert!(!after_uninstall.signed_in);
    assert!(!after_uninstall.recognized);
    assert!(!after_uninstall.imported);
    assert_eq!(after_uninstall.uncollected_login, None);

    // 即使残留的是无法识别的 .info 或登出标记，也同样不提示已登录
    std::fs::write(fx.paths.info(), br#"{"account":{}}"#).unwrap();
    let with_unrecognized = manager.live_state_for(WorkBuddyEdition::Cn);
    assert!(!with_unrecognized.installed);
    assert!(!with_unrecognized.signed_in);
    assert!(!with_unrecognized.recognized);

    std::fs::write(fx.paths.logout_marker(), b"2026-12-03T00:00:00Z").unwrap();
    let with_logout_marker = manager.live_state_for(WorkBuddyEdition::Cn);
    assert!(!with_logout_marker.installed);
    assert!(!with_logout_marker.signed_in);
}

#[test]
fn overlapping_edition_files_block_import_and_switch_without_changing_credentials() {
    let fx = Fixture::new();
    fx.sign_in("cn-a", 1);
    fx.sign_in_ai("ai-user", 1);
    fx.manager()
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    fx.manager()
        .import_current_edition(WorkBuddyEdition::Global)
        .unwrap();
    fx.sign_in("cn-b", 2);
    let ai_keyblob = fx.ai_keyblob();
    let cn_keyblob = fx.keyblob();
    let ai_info = fx.ai_info();
    let cn_info = fx.info();

    for file in ["keyblob", "profile_snapshot", "wbipc_discovery"] {
        let mut cn = fx.paths.clone();
        match file {
            "keyblob" => cn.keyblob = fx.ai_paths.keyblob.clone(),
            "profile_snapshot" => cn.profile_snapshot = fx.ai_paths.profile_snapshot.clone(),
            "wbipc_discovery" => cn.wbipc_discovery = fx.ai_paths.wbipc_discovery.clone(),
            _ => unreachable!(),
        }
        let manager = WorkBuddyAccountManager::with_paths(
            fx.data_dir.clone(),
            WorkBuddyPaths {
                cn,
                ai: fx.ai_paths.clone(),
            },
            Arc::new(|_| false),
        );
        let err = manager
            .import_current_edition(WorkBuddyEdition::Cn)
            .unwrap_err();
        assert!(
            err.to_string().contains("WORKBUDDY_CONFIG_DIR"),
            "{file}: {err}"
        );
        assert!(manager
            .status_for(WorkBuddyEdition::Cn)
            .unwrap()
            .current_account_id
            .is_none());
        assert!(manager.switch_to("cn-a").is_err(), "{file}");
        assert!(
            manager
                .prepare_new_login_edition(WorkBuddyEdition::Cn)
                .is_err(),
            "{file}"
        );
        assert_eq!(fx.ai_keyblob(), ai_keyblob, "{file}");
        assert_eq!(fx.keyblob(), cn_keyblob, "{file}");
        assert_eq!(fx.ai_info(), ai_info, "{file}");
        assert_eq!(fx.info(), cn_info, "{file}");
        assert!(!fx.paths.logout_marker().exists(), "{file}");
        assert!(!fx.ai_paths.logout_marker().exists(), "{file}");
    }
}

#[cfg(unix)]
#[test]
fn credential_isolation_resolves_directory_and_file_symlinks() {
    let fx = Fixture::new();
    fx.sign_in("cn-a", 1);
    fx.sign_in_ai("ai-user", 1);
    let alias = fx._dir.path().join("cn-alias");
    std::os::unix::fs::symlink(fx.paths.keyblob.parent().unwrap(), &alias).unwrap();
    let paths = WorkBuddyPaths {
        cn: fx.paths.clone(),
        ai: WorkBuddyEditionPaths::in_dirs(
            WorkBuddyEdition::Global,
            fx.ai_paths.legacy_auth_dir.clone(),
            alias,
        ),
    };
    assert!(paths.ensure_isolated().is_err());

    std::fs::remove_file(&fx.ai_paths.keyblob).unwrap();
    std::os::unix::fs::symlink(&fx.paths.keyblob, &fx.ai_paths.keyblob).unwrap();
    assert!(fx
        .manager()
        .import_current_edition(WorkBuddyEdition::Cn)
        .is_err());
    assert_eq!(fx.keyblob(), "keyblob-cn-a-1");

    // 恢复独立 keyblob，再测共享 auth 目录下 `.info` / `.logged-out` 符号链接串版（#9649 / #9786 workaround）
    std::fs::remove_file(&fx.ai_paths.keyblob).unwrap();
    std::fs::write(&fx.ai_paths.keyblob, b"keyblob-ai-user-1").unwrap();
    let isolated_paths = WorkBuddyPaths {
        cn: fx.paths.clone(),
        ai: fx.ai_paths.clone(),
    };
    assert!(isolated_paths.ensure_isolated().is_ok());

    std::fs::remove_file(fx.paths.info()).unwrap();
    std::os::unix::fs::symlink(fx.ai_paths.info(), fx.paths.info()).unwrap();
    assert!(isolated_paths.ensure_isolated().is_err());

    std::fs::remove_file(fx.paths.info()).unwrap();
    std::fs::write(fx.paths.info(), b"restored").unwrap();
    std::os::unix::fs::symlink(fx.ai_paths.logout_marker(), fx.paths.logout_marker()).unwrap();
    assert!(isolated_paths.ensure_isolated().is_err());
}

#[test]
fn shared_auth_file_path_blocks_access_without_modifying_credentials() {
    let fx = Fixture::new();
    fx.sign_in("cn-a", 1);
    fx.sign_in_ai("ai-user", 1);
    // 同一个 auth 文件名同时被 cn 与 ai 使用时必须被拦截
    let mut cn_paths = fx.paths.clone();
    cn_paths.edition = WorkBuddyEdition::Global;
    cn_paths.auth_dir = fx.ai_paths.auth_dir.clone();
    let paths = WorkBuddyPaths {
        cn: cn_paths,
        ai: fx.ai_paths.clone(),
    };
    assert!(paths.ensure_isolated().is_err());
}

#[test]
fn detects_windows_and_unix_processes_per_edition_including_5_12_1_rename() {
    // Windows 国内版：既认 WorkBuddy.exe 也认 5.12.1 起的 WorkBuddy-app.exe
    assert!(is_windows_workbuddy_process(
        "WorkBuddy.exe",
        WorkBuddyEdition::Cn
    ));
    assert!(is_windows_workbuddy_process(
        "WorkBuddy-app.exe",
        WorkBuddyEdition::Cn
    ));
    assert!(is_windows_workbuddy_process(
        "workbuddy-app.exe",
        WorkBuddyEdition::Cn
    ));
    assert!(!is_windows_workbuddy_process(
        "WorkBuddyAI.exe",
        WorkBuddyEdition::Cn
    ));
    assert!(!is_windows_workbuddy_process(
        "WorkBuddy-AI.exe",
        WorkBuddyEdition::Cn
    ));
    assert!(!is_windows_workbuddy_process(
        "Uninstall WorkBuddy.exe",
        WorkBuddyEdition::Cn
    ));

    // Windows 国际版：认 WorkBuddyAI.exe 及 -app / WorkBuddy-AI 变体，不认国内版
    assert!(is_windows_workbuddy_process(
        "WorkBuddyAI.exe",
        WorkBuddyEdition::Global
    ));
    assert!(is_windows_workbuddy_process(
        "WorkBuddyAI-app.exe",
        WorkBuddyEdition::Global
    ));
    assert!(is_windows_workbuddy_process(
        "WorkBuddy AI.exe",
        WorkBuddyEdition::Global
    ));
    assert!(is_windows_workbuddy_process(
        "WorkBuddy-AI.exe",
        WorkBuddyEdition::Global
    ));
    assert!(!is_windows_workbuddy_process(
        "WorkBuddy.exe",
        WorkBuddyEdition::Global
    ));
    assert!(!is_windows_workbuddy_process(
        "WorkBuddy-app.exe",
        WorkBuddyEdition::Global
    ));

    // macOS / Linux 进程识别严格区分国内版和国际版（包括 .app 内嵌二进制名与大小写）
    assert!(is_workbuddy_process_for(
        "/Applications/WorkBuddy.app/Contents/MacOS/Electron",
        WorkBuddyEdition::Cn
    ));
    assert!(!is_workbuddy_process_for(
        "/Applications/WorkBuddy AI.app/Contents/MacOS/Electron",
        WorkBuddyEdition::Cn
    ));
    assert!(!is_workbuddy_process_for(
        "/Applications/WorkBuddy AI.app/Contents/MacOS/WorkBuddy",
        WorkBuddyEdition::Cn
    ));
    assert!(is_workbuddy_process_for(
        "/Applications/WorkBuddy AI.app/Contents/MacOS/Electron",
        WorkBuddyEdition::Global
    ));
    assert!(is_workbuddy_process_for(
        "/Applications/WorkBuddy AI.app/Contents/MacOS/WorkBuddy",
        WorkBuddyEdition::Global
    ));
    assert!(is_workbuddy_process_for(
        "/Applications/workbuddy ai.app/Contents/MacOS/Electron",
        WorkBuddyEdition::Global
    ));
    assert!(is_workbuddy_process_for(
        "/opt/WorkBuddyAI/workbuddy-ai",
        WorkBuddyEdition::Global
    ));
    assert!(!is_workbuddy_process_for(
        "/Applications/WorkBuddy.app/Contents/MacOS/Electron",
        WorkBuddyEdition::Global
    ));
    assert!(!is_workbuddy_process_for(
        "/Applications/WorkBuddy.app/Contents/MacOS/workbuddy-ai",
        WorkBuddyEdition::Global
    ));
}

#[test]
fn quota_context_uses_each_editions_own_discovery_and_running_state() {
    let fx = Fixture::new();
    fx.sign_in("u-cn", 0);
    fx.sign_in_ai("u-ai", 0);
    let manager = fx.manager();
    manager
        .import_current_edition(WorkBuddyEdition::Cn)
        .unwrap();
    manager
        .import_current_edition(WorkBuddyEdition::Global)
        .unwrap();

    fx.running.store(false, Ordering::SeqCst);
    fx.ai_running.store(true, Ordering::SeqCst);

    let cn_ctx = manager.quota_context("u-cn").unwrap();
    assert!(cn_ctx.current);
    assert!(!cn_ctx.running);
    assert_eq!(cn_ctx.discovery, fx.paths.wbipc_discovery);

    let ai_ctx = manager.quota_context("ai:u-ai").unwrap();
    assert!(ai_ctx.current);
    assert!(ai_ctx.running);
    assert_eq!(ai_ctx.discovery, fx.ai_paths.wbipc_discovery);
}

#[test]
#[serial_test::serial]
fn system_manager_picks_up_runtime_per_edition_dir_overrides() {
    let home = crate::test_support::TestHome::new();
    let app_data = home.path().join(".cc-switch");
    std::fs::create_dir_all(&app_data).unwrap();
    let prev = crate::settings::get_settings();

    let cn_dir = home.path().join("custom-wb-cn");
    let ai_dir = home.path().join("custom-wb-ai");
    let manager = WorkBuddyAccountManager::new(app_data);

    let mut next = prev.clone();
    next.workbuddy_config_dir = Some(cn_dir.to_string_lossy().into_owned());
    next.workbuddy_ai_config_dir = Some(ai_dir.to_string_lossy().into_owned());
    crate::settings::update_settings(next).unwrap();

    let resolved = manager.paths.resolve();
    assert_eq!(resolved.cn.keyblob, cn_dir.join("keyblob"));
    assert_eq!(
        resolved.cn.wbipc_discovery,
        cn_dir.join("wbipc/endpoint.json")
    );
    assert_eq!(resolved.ai.keyblob, ai_dir.join("keyblob"));
    assert_eq!(
        resolved.ai.wbipc_discovery,
        ai_dir.join("wbipc/endpoint.json")
    );

    crate::settings::update_settings(prev).unwrap();
}
