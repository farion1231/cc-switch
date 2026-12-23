---
name: cc-switch-sessions
description: Search and read the user's past AI coding agent conversations (Claude Code, Codex, Gemini and others) stored on this machine, using the cc-switch-sessions command. Use it when the user refers to an earlier discussion, asks "did we talk about X", wants the context of a past decision, or when you need what was said in another session of the same project.
---

# cc-switch-sessions

`cc-switch-sessions`, the command-line companion of CC Switch, reads the user's conversations with AI coding agents on this machine (`providerId` tells which agent) and prints JSON.

This file (`cc-switch-sessions docs`) has the workflow and the compact output fields, `reference.md` (`cc-switch-sessions docs reference`) every option and the `--full` fields. Together they are the authoritative JSON contract.

## When to use it

The user mentions an earlier conversation ("what did we decide about the cache last week?"), or you need prior discussion of the project, or its exact wording, that is not in your context.

`search` looks in three scopes (`--in`, default all): `text`, what the user and the agent wrote; `tool`, the agent's tool calls (commands, paths, search terms, URLs), failed tool results and subagent reports; `agent`, the messages inside subagent transcripts, counted under the session that started the subagent. Output of successful tool calls, file contents and text injected by the agent harness are not indexed. A query of 1 or 2 ASCII characters skips `tool` (with `--in tool` alone: a `usage` error).

Matching is a case-insensitive substring match, not a semantic search: use distinctive words that were actually written. Words separated by spaces must all occur, in any order, in one message or spread over the session. More words give fewer results: if nothing is found, drop one. `--phrase` finds only the exact text. Quotes and `OR` are plain text, not operators.

- `summary` (only with `--full`) is the last message of the session, not a summary of it. Judge relevance by `title` and the excerpts.
- A name with aliases or several spellings: one search for each. In one query they would all have to occur.
- Sessions can share a `title`. Tell them apart by `lastActiveAt` and `sessionId`.

## Workflow: search, then show

1. `cc-switch-sessions search "<words>" [--project .] [--provider claude] [--since 7d]`. Add `--exclude-session <your own sessionId>` when you run inside a session (often the first hit: `lastActiveAt` within minutes, excerpts from this conversation).
2. Pick a hit. Name its session: `--session <sessionId>`, or, when the hit has `sourcePath`, `--provider <providerId> --source <sourcePath>`. Take a `snippets[].messageIndex`. If that excerpt has `agent`, add `--agent <agent>` (as is) in step 3: its `messageIndex` counts in that subagent transcript, not in the session.
3. `cc-switch-sessions show --session <sessionId> [--agent <agent>] --around <messageIndex> -n 0 --match <the same query>` reads that message, a tool call or result included (`"in":"tool"`); `-n 3` adds three on each side. Read on with `--from <nextFrom>` while `nextFrom` is present; `--tail -n 5` reads the end. Add `--tools` to also see the tool calls and failed results between the messages. `-n 0` needs `--around`.

With several words, hits come in three levels, closest first: no `level` (a message has the query as written), `"level":"message"` (a message has all the words), `"level":"session"` (the words are in different messages, perhaps unrelated: check the excerpts).

An excerpt without `in` is from the conversation, `"in":"tool"` from a tool call or result, `"in":"agent"` from a subagent. `matchIn` counts matches outside `text`; when it adds up to `matchCount`, the query was only touched while working (a command, an error, a subagent), never discussed. That does not apply to `"level":"session"`, whose `matchCount` is 0. `--in text` searches only the conversation, `--in tool,agent` only the rest.

`messageIndex` is the message's position in the whole session. Hidden messages count, so it has gaps and can exceed `totalMessages`. Always take it from `snippets[].messageIndex`, `messages[].messageIndex` or `nextFrom`.

Keeping output small: lower `--limit`; `--snippets 0` (only which sessions match); `show -n 0`; lower `--max-chars`. Do not redirect output to a file. Within a level, the default `--rank recent` lists sessions with a `text` match first, then the rest, each by last activity; `bm25` finds the session that discusses a common word most.

## Invocation

```
cc-switch-sessions [global options] <command> [options]
```

| Global option | Meaning |
|---|---|
| `--config-dir <dir>` | Another CC Switch config directory; rarely needed. |
| `--json` / `--jsonl` | One JSON document (default) / one object per line, the summary last. |
| `--full` | Print every field (default: the compact set below). |
| `-h`, `--help`, `--version` | Plain text, exit 0. |

Empty optional fields are omitted, so test for presence. On failure stdout holds the error document (see Errors); do not parse stderr.

