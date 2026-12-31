# Flatpak Build Guide

This directory contains the Flatpak manifest (`com.ccswitch.desktop`) for CC Switch, used to convert a locally built `.deb` artifact into an installable `.flatpak` package.

## Dependencies

- `flatpak`
- `flatpak-builder`
- Flathub remote (for installing `org.gnome.Platform//46` runtime)

For Ubuntu/Debian:

```bash
sudo apt install flatpak flatpak-builder
flatpak remote-add --if-not-exists flathub https://flathub.org/repo/flathub.flatpakrepo
flatpak install -y --user flathub org.gnome.Platform//46 org.gnome.Sdk//46
```

## Local Build (Generate .flatpak from .deb)

1) Build the deb on Linux first:

```bash
pnpm tauri build --bundles deb
```

The last step of this build signs the auto-update bundles, which requires the release private key `TAURI_SIGNING_PRIVATE_KEY`. Without the key, the `.deb` is still produced but the command exits with an error. To skip updater bundle generation instead:

```bash
pnpm tauri build --bundles deb -c '{"bundle":{"createUpdaterArtifacts":false}}'
```

2) Copy the generated deb to this directory:

```bash
cp "$(find src-tauri/target/release/bundle -name '*.deb' | head -n 1)" flatpak/cc-switch.deb
```

3) Build the local Flatpak repository and export the `.flatpak`:

```bash
flatpak-builder --force-clean --user --disable-cache --repo flatpak-repo flatpak-build flatpak/com.ccswitch.desktop.yml
flatpak build-bundle --runtime-repo=https://flathub.org/repo/flathub.flatpakrepo flatpak-repo CC-Switch-Linux.flatpak com.ccswitch.desktop
```

4) Install and run:

```bash
flatpak install --user ./CC-Switch-Linux.flatpak
flatpak run com.ccswitch.desktop
```

## Permissions Note

The current manifest uses `--filesystem=home` by default for "download and run" convenience, allowing the app to directly read/write CLI configuration files and app data on the host (and supporting the "directory override" feature).

If you prefer minimal permissions (e.g., for Flathub submission or security concerns), you can replace `--filesystem=home` in `flatpak/com.ccswitch.desktop.yml` with more precise grants:

```yaml
  - --filesystem=~/.cc-switch:create
  - --filesystem=~/.claude:create
  - --filesystem=~/.claude.json
  - --filesystem=~/.codex:create
  - --filesystem=~/.gemini:create                # Gemini CLI & Antigravity
  - --filesystem=~/.config/opencode:create
  - --filesystem=~/.openclaw:create
  # Add config directories for any other supported tools you enable, e.g.:
  # - --filesystem=~/.config/Claude:create       # Claude Desktop (official)
  # - --filesystem=~/.config/Claude-3p:create    # Claude Desktop (third-party)
  # - --filesystem=~/.grok:create                # Grok Build
  # - --filesystem=~/.hermes:create              # Hermes Agent
  # - --filesystem=~/.pi:create                  # Pi
  # - --filesystem=~/.minimax:create             # MiniMax Code
  # - --filesystem=~/.kimi-code:create           # Kimi Code
  # - --filesystem=~/.dsh:create                 # DeepSeek Harness
  # - --filesystem=~/.omp:create                 # Oh My Pi
  # - --filesystem=~/.copilot:create             # GitHub Copilot CLI
  # - --filesystem=~/.workbuddy:create           # WorkBuddy (CN)
  # - --filesystem=~/.workbuddy-ai:create        # WorkBuddy (Global)
  # - --filesystem=~/.codebuddy:create           # WorkBuddy Code
  # - --filesystem=~/.zcode:create               # ZCode
  # - --filesystem=~/.qoder:create               # Qoder CLI (Global)
  # - --filesystem=~/.qoder-cn:create            # Qoder CLI (CN)
```

Note: Flatpak's `:create` modifier only works with directories, not files. Therefore, `~/.claude.json` cannot use `:create`. If this file doesn't exist on the user's machine, the app may not be able to create it with restricted permissions. Users should either run Claude Code once to generate it, or manually create an empty JSON file (content: `{}`).

If you plan to publish on Flathub or want stricter permission control, adjust the `finish-args` in `flatpak/com.ccswitch.desktop.yml` accordingly.
