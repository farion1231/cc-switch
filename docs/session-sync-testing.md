# Session sync verification

Run `cargo test --manifest-path src-tauri/Cargo.toml --lib services::session_sync` and `pnpm test:unit --project=jsdom tests/components/SessionCloudDialog.test.tsx`.

## Windows handoff

Use two isolated homes with different project folders and CLI providers. Configure the same storage, profile and encryption key. Start a task on A, upload, preview on B, restore twice and resume. Check that both restores return the same local path, the request includes earlier turns and the CLI uses B’s project and provider. Upload from B and repeat on A. Continue both copies separately to check that both branches remain visible.

- Codex CLI 0.180.0 and Claude Code 2.1.358 with local model responses and rclone 1.76.0 serving WebDAV and S3. All four combinations completed six round trips each (48 handoffs). Codex checks wait for `turn/completed` before reading the final turn.
- Both backends passed offline retry, lost responses, incorrect keys, damaged objects, concurrent branches and 1/8/32 MiB transfers. Listing fetched no transcripts.
- Ten pending sessions published in batches of eight and two, with one index write per batch. Restarting or compressing a restored Codex transcript without editing it made no cloud requests. A missing object was repaired on manual upload. Corrupt objects were left untouched.

[Earlier macOS/Linux trials and reproduction steps](https://github.com/JasperRoc/cc-switch/blob/7e9f9ef07280667fd663738b8fc56d3c37daece5/docs/session-sync-testing.md) cover a previous revision. Commercial WebDAV, AWS S3, OSS, COS, separate Windows machines and live Claude multi-turn and subagent tasks remain unverified.