| Command | Main options |
|---|---|
| `list` | `--provider <id>`, `--project <dir>`, `--since <time>`, `--until <time>`, `--limit <n>` (50), `--offset <k>`, `--refresh` |
| `sync` | none. Rescans sessions and updates the content index. Run it on `index_not_built`. |
| `search <query>` | the `list` filters, `--phrase`, `--in <text,tool,agent\|all>` (all), `--limit <n>` (20, at most 200), `--rank <recent\|bm25>`, `--session <id>`, `--exclude-session <id>`, `--snippets <n>` (3), `--snippet-chars <n>` (120), `--no-sync`, `--sync-timeout <s>` (10) |
| `show` | `--session <id>` or `--provider <id> --source <path>`; `--agent <agent>`, `--tools`, `--around <i>`, `--from <i>`, `--tail`, `-n <n>`, `--max-chars <n>` (2000), `--match <text>` |

`<time>` is RFC 3339, a date (`2026-03-06`, local midnight) or a relative value (`30m`, `24h`, `7d` ago). `--provider`, `--in`, `--session` and `--exclude-session` can repeat. `search` needs "message content search" turned on in CC Switch (Sessions page). It brings the index up to date first when it can, and the result says how (`sync`, `stale`, `incomplete`). `show` reads the session file and does not need the index.

Only `search` accepts `--no-sync` (elsewhere a `usage` error): `list` reads the saved list (`--refresh` rescans), `show` and `docs` never sync.

## Output contract

Every JSON document has `schemaVersion`.

Current schema version: `2`

Fail loudly if it is not the one you were written for (`reference.md` says when it changes). All times are RFC 3339 local time with a UTC offset, to the second, and can be passed to `--since` / `--until`.

The `Default` and `--full` columns say in which tier a field appears: `yes`, `no`, the condition, or `same`. Only `--full` adds `summary`, `resumeCommand` and `snippets[].highlights` (see `reference.md`), but the `session` of `show` always has `resumeCommand`.

### Output: envelope

| Field | Type | Meaning |
|---|---|---|
| `schemaVersion` | number | Version of this contract. |

### Output: session

In `list` (each of `sessions`), `search` (each of `hits`) and `show` (`session`).

| Field | Type | Default | `--full` | Meaning |
|---|---|---|---|---|
| `providerId` | string | yes | yes | The agent: `claude`, `codex`, `gemini`... |
| `sessionId` | string, optional | yes | yes | Absent for a `search` hit whose session is not in the saved list: use `providerId` and `sourcePath`. |
| `title` | string, optional | yes | yes | |
| `projectDir` | string, optional | yes | yes | Directory the session ran in. |
| `lastActiveAt` | string, optional | yes | yes | Absent when the session file carries no time. |
| `createdAt` | string, optional | only when `lastActiveAt` is absent | yes | Creation time; stands in for an absent `lastActiveAt`. |
| `sessionRecords` | number, optional | when greater than 1 | same | Records sharing this `providerId` and `sessionId` (a Codex session split over files, each with its own `messageIndex` numbers). When present, use `sourcePath`. |
| `sourcePath` | string, optional | only when `sessionId` is absent or `sessionRecords` is present | yes | For `show --provider <providerId> --source <sourcePath>`. |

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
| `words` | array of string, optional | with several words | same | The words searched for. Absent: only the query as a whole was. |
| `hits` | array | yes | yes | One per session: its session fields plus those below. |
| `hits[].level` | `"message"` or `"session"`, optional | when not the whole query | same | See the workflow. |
| `hits[].matchCount` | number | yes | yes | Messages matching at this hit's level, all scopes searched; 0 for `session`. |
| `hits[].matchIn` | object, optional | when a match is outside `text` | same | Matches per scope other than `text`. |
| `matchIn.tool`, `matchIn.agent` | number, optional | when greater than 0 | same | Matching messages in that scope. |
| `hits[].snippets` | array | yes | yes | Excerpts; absent with `--snippets 0`. |
| `snippets[].messageIndex` | number | yes | yes | Use with `show --around`. |
| `snippets[].role` | `"user"`, `"assistant"` or `"tool"` | yes | yes | Who wrote the message; `tool` for a tool result. |
| `snippets[].in` | `"tool"` or `"agent"`, optional | when not `text` | same | Scope of the excerpt; absent for `text`. |
| `snippets[].agent` | string, optional | when `in` is `agent` | same | The subagent transcript; `messageIndex` counts in it. |
| `snippets[].text` | string | yes | yes | Excerpt of the message. |
| `totalSessions` | number | yes | yes | Sessions with a match, before `--limit`. |
| `levels` | object, optional | with `words` | same | Splits `totalSessions`. |
| `levels.phrase`, `levels.message`, `levels.session` | number | with `words` | same | Also when 0. `phrase`: hits without `level`. |
| `textSessions` | number | yes | yes | Of `totalSessions`, those with a matching message in `text`; 0 without `text`. |
| `totalMatches` | number | yes | yes | Sum of `matchCount`. |
| `truncated` | boolean | yes | yes | `--limit` cut the hits. |
| `sync` | string | yes | yes | Before searching: `completed`, `timed_out`, `skipped_fresh`, `skipped_app_running`, `skipped_flag` or `skipped_busy`. |
| `stale` | boolean | yes | yes | May miss the newest messages. About time only. |
| `incomplete` | boolean | yes | yes | The index is missing content: `skippedSources` > 0 or `incompleteProviders` not empty. |
| `skippedSources` | number | yes | yes | Session files the last full sync skipped, so missing or out of date. |
| `incompleteProviders` | array of string | yes | yes | Providers not fully scanned in the last full sync. |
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
| `messages[].in` | `"tool"`, optional | Tool calls, failed results or subagent reports of the message, redacted as in `search`; absent for text. |
| `messages[].text` | string | Possibly cut by `--max-chars`. |
| `messages[].ts` | string, optional | Message time. |
| `messages[].truncated` | boolean | `text` was cut by `--max-chars`. |
| `messages[].textOffset` | number, optional | Present when `text` starts later than the message (see `--match`): at this character. |
| `totalMessages` | number | Visible messages in the session (with `--tools`, also those with only tool calls). `-n` and `nextFrom` count messages too, not elements. |
| `nextFrom` | number, optional | The next visible message; pass it as `--from`. Never present with `--tail`. |

