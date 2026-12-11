import { beforeEach, describe, expect, it, vi } from "vitest";
import type { TFunction } from "i18next";
import { desktopRestartAction } from "@/utils/desktopRestartAction";

const mocks = vi.hoisted(() => ({
  ask: vi.fn(),
  restart: vi.fn(),
  info: vi.fn(),
  success: vi.fn(),
  error: vi.fn(),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ ask: mocks.ask }));
vi.mock("@/lib/api/proxy", () => ({
  proxyApi: { restartProviderDesktop: mocks.restart },
}));
vi.mock("@/lib/platform", () => ({
  isWindows: () => true,
  isMac: () => false,
}));
vi.mock("@/lib/toast", () => ({ toast: mocks }));

const t = ((key: string) => key) as TFunction;

describe("desktop restart action", () => {
  beforeEach(() => vi.resetAllMocks());

  it("keeps Codex and CLI controls independent of this action", () => {
    for (const app of ["codex", "gemini", "grokbuild", "claude"] as const) {
      expect(desktopRestartAction(app, t)).toBeUndefined();
    }
  });

  it("follows the original restart-hint conditions when switching route targets", () => {
    const unchanged = { kind: "route", clientConfigChanged: false } as const;
    expect(
      desktopRestartAction("claude-desktop", t, unchanged),
    ).toBeUndefined();
    expect(desktopRestartAction("agy", t, unchanged)).toBeDefined();
    expect(
      desktopRestartAction("claude-desktop", t, {
        ...unchanged,
        clientConfigChanged: true,
      }),
    ).toBeDefined();
    expect(
      desktopRestartAction("agy", t, {
        ...unchanged,
        kind: "remembered",
      }),
    ).toBeUndefined();
  });

  it("only restarts the named desktop after confirmation", async () => {
    const action = desktopRestartAction("claude-desktop", t)!;
    mocks.ask.mockResolvedValueOnce(false).mockResolvedValueOnce(true);
    mocks.restart.mockResolvedValue("restarted");
    await action.onClick();
    expect(mocks.restart).not.toHaveBeenCalled();
    await action.onClick();
    expect(mocks.restart).toHaveBeenCalledTimes(1);
    expect(mocks.restart).toHaveBeenCalledWith("claude-desktop");
    expect(mocks.success).toHaveBeenCalledWith("desktopRestart.done");
  });
});
