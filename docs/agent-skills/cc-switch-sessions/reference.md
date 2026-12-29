# cc-switch-sessions reference

The long form of the contract. `SKILL.md` (`cc-switch-sessions docs`) has the workflow, the main options and the compact output fields; this file (`cc-switch-sessions docs reference`) has every option in full, the fields that only `--full` prints, the `sync` output, the error details, more examples and the version history. The two files together are the authoritative source of the JSON contract. The tables are checked against the CLI's golden outputs by a test; any change to a field, an error code or `schemaVersion` must change these files, the golden files and the code together.

## Invocation

Only enabled apps participate in `list`, `search` and `show`. Turning off Sessions hides all providers. Their saved rows are retained for re-enabling. Turning off content search alone still allows `list` and `show`.

```
cc-switch-sessions [global options] <command> [options]
```

Global options (they may appear anywhere on the command line):

| Option | Default | Meaning |
|---|---|---|
| `--config-dir <dir>` | the directory the CC Switch app uses | Use another CC Switch config directory. Normally not needed. |
| `--json` | on | Print one JSON document. |
| `--jsonl` | off | Print one JSON object per line: the results first, then one summary line. |
| `--full` | off | Print every field. Without it, `list`, `search` and `show` print a compact set of fields (see "Output tiers"). No effect on `sync` and on errors. |
| `-h`, `--help` | | Print help to stdout, exit 0. |
| `--version` | | Print `cc-switch-sessions <version>` (plain text), exit 0. |

Output goes to stdout, compact, ending in a newline. Optional fields whose value is empty are omitted, so test for presence. When a command fails, stdout holds the complete error document (see Errors) and stderr one short line for humans: `cc-switch-sessions: <code>: <message>`, the message cut to 200 characters. Do not parse stderr.

### list

Lists sessions from the saved session list, newest activity first.

| Option | Default | Meaning |
|---|---|---|
| `--provider <id>` | all | Only this provider. Repeatable. |
| `--project <dir>` | none | Sessions whose project directory is this directory or below it. A relative path is resolved against the current directory. |
| `--since <time>` | none | Last active at or after this time. |
| `--until <time>` | none | Last active at or before this time. A bare `YYYY-MM-DD` includes that whole day (until the end of it in the local time zone); a time of day or a relative value is used as given. `--since` with a bare date starts at 0:00 of that day. |
| `--limit <n>` | 50 | Maximum number of sessions. |
| `--offset <k>` | 0 | Skip the first `k` sessions of the sorted list. To read the next page, pass `nextOffset` from the previous result. |
| `--refresh` | off | Rescan the sessions first. |

`<time>` is RFC 3339 (`2026-03-06T21:50:00Z`), a date (`2026-03-06`, local midnight) or a relative value (`30m`, `24h`, `7d`, `2w`, meaning that long ago). The time of a session is its last activity, or its creation time when that is unknown.

If the session list has never been saved, `list` scans by itself. With `--refresh`, or in that case, the result is always a fresh scan. Otherwise it is the saved list as it is: `list` has no `--no-sync` (a `usage` error), use `--refresh` when you need it rescanned.

### sync

Rescans the sessions and updates the saved list; when message content search is enabled, also updates the content index (no time limit). It takes no options. Use it when `search` reports `index_not_built`, or to refresh before a long series of searches.

### search

`cc-switch-sessions search <query>` finds sessions that contain the query in the scopes chosen with `--in`: the conversation (`text`), the tool calls and failed tool results (`tool`), or subagent transcripts (`agent`). The query is one argument: quote it for the shell when it has spaces.

A query without spaces is matched as it is, a case-insensitive substring. The words of a query with spaces must all occur, each as a case-insensitive substring; they need not be next to each other or in that order. A session gets the first of these levels that it reaches:

| Level | `hits[].level` | Condition |
|---|---|---|
| `phrase` | absent | One message contains the whole query as written, spaces included. |
| `message` | `"message"` | One message contains all the words. |
| `session` | `"session"` | The session contains all the words, but no single message does: they are in different messages, or in different scopes of those searched (one in the conversation, another in a tool call or a subagent). |

- All three levels are always searched, and all filters apply to all of them. Sessions are ordered by level first, so the hits of the whole query come first, as with `--phrase`.
- More words give fewer results, because every word is required. When nothing is found, drop the least certain word. For alternatives (aliases, spellings, translations) run one search each.
- `--phrase` searches only for the whole query. Use it when you need that exact text, or when many `session` hits are in the way.
- Any white space separates words, the full-width space included. Nothing else does: Chinese text without spaces is one word, and punctuation is part of a word (`foo - bar` is three words). Repeated words count once. There is no query syntax: quotes, `OR`, `NOT` and `*` are searched for literally.
- A query of more than 16 different words is only searched for as a whole.
- A word of 1 or 2 ASCII characters (`db`) among others is looked for in tool calls only in messages that contain the other words; for the level `session`, and when all the words are that short, it counts only in `text` and `agent`. The whole query is still looked for in every scope.

