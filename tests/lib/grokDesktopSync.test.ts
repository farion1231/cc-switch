import { readFileSync } from "node:fs";
import type { TFunction } from "i18next";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { providersApi } from "@/lib/api/providers";
import { desktopAppApi } from "@/lib/api/desktopApp";
import {
  showGrokDesktopSyncNotice,
  showSuccessWithDesktopRestart,
} from "@/lib/grokDesktopSync";
import { toast } from "@/lib/toast";
import {
  dismissDesktopRestartRequest,
  getDesktopRestartRequest,
} from "@/utils/desktopRestartToast";

vi.mock("@/lib/toast", () => ({
  toast: {
    info: vi.fn(),
    warning: vi.fn(),
    success: vi.fn(),
    error: vi.fn(),
    dismiss: vi.fn(),
  },
}));

const t = ((key: string, options?: { error?: string }) =>
  options?.error ? `${key}|${options.error}` : key) as unknown as TFunction;

/** 弹出这条提示，返回它的文案和选项 */
function show(code: string, detail?: string) {
  vi.mocked(toast.info).mockClear();
  vi.mocked(toast.warning).mockClear();
  showGrokDesktopSyncNotice({ code, detail }, t);
  const calls = [
    ...vi.mocked(toast.info).mock.calls,
    ...vi.mocked(toast.warning).mock.calls,
  ];
  expect(calls).toHaveLength(1);
  const [message, options] = calls[0];
  return {
    message: String(message),
    id: options?.id,
    action: options?.action as
      | { label: string; onClick: () => void }
      | undefined,
  };
}

describe("showGrokDesktopSyncNotice", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.restoreAllMocks();
  });

  it("has its own message for every code the backend sends", () => {
    const source = readFileSync(
      "src-tauri/src/services/grokbuild_desktop_account/mod.rs",
      "utf8",
    );
    const mapping = source.slice(
      source.indexOf("impl From<AppError> for DesktopSyncNotice"),
      source.indexOf("fn syncs_byok"),
    );
    const codes = Array.from(
      mapping.matchAll(/=> "([a-z_]+)"/g),
      (match) => match[1],
    ).filter((code) => code !== "failed");
    expect(codes).toHaveLength(4);
    expect(source).toContain(
      'const NOTICE_RESTART_REQUIRED: &str = "restart_required"',
    );

    const messages = [...codes, "restart_required"].map(
      (code) => show(code).message,
    );
    expect(new Set(messages).size).toBe(messages.length);
    expect(messages.join()).not.toContain("failed");
    expect(show("failed", "boom").message).toBe(
      "notifications.grokBuildDesktop.failed|boom",
    );
  });

  it("offers a retry only when retrying can help", () => {
    for (const code of [
      "running",
      "not_initialized",
      "has_own_keys",
      "failed",
    ]) {
      expect(show(code).action?.label, code).toBe("common.retry");
    }
    expect(show("restart_required").action?.label).toBe(
      "appPage.desktopApp.restartApp",
    );
    expect(show("unsupported_card").action).toBeUndefined();
  });

  it("replaces the previous notice instead of updating it", () => {
    const first = show("not_initialized");
    vi.mocked(toast.dismiss).mockClear();
    const second = show("restart_required");
    expect(toast.dismiss).toHaveBeenCalledWith(first.id);
    expect(second.id).not.toBe(first.id);
  });

  it("folds the restart notice into the result of the action that caused it", () => {
    const { id } = show("restart_required");
    showSuccessWithDesktopRestart("codex", "other app", t);
    expect(toast.success).toHaveBeenLastCalledWith("other app", undefined);

    showSuccessWithDesktopRestart("grokbuild", "switched", t);
    expect(toast.success).toHaveBeenLastCalledWith(
      "switched",
      expect.objectContaining({
        id,
        description: "notifications.grokBuildDesktop.restartRequired",
        action: expect.objectContaining({
          label: "appPage.desktopApp.restartApp",
        }),
      }),
    );

    // 只并一次，后面的操作各弹各的
    showSuccessWithDesktopRestart("grokbuild", "saved", t);
    expect(toast.success).toHaveBeenLastCalledWith("saved", undefined);
  });

  it("leaves a sync problem on screen next to the result", () => {
    show("restart_required");
    show("has_own_keys");
    showSuccessWithDesktopRestart("grokbuild", "switched", t);
    expect(toast.success).toHaveBeenLastCalledWith("switched", undefined);
  });

  it("asks before restarting a running desktop app", async () => {
    vi.spyOn(desktopAppApi, "getStatus").mockResolvedValue({
      supported: true,
      installed: true,
      running: true,
      displayName: "Grok Build Desktop",
    });
    const restart = vi.spyOn(desktopAppApi, "restart").mockResolvedValue();
    show("restart_required").action?.onClick();
    await vi.waitFor(() =>
      expect(getDesktopRestartRequest()).toMatchObject({
        app: "grokbuild",
        displayName: "Grok Build Desktop",
      }),
    );
    expect(restart).not.toHaveBeenCalled();
    dismissDesktopRestartRequest();
  });

  it("reports the retry only when it synced or the call itself failed", async () => {
    const retry = vi.spyOn(providersApi, "retryGrokDesktopSync");
    const { action } = show("not_initialized");

    // 还是没同步上：后端会再发一次事件，这里不重复提示
    retry.mockResolvedValueOnce(false);
    action?.onClick();
    await vi.waitFor(() => expect(retry).toHaveBeenCalledTimes(1));
    await Promise.resolve();
    expect(toast.success).not.toHaveBeenCalled();

    retry.mockResolvedValueOnce(true);
    action?.onClick();
    await vi.waitFor(() =>
      expect(toast.success).toHaveBeenCalledWith(
        "notifications.grokBuildDesktop.synced",
      ),
    );

    retry.mockRejectedValueOnce(new Error("offline"));
    action?.onClick();
    await vi.waitFor(() =>
      expect(toast.error).toHaveBeenCalledWith(
        "notifications.grokBuildDesktop.failed|offline",
      ),
    );
  });
});
