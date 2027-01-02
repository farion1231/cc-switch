# Codex subscription limits for desktop clients on Windows

A local status bar such as [Smooth](https://github.com/fursonek/smooth) can show one indicator per managed Codex account. The source is the Auth Center account list, including accounts with no provider card. This endpoint exposes a display snapshot. It has no operations for account selection, configuration changes or credential retrieval.

## Start a server

The pipe is **off by default**. Fully exit CC Switch, including the tray process. From the directory containing a Windows build with this feature, run these commands in PowerShell.

```powershell
$env:CC_SWITCH_CODEX_QUOTA_PIPE = '1'
Start-Process -FilePath '.\cc-switch.exe'
```

Use the actual executable name for your build. A second launch that reuses an existing process cannot change the running process's environment.

| Value at launch | Account labels |
| --- | --- |
| `1` | Stable aliases, such as `Codex · a1b2c3`. The workspace field is omitted. |
| `names` | The Auth Center display login (possibly an email address) and workspace when available. |
| Unset or anything else | Pipe disabled. |

To disable it, exit CC Switch, run `Remove-Item Env:CC_SWITCH_CODEX_QUOTA_PIPE -ErrorAction SilentlyContinue` in the same shell and relaunch.

The server rejects remote connections, uses an owner-only Windows ACL and refuses to start if the pipe is already owned. **Any local process with access as that user can request the same data.** Aliases are stable and linkable. Treat snapshots as private even in alias mode. Only enable names when that exposure is acceptable. Clients should use identification-level security QoS, treat replies as untrusted display data and never send secrets. No proxy port, database migration or additional credentials are required.

## Read a snapshot

1. Open the local byte pipe `\\.\pipe\CCSwitch.CodexQuota.v1` for reading and writing. Retry a busy pipe with a bounded backoff.
2. Write the UTF-8 bytes `GET /v1/codex/quota\n`, ending in one LF. This is the only request. No headers or body are needed.
3. Read one UTF-8 JSON line through LF, then close the handle promptly. The server handles one connection at a time with a three-second deadline. An unknown request gets no response.

Example with invented data, formatted here for readability.

```json
{
  "version": 1,
  "app": "codex",
  "manual": false,
  "accounts": [
    {
      "id": "a1b2c3000000000000000001",
      "name": "Codex · a1b2c3",
      "default": true,
      "status": "ok",
      "seen": 1767225600,
      "plan": "Plus",
      "credits": null,
      "spare": 0,
      "windows": [
        { "used": 24, "minutes": 300, "label": "", "resets_at": "2026-01-01T04:00:00Z" },
        { "used": 17, "minutes": 10080, "label": "", "resets_at": null }
      ]
    },
    {
      "id": "f2e3d4000000000000000002",
      "name": "Codex · f2e3d4",
      "default": false,
      "status": "login"
    }
  ]
}
```

Check `version` and `app` before reading accounts. Ignore unknown fields. Key rows by the opaque 24-hex-character `id`, even if two names are identical. Only `ok` rows have usable limits. `seen` is Unix time in seconds. `used` is a percentage from 0 to 100. A zero duration denotes an unknown interval. `label` can qualify a model-specific window. Reset times are ISO 8601 or null. Discard expired windows. `plan` and `credits` can be null. `spare` counts available resets.

| Status | Client behavior |
| --- | --- |
| `ok` | Display the fresh windows. |
| `pending` | A background lookup was requested. Retry after a few seconds. |
| `login` | Keep the account visible and direct the user to sign in again. |
| `manual` | The user opted for manual queries. Refresh in the Auth Center. |
| `unavailable` | Keep an empty indicator and try again at the next ordinary refresh. |

No polling task runs while there are no clients. A read returns the current cache. In automatic mode it may also schedule the existing CC Switch quota command, which handles OAuth refresh internally. Pipe-triggered requests are limited to once per account every five minutes, with up to three concurrent lookups per batch. Successful readings older than 15 minutes are omitted. A failed account never supplies a percentage for another account.

The protocol carries no raw account IDs, OAuth tokens, error messages, prompts, session files or per-request logs. Clients that want daily token totals can compute them independently from their local history.

Run `cargo test --lib codex_quota_ipc` in `src-tauri` on Windows to exercise the field selection, refresh policy and a disposable test pipe.