| Option | Default | Meaning |
|---|---|---|
| `--provider`, `--project`, `--since`, `--until` | as for `list` | Same filters. |
| `--limit <n>` | 20 | Maximum number of sessions returned; values above 200 are cut to 200. |
| `--rank <recent\|bm25>` | `recent` | `recent` puts sessions with a match in `text` first, then those matching only in `tool` or `agent`, each group by last activity (latest first); `bm25` orders by text relevance. Both apply within a level: the hits of the whole query come first, then `message`, then `session`, the last always by last activity. |
| `--in <scopes>` | `all` | Where to search: `text`, `tool`, `agent`, or `all` for the three. Join several with commas (`--in tool,agent`) or repeat the option; order and duplicates do not matter. Any other value is a `usage` error. `--in text` searches only the conversation, as before the other scopes existed. A query of 1 or 2 characters that are all ASCII (`rg`, `a`) does not search `tool`, where it would match nearly every session: `in` in the output then lists only the scopes searched, and `--in tool` alone is a `usage` error. Short queries with a non-ASCII character (`心跳`) search every scope given. |
| `--phrase` | off | Search only for the whole query, as one piece of text, instead of also for its words. The output then has no `words`, `levels` and `hits[].level`. Changes nothing for a query without spaces. |
| `--exclude-session <id>` | none | Drop the session whose `sessionId` or `sourcePath` equals this value exactly. Repeatable. |
| `--session <id>` | none | Search only the sessions whose `sessionId` or `sourcePath` equals this value exactly. Repeatable; combined with the other filters it narrows the result. Given together with `--exclude-session` for the same id, nothing is found. |
| `--snippets <n>` | 3 | Excerpts per session, 0 to 20 (larger values are cut to 20). With `0` the hits have no `snippets` key and only `matchCount` tells how many messages match. At the level `session` each excerpt shows a word not shown yet, so with fewer excerpts than words some words are not shown. |
| `--snippet-chars <n>` | 120 | Characters of context around the match in each excerpt, 40 to 2000 (values outside are cut to the nearest). A quarter of it comes before the match, the rest after. At the level `message` the excerpt covers the shortest stretch with all the words; when that is longer than this, it shows a piece around each word, joined by `…`, and the pieces share the characters. |
| `--no-sync` | off | Do not update the index before searching. |
| `--sync-timeout <seconds>` | 10 | Time limit for the update before searching. It waits for another writer for 1 second at most (never longer than the limit). The limit is checked before the scan starts and between sources; the scan itself (about 1–2 seconds) and the source being parsed are not interrupted. `0` means no scan and no update. |

Searching requires "message content search" to be turned on in CC Switch (Sessions page). It cannot be turned on from the command line. Before searching, the command brings the index up to date when it can; the `sync` field of the result says what happened, `stale` says whether the result may be out of date and `incomplete` whether the index is missing content.

The first row that applies decides the value of `sync`:

| `sync` | When | Index used |
|---|---|---|
| `skipped_flag` | You passed `--no-sync`. | As it is. |
| `skipped_fresh` | The last full sync is less than 60 seconds old, whoever ran it. | As it is; messages from the last minute may be missing. |
| `skipped_app_running` | The CC Switch app is running (or started during the update); it keeps the index current. | As it is. |
| `completed` | The update finished within `--sync-timeout`. | Up to date. |
| `timed_out` | `--sync-timeout` was reached before the update finished. | Partly updated. |
| `skipped_busy` | Another command line process is writing the index. | As it is. |

Consecutive searches within 60 seconds reuse the last full sync and return in a fraction of a second. To force a refresh (for example to find a message written in the last minute), run `cc-switch-sessions sync` first.

### show

Reads the messages of one session directly from its file. It does not need the content index and works when message content search is off. It never syncs, and neither does `docs`: `--no-sync` belongs to `search` only, and giving it to another command is a `usage` error (`--no-sync is not an option of ...`).

