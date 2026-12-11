use std::collections::HashMap;
use std::path::PathBuf;

use crate::session_manager::SessionMeta;

use super::opencode;
use super::utils::ScanStatus;

const PROVIDER_ID: &str = "codearts";

const STORE_DIRS: [&str; 3] = ["cli-data", "codearts-data", "vscode-data"];

pub(crate) fn database_paths() -> [PathBuf; 3] {
    let root = crate::config::get_home_dir().join(".codeartsdoer");
    STORE_DIRS.map(|name| root.join(name).join("opencode.db"))
}

pub fn scan_sessions() -> Vec<SessionMeta> {
    scan_sessions_with_status(&mut ScanStatus::default())
}

pub(crate) fn scan_sessions_with_status(status: &mut ScanStatus) -> Vec<SessionMeta> {
    scan_stores(&database_paths(), status)
}

fn scan_stores(paths: &[PathBuf], status: &mut ScanStatus) -> Vec<SessionMeta> {
    let mut by_id: HashMap<String, SessionMeta> = HashMap::new();
    for path in paths {
        for mut session in opencode::scan_sqlite_sessions_at(path, status) {
            session.provider_id = PROVIDER_ID.to_owned();
            // The desktop and IDE use independent stores. A CLI resume command
            // could open a different session, so leave resuming to CodeArts.
            session.resume_command = None;
            if let Some(existing) = by_id.get(&session.session_id) {
                if existing.last_active_at >= session.last_active_at {
                    continue;
                }
            }
            by_id.insert(session.session_id.clone(), session);
        }
    }
    let mut sessions: Vec<_> = by_id.into_values().collect();
    sessions.sort_by(|a, b| {
        b.last_active_at
            .cmp(&a.last_active_at)
            .then(a.session_id.cmp(&b.session_id))
    });
    sessions
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn merges_all_three_stores_and_reads_the_newest_copy() {
        let root = tempfile::tempdir().unwrap();
        let paths = STORE_DIRS.map(|name| root.path().join(name).join("opencode.db"));
        for (index, path) in paths.iter().enumerate() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let conn = Connection::open(path).unwrap();
            conn.execute_batch("CREATE TABLE session (id TEXT, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER)").unwrap();
            for id in ["ses_shared".to_owned(), format!("ses_{index}")] {
                conn.execute(
                    "INSERT INTO session VALUES (?1, ?2, '/project', 10, ?3)",
                    rusqlite::params![id, STORE_DIRS[index], 20 + index as i64],
                )
                .unwrap();
            }
        }

        let sessions = scan_stores(&paths, &mut ScanStatus::default());
        assert_eq!(sessions.len(), 4);
        let shared = sessions
            .iter()
            .find(|s| s.session_id == "ses_shared")
            .unwrap();
        assert_eq!(shared.provider_id, PROVIDER_ID);
        assert_eq!(shared.title.as_deref(), Some("vscode-data"));
        assert_eq!(shared.project_dir.as_deref(), Some("/project"));
        let (db, id) =
            opencode::parse_sqlite_source(shared.source_path.as_deref().unwrap()).unwrap();
        assert_eq!(db, paths[2]);
        assert_eq!(id, "ses_shared");
        assert!(sessions.iter().all(|s| s.resume_command.is_none()));
    }
}
