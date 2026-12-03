//! Step Code session usage importer.
//!
//! Step Code persists Pi's session JSONL format under its own agent directory
//! (`~/.stepcode/agent/sessions` by default), so parsing and incremental sync
//! reuse [`super::session_usage_pi`] with Step Code's own [`Flavor`] identity.

use crate::database::Database;
use crate::error::AppError;
use crate::services::session_usage::{SessionSyncResult, SyncCursors};
use crate::services::session_usage_pi::Flavor;
use crate::session_manager::providers::{pi, stepcode};

pub(crate) const STEPCODE: Flavor = Flavor {
    app_type: "stepcode",
    data_source: "stepcode_session",
    provider_placeholder: "_stepcode_session",
    cutoff_key: None,
    id_prefix: "stepcode_session",
    hash_tag: "stepcode-session",
    label: "Step Code",
    model_usage_carrier: false,
    title_slot: false,
    subagent_tool_results: false,
    session_files: || pi::session_files_for(&stepcode::STEPCODE),
};

/// Import usage from every Step Code session file under the session browser's
/// current root and layout rules.
pub(crate) fn sync_stepcode_usage(
    db: &Database,
    cursors: &SyncCursors,
) -> Result<SessionSyncResult, AppError> {
    super::session_usage_pi::sync_flavor_with_cursors(db, &STEPCODE, cursors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::lock_conn;
    use crate::services::session_usage_pi::sync_pi_files;
    use rust_decimal::Decimal;
    use std::fs::File;
    use std::io::Write;
    use std::path::Path;
    use std::str::FromStr;

    fn write_lines(path: &Path, lines: &[&str]) {
        let mut file = File::create(path).expect("create session");
        for line in lines {
            writeln!(file, "{line}").expect("write session line");
        }
    }

    #[test]
    fn imports_assistant_usage_and_ignores_step_activity_entries() -> Result<(), AppError> {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("stepcode-session.jsonl");
        write_lines(
            &path,
            &[
                r#"{"type":"session","version":3,"id":"step-sess-1","timestamp":"2026-10-29T13:16:32.926Z","cwd":"/work"}"#,
                r#"{"type":"message","id":"u1","parentId":null,"timestamp":"2026-10-29T13:17:00.000Z","message":{"role":"user","content":[{"type":"text","text":"hello"}]}}"#,
                r#"{"type":"message","id":"a1","parentId":"u1","timestamp":"2026-10-29T13:17:10.000Z","message":{"role":"assistant","content":[{"type":"text","text":"ok"}],"api":"openai-completions","provider":"step","model":"step-3.5-flash","timestamp":1793279825000,"usage":{"input":300,"output":120,"cacheRead":2048,"cacheWrite":64,"totalTokens":2532,"cost":{"input":0.0003,"output":0.0006,"cacheRead":0.0001,"cacheWrite":0.00005,"total":0.00105}},"stopReason":"stop"}}"#,
                // Step Code custom activity records must not be counted as usage even if they carry nested usage data.
                r#"{"type":"custom","customType":"step.activity","id":"act-1","parentId":"a1","timestamp":"2026-10-29T13:17:11.000Z","data":{"kind":"turn_summary","usage":{"input":300,"output":120,"cacheRead":2048,"cacheWrite":64,"totalTokens":2532,"cost":{"total":0.00105}}},"usage":{"input":300,"output":120,"totalTokens":420}}"#,
                // Compaction without provider/model lands on Step Code's placeholder row.
                r#"{"type":"compaction","id":"c1","parentId":"act-1","timestamp":"2026-10-29T13:18:00.000Z","summary":"compacted","usage":{"input":20,"output":10,"cacheRead":0,"cacheWrite":0,"totalTokens":30,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}"#,
            ],
        );

        let db = Database::memory()?;
        let result = sync_pi_files(&db, &STEPCODE, std::slice::from_ref(&path));
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(result.imported, 2);

        {
            let conn = lock_conn!(db.conn);
            type UsageRow = (String, String, String, i64, i64, i64, i64, String);
            let rows: Vec<UsageRow> = conn
                .prepare(
                    "SELECT app_type, provider_id, model, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, total_cost_usd
                     FROM proxy_request_logs WHERE data_source = 'stepcode_session'
                     ORDER BY created_at",
                )?
                .query_map([], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                    ))
                })?
                .collect::<Result<_, _>>()?;
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().all(|row| row.0 == "stepcode"));
            assert_eq!(rows[0].1, "step");
            assert_eq!(rows[0].2, "step-3.5-flash");
            assert_eq!(
                (rows[0].3, rows[0].4, rows[0].5, rows[0].6),
                (300, 120, 2048, 64)
            );
            assert_eq!(
                Decimal::from_str(&rows[0].7).expect("assistant cost"),
                Decimal::from_str("0.00105").expect("expected cost")
            );
            assert_eq!(rows[1].1, "_stepcode_session");
            assert_eq!((rows[1].3, rows[1].4), (20, 10));
        }

        let providers = db.get_provider_stats(None, None, Some(STEPCODE.app_type), None, None)?;
        assert!(providers.iter().any(|provider| {
            provider.provider_id == STEPCODE.provider_placeholder
                && provider.provider_name == "Step Code (Session)"
        }));
        Ok(())
    }
}
