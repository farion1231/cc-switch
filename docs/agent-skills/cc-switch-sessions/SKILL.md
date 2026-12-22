---
name: cc-switch-sessions
description: Search and read the user's past AI coding agent conversations (Claude Code, Codex, Gemini and others) stored on this machine, using the cc-switch-sessions command. Use it when the user refers to an earlier discussion, asks "did we talk about X", wants the context of a past decision, or when you need what was said in another session of the same project.
---

# cc-switch-sessions

`cc-switch-sessions` is the command-line companion of CC Switch. It reads the history of conversations that the user had with AI coding agents on this machine, across agents (`providerId` tells which one), and prints JSON.

Full options and the `--full` fields are in `reference.md`, or run `cc-switch-sessions docs reference`. This file (`cc-switch-sessions docs`) holds the workflow and the compact output fields. Together they are the authoritative JSON contract.

## When to use it

- The user mentions an earlier conversation ("what did we decide about the cache last week?").
- You need prior discussion about the current project that is not in your context.
- You want the exact wording around a hit, not just a summary.

`search` looks in three scopes (`--in`, default all): `text`, the messages the user and the agent exchanged; `tool`, the agent's tool calls (commands, paths, search terms, URLs), failed tool results and subagent reports; `agent`, the messages inside subagent transcripts, counted under the session that started the subagent. Output of successful tool calls, file contents and text injected by the agent harness are not indexed. Matching is a case-insensitive substring match, not a semantic search: search for distinctive words that were actually used. A query of 1 or 2 ASCII characters skips `tool` (with `--in tool` alone: a `usage` error).

- `summary` (only with `--full`) is the last message of the session, not a summary of it. Judge relevance by `title` and the excerpts.
- A name with aliases or several spellings (a project and its code name): search each one separately.
- Sessions can share a `title`. Tell them apart by `lastActiveAt` and `sessionId`.

## Workflow: search, then show

1. `cc-switch-sessions search <word> [--project .] [--provider claude] [--since 7d]`. Add `--exclude-session <your own sessionId>` when you run inside a session (it usually comes first: look for a `lastActiveAt` within minutes and excerpts that are this conversation).
2. Pick a hit. Name its session: `--session <sessionId>`, or, when the hit has `sourcePath`, `--provider <providerId> --source <sourcePath>`. Take a `snippets[].messageIndex`. If that excerpt has `agent`, add `--agent <agent>` (as is) in step 3: its `messageIndex` counts in that subagent transcript, not in the session.
3. `cc-switch-sessions show --session <sessionId> [--agent <agent>] --around <messageIndex> -n 0 --match <the same word>` reads that message, a tool call or result included (`"in":"tool"`); `-n 3` adds three on each side. Read on with `--from <nextFrom>` while `nextFrom` is present; `--tail -n 5` reads the end. Add `--tools` to also see the tool calls and failed results between the messages.

An excerpt without `in` is from the conversation, `"in":"tool"` from a tool call or result, `"in":"agent"` from a subagent. `matchIn` counts matches outside `text`; when it adds up to `matchCount`, the word was only touched while working (a command, an error, a subagent), never discussed. `textSessions` counts the sessions that discuss it; `--in text` keeps only those. The other `totalSessions - textSessions` come last; for tool and subagent matches only, use `--in tool,agent`.

`messageIndex` is the message's position in the whole session. It is the only message number; hidden messages take numbers too, so it is not consecutive and can exceed `totalMessages`. Always take it from `snippets[].messageIndex`, `messages[].messageIndex` or `nextFrom`.

Keeping output small: lower `--limit`; `--snippets 0` when you only need which sessions match; `show -n 0`; lower `--max-chars`. Do not redirect output to a file to cut it down. The default `--rank recent` lists sessions with a `text` match first, then the rest, each by last activity; use `bm25` to find the session that discusses a common word most.

## Invocation

```
cc-switch-sessions [global options] <command> [options]
```

| Global option | Meaning |
|---|---|
| `--config-dir <dir>` | Another CC Switch config directory. Normally not needed. |
| `--json` / `--jsonl` | One JSON document (default) / one object per line, the summary last. |
| `--full` | Print every field (default: the compact set below). |
| `-h`, `--help`, `--version` | Plain text, exit 0. |

Output goes to stdout, compact, ending in a newline. Optional fields whose value is empty are omitted, so test for presence. On failure stdout holds the error document (see Errors); stderr one line for humans, not to be parsed. `docs` prints this file (`docs reference`: the reference) as plain text.

| Command | Main options |
|---|---|
| `list` | `--provider <id>`, `--project <dir>`, `--since <time>`, `--until <time>`, `--limit <n>` (50), `--offset <k>`, `--refresh` |
| `sync` | none. Rescans sessions and updates the content index. Run it when `search` reports `index_not_built`. |
| `search <query>` | the `list` filters, `--in <text,tool,agent\|all>` (all), `--limit <n>` (20, at most 200), `--rank <recent\|bm25>`, `--session <id>`, `--exclude-session <id>`, `--snippets <n>` (3), `--snippet-chars <n>` (120), `--no-sync`, `--sync-timeout <s>` (10) |
| `show` | `--session <id>` or `--provider <id> --source <path>`; `--agent <agent>`, `--tools`, `--around <i>`, `--from <i>`, `--tail`, `-n <n>`, `--max-chars <n>` (2000), `--match <text>` |

