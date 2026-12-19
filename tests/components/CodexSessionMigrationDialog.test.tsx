import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import zh from "@/i18n/locales/zh.json";
import { CodexSessionMigrationDialog } from "@/components/providers/CodexSessionMigrationDialog";
import { settingsApi, type CodexSessionPreview } from "@/lib/api/settings";
import { requestCodexMigration } from "@/utils/codexHistorySplitHint";
import { toast } from "@/lib/toast";

vi.mock("@/lib/toast", () => ({ toast: { success: vi.fn(), info: vi.fn() } }));
const preview: CodexSessionPreview = {
  previousBucket: "openai",
  currentBucket: "custom",
  providerName: "Relay A",
  previewId: "snapshot",
  count: 12,
  archived: 3,
};
const start = async (hint: CodexSessionPreview | null = preview) => {
  render(<CodexSessionMigrationDialog />);
  await act(async () => requestCodexMigration(hint));
};
const confirm = () => screen.getByRole("button", { name: "迁移旧会话" });

describe("Codex session migration", () => {
  beforeEach(() => {
    i18n.addResourceBundle("zh", "translation", zh, true, true);
    vi.spyOn(settingsApi, "previewCodexSessionBucket").mockResolvedValue(
      preview,
    );
    vi.spyOn(settingsApi, "isCodexProcessRunning").mockResolvedValue(false);
    vi.spyOn(settingsApi, "migrateCodexSessionBucket").mockResolvedValue(12);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("shows the target, archived count and local-only change, and defaults to skipping", async () => {
    await start();
    expect(screen.getByRole("dialog")).toHaveTextContent("Relay A");
    expect(screen.getByRole("dialog")).toHaveTextContent("其中 3 个已归档");
    expect(screen.getByRole("dialog")).toHaveTextContent("只修改本地记录");
    expect(screen.getByRole("button", { name: "暂不迁移" })).toHaveFocus();
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(settingsApi.migrateCodexSessionBucket).not.toHaveBeenCalled();
  });

  it("keeps a stable button during slow background checks and never overlaps polls", async () => {
    vi.useFakeTimers();
    vi.mocked(settingsApi.isCodexProcessRunning)
      .mockResolvedValueOnce(true)
      .mockResolvedValueOnce(false)
      .mockResolvedValueOnce(false)
      .mockImplementation(() => new Promise(() => {}));
    await start();
    expect(confirm()).toBeDisabled();
    await act(async () => vi.advanceTimersByTimeAsync(1500));
    expect(confirm()).toBeEnabled();
    await act(async () => vi.advanceTimersByTimeAsync(5000));
    expect(confirm()).toBeEnabled();
    expect(settingsApi.isCodexProcessRunning).toHaveBeenCalledTimes(4);
    expect(settingsApi.previewCodexSessionBucket).toHaveBeenCalledTimes(2);
  });

  it("blocks on detection errors, refreshes on retry and requires explicit consent", async () => {
    vi.mocked(settingsApi.isCodexProcessRunning).mockRejectedValueOnce("error");
    await start();
    expect(screen.getByRole("status")).toHaveTextContent("无法确认");
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    await screen.findByText(/Codex 已退出/);
    expect(settingsApi.previewCodexSessionBucket).toHaveBeenCalledTimes(2);
    expect(settingsApi.migrateCodexSessionBucket).not.toHaveBeenCalled();
    fireEvent.click(confirm());
    await act(async () => {});
    expect(settingsApi.migrateCodexSessionBucket).toHaveBeenCalledWith(
      "snapshot",
    );
    expect(toast.success).toHaveBeenCalledWith(
      expect.stringContaining("12"),
      expect.anything(),
    );
  });

  it("keeps failures visible and re-previews a changed set without automatic retry", async () => {
    vi.mocked(settingsApi.migrateCodexSessionBucket).mockRejectedValueOnce(
      "history_changed",
    );
    await start();
    fireEvent.click(confirm());
    await screen.findByText(/配置或会话已变化/);
    expect(screen.getByRole("dialog")).not.toHaveTextContent("自动重试");
    vi.mocked(settingsApi.previewCodexSessionBucket).mockResolvedValue({
      ...preview,
      count: 20,
      previewId: "next",
    });
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    await screen.findByText(/20 个会话/);
    expect(settingsApi.migrateCodexSessionBucket).toHaveBeenCalledTimes(1);
  });

  it("supports a manual move back to the official provider and prevents double submits", async () => {
    vi.mocked(settingsApi.previewCodexSessionBucket).mockResolvedValue({
      ...preview,
      previousBucket: "custom",
      currentBucket: "openai",
      providerName: "OpenAI",
    });
    vi.mocked(settingsApi.migrateCodexSessionBucket).mockImplementation(
      () => new Promise(() => {}),
    );
    await start(null);
    expect(screen.getByRole("dialog")).toHaveTextContent("官方订阅 (OpenAI)");
    fireEvent.click(confirm());
    fireEvent.click(confirm());
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.getByRole("status")).toHaveTextContent("正在备份");
    expect(settingsApi.migrateCodexSessionBucket).toHaveBeenCalledTimes(1);
  });

  it("does not interrupt when no matching sessions exist", async () => {
    vi.mocked(settingsApi.previewCodexSessionBucket).mockResolvedValue({
      ...preview,
      count: 0,
      archived: 0,
    });
    await start();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(settingsApi.isCodexProcessRunning).not.toHaveBeenCalled();
    expect(toast.success).toHaveBeenCalledOnce();
  });
});
