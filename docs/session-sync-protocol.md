# Session sync v1

Related: #9562. This channel is separate from configuration snapshots and usage data.

Remote paths are relative to the configured root and profile:

```
sessions/v1/<profile>/indexes/<device UUID>.bin
sessions/v1/<profile>/objects/<client>/<logical session UUID>/<SHA-256>.bin
```

Both object types use `sync_crypto::encrypt/decrypt` (`CCSWITCH ENC v2`), with the storage backend's existing encryption key. No second encryption format or password is introduced. The first write by a new device checks an existing encrypted index before publishing. Two devices initializing an empty store simultaneously must still use the same configured key.

A device index is `{version:1,deviceId,entries}`. Each entry records the client, logical session UUID, content hash, optional parent hash, source mtime/size, title, project path, timestamp and publishing device. An uploader reads only its own index, uploads a content-addressed object first, then publishes its encrypted index. It never rewrites another device's index and does not require `If-None-Match` support. A failed index write can leave an unreferenced object; it cannot remove a peer's entries.

Readers list the indexes directory and download only those small indexes. If a device index cannot be read or decrypted, the list shows the readable sessions and a count of skipped devices. A failed directory listing or a nonempty directory with no readable indexes returns an error. The first write still requires a successful key check when the store already has an index.

Duplicate content hashes are deduplicated. Revisions referenced as parents are hidden from the latest-version list. Multiple remaining heads for a logical session are shown as conflicts. No clock-based winner is chosen.

Native restore creates a new UUID and relocates the workspace and Codex provider bucket. A private local origin map keeps that native copy associated with the logical cloud session when it is uploaded again. Repeating the same restore into the same project returns the existing restored path.

WebDAV uses the existing MKCOL/PUT/GET transport plus Depth-1 PROPFIND. S3 uses the existing SigV4 PUT/GET plus bounded ListObjectsV2 with a delimiter. Limits: 128 devices, 2,000 entries / 4 MiB plaintext per index, 128 MiB per archive. Unknown versions, oversized responses and invalid paths are rejected. Existing objects are verified before reuse. Index publication is not a distributed transaction; readers may need to refresh after concurrent publishing or eventual-consistency delays.

Automatic upload is off by default. Once enabled it checks completed Codex and Claude Code sessions, including existing history and Claude subagents. Every minute a blocking worker scans for changes, newest first. A batch publishes up to eight objects and one index. An upload error delays the next scan for five minutes. Switching destinations disables automatic uploads.

Restore is explicit. Project files, CLI configuration and deletions do not sync. See [verification notes](session-sync-testing.md).
