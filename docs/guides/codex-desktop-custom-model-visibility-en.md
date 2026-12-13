# Can't See Custom Models in the Codex Desktop App? (FAQ)

> Applies to CC Switch v3.16.1 and later. This article explains "why the Codex desktop app can't see custom models" and the available mitigation; for the detailed step-by-step setup with screenshots, see [Keep Codex Remote Control and Official Plugins While Using Third-Party APIs](./codex-official-auth-preservation-guide-en.md).

## Symptom

After you switch Codex to a third-party / custom model in CC Switch (DeepSeek, Kimi, GLM, MiniMax, an aggregator, etc.):

- The model picker in the **Codex desktop app** doesn't show these custom models — often only the official default model remains, and the reasoning level falls back to the official default;
- but everything works fine in the **command-line `codex`** `/model` menu.

Many users have run into this. Here's why, and what you can do about it.

## Why this happens

For the direct-switch symptom described above, this is usually the **Codex desktop app's (the upstream closed-source client's) own model-gating behavior**, not a CC Switch local-config problem. Aggregation with an official default has a separate catalog prerequisite, described below.

The Codex desktop app's model picker decides which models to allow based on your **current login identity**: when it can't detect an official ChatGPT / Codex login state, it forces the picker back to the official default model and hides the custom models you configured through `config.toml` (the reasoning level falls back to the official default too). The upstream has marked "exposing custom-provider models in the desktop GUI" as not planned, so CC Switch cannot fully fix this at the desktop-GUI level.

The command-line `codex` `/model` menu and request routing both recognize the custom providers in `config.toml` correctly — **only the desktop GUI picker is constrained by this gating layer**.

## Mitigation: keep the official login

The workaround is to **keep the official login state** so the desktop app's gating allows your custom models through. The key points are below (the full step-by-step setup with screenshots is in the linked guide):

1. Log in once with an official ChatGPT / Codex account in Codex (a Free subscription is enough) to keep the official login state.
2. In CC Switch, enable `Settings -> General -> Codex App Enhancements -> Keep official login for direct switches` (**off by default**). While routing takeover is enabled, the official login is always preserved, regardless of this toggle.
3. If this third-party provider shows the `Needs Routing` badge (Chat Completions protocol, such as SiliconFlow or ModelScope), enable local routing and route Codex through it; presets that connect directly, such as DeepSeek, Kimi, and MiniMax, do not need this step.
4. Fully quit and restart Codex.

Once enabled, CC Switch preserves the official login state in `~/.codex/auth.json` when switching to a third-party provider and writes the third-party key into `config.toml`, so the desktop app still recognizes the official login identity, the gating lets your models through, and the custom models you configured reappear in the picker. **The preserved official token is never sent to the third party** — third-party model requests are still sent with the key you configured (forwarded through the local route when routing takeover is enabled).

> Detailed step-by-step setup: [Keep Codex Remote Control and Official Plugins While Using Third-Party APIs](./codex-official-auth-preservation-guide-en.md)

## Still can't see them?

### Aggregated models with an official default provider

When an official provider is the aggregation default, CC Switch must include
official model entries alongside the currently configured aggregation members.
If the official login is stale, CC Switch can reuse its own last successful
official catalog only when the workspace, user identity, and Codex client version
still match and the catalog contains valid selectable models. It does not fetch
with the stale token or refresh Codex-owned credentials. The catalog is rebuilt
from the current members, so removed third-party models are not restored.

If the identity or client version cannot be verified, the cache is incompatible,
or no usable cache exists, CC Switch still tries the CLI's bundled models. When
neither source is usable, the aggregation view reports why models were not
published; refresh the official login through Codex or restore the Codex CLI,
then retry and restart clients if prompted. This catalog recovery does not renew
the official login or change the desktop client's own model-gating behavior.

### Other checks

- **Confirm the toggle is on**: this toggle is off by default, and while it is off, a direct switch to a third-party provider deletes `auth.json`. That is how many people lose the official login state the first time they switch to a third-party provider, which is exactly why the models disappear — follow steps 1 and 2 above.
- **The official login state expires**: if you haven't used the official login for several days, the picker may go empty again once the token expires — log in to the official account once more to restore it.
- **Command-line fallback diagnosis**: run `codex debug models` to list the models actually available on the CLI side and confirm the model itself is configured correctly (the CLI is unaffected by this gating).
- Individual Codex desktop versions may behave slightly differently; this is in the upstream client's domain, and no CC Switch version can fully fix it at the desktop-GUI level.

## References

- [Keep Codex Remote Control and Official Plugins While Using Third-Party APIs](./codex-official-auth-preservation-guide-en.md)
- [Using Chat-Format APIs in Codex: Local Routing Guide](./codex-deepseek-routing-guide-en.md)
- [Local Routing](../user-manual/en/4-proxy/4.2-routing.md)
