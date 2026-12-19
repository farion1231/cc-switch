# Claude Desktop profiles on Windows

Use this experimental feature to keep a routed Claude Desktop window and separate official windows open together. It requires the Microsoft Store installation. It launches the same application with another data directory. A profile is not a security boundary or a second Windows user.

1. Keep your usual provider selected for Claude Desktop.
2. Open Settings → App config → Claude Desktop → Clone Claude Desktop.
3. Enter a name. Leave the directory blank to create a new folder, or select an empty folder or an existing isolated root containing Claude and Code. Do not select the main application directory.
4. Save and open the profile from the sidebar. Sign in through Claude. The system login callback may still open the default window.
5. Use Manage to rename the profile. Names are independent of usage IDs. Unlink removes the registration and keeps the files. Registering the same directory again currently assigns a new ID.

Each additional window uses separate Claude, Code, Roaming and Claude-3p directories. The launcher does not copy credentials or transcripts. Additional profiles are official-only launchers. They do not have separate CC Switch routing policies.

## Usage

With profiles registered, Desktop · Router selects proxy traffic. Named profiles select recorded Code usage under Code/projects or Usage/projects inside that profile. The normal Claude total still includes the desktop gateway, so do not add the aggregate to its subset. The feature cannot measure unlogged web chats, subscription balances or SSH sessions without imported records. An empty view means no attributable records were found.

## Restart prompts

Enable the Windows prompts separately under Settings → General. CC Switch observes the saved mode, routing target and selected provider. It waits briefly for the change to settle, then asks before terminating a matching main desktop process. No is the default. Confirming can interrupt running tasks and lose unsaved work. The Codex package can host ChatGPT in the same process. Leave its option off while working in that application.

Processes with a custom user data directory, helper processes and CLI executables are excluded. Closed applications stay closed. If the application or route changes before confirmation, the restart is skipped. No background script is required.
