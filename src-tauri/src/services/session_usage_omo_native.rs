//! OmO Native session usage importer.
//!
//! OmO Native is the standalone CLI of Oh My OpenAgent. It keeps its agent dir
//! under `~/.omo/agent` and writes Senpi's session JSONL, which is the Pi
//! session format: `sessions/--<path>--/<timestamp>_<id>.jsonl`. The parsing
//! engine is shared with [`super::session_usage_pi`]; this module declares only
//! what makes OmO its own source.

use crate::database::Database;
use crate::error::AppError;
use crate::services::session_usage::{SessionSyncResult, SyncCursors};
use crate::services::session_usage_pi::Flavor;
use std::fs;
use std::path::{Path, PathBuf};

/// Deep enough for `sessions/--<project>--/`, including nested subagent files.
const MAX_SESSION_DEPTH: usize = 4;

pub(crate) const OMO_NATIVE: Flavor = Flavor {
    app_type: "omo-native",
    data_source: "omo_native_session",
    provider_placeholder: "_omo_native_session",
    cutoff_key: None,
    id_prefix: "omo_native_session",
    hash_tag: "omo-native-session",
    label: "OmO Native",
    model_usage_carrier: false,
    title_slot: false,
    // OmO's subagents keep their own session files, like Oh My Pi's.
    subagent_tool_results: false,
    session_files,
};

fn session_files() -> Result<Vec<PathBuf>, String> {
    let agent_dir =
        crate::omo_native_config::get_omo_native_agent_dir().map_err(|error| error.to_string())?;
    let mut files = Vec::new();
    collect_jsonl(&agent_dir.join("sessions"), &mut files, MAX_SESSION_DEPTH);
    files.sort();
    Ok(files)
}

fn collect_jsonl(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_jsonl(&path, out, depth - 1);
        } else if path.extension().is_some_and(|ext| ext == "jsonl") {
            out.push(path);
        }
    }
}

/// Import usage from every OmO Native session file under the agent dir.
pub(crate) fn sync_omo_native_usage(
    db: &Database,
    cursors: &SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    super::session_usage_pi::sync_flavor_with_cursors(db, &OMO_NATIVE, cursors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::lock_conn;
    use crate::services::session_usage::SyncCursors;
    use serde_json::json;

    fn session_line(provider: &str, model: &str, input: u64, output: u64) -> String {
        json!({
            "type": "message",
            "id": "m1",
            "timestamp": "2026-12-08T00:36:49.704Z",
            "message": {
                "role": "assistant",
                "provider": provider,
                "model": model,
                "usage": {
                    "input": input,
                    "output": output,
                    "cacheRead": 0,
                    "cacheWrite": 0,
                    "reasoning": 0,
                    "totalTokens": input + output,
                    "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}
                },
                "timestamp": 1_796_690_208_312_i64,
                "timing": {"generationMs": 82}
            }
        })
        .to_string()
    }

    #[test]
    fn imports_omo_native_session_usage_under_its_own_source(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let _agent_dir = crate::omo_native_config::test_support::TestAgentDir::new();
        let agent_dir = crate::omo_native_config::get_omo_native_agent_dir()?;
        let project = agent_dir.join("sessions/--Users-me--");
        fs::create_dir_all(&project)?;
        fs::write(
            project.join("2026-12-08T00-36-15-288Z_s1.jsonl"),
            format!(
                "{}\n{}\n",
                json!({"type": "session", "id": "s1"}),
                session_line("my-provider", "deepseek-v4.1-flash", 120, 30)
            ),
        )?;

        let db = Database::memory()?;
        sync_omo_native_usage(&db, &SyncCursors::default())?;

        let conn = lock_conn!(&db.conn);
        let row: (String, String, String, i64) = conn.query_row(
            "SELECT app_type, data_source, model, output_tokens FROM proxy_request_logs",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        assert_eq!(row.0, "omo-native");
        assert_eq!(row.1, "omo_native_session");
        assert_eq!(row.2, "deepseek-v4.1-flash");
        assert_eq!(row.3, 30);
        Ok(())
    }
}
