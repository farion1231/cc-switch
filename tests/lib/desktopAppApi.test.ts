import { describe, expect, it, vi } from "vitest";
import { desktopAppApi } from "@/lib/api/desktopApp";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

describe("desktopAppApi IPC", () => {
  it("只有显式重新检测传 forceRefresh，之后的普通请求仍只传 app", async () => {
    const status = { supported: true, installed: true, running: false };
    invoke.mockResolvedValue(status);

    await expect(desktopAppApi.getStatus("codex")).resolves.toEqual(status);
    await desktopAppApi.getStatus("codex", true);
    await desktopAppApi.getStatus("codex", false);

    expect(invoke.mock.calls).toEqual([
      ["get_desktop_app_status", { app: "codex" }],
      ["get_desktop_app_status", { app: "codex", forceRefresh: true }],
      ["get_desktop_app_status", { app: "codex" }],
    ]);
  });

  it("启动和重启只发送目标 app，并保留后端错误", async () => {
    invoke.mockResolvedValueOnce(undefined).mockRejectedValueOnce("failed");

    await desktopAppApi.launch("claude-desktop");
    await expect(desktopAppApi.restart("opencode")).rejects.toBe("failed");

    expect(invoke.mock.calls).toEqual([
      ["launch_desktop_app", { app: "claude-desktop" }],
      ["restart_desktop_app", { app: "opencode" }],
    ]);
  });
});