`<time>` is RFC 3339, a date (`2026-03-06`, local midnight) or a relative value (`30m`, `24h`, `7d` ago). `--provider`, `--in`, `--session` and `--exclude-session` can repeat. `search` needs "message content search" turned on in CC Switch (Sessions page); it cannot be turned on from the command line. It brings the index up to date first when it can, and the result says how (`sync`, `stale`, `incomplete`). `show` reads the session file directly and does not need the index.

## Output contract

Every JSON document has `schemaVersion`.

Current schema version: `2`

Check it and fail loudly if it is not the one you were written for (`reference.md` says when it changes). With `--jsonl`, `list`, `search` and `show` print the result elements (`sessions`, `hits`, `messages`) one per line, then a summary line with `schemaVersion` and the other fields. All times are RFC 3339 local time with a UTC offset, to the second, and can be passed to `--since` / `--until`.

The `Default` and `--full` columns say in which tier a field appears: `yes`, `no`, or the condition. `reference.md` lists the fields that only `--full` adds (`summary`, `resumeCommand` outside `show`, `snippets[].highlights`).

### Output: envelope

| Field | Type | Meaning |
|---|---|---|
| `schemaVersion` | number | Version of this contract. |

### Output: session

Used by `list` (each element of `sessions`), `search` (the base of each element of `hits`) and `show` (`session`).

| Field | Type | Default | `--full` | Meaning |
|---|---|---|---|---|
| `providerId` | string | yes | yes | The agent: `claude`, `codex`, `gemini`... |
| `sessionId` | string, optional | yes | yes | The agent's session id. A `search` hit whose session is not in the saved list has none: identify it by `providerId` and `sourcePath`. |
| `title` | string, optional | yes | yes | |
| `projectDir` | string, optional | yes | yes | Directory the session ran in. |
| `lastActiveAt` | string, optional | yes | yes | Last activity. Absent when the session file carries no time. |
| `createdAt` | string, optional | only when `lastActiveAt` is absent | yes | Creation time; the one time to sort by when `lastActiveAt` is absent. |
| `sessionRecords` | number, optional | when greater than 1 | when greater than 1 | Records sharing this `providerId` and `sessionId` (a Codex session split over several files, each with its own `messageIndex` numbers). When present, name the session by `sourcePath`. |
| `sourcePath` | string, optional | only when `sessionId` is absent or `sessionRecords` is present | yes | Pass with `providerId` to `show --provider <providerId> --source <sourcePath>`. |

### Output: list

| Field | Type | Meaning |
|---|---|---|
| `sessions` | array of session | |
| `total` | number | Sessions matching the filters, before `--limit`. |
| `truncated` | boolean | More sessions follow this page. |
| `nextOffset` | number, optional | The `--offset` of the next page, present when `truncated`. |
| `scannedAt` | string, optional | When the list was scanned. |

### Output: search

| Field | Type | Default | `--full` | Meaning |
|---|---|---|---|---|
| `query` | string | yes | yes | The query as searched. |
| `rank` | `"recent"` or `"bm25"` | yes | yes | The order actually used. |
| `in` | array of string | yes | yes | Scopes searched, in the order `text`, `tool`, `agent`. |
| `hits` | array | yes | yes | Session fields plus `matchCount`, `matchIn` and `snippets`; one hit per session. |
| `hits[].matchCount` | number | yes | yes | Matching messages in this session, all scopes searched. |
| `hits[].matchIn` | object, optional | when a match is outside `text` | when a match is outside `text` | Matches per scope other than `text`. |
| `matchIn.tool`, `matchIn.agent` | number, optional | when greater than 0 | when greater than 0 | Matching messages in that scope. |
| `hits[].snippets` | array | yes | yes | Excerpts of matching messages, `text` first; absent with `--snippets 0`. |
| `snippets[].messageIndex` | number | yes | yes | Use with `show --around`. |
| `snippets[].role` | `"user"`, `"assistant"` or `"tool"` | yes | yes | Who wrote the message; `tool` for a tool result. |
| `snippets[].in` | `"tool"` or `"agent"`, optional | when not `text` | when not `text` | Scope of the excerpt; absent for `text`. |
| `snippets[].agent` | string, optional | when `in` is `agent` | when `in` is `agent` | The subagent transcript; `messageIndex` counts in it. |
| `snippets[].text` | string | yes | yes | Excerpt of the message. |
| `totalSessions` | number | yes | yes | Sessions with a match, before `--limit`. |
| `textSessions` | number | yes | yes | Of `totalSessions`, those with a match in `text`; 0 without `text`. |
| `totalMatches` | number | yes | yes | Matching messages in total. |
| `truncated` | boolean | yes | yes | True when `--limit` cut the hits. |
| `sync` | string | yes | yes | What happened before searching: `completed`, `timed_out`, `skipped_fresh`, `skipped_app_running`, `skipped_flag` or `skipped_busy`. |
| `stale` | boolean | yes | yes | The result may miss the newest messages. About time only. |
| `incomplete` | boolean | yes | yes | The index is missing content: `skippedSources` > 0 or `incompleteProviders` not empty. |
| `skippedSources` | number | yes | yes | Session files the last full sync had to skip. Their messages are missing or out of date. |
| `incompleteProviders` | array of string | yes | yes | Providers whose scan was incomplete in the last full sync. |
| `syncedAt` | string, optional | yes | yes | When the index was last fully synced. |