| Option | Default | Meaning |
|---|---|---|
| `--provider <id>` with `--source <sourcePath>` | | Name the session by the `providerId` and `sourcePath` of a `list` or `search` result (the compact output has `sourcePath` only when `--session` cannot identify the session), or of one of `error.candidates`. |
| `--session <id>` | | Name the session by `sessionId`, looked up in the saved session list (scanned once first if the list was never written). `--provider` narrows the lookup. Do not combine with `--source`. When several records share the id, fails with `ambiguous_session` and lists them in `error.candidates`. |
| `--agent <agent>` | none | Read one subagent transcript of the session instead of the session file: pass `snippets[].agent` of a search excerpt as is, together with `--session` or `--provider` and `--source` of the session that started the subagent. `messageIndex`, `--around`, `--from` and `nextFrom` then count in that transcript; `session` is still the parent session and the output echoes `agent`. An `agent` that does not exist in this session, or that contains `..`, fails with `not_found`. A subagent transcript has no tool rows, so `--tools` changes nothing there. |
| `--tools` | off | Also return the tool rows as visible messages: for each message, its tool calls (`[<tool name>] <command, path, pattern or URL> (<description>)`), failed results (`[error] <first lines>`) and subagent reports (`[agent result] <first lines>`), the same text the `tool` scope of `search` indexes, credential-like values replaced by `[REDACTED]`. Such an element has `"in":"tool"`. A message with both text and tool rows gives two elements with the same `messageIndex`, the text first. |
| `--around <messageIndex>` | none | Centre the window on this position. A tool-only centre is included even without `--tools`. For a message with both text and a tool call, use `--tools` to read both. Without an anchor, an invisible centre falls forward to the next visible message or fails with `not_found`. |
| `--anchor <anchor>` | none | Pass the excerpt’s `anchor` with `--around`. Checks the role, scope, subagent and indexed text at that position. A tool anchor implies `--tools`. Follows a unique moved match. The summary gives its current position in `anchorMessageIndex`. If missing or ambiguous, returns `not_found`. Sync and search again. Identical indexed content at the original position is indistinguishable. The check uses the indexed prefix (up to 20,000 characters) and redacted tool text, without opening the content index. |
| `--from <messageIndex>` | `0` when none of the three selectors is given | Read forward: start at the first visible message whose `messageIndex` is not less than this, and return `-n` messages in order. If no visible message follows, `messages` is empty and the exit code is 0. |
| `--tail` | off | Return the last `-n` visible messages. |
| `-n <n>` | 3 with `--around`, 10 with `--from` or `--tail` | With `--around`: messages on each side, `0` is allowed (only the centre message). With `--from` or `--tail` (also when no selector is given): how many messages, at least 1; `-n 0` there is a `usage` error. |
| `--max-chars <n>` | 2000 | Cut each message to this many characters; 0 means no cut. |
| `--match <text>` | none | When a message is cut and contains this text (substring, case-insensitive), the cut window moves to the first match instead of starting at the message start: it begins `--max-chars / 4` characters before the match and never runs past the end. When the text has spaces and the message does not contain it as a whole, the window moves to the start of the shortest stretch that contains all of its words (in any order), or, when some word is missing, to the word that appears first. More than 16 different words are only looked for as a whole. Does not filter messages. Must not be empty. |

`--around`, `--from` and `--tail` are mutually exclusive (giving two is a `usage` error). `show` has no `--offset`: that option exists only for `list`.

Visible messages are the user and assistant text messages (the `text` scope of `search`), and with `--tools` also the messages with tool rows. `-n`, `totalMessages` and `nextFrom` count messages, not elements: with `--tools`, `-n 1` can return two elements of one message. `messageIndex` is the message's position in the whole session (with `--agent`, in that subagent transcript) and is the only message number in the output: it is the same number that `search` reports in `snippets[].messageIndex`, and the one `--around`, `--from` and `nextFrom` use. Hidden messages (tool calls and the like) also take a number, so `messageIndex` is not consecutive and can be larger than `totalMessages`. A message cut by `--max-chars` has `truncated: true`; to read it whole use `--around <messageIndex> --anchor <anchor> -n 0 --max-chars 0`.

### docs

`cc-switch-sessions docs` prints `SKILL.md` as it was compiled into the binary, so it always matches the version you run; `cc-switch-sessions docs reference` prints this file. Plain text, exit 0, not JSON and without `schemaVersion`. It reads no configuration and opens no index. An unknown topic or an extra argument is a `usage` error.

## Output

Every JSON document has `schemaVersion`. The declaration `Current schema version: `2`` is in `SKILL.md`. Compatible additions (new optional fields) do not change it; it changes whenever a field is removed or retyped or its meaning changes.

With `--jsonl`, `list`, `search` and `show` print the result elements one per line (`sessions`, `hits`, `messages` respectively) and then a final summary line holding `schemaVersion` and the remaining fields. `sync` and errors are a single line.

### Output tiers

By default `list`, `search` and `show` print a compact set of fields: what you need to pick a session and read it. `--full` prints every field. The `Default` and `--full` columns of the session and search tables (in `SKILL.md`, and the rows below) say in which tier each field appears: `yes`, `no`, the condition under which it appears, or `same` (as in the default tier). All other fields (the summary fields of `list` and `show`, `messages`) are the same in both tiers. With `--jsonl` every line uses the same tier.

