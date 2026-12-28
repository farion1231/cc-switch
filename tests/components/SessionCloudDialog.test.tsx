import i18n from "i18next";
import zh from "@/i18n/locales/zh.json";
import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { SessionCloudDialog } from "@/components/sessions/SessionCloudDialog";
import { SessionManagerPage } from "@/components/sessions/SessionManagerPage";
import { sessionCloudApi, type CloudSession } from "@/lib/api/sessionCloud";
import { open } from "@tauri-apps/plugin-dialog";
import type { SessionMeta } from "@/types";
import { setSessionFixtures, setSettings } from "../msw/state";
import { renderWithQueryClient } from "../utils/testQueryClient";

vi.mock("@/lib/api/sessionCloud");
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

const api = vi.mocked(sessionCloudApi, true);
const options = { enabled: true, autoUpload: false, backend: "s3" } as const;
const emptyList = { sessions: [], skippedDevices: 0 };
const remote: CloudSession = {
  revision: "a".repeat(64),
  providerId: "codex",
  sessionId: "123e4567-e89b-12d3-a456-426614174000",
  title: "Remote task",
  projectDir: "/source",
  createdAt: 1,
  deviceId: "device-a",
  modifiedAt: 1,
  size: 10,
  conflict: true,
  parent: null,
};

const local = {
  providerId: "codex",
  sessionId: remote.sessionId,
  sourcePath: "/local.jsonl",
};

const setup = (sessions: SessionMeta[] = []) =>
  renderWithQueryClient(
    <SessionCloudDialog sessions={sessions} onClose={vi.fn()} />,
  );
const button = (name: string) => screen.getByRole("button", { name });
const clickButton = async (name: string) =>
  userEvent.click(await screen.findByRole("button", { name }));
const select = async (name: string, option: string) => {
  await userEvent.click(await screen.findByRole("combobox", { name }));
  await userEvent.click(await screen.findByRole("option", { name: option }));
};

