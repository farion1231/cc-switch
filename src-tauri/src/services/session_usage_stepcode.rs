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
    usage_entries: false,
    title_slot: false,
    subagent_tool_results: false,
    step_auto_clm_usage: true,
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
    use std::str::FromStr;

    type Row = (String, String, [i64; 4], Decimal, i64, Option<String>);

    fn step_row(tok: [i64; 4], cost: &str, err: Option<&str>) -> Row {
        let status = if err.is_some() { 500 } else { 200 };
        (
            "step".into(),
            "step-3.5-flash".into(),
            tok,
            Decimal::from_str(cost).unwrap(),
            status,
            err.map(str::to_string),
        )
    }

    fn query_rows(db: &Database) -> Result<Vec<Row>, AppError> {
        let conn = lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT app_type, provider_id, model, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, total_cost_usd, status_code, error_message
             FROM proxy_request_logs WHERE data_source = 'stepcode_session'
             ORDER BY created_at, request_id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                assert_eq!(r.get::<_, String>(0)?, "stepcode");
                let tok = [r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?];
                let cost = Decimal::from_str(&r.get::<_, String>(7)?).unwrap();
                Ok((r.get(1)?, r.get(2)?, tok, cost, r.get(8)?, r.get(9)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    #[test]
    fn imports_assistant_usage_and_ignores_step_activity_entries() -> Result<(), AppError> {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("stepcode-session.jsonl");
        let lines = [
            r#"{"type":"session","version":3,"id":"step-sess-1","timestamp":"2026-10-29T13:16:32.926Z","cwd":"/work"}"#,
            r#"{"type":"message","id":"u1","parentId":null,"timestamp":"2026-10-29T13:17:00.000Z","message":{"role":"user","content":[{"type":"text","text":"hello"}]}}"#,
            r#"{"type":"message","id":"a1","parentId":"u1","timestamp":"2026-10-29T13:17:10.000Z","message":{"role":"assistant","content":[{"type":"text","text":"ok"}],"api":"openai-completions","provider":"step","model":"step-3.5-flash","timestamp":1793279825000,"usage":{"input":300,"output":120,"cacheRead":2048,"cacheWrite":64,"totalTokens":2532,"cost":{"input":0.0003,"output":0.0006,"cacheRead":0.0001,"cacheWrite":0.00005,"total":0.00105}},"stopReason":"stop"}}"#,
            // `step.activity` must not be counted even with nested/top-level usage.
            r#"{"type":"custom","customType":"step.activity","id":"act-1","parentId":"a1","timestamp":"2026-10-29T13:17:11.000Z","data":{"kind":"turn_summary","usage":{"input":300,"output":120,"cacheRead":2048,"cacheWrite":64,"totalTokens":2532,"cost":{"total":0.00105}}},"usage":{"input":300,"output":120,"totalTokens":420}}"#,
            // Compaction without provider/model lands on placeholder row.
            r#"{"type":"compaction","id":"c1","parentId":"act-1","timestamp":"2026-10-29T13:18:00.000Z","summary":"compacted","usage":{"input":20,"output":10,"cacheRead":0,"cacheWrite":0,"totalTokens":30,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}"#,
        ];
        std::fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();

        let db = Database::memory()?;
        let res = sync_pi_files(&db, &STEPCODE, std::slice::from_ref(&path));
        assert!(res.errors.is_empty() && res.imported == 2, "{res:?}");
        let rows = query_rows(&db)?;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], step_row([300, 120, 2048, 64], "0.00105", None));
        assert_eq!(
            (rows[1].0.as_str(), rows[1].2[0], rows[1].2[1]),
            ("_stepcode_session", 20, 10)
        );
        let stats = db.get_provider_stats(None, None, Some("stepcode"), None, None)?;
        assert!(stats.iter().any(|p| {
            p.provider_id == "_stepcode_session" && p.provider_name == "Step Code (Session)"
        }));
        Ok(())
    }

    #[test]
    fn imports_matching_step_auto_clm_usage_and_skips_mismatched_origin() -> Result<(), AppError> {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("stepcode-auto-clm.jsonl");
        let lines = [
            r#"{"type":"session","version":3,"id":"step-sess-child","timestamp":"2026-10-29T13:16:32.926Z","cwd":"/work"}"#,
            // Matching sessionId with entry id + second request without id (attemptId + request).
            r#"{"type":"custom","customType":"step-auto-clm-usage","id":"clm-1","parentId":null,"timestamp":"2026-10-29T13:17:05.000Z","data":{"version":1,"attemptId":"att-1","sessionId":"step-sess-child","sourceLeafId":"u1","provider":"step","model":"step-3.5-flash","request":1,"stopReason":"stop","missingUsage":false,"late":false,"usage":{"input":1200,"output":250,"cacheRead":4096,"cacheWrite":128,"totalTokens":5674,"cost":{"input":0.0012,"output":0.00075,"cacheRead":0.0002,"cacheWrite":0.0001,"total":0.00225}}}}"#,
            r#"{"type":"custom","customType":"step-auto-clm-usage","timestamp":"2026-10-29T13:17:06.000Z","data":{"version":1,"attemptId":"att-1","sessionId":"step-sess-child","provider":"step","model":"step-3.5-flash","request":2,"stopReason":"stop","usage":{"input":1200,"output":250,"cacheRead":4096,"cacheWrite":128,"totalTokens":5674,"cost":{"input":0.0012,"output":0.00075,"cacheRead":0.0002,"cacheWrite":0.0001,"total":0.00225}}}}"#,
            // Failed request without usage -> status 500 + error.
            r#"{"type":"custom","customType":"step-auto-clm-usage","id":"clm-err","parentId":"clm-1","timestamp":"2026-10-29T13:17:07.000Z","data":{"version":1,"attemptId":"att-2","sessionId":"step-sess-child","provider":"step","model":"step-3.5-flash","request":1,"stopReason":"error","missingUsage":true,"late":false,"error":"context window exceeded"}}"#,
            // Mismatched sessionId, missing sessionId, zero-usage non-error, and activity/capability records are skipped.
            r#"{"type":"custom","customType":"step-auto-clm-usage","id":"clm-parent","parentId":"clm-err","timestamp":"2026-10-29T13:17:08.000Z","data":{"version":1,"attemptId":"att-0","sessionId":"step-sess-parent","provider":"step","model":"step-3.5-flash","request":1,"stopReason":"stop","usage":{"input":9999,"output":888,"cacheRead":0,"cacheWrite":0,"totalTokens":10887,"cost":{"total":0.5}}}}"#,
            r#"{"type":"custom","customType":"step-auto-clm-usage","id":"clm-missing-sid","parentId":"clm-parent","timestamp":"2026-10-29T13:17:09.000Z","data":{"version":1,"attemptId":"att-3","provider":"step","model":"step-3.5-flash","request":1,"stopReason":"stop","usage":{"input":500,"output":100,"cacheRead":0,"cacheWrite":0,"cost":{"total":0.05}}}}"#,
            r#"{"type":"custom","customType":"step-auto-clm-usage","id":"clm-zero","parentId":"clm-missing-sid","timestamp":"2026-10-29T13:17:10.000Z","data":{"version":1,"attemptId":"att-4","sessionId":"step-sess-child","provider":"step","model":"step-3.5-flash","request":1,"stopReason":"stop","usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"cost":{"total":0}}}}"#,
            r#"{"type":"custom","customType":"step.activity","id":"act-2","parentId":"clm-zero","timestamp":"2026-10-29T13:17:11.000Z","data":{"sessionId":"step-sess-child","kind":"skill","usage":{"input":777,"output":333,"cost":{"total":0.99}}}}"#,
            r#"{"type":"custom","customType":"step.activity_capabilities","id":"cap-1","parentId":"act-2","timestamp":"2026-10-29T13:17:12.000Z","data":{"sessionId":"step-sess-child","usage":{"input":555,"output":111,"cost":{"total":0.55}}}}"#,
        ];
        std::fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();

        let db = Database::memory()?;
        let r1 = sync_pi_files(&db, &STEPCODE, std::slice::from_ref(&path));
        assert!(r1.errors.is_empty() && r1.imported == 3, "{r1:?}");

        // Copying and re-syncing deduplicates without double counting.
        let copy = temp.path().join("stepcode-auto-clm-copy.jsonl");
        std::fs::copy(&path, &copy).unwrap();
        let r2 = sync_pi_files(&db, &STEPCODE, std::slice::from_ref(&copy));
        assert!(r2.errors.is_empty() && (r2.imported, r2.skipped) == (0, 3));

        let ok = || step_row([1200, 250, 4096, 128], "0.00225", None);
        let err = step_row([0; 4], "0", Some("context window exceeded"));
        assert_eq!(query_rows(&db)?, vec![ok(), ok(), err]);
        Ok(())
    }
}
