# Session retrieval contract

CC Switch maintains the shared index when session content search is enabled. Open Sessions and let indexing finish before the first search. The CLI reads the saved index and verified source messages. It does not create the index, change settings or save queries. A missing or outdated index is an error.

New indexes cover main conversations. For tool or subagent searches, enable **Index tool summaries and subagent conversations** in the Sessions menu. Changing this setting rebuilds the index and keeps the saved session list. The desktop app keeps this option on for an existing fully synced v8 index.

## Script

The [agent guide](SKILL.md) contains the invocation. The process accepts one UTF-8 JavaScript function body on standard input. Use a synchronous JSON return value. The isolated QuickJS context exposes `search(text, options)` and ordinary language built-ins. It has no module loader, filesystem, network, shell or SQL interface.

| Option | Meaning |
| --- | --- |
| `provider`, `session`, `excludeSession` | A string or nonempty array. Session selectors match IDs or indexed source paths. Exclusions take precedence. |
| `project` | Directory and descendants, relative to the working directory when needed. |
| `since`, `until` | Inclusive activity bounds. Use RFC 3339, a local date or a duration before invocation such as `7d`. |
| `in` | One or more of `text`, `tool`, `agent`. Use `"text"` for a basic index. Omitting `in` requests all scopes. One or two ASCII characters skip tools. |
| `phrase` | With `true`, require a contiguous case-insensitive substring. Otherwise also match all words within a message, then across a session. |
| `rank` | `recent` by default. `bm25` ranks by relevance when available. |
| `limit`, `offset` | 1–50 sessions, default 20. Skip the first `offset` sessions, default 0. |
| `snippetOffset` | Skip this many matching previews per session. Default 0. For a specific hit, narrow by `session` with its `sourcePath` or `sessionId`, keeping the same filters. |
| `snippets`, `snippetChars` | 0–5 previews per session, default 3. Context outside the match is 40–512 characters, default 120. |

## Evidence

`search` returns `hits`, `totalSessions`, `totalMatches`, `textSessions`, optional `nextOffset`, actual `in` and `rank`, `levels`, optional `words`, `syncedAt`, `skippedSources`, `incompleteProviders` and coverage flags. Times are Unix milliseconds. Filtering and ordering precede pagination. A session-level word match can span multiple messages, so its individual match count is zero.

A hit has `providerId`, available session metadata, `level`, `matchCount`, `matchIn` and `snippets`. Identical IDs can refer to distinct sources. Keep the original snippet for verification. Each preview includes `messageIndex`, `role`, `in`, `text` and an optional subagent ID. Previews normalize whitespace. A hit with more previews includes `nextSnippetOffset`. A session-level word match returns evidence covering the search words. With zero requested previews, only the counts are returned.

`snippet.read(radius, offset)` verifies the original visible row, then returns `session`, `anchorMessageIndex`, `messages`, optional `agent` and `truncated`. Radius defaults to 0 and allows up to three visible messages on each side. A moved row must have one unique match. A missing or ambiguous row fails the query. Each message has its original index, role, scope, available timestamp `ts`, text and zero-based Unicode character `offset`. Read up to 4,096 characters per message. The default page includes the match. Use an explicit offset for consecutive pages. A tool summary may share its index with a text message.

The index preserves the parser's complete visible user and assistant text. Source files remain authoritative. Internal reasoning, injected prompts, arbitrary tool payloads and successful tool output are excluded. Tool summaries retain CC Switch's masking and length limits. Third-party providers can omit or transform data before indexing.

## Envelope and limits

Success returns `schemaVersion: 3`, `result`, `calls`, `stale`, `incomplete` and `truncated`. Flags accumulate across reads, even if the script returns only a count. An index older than 15 minutes is stale. Skipped sources or incomplete scans set `incomplete`. More sessions, more previews or a partial source window set `truncated`. Check the page and message offsets for continuation.

Per process, the input is limited to 32 KiB, QuickJS heap to 16 MiB, stack to 256 KiB, retrieval to 16 reads, 8 KiB per request and 2 MiB cumulative responses. The returned JSON value is limited to 64 KiB. The five-second interrupt is cooperative. An in-progress native lookup or file read can finish later. For untrusted workloads, apply a process timeout and OS isolation as well.

A request for unavailable scopes returns `extended_index_disabled` (exit 3). Use `{in: "text"}` to search main conversations only. After enabling the extra scopes, wait for the rebuild to finish if you get `index_not_built`.

Failures return `schemaVersion` and `error` with `code` and `message`. Exit codes are 1 for internal errors, 2 for invalid requests or budgets, 3 for disabled or missing indexes, 4 for unverifiable evidence, 5 for a busy index and 6 for a newer format. Host errors cannot be suppressed by catching a JavaScript exception.

Administrators can use `--config-dir` with an absolute directory to override the GUI's store location. Scripts cannot select it. `--help` prints the agent guide and `--version` prints the build version.