describe("session cloud controls", () => {
  beforeEach(() => {
    Element.prototype.scrollIntoView ??= vi.fn();
    i18n.addResourceBundle("zh", "translation", zh, true, true);
    api.options.mockResolvedValue(options);
    api.save.mockResolvedValue();
    api.upload.mockResolvedValue(remote);
    api.list.mockResolvedValue({ sessions: [remote], skippedDevices: 0 });
    vi.mocked(open).mockResolvedValue("/local/project");
  });

  it("opens from the sessions menu and offers only visible local sources", async () => {
    setSettings({ managedApps: ["codex"] });
    setSessionFixtures(
      [local, { ...local, providerId: "claude", sourcePath: "/hidden.jsonl" }],
      {},
    );
    renderWithQueryClient(<SessionManagerPage appId="all" />);
    expect(api.options).not.toHaveBeenCalled();
    const menu = button("会话的更多操作");
    await userEvent.click(menu);
    await userEvent.click(
      await screen.findByRole("menuitem", { name: "会话云同步" }),
    );
    await userEvent.click(
      await screen.findByRole("combobox", { name: "选择本机会话" }),
    );
    await userEvent.click(screen.getByRole("option"));
    api.list.mockResolvedValueOnce(emptyList);
    await clickButton("刷新云端会话");
    await screen.findByText(zh.sessionCloud.empty);
    await clickButton("上传");
    await screen.findByText(zh.sessionCloud.uploaded);
    expect(screen.queryByText(zh.sessionCloud.empty)).toBeNull();
    expect(api.upload).toHaveBeenCalledWith("s3", local);
    await userEvent.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
    await waitFor(() => expect(menu).toHaveFocus());
  });

  it("stays idle until refresh and restores a chosen remote version into the local project", async () => {
    setup();
    expect(
      await screen.findByRole("combobox", { name: "选择本机会话" }),
    ).toBeDisabled();
    expect(api.list).not.toHaveBeenCalled();
    await clickButton("刷新云端会话");
    await screen.findByText("Remote task");
    expect(screen.getByText(zh.sessionCloud.conflict)).toBeInTheDocument();
    vi.mocked(open).mockResolvedValueOnce(null);
    await clickButton("恢复");
    expect(api.restore).not.toHaveBeenCalled();
    await clickButton("恢复");
    await screen.findByText(zh.sessionCloud.restored);
    expect(api.restore).toHaveBeenCalledWith("s3", remote, "/local/project");
  });

  it("keeps partial results when toggling auto-upload until a complete refresh", async () => {
    api.list.mockResolvedValueOnce({ sessions: [remote], skippedDevices: 2 });
    setup();
    await clickButton("刷新云端会话");
    await screen.findByText("Remote task");
    const auto = screen.getByRole("switch", { name: "自动上传会话新版本" });
    await userEvent.click(auto);
    await waitFor(() => expect(auto).toBeChecked());
    expect(screen.getByRole("alert")).toHaveTextContent("2 台设备");
    expect(screen.getByText("Remote task")).toBeInTheDocument();
    await clickButton("刷新云端会话");
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
    expect(screen.getByText("Remote task")).toBeInTheDocument();
  });

  it("resets uploads and remote data only after saving the new storage", async () => {
    api.options.mockResolvedValueOnce({ ...options, autoUpload: true });
    api.preview.mockResolvedValueOnce([{ role: "user", content: "Question" }]);
    setup([{ ...local, title: "Local" }]);
    await select("选择本机会话", "Codex · Local");
    await clickButton("刷新云端会话");
    await clickButton("查看");
    await screen.findByText("Question");

    let fail!: (error: Error) => void;
    api.save.mockReturnValueOnce(
      new Promise((_, reject) => {
        fail = reject;
      }),
    );
    await select("存储", "WebDAV");
    expect(button("刷新云端会话")).toBeDisabled();
    expect(button("关闭")).toBeDisabled();
    fail(new Error("save failed"));
    expect(await screen.findByRole("alert")).toHaveTextContent("save failed");
    expect(button("上传")).toBeEnabled();
    expect(
      screen.getByRole("switch", { name: "自动上传会话新版本" }),
    ).toBeChecked();
    expect(screen.getByText("Question")).toBeInTheDocument();

    await select("存储", "WebDAV");
    expect(api.save).toHaveBeenLastCalledWith({
      ...options,
      backend: "webdav",
    });
    await waitFor(() => expect(screen.queryByText("Question")).toBeNull());
    expect(button("上传")).toBeDisabled();
    expect(screen.queryByText("Remote task")).toBeNull();
    expect(api.list).toHaveBeenCalledTimes(1);
    api.list.mockResolvedValueOnce(emptyList);
    await clickButton("刷新云端会话");
    await screen.findByText(zh.sessionCloud.empty);
    expect(api.list).toHaveBeenLastCalledWith("webdav");
  });

  it("clears the previous transcript if viewing another session fails", async () => {
    const other: CloudSession = {
      ...remote,
      revision: "b".repeat(64),
      deviceId: "device-a",
    };
    api.list.mockResolvedValueOnce({
      sessions: [remote, other],
      skippedDevices: 0,
    });
    api.preview
      .mockResolvedValueOnce([{ role: "assistant", content: "First reply" }])
      .mockRejectedValueOnce(new Error("preview failed"));
    setup();
    await clickButton("刷新云端会话");
    const [first] = await screen.findAllByRole("button", { name: "查看" });
    await userEvent.click(first);
    await screen.findByText("First reply");
    expect(screen.getByRole("region", { name: "Remote task" })).toHaveFocus();
    expect(screen.getByText(/device-a.*aaaaaaaa/)).toBeInTheDocument();
    expect(screen.queryByText(/bbbbbbbb/)).toBeNull();
    await clickButton("恢复");
    await screen.findByText(zh.sessionCloud.restored);
    expect(api.restore).toHaveBeenCalledWith("s3", remote, "/local/project");
    await clickButton("返回");
    expect(screen.getAllByRole("button", { name: "查看" })[0]).toHaveFocus();
    await userEvent.click(screen.getAllByRole("button", { name: "查看" })[1]);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "preview failed",
    );
    expect(screen.queryByText("First reply")).toBeNull();
  });

  it("turns off automatic upload with sync and keeps both enabled if saving fails", async () => {
    api.options.mockResolvedValueOnce({ ...options, autoUpload: true });
    setup();
    const enabled = await screen.findByRole("switch", { name: "启用会话同步" });
    api.save.mockRejectedValueOnce(new Error("save failed"));
    await userEvent.click(enabled);
    await screen.findByRole("alert");
    expect(enabled).toBeChecked();
    await userEvent.click(enabled);
    await waitFor(() => expect(enabled).not.toBeChecked());
    expect(api.save).toHaveBeenLastCalledWith({ ...options, enabled: false });
    expect(api.list).not.toHaveBeenCalled();
  });
});