You need `--full` only for `summary`, `resumeCommand` (outside `show`, whose `session` always has it) and `snippets[].highlights`, or for `sourcePath` of a session that `sessionId` already identifies.

### Output: session

The rows that only `--full` adds to the session table of `SKILL.md`:

| Field | Type | Default | `--full` | Meaning |
|---|---|---|---|---|
| `summary` | string, optional | no | yes | Text of the last message. Not a summary of the session. |
| `resumeCommand` | string, optional | no | yes | Command line that resumes the session in its agent. The `session` of `show` has it in both tiers (see `session.resumeCommand` in `SKILL.md`). |

The full meaning of the compact rows:

- `sessionId` is always present in `list` and `show --session`; a `search` hit whose session is not in the saved list has none (the key is absent), so identify it by `providerId` and `sourcePath`.
- `lastActiveAt` is an RFC 3339 local time with its UTC offset, such as `2026-12-15T19:38:38+08:00`, to the second; it can be passed as is to `--since` / `--until`. It is absent when the last records of the session file carry no time.
- `createdAt` is the creation time, same format. Filters and order use `lastActiveAt`, or `createdAt` when it is absent; the compact output gives the one actually used.
- `sessionRecords` is the number of records in the saved session list with this `providerId` and `sessionId`, counted over the whole list, whatever the filters and `--limit`. When present, `show --session` cannot pick one record: use `sourcePath`.
- `sourcePath` is present on every session when the records could not be counted.

To read a session: when the result has `sourcePath`, use `show --provider <providerId> --source <sourcePath>`; otherwise use `show --session <sessionId>`.

For `show --provider ... --source ...` on a session that is not in the saved list, `session` holds only `providerId` and `sourcePath`, in both tiers.

### Output: list

`list` has the same fields in both tiers, apart from the session objects in `sessions`; see `SKILL.md`. `nextOffset` is present when `truncated` is true: this page's `--offset` plus its number of sessions. `scannedAt` has the same format as `lastActiveAt`.

### Output: search

The rows that only `--full` adds to the search table of `SKILL.md`:

| Field | Type | Default | `--full` | Meaning |
|---|---|---|---|---|
| `snippets[].highlights` | array of object | no | yes | Match ranges in `text`: the whole query, or every occurrence of each word. |
| `highlights[].start` | number | no | yes | Start offset in `text`, in UTF-16 code units. |
| `highlights[].end` | number | no | yes | End offset (exclusive), in UTF-16 code units. |

Scopes: `text` is what the user and the agent wrote. `tool` is one line per message for its tool calls (`[<tool name>] <command, path, pattern or URL> (<description>)`), its failed results (`[error] <first lines>`) and the reports subagents return (`[agent result] <first lines>`), with credential-like values replaced by `[REDACTED]` (see "Sensitive content" in `SKILL.md`); output of successful tool calls is not indexed. `agent` is the conversation inside subagent transcripts; their matches count under the session that started the subagent, and an excerpt from one has `agent` (an opaque name to pass back as is) and a `messageIndex` that numbers the messages of that transcript. Every hit, count and filter (`--session`, `--exclude-session`, `--project`, times) is per session, all scopes included; `--session` and `--exclude-session` take the session's id or `sourcePath`, never a subagent transcript.

`words`, `levels` and `hits[].level` appear when the query has several words (see "search" above). `words` is in lower case, without repeats, in the order of the query; when it is absent, only the whole query was searched for (no spaces, `--phrase`, or more than 16 words). `levels` counts all matching sessions, before `--limit`, and lists all three levels, also those with 0. A hit without `level` matches the whole query.

`matchCount` and `matchIn` count messages at the level of the hit: those with the whole query, or, for `message`, those with all the words. For `session` no single message matches: `matchCount` is 0, `matchIn` is absent, and the excerpts are the only sign of where the words are. So "`matchIn` adds up to `matchCount`: never discussed" does not apply there. `textSessions` leaves out hits of the level `session`.

`matchCount`, `totalSessions` and `totalMatches` count over the scopes searched. `matchIn` has `tool` and `agent` only when greater than 0 and is absent when every match is in `text`; `text` itself has no entry, it is `matchCount` minus the others. `textSessions` is counted like `totalSessions` (filters applied, before `--limit`) and is 0 when `text` is not searched. Within a level, with `--rank recent` sessions with a `text` match come first, then those matching only in `tool` or `agent`, each group by last activity; when `text` is the only scope searched, or is not searched, there is one group. With `--rank bm25` sessions with a `text` match come first, then those matching only in `tool`, then only in `agent`.

