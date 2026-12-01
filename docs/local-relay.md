# Provider-scoped local relay

[简体中文](./local-relay.zh-CN.md)

## Purpose

The **Local routing** sidebar page lets other API-compatible AI clients use a
provider through CC Switch without changing that provider's normal client
configuration. It runs inside the existing Rust proxy listener: there is no
additional server process or runtime dependency.

Each provider gets its own upstream endpoints, model selection, local credential,
client-header preset and optional appended system instructions. Saving the page
updates only `meta.localRelay`; it does not rewrite provider API settings,
endpoint membership or client live files.

## Setup

1. Add a provider in the relevant application's provider list, then open **Local
   routing** and select that application and provider.
2. Enable the relay. Set any of the Chat Completions, Responses and Anthropic
   Messages upstream Base URLs. Root URLs, versioned gateway URLs and complete API
   endpoint URLs are accepted.
3. Enter the upstream API key. Each protocol may override the shared key.
4. Click **Discover models**, then select the models to expose locally. Manual
   model IDs and a test request are also available. Discovery uses authenticated
   upstream `/models` requests; a listed model does not guarantee inference access.
5. Optionally select a client-header compatibility preset and enter system
   instructions to append.
6. Click **Save route configuration**, or **Start local relay** to save and start
   in one action. Copy the displayed Base URL and **local** API key into your
   other client, and choose an allowed model. Keep CC Switch running.

Drafts remain separate when changing providers or applications. Leaving the page
with unsaved changes uses the existing unsaved-editor confirmation.

![Local routing renderer preview with synthetic provider data](./images/local-relay.png)

## Local API

API clients can use the existing proxy listener with a standard Base URL:

```text
http://127.0.0.1:15721/v1
```

`15721` is the default proxy port. Use the generated URL rather than assembling
application or provider identifiers by hand. IPv6 loopback is supported too.

| Method | Relative endpoint | Behavior |
| --- | --- | --- |
| GET | `/models` | Lists only the selected model IDs |
| POST | `/chat/completions` | Forwards Chat Completions |
| POST | `/responses` | Forwards Responses |
| POST | `/messages` | Forwards Anthropic Messages |
| POST | `/messages/count_tokens` | Forwards Anthropic token counting with the same appended instructions |

The relay checks the actual connection peer and accepts only loopback clients,
including when the shared proxy listener also serves a LAN interface. It requires
the provider's independent local key (at least 16 characters), supplied as bearer
authentication or `x-api-key`. This local key is never forwarded upstream.
Unselected models and models discovered only under another protocol are rejected.

JSON and SSE response bodies stream through without full-response buffering.
Upstream status, selected response headers and error bodies are preserved;
automatic redirects are disabled so credentials are not sent to another endpoint.
Only the supported protocol headers are copied from the downstream request.

## Header presets

The standard API, Claude Code, Claude Desktop and ChatGPT options select a small
set of HTTP compatibility headers, such as `User-Agent`, `x-app` or `originator`.
They do not implement those applications' authentication or session protocols.
The upstream API must still accept the supplied key, protocol and model.

This relay forwards each protocol to its configured endpoint. It does not convert
Chat Completions, Responses and Messages into one another or grant additional
account capabilities.

## Append-only system instructions

An empty value leaves instructions unchanged. Otherwise, the configured text is
appended to the outbound protocol's instruction field:

- **Chat Completions:** append to the last existing `system` or `developer`
  message, preserving other messages; create an initial `system` message if needed.
- **Responses:** append to `instructions`.
- **Anthropic Messages:** append to `system`.

Existing strings get a blank-line separator. Existing text-block arrays retain
their original blocks and metadata, with a new text block appended. Unsupported
instruction shapes return a request error instead of discarding content.

For an enabled relay, the same provider-scoped instructions are also applied in
the regular CC Switch proxy, after any protocol conversion. They are applied to a
fresh outbound request, not written into saved client configuration. Direct calls
that bypass CC Switch are unaffected.

## Storage and testing

Configuration is optional provider metadata under `meta.localRelay`; existing
providers need no migration. Credentials follow the existing provider database's
storage model. The dedicated save command patches only that metadata subtree,
preserves unknown sibling metadata, and relies on the database update hook to
invalidate cached provider reads.

Relevant automated checks (run from the repository root):

```sh
pnpm typecheck
pnpm format:check
pnpm knip
pnpm build:renderer
pnpm test:unit tests/components/LocalRelayField.test.tsx tests/components/LocalRelayPage.test.tsx tests/components/ProviderForm.localRelay.test.tsx tests/config/localeParity.test.ts
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib local_relay
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
```

Use `CC_SWITCH_TEST_HOME` as described in [CONTRIBUTING.md](../CONTRIBUTING.md)
when running backend tests. The relay tests use local HTTP fixtures and in-memory
databases; they do not require real API keys or paid inference. Linux and macOS
runtime behavior still needs verification on those platforms.

## Cherry Studio standard Base URL

Save and start the relay first. For an OpenAI-compatible provider, copy the displayed Base URL, local API key and a selected model ID into Cherry Studio. The local key selects the provider; use a different key for each enabled relay. Ambiguous keys return HTTP 409. Existing namespaced URLs remain available. For an Anthropic provider, use http://127.0.0.1:15721 and let the SDK append /v1/messages; use the actual port shown by CC Switch.