## Errors and exit codes

On failure stdout holds `{"schemaVersion":2,"error":{"code":"...","message":"..."}}`. Branch on `code` or the exit code; `message` is for humans. `ambiguous_session` also has `error.candidates`, see `reference.md`.

| Exit code | `error.code` | When | What to do |
|---|---|---|---|
| 0 | none | Success, including a search without matches. | |
| 1 | `internal` | A read or write failed, or the index is damaged beyond repair. | Report the message to the user; do not keep retrying. |
| 2 | `usage` | Bad arguments, unknown command, bad time format. | Fix the command line. |
| 3 | `content_search_disabled` | `search` while message content search is off. | Ask the user to turn it on in CC Switch. You cannot. `list` and `show` still work. |
| 3 | `index_not_built` | Content search is on but the index was never fully built. | Run `cc-switch-sessions sync`, then search again. |
| 4 | `not_found` | `show` found no such session, or the source cannot be read. | Check the id or `sourcePath`; try `list --refresh`. |
| 4 | `ambiguous_session` | `show --session` matched several sessions. | Pick one of `error.candidates`: `--provider <providerId> --source <sourcePath>`. |
| 5 | `index_owned_by_app` | `sync` while the CC Switch app is running. | Nothing to do: the app keeps the index current. |
| 5 | `index_busy` | `sync` while another command line process is writing the index. | Wait a little and retry. |
| 6 | `index_newer` | The index was created by a newer CC Switch. | Tell the user to upgrade this command; do not retry. |

## Sensitive content

The index copies session content; `text` and `agent` are stored as written, pasted secrets included. In `tool`, credential-like values become `[REDACTED]` before indexing (token prefixes such as `sk-` or `ghp_`, JWTs, `Bearer`/`Basic` values, values of names with `key`, `token`, `secret`, `password` or `credential`, or after Chinese labels such as `密码：`, URL passwords, private keys); the names stay searchable. Best effort, not a guarantee. Successful tool output is not indexed: to find text in it, read the session file (`sourcePath`, with `--full`) or use `rg`.

## Reading `stale` and `incomplete`

- `stale` is true when `sync` is `timed_out`, or is not `completed` and `syncedAt` is over 15 minutes old. Run `cc-switch-sessions sync` and search again, or read the session you suspect with `show`. If you need a recent conversation, say so to the user instead of concluding that nothing was discussed. `skipped_fresh` is never stale.
- `incomplete` is true when part of the history is not in the index, however fresh: a search can miss it whatever the words. Repeating `search` or `sync` does not clear it. Tell the user which `incompleteProviders` or how many `skippedSources` are not indexed; to look anyway, find the session with `list` and read it with `show`.
