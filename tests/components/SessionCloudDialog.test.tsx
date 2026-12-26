import i18n from "i18next";
import zh from "@/i18n/locales/zh.json";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { SessionCloudDialog } from "@/components/sessions/SessionCloudDialog";
import { sessionCloudApi } from "@/lib/api/sessionCloud";
import { open } from "@tauri-apps/plugin-dialog";
vi.mock("@/lib/api/sessionCloud", () => ({
  sessionCloudApi: {
    options: vi.fn(),
    save: vi.fn(),
    list: vi.fn(),
    preview: vi.fn(),
    restore: vi.fn(),
    upload: vi.fn(),
  },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
const remote = {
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
};
function setup() {
  const query = new QueryClient();
  return render(
    <QueryClientProvider client={query}>
      <SessionCloudDialog sessions={[]} onClose={vi.fn()} />
    </QueryClientProvider>,
  );
}
describe("session cloud controls", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    i18n.addResourceBundle("zh", "translation", zh, true, true);
    vi.mocked(sessionCloudApi.options).mockResolvedValue({
      enabled: true,
      autoUpload: false,
      backend: "s3",
    });
    vi.mocked(sessionCloudApi.save).mockResolvedValue();
    vi.mocked(sessionCloudApi.list).mockResolvedValue({
      sessions: [remote],
      skippedDevices: 0,
    });
    vi.mocked(open).mockResolvedValue("/local/project");
    vi.mocked(sessionCloudApi.restore).mockResolvedValue(
      "/sessions/restored.jsonl",
    );
  });
  it("stays idle until refresh and restores a chosen remote version into the local project", async () => {
    setup();
    await screen.findByRole("button", { name: "刷新云端会话" });
    expect(sessionCloudApi.list).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "刷新云端会话" }));
    await screen.findByText("Remote task");
    expect(screen.getByText("存在多个版本，均已保留。")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "恢复" }));
    await waitFor(() =>
      expect(sessionCloudApi.restore).toHaveBeenCalledWith(
        "s3",
        remote,
        "/local/project",
      ),
    );
    await screen.findByText("已恢复为新会话，在会话列表中打开即可继续。");
  });
  it("shows readable sessions with a warning until the next complete refresh", async () => {
    vi.mocked(sessionCloudApi.list).mockResolvedValueOnce({
      sessions: [remote],
      skippedDevices: 2,
    });
    setup();
    const refresh = await screen.findByRole("button", { name: "刷新云端会话" });
    fireEvent.click(refresh);
    await screen.findByText("Remote task");
    expect(screen.getByRole("alert")).toHaveTextContent("2 台设备");
    fireEvent.click(refresh);
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
    expect(screen.getByText("Remote task")).toBeInTheDocument();
  });
  it("turns off independently and keeps the switch enabled if saving fails", async () => {
    setup();
    const enabled = await screen.findByRole("switch", { name: "启用会话同步" });
    vi.mocked(sessionCloudApi.save).mockRejectedValueOnce(
      new Error("save failed"),
    );
    fireEvent.click(enabled);
    await screen.findByRole("alert");
    expect(enabled).toHaveAttribute("aria-checked", "true");
    fireEvent.click(enabled);
    await waitFor(() =>
      expect(enabled).toHaveAttribute("aria-checked", "false"),
    );
    expect(sessionCloudApi.save).toHaveBeenLastCalledWith({
      enabled: false,
      autoUpload: false,
      backend: "s3",
    });
    expect(sessionCloudApi.list).not.toHaveBeenCalled();
  });
});