Details of the other rows: within a hit (at the level `session`, for each word in turn), excerpts from `text` come first, then `tool`, then `agent`, so when `text` fills `--snippets` the other scopes appear only in `matchCount` and `matchIn`; within a scope the order is not significant. A `tool` excerpt has `role` `assistant` when the agent made the call, `tool` when it is a result. With `--snippets 0` the key is absent (not an empty array) and only `matchCount` tells how many messages match. `skippedSources` and `incompleteProviders` are always present (`0` and `[]` when none) and come from the last full sync stored in the index, so they are reported with `--no-sync` and while the app is running too. Sessions of an incomplete provider that the scan did not reach keep their indexed messages, which may be out of date; sessions never indexed before cannot be found.

`stale` is true when `sync` is `timed_out`, or when `sync` is not `completed` and `syncedAt` is more than 15 minutes old. It says nothing about missing content: that is `incomplete`, which can stay true for a long time (for example while one file cannot be read) and does not go away by searching again. An empty `hits` array with no error means no match in the indexed text, which may not be the whole history when `incomplete` is true.

### Output: show

`show` has the same fields in both tiers, apart from `session`; see `SKILL.md`. In the compact tier `session` also keeps `resumeCommand`: once you read a session, resuming it is the likely next step. `agent` is present only with `--agent`. `messages[].in` is `tool` for a tool row (see `--tools`) and absent for text; a tool row's `role` is `assistant` when the agent made the call and `tool` when it is a result. Without `--tools`, a centre message that holds only tool rows is returned as the centre of `--around` but not counted in `totalMessages`. `--max-chars`, `--match`, `truncated` and `textOffset` apply to tool rows as to text; a tool row is at most 20,000 characters. `messages[].truncated` is true when `text` was cut at either end. `textOffset` is counted in characters, the same unit as `--max-chars`. `nextFrom` applies to `--around` and `--from`; with `--tail` it is never present.

### Output: sync

| Field | Type | Meaning |
|---|---|---|
| `sessions` | number | Sessions found by the scan. |
| `incompleteProviders` | array of string | Providers whose scan was incomplete; their older entries are kept. |
| `written` | boolean | Whether the saved list was updated. |
| `content` | object | Result of the content index update. |
| `content.status` | `"synced"` or `"disabled"` | `disabled`: message content search is off, only the session list was updated. |
| `content.changed` | number, only when `synced` | Sources whose content was re-read. |
| `content.total` | number, only when `synced` | Sources in the content index. |
| `content.skippedSources` | number, only when `synced` | Sources skipped in this sync because they failed validation or could not be read or written; `0` when none. Same meaning as `skippedSources` of `search`. |
| `durationMs` | number | |

## Errors and exit codes

The exit code table is in `SKILL.md`. On failure stdout holds `{"schemaVersion":2,"error":{"code":"...","message":"..."}}`. `message` is for humans; branch on `code` or on the exit code. For `ambiguous_session` the error also has `candidates`. stderr repeats `code` and `message` on one line, `cc-switch-sessions: <code>: <message>`, the message cut to 200 characters; everything you need is in the stdout document.

| Field | Type | Meaning |
|---|---|---|
| `error` | object | Present only on failure. |
| `error.code` | string | One of the codes below. |
| `error.message` | string | Human-readable explanation. |
| `error.candidates` | array, only for `ambiguous_session` | The records that share the id, most recently active first. |
| `candidates[].providerId` | string | |
| `candidates[].sourcePath` | string | Pass with `providerId` to `show --provider <providerId> --source <sourcePath>`. |
| `candidates[].title` | string, optional | |
| `candidates[].lastActiveAt` | string, optional | Same format as `lastActiveAt`. |


## Examples

Find the latest discussion of a topic in the current project, newest first:

```
cc-switch-sessions search "rollout" --project .
```

Several words that must all occur, wherever they are in the session; then only the exact text:

```
cc-switch-sessions search "index rollout flag"
cc-switch-sessions search "index rollout" --phrase
```

Search every project but leave out the session you are running in (pass your own session id, or its `sourcePath`):

```
cc-switch-sessions search "rollout" --exclude-session <current-session-id>
```

Only what was discussed in the conversation, leaving out commands, errors and subagents:

```
cc-switch-sessions search "rollout" --in text
```

Only recent history, one agent:

```
cc-switch-sessions search "migration" --provider claude --since 7d --limit 5
```

List what happened in a project this month:

```
cc-switch-sessions list --project /path/to/project --since 2026-03-01
```

Read the context of a hit. Most hits have no `sourcePath`: take its `sessionId` and a `snippets[].messageIndex`:

```
cc-switch-sessions show --session <sessionId> --around <messageIndex> --anchor <anchor> --match <the same query>
```

When the hit has `sourcePath` (its `sessionId` is absent or shared by several records, see `sessionRecords`), take `providerId` and `sourcePath` instead:

```
cc-switch-sessions show --provider <providerId> --source <sourcePath> --around <messageIndex> --anchor <anchor> -n 3 --match <the same query>
```

Find every place in one session where a word occurs (up to 20 excerpts; raise `--snippet-chars` for longer context):

```
cc-switch-sessions search "rollout" --session <sessionId> --snippets 20
```

Page through `list`; repeat with `nextOffset` while it is present:

```
cc-switch-sessions list --project . --limit 20 --offset <nextOffset>
```

Read a session page by page; repeat with `--from <nextFrom>` while `nextFrom` is present:

```
cc-switch-sessions show --session <sessionId> --from 0 -n 10 --max-chars 1000
```

Read the end of a session:

```
cc-switch-sessions show --session <sessionId> --tail -n 5
```

Build the content index when `search` fails with `index_not_built`:

```
cc-switch-sessions sync
cc-switch-sessions search "rollout"
```

### From a search to the surrounding messages

The full path, step by step. Values in `<...>` come from the output of the step before; the outputs are shortened.

1. Search with a distinctive word, or several (quoted: `"rollout cache"`). Add `--exclude-session` for your own session if you are inside one (see "Your own running session").

   ```
   cc-switch-sessions search rollout --limit 2
   ```

   ```
   {"schemaVersion":2,"query":"rollout","rank":"recent","in":["text","tool","agent"],"hits":[
    {"providerId":"claude","sessionId":"aaaaaaaa-1111-2222-3333-444444444444","title":"How should we handle the rollout of the new cache?","projectDir":"/tmp/demo","lastActiveAt":"2026-12-20T18:13:00+08:00","matchCount":14,
     "snippets":[{"messageIndex":4,"anchor":"<anchor>","role":"assistant","text":"Message 3: rollout step 3, details about the cache and the rollout plan."}, ...]},
    {"providerId":"codex","sessionId":"019c0000-0000-7000-8000-000000000001","title":"Plan the rollout part one","projectDir":"/tmp/proj","lastActiveAt":"2026-12-15T19:00:02+08:00","sessionRecords":2,"sourcePath":"/.../rollout-2026-12-15T11-00-00-019c0000-0000-7000-8000-000000000001.jsonl","matchCount":2,
     "snippets":[{"messageIndex":1,"anchor":"<anchor>","role":"assistant","text":"The rollout is staged part one"}, ...]}],
    "totalSessions":3,"textSessions":3,"totalMatches":18,"truncated":true, ...}
   ```

2. Pick a hit. Keep the session identifier and both `messageIndex` and `anchor` from one excerpt.
   - The hit has no `sourcePath` (the first one): name it with `sessionId`, so `--session <sessionId>`.
   - The hit has `sourcePath` (the second one; its `sessionId` is shared by several records, here `sessionRecords` is 2): name it with `providerId` and `sourcePath`, so `--provider <providerId> --source <sourcePath>`.

3. Read the message with `--around <messageIndex> --anchor <anchor> -n 0`, giving the same query to `--match` so that a long message is cut around the match:

   ```
   cc-switch-sessions show --session <sessionId> --around <messageIndex> --anchor <anchor> -n 0 --match <the same query>
   ```

   ```
   {"schemaVersion":2,"session":{...},"messages":[{"messageIndex":4,"role":"assistant","text":"Message 3: rollout step 3, details about the cache and the rollout plan.","ts":"2026-12-20T18:03:00+08:00","truncated":false}],"anchorMessageIndex":4,"totalMessages":14,"nextFrom":5}
   ```

   Use `-n 3` instead of `-n 0` to get three messages on each side. For the second kind of hit the command is `show --provider <providerId> --source <sourcePath> --around <messageIndex> --anchor <anchor> -n 0 --match <the same query>`. For `"in":"tool"`, pass `--tools` to include the tool row even when the message also has text. The tool anchor also enables this. For `"in":"agent"`, include the original `agent`.

   ```
   cc-switch-sessions show --session <sessionId> --agent <agent> --around <messageIndex> --anchor <anchor> -n 0 --match <the same query>
   ```

4. To read on from there, pass `nextFrom` of the previous output as `--from`, and repeat while `nextFrom` is present:

   ```
   cc-switch-sessions show --session <sessionId> --from <nextFrom> -n 3
   ```

   ```
   {"schemaVersion":2,"session":{...},"messages":[{"messageIndex":5,...},{"messageIndex":6,...},{"messageIndex":8,...}],"totalMessages":14,"nextFrom":9}
   ```

If `show --session` fails with `ambiguous_session`, take `providerId` and `sourcePath` from one of `error.candidates` (they are listed most recently active first) and use them as in step 2.

### Things to know

