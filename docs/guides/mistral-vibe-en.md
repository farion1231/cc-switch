# Mistral Vibe

These behaviors were checked with Vibe CLI 3.2.1 and the local configuration used by Vibe Desktop 1.8.0 on Windows. Point CC Switch and Vibe at the same home directory. The default is `~/.vibe`. Project settings, administrator settings and command-line overrides may change what a particular Vibe session uses. See the [Vibe configuration reference](https://docs.mistral.ai/vibe/code/cli/configuration-reference).

## Accounts, providers and updates

In **Settings → Auth Center → Mistral Vibe**, **Check status** asks the local app-server for the credential source of the official Mistral provider. It works with a different active model. **Open Vibe sign-in** starts `vibe --setup` in a terminal. Vibe owns the browser flow and the credentials. Desktop-only Windows users can check the source through the bundled app-server and sign in within Desktop. Checking the local credential source does not establish subscription status, balance or remote token validity. See [API keys and profiles](https://docs.mistral.ai/vibe/code/cli/api-keys-profiles).

Adding a custom card writes its provider and model entries. **Set as default** changes the active model, including after the default alias on the active card has been edited. Opening a terminal with a card uses its model for that invocation.

The Apps page checks the CLI release on PyPI. A uv installation can be updated with `uv tool upgrade mistral-vibe`. On native installations CC Switch checks the selected launcher against uv’s installation receipt. Other package managers and Desktop retain their own update paths.

## Sessions and usage

Choose **Mistral Vibe** on the Usage page (also included in the **All** view). CC Switch syncs Vibe 3.2.1 `unified` session logs under `$VIBE_HOME/logs/session/unified/<id>/` directly into the unified usage database:

- **Per-request logs and timing** come from retained journal events. Cancellations appear as 499 and other failures as 500. A failure is counted even when it is the final event. A later timestamp can fill in its duration. Vibe does not record time to first token, so that column displays a dash.
- **Compacted history** contributes the difference between a session’s cumulative tokens and its known requests. Each estimate counts as one successful row and uses the available session model for pricing. The summary cannot recover the original request count, per-request models or costs. Copies of the same session share a balance. Restored journal events replace the corresponding estimate, including estimates archived to daily totals by this version. Estimates already archived by an older test build may lack an itemized record. Sync preserves those totals and reports recovered events that may overlap them.
- **Subagents, models and providers**: Subagent sessions (`child-*`) roll up under the root session and inherit unresolved model/provider identity from their parent. Costs are automatically computed via the pricing table (`input_tokens` normalized to fresh input after subtracting cached tokens), and providers resolve from runtime completion metadata or `config.toml` endpoints with `Mistral Vibe (Session)` fallback.
- **Session manager & directory notes**: Absolute `session_logging.save_dir` paths are supported; relative directories depend on the launching project. Disabling session logging stops new usage records. The Sessions page lists summaries, reads saved messages from generation chunks, and resumes in the original project directory; archive and delete in Vibe to preserve subagents and plugin snapshots.

With automatic session scanning enabled in Usage settings, opening the dashboard starts a scan. The visible dashboard then scans at the selected interval, and CC Switch scans every ten minutes in the background. **Sync now** runs a scan on demand. All scans read the session directory of the configured Vibe profile.

## Prompts, Skills and MCP

- **Prompts** manage the global `$VIBE_HOME/AGENTS.md`. Project instruction files remain untouched.
- **Skills** use `$VIBE_HOME/skills/<directory>/SKILL.md`. CC Switch can import, enable and remove its own copies. A user-owned directory with the same name is preserved. Vibe retains its own enable/disable filters and additional search paths.
- **MCP** updates the `mcp_servers` entries in `config.toml`. Vibe 3.2.1 supports stdio and Streamable HTTP. Both native spellings, `http` and `streamable-http`, import as Streamable HTTP. CC Switch refuses legacy SSE before saving. Each name must contain an ASCII letter or digit and have a unique tool prefix after Vibe normalizes it. Portable environment settings and static HTTP headers are supported. Disabled, conflicting or native-authentication entries such as OAuth servers are left in Vibe. Its project policy and `enable_mcp` setting still apply.