An empty `hits` with no error means no match in the indexed text, which is not the whole history when `incomplete` is true.

### Output: show

Same in both tiers, apart from `session`.

| Field | Type | Default | `--full` | Meaning |
|---|---|---|---|---|
| `session.resumeCommand` | string, optional | yes | yes | Resumes the session in its agent; run it in `projectDir`. |

| Field | Type | Meaning |
|---|---|---|
| `session` | session | See above. With `--agent`, still the session that started the subagent. |
| `agent` | string, optional | The `--agent` given. |
| `messages` | array | The selected messages, in order. With `--tools` a message with text and tool calls gives two elements, text first. |
| `messages[].messageIndex` | number | Position in the whole session (with `--agent`, in that transcript). |
| `messages[].role` | `"user"`, `"assistant"` or `"tool"` | `tool` for a tool result. |
| `messages[].in` | `"tool"`, optional | The element holds the message's tool calls, failed results or subagent reports, redacted like `search`; absent for text. |
| `messages[].text` | string | Possibly cut by `--max-chars`. |
| `messages[].ts` | string, optional | Message time. |
| `messages[].truncated` | boolean | True when `text` was cut by `--max-chars`. |
| `messages[].textOffset` | number, optional | Present when `text` does not start at the message start (see `--match`): the character where the window starts. |
| `totalMessages` | number | Visible messages in the session (with `--tools`, also those with only tool calls). `-n` and `nextFrom` count messages too, not elements. |
| `nextFrom` | number, optional | The `messageIndex` of the next visible message; pass it as `--from`. Never present with `--tail`. |

## Errors and exit codes

On failure stdout holds `{"schemaVersion":2,"error":{"code":"...","message":"..."}}`. Branch on `code` or the exit code; `message` is for humans. `ambiguous_session` also has `error.candidates`, see `reference.md`.

| Exit code | `error.code` | When | What to do |
|---|---|---|---|
| 0 | none | Success, including a search without matches. | |
| 1 | `internal` | A read or write failed, or the index is damaged beyond repair. | Report the message to the user; do not retry in a loop. |
| 2 | `usage` | Bad arguments, unknown command, bad time format. | Fix the command line. |
| 3 | `content_search_disabled` | `search` while message content search is off. | Ask the user to turn it on in CC Switch. You cannot. `list` and `show` still work. |
| 3 | `index_not_built` | Content search is on but the index was never fully built. | Run `cc-switch-sessions sync`, then search again. |
| 4 | `not_found` | `show` found no such session, or the source cannot be read. | Check the id or `sourcePath`; try `list --refresh`. |
| 4 | `ambiguous_session` | `show --session` matched several sessions. | Pick one of `error.candidates`: `--provider <providerId> --source <sourcePath>`. |
| 5 | `index_owned_by_app` | `sync` while the CC Switch app is running. | Nothing to do: the app keeps the index current. |
| 5 | `index_busy` | `sync` while another command line process is writing the index. | Wait a little and retry. |
| 6 | `index_newer` | The index was created by a newer CC Switch. | Tell the user to upgrade this command; do not retry. |

## Sensitive content

The index copies session content; `text` and `agent` are stored as written, pasted secrets included. In `tool`, credential-like values become `[REDACTED]` before indexing (token prefixes such as `sk-` or `ghp_`, JWTs, `Bearer`/`Basic` values, values of names with `key`, `token`, `secret`, `password` or `credential`, or after Chinese labels such as `密码：`, URL passwords, private keys); the names stay searchable. This is best effort, not a guarantee. Successful tool output is not indexed: to find text in it, read the session file (`sourcePath`, with `--full`) or use `rg`.

## Reading `stale` and `incomplete`

- `stale` is true when `sync` is `timed_out`, or when `sync` is not `completed` and `syncedAt` is over 15 minutes old: the newest messages may be missing. Run `cc-switch-sessions sync` and search again, or read the session you suspect with `show`. If a recent conversation is what you need, say so to the user instead of concluding that nothing was discussed. `skipped_fresh` is never stale.
- `incomplete` is true when part of the history is not in the index, however fresh it is: a search can miss those sessions whatever the words. Repeating `search` or `sync` does not clear it. Tell the user which `incompleteProviders` or how many `skippedSources` could not be indexed; to look anyway, find the session with `list` and read it with `show`.