- **One message number.** The only message number is `messageIndex`. It is the message's position in the whole session (or, for an excerpt with `agent`, in that subagent transcript: read it with `show --agent <agent>`), and hidden messages (tool calls and the like) also take a number. So it is not consecutive (in the output above 6 is followed by 8) and can be larger than `totalMessages`, which counts only the visible messages. Never use `totalMessages` or a count of messages you have read as a position; always take the number from `snippets[].messageIndex`, `messages[].messageIndex` or `nextFrom`. `show` has no other numbering.
- **`--around <messageIndex> --anchor <anchor> -n 0`** is valid and returns only that message. It is the cheapest way to read a hit, and with `--max-chars 0` it returns the message whole.
- **Keeping the output small.** The default output is already compact. To shrink it further: lower `--limit`; use `--snippets 0` when you only need to know which sessions match (each hit then has only its counts and `level`); lower `show --max-chars` or read with `-n 0`. Raise `--snippet-chars` or `--snippets` only when the excerpts are not enough. Add `--full` only when you need `summary`, `resumeCommand` (outside `show`) or `snippets[].highlights`, or `sourcePath` for a session that `sessionId` already identifies. Do not redirect the output to a file to cut it down.
- **Matches outside the conversation.** Within a level, sessions where the query was only touched in a tool call or a subagent come after those with a `text` match. `totalSessions - textSessions` counts them, together with the `levels.session` sessions when the query has several words. To see only the matches in tool calls and subagents, use `--in tool,agent`.
- **When to use `--rank bm25`.** The default `recent` answers "where did we talk about this lately". Use `bm25` when the word is common and you want the session that discusses it most thoroughly, whenever that was. A query of 1 or 2 characters always uses `recent`; `rank` in the output tells which order was used.
- **Your own running session.** It usually comes first in a search: it was active a moment ago and contains the words you are searching for. To recognise it, look for a `lastActiveAt` within the last few minutes, a `projectDir` equal to your current directory, and excerpts that are this very conversation. Then repeat the search with `--exclude-session <its sessionId>`. If your environment tells you your own session id, pass that directly. The command cannot find out which session is yours.
- **Several records with one `sessionId`.** `sessionRecords` is the number of records that share the hit's `providerId` and `sessionId`; it is absent when that number is 1. A Codex session is often written as several rollout files, each of them a record with its own `sourcePath` and its own `messageIndex` numbers: a `messageIndex` is only meaningful for the file of the hit it came from, so always read it with that hit's `sourcePath`.
- **`resumeCommand`** (in `show` always, elsewhere only with `--full`: the compact `search` and `list` output does not have it, so pick a session first and take it from `show`) does not contain the directory. Run it in the session's `projectDir` (the CC Switch app also opens its terminal in that directory when it resumes a session).
- **A missing `lastActiveAt`.** It is absent when the last records of the session file carry no time. Filters and sorting then use `createdAt`, and the compact output gives `createdAt` instead, so you always have one time to sort by.

- **What `[REDACTED]` replaces.** In tool rows (`search` scope `tool`, `show --tools`) a value is masked when it follows a name containing `key`, `token`, `secret`, `password`, `passwd`, `pwd`, `credential` or `authorization` and one of `:`, `=`, `：`, `＝`, or a Chinese label (`密码`, `口令`, `密钥`, `秘钥`, `令牌`, `凭据`, `凭证`) and one of the same separators. The value must have at least 8 characters; after a Chinese label or a full-width separator, 8 visible ASCII characters, so that a Chinese explanation is left alone. Two command-line forms are masked too: the password in `-u <user>:<password>` or `--user <user>:<password>` of a `curl` command, whatever its length (the user name stays and may be empty), and the value after `--password` or `--token` and a space, if it has at least 8 visible ASCII characters, is not all lowercase letters and does not start with `-`, `<` or `[`. Other forms, such as `mysql -p<password>`, are not recognized. Variable references (`$NAME`) and paths are not masked, and neither is a value introduced by other words (`密码是 ...`). The other kinds of masked values are listed under "Sensitive content" in `SKILL.md`. This is best effort, not a guarantee.

### Reading `stale`

If `stale` is true, the newest messages may be missing. The text of `sync` says why: `timed_out` (the update did not finish in `--sync-timeout`; run `sync` or raise the limit), `skipped_busy` (another process is updating), `skipped_app_running` (the app is responsible for the index, or started during the update, and may lag by minutes), `skipped_flag` (you passed `--no-sync`). If a recent conversation is what you need and the result is stale, say so to the user instead of concluding that nothing was discussed, or read the session you suspect directly with `show`.

`skipped_fresh` is never stale: the index was fully synced less than a minute ago. Only messages written since then can be missing; if that is what you are looking for, run `cc-switch-sessions sync` and search again.

### Reading `incomplete`

