import { invoke } from "@tauri-apps/api/core";
import type { AppId } from "./types";

export interface DesktopAppStatus {
  supported: boolean;
  installed: boolean;
  running: boolean;
  displayName?: string | null;
}

export const DESKTOP_CAPABLE_APPS: ReadonlySet<AppId> = new Set([
  "claude-desktop",
  "codex",
  "opencode",
  "agy",
  "dsh",
  "workbuddy",
  "zcode",
]);

export const desktopAppApi = {
  async getStatus(app: AppId, forceRefresh = false): Promise<DesktopAppStatus> {
    return await invoke("get_desktop_app_status", { app, forceRefresh });
  },

  async restart(app: AppId): Promise<void> {
    await invoke("restart_desktop_app", { app });
  },
};