If `incomplete` is true, part of the history is not in the content index, however fresh it is: a search can miss those sessions no matter which words you use. Tell the user which providers (`incompleteProviders`) or how many session files (`skippedSources`) could not be indexed, and do not try to clear it by repeating `search` or `sync`: it usually stays until the cause (for example a file that cannot be read) is fixed. To look for a session anyway, find it with `list` and read it directly with `show`. A session in `skippedSources` is usually still listed by `list`, but `show` may fail on it too (with `not_found` when the source fails validation, or `internal` when the file cannot be read).

## Version history

- `2`: All times are RFC 3339 strings in the local time zone with the UTC offset, to the second (`createdAt`, `lastActiveAt`, `candidates[].lastActiveAt`, `messages[].ts`, `syncedAt`, `scannedAt`), no longer millisecond numbers; `durationMs` is unchanged, and the values can be passed as is to `--since` / `--until`. `sessionId` is optional (absent for a `search` hit whose session is not in the saved list; it used to be an empty string). New fields `skippedSources` (`search`) and `content.skippedSources` (`sync`). `--until` with a bare date now includes that whole day. `show --session` scans once when the saved list was never written, instead of failing with `not_found`. Revisions after testing on real data, also part of `2` because the command had not been released: `stale` is only about time and no longer depends on `skippedSources`; new `search` fields `incomplete` and `incompleteProviders`; new `sync` value `skipped_fresh` (a full sync less than 60 seconds old is reused); new `show` option `--match` and field `messages[].textOffset` (a long message is cut around the match instead of from its start); the update before searching waits for another writer for 1 second at most and does not start the scan once `--sync-timeout` has passed. Usability revisions, also part of `2`: `list`, `search` and `show` print a compact set of fields by default and every field with the new global option `--full` (`summary`, `resumeCommand` and `snippets[].highlights` only with `--full`; in the compact output `createdAt` only when `lastActiveAt` is absent, and `sourcePath` only when `sessionId` is absent or shared by several records); new session field `sessionRecords`; new `search` options `--session`, `--snippets` and `--snippet-chars` (with `--snippets 0` a hit has no `snippets` key); new `list` option `--offset` and field `nextOffset` (`truncated` now means more sessions follow this page); `show` selects messages by `messageIndex` only: new options `--from` and `--tail` and field `nextFrom` replace `--offset` and `nextOffset`, the default `-n` is 10 with `--from` or `--tail` (was 20), the default `--max-chars` is 2000 (was 4000); `ambiguous_session` lists the matching records in `error.candidates` and `error.message` no longer lists their paths; stderr is one line `cc-switch-sessions: <code>: <message>`, the message cut to 200 characters. Documentation revisions, also part of `2`: the new command `docs` prints the documentation built into the binary, and the contract document is split into `SKILL.md` (workflow and compact fields) and this file. Recall revisions, also part of `2`: `search` also looks in tool calls, failed tool results and subagent reports (`tool`) and in subagent transcripts (`agent`), by default together with the conversation (`text`); the new option `--in` narrows it, and `--in text` gives the results of before; new fields `in` and `textSessions` (top level), `hits[].matchIn`, `snippets[].in` and `snippets[].agent`, in both tiers; `snippets[].role` can be `tool`; `matchCount`, `totalSessions` and `totalMatches` count over the scopes searched. New `show` options `--agent` (read a subagent transcript of the session; the output echoes `agent`) and `--tools` (tool rows as elements with `messages[].in` `tool`; `messages[].role` can be `tool`; `-n`, `totalMessages` and `nextFrom` count messages, not elements); `show --around` returns its centre message even when it holds only tool rows (it used to move to the next text message); `session.resumeCommand` of `show` is in the compact tier too. Index format 7, also part of `2`: tool rows also mask values after Chinese labels (`密码：...`) and after the full-width separators `：` and `＝`; an index of an older format has to be rebuilt once, so `search` reports `index_not_built` until `sync` (or the CC Switch app) has finished, and a command that only knows an older format reports `index_newer`. A query of 1 or 2 ASCII characters no longer searches the scope `tool`: the top-level `in` leaves it out, and it is a `usage` error when `tool` is the only scope given. `--rank recent` lists sessions with a match in `text` before those matching only in `tool` or `agent` (it used to order by last activity alone); `--in text` and `--in tool,agent` keep the order by last activity. Several words, also part of `2`: the words of a query with spaces no longer have to stand next to each other; the sessions that contain the query as a whole come first and are the same as before, followed by those with all the words in one message and those with the words spread over the session. New fields `words` and `levels` (top level) and `hits[].level`, in both tiers; the new option `--phrase` gives the results of before. `show --match` moves to where the words are closest together when the message does not contain the whole text.
- `1`: first version.
