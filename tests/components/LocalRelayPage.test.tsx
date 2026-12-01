import i18n from "i18next";
import zh from "@/i18n/locales/zh.json";
import { QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { LocalRelayPage } from "@/components/local-relay/LocalRelayPage";
import { localRelayApi, localRelayDefaults } from "@/lib/api/localRelay";
import { providersApi } from "@/lib/api/providers";
import { proxyApi } from "@/lib/api/proxy";
import { hasUnsavedChanges } from "@/lib/unsavedChanges";
import { parseView, storeView, readStoredView } from "@/lib/navigation";
import { createTestQueryClient } from "../utils/testQueryClient";
import type { Provider } from "@/types";

vi.mock("@/lib/api/providers", () => ({ providersApi: { getAll: vi.fn() } }));
vi.mock("@/lib/api/proxy", () => ({
  proxyApi: { getProxyStatus: vi.fn(), startProxyServer: vi.fn() },
}));
vi.mock("@/lib/api/localRelay", async (original) => ({
  ...(await original<typeof import("@/lib/api/localRelay")>()),
  localRelayApi: { discover: vi.fn(), probe: vi.fn(), save: vi.fn() },
}));
const provider = (id: string, prompt: string): Provider => ({
  id,
  name: `Relay ${id}`,
  settingsConfig: { env: { ANTHROPIC_BASE_URL: "https://keep.example" } },
  meta: {
    isPartner: true,
    localRelay: localRelayDefaults({
      enabled: true,
      chatBaseUrl: "https://upstream.example/v1",
      apiKey: "upstream-key",
      localKey: "local-key-123456789",
      models: ["model"],
      systemPromptAppend: prompt,
    }),
  },
});
const a = provider("a", "prompt a"),
  b = provider("b", "prompt b");
const mount = () => {
  const client = createTestQueryClient();
  render(
    <QueryClientProvider client={client}>
      <LocalRelayPage />
    </QueryClientProvider>,
  );
  return client;
};
beforeEach(() => {
  vi.mocked(providersApi.getAll).mockImplementation(
    async (app): Promise<Record<string, Provider>> =>
      app === "codex" ? { a: provider("a", "codex prompt") } : { a, b },
  );
  vi.mocked(localRelayApi.save).mockImplementation(async (_app, _id, config) =>
    structuredClone(config),
  );
  vi.mocked(proxyApi.getProxyStatus).mockResolvedValue({
    running: false,
    port: 15721,
    address: "127.0.0.1",
  } as Awaited<ReturnType<typeof proxyApi.getProxyStatus>>);
  vi.mocked(proxyApi.startProxyServer).mockResolvedValue({
    port: 15721,
    address: "127.0.0.1",
    started_at: "test",
  });
});
describe("standalone local routing", () => {
  it("loads existing metadata and keeps drafts separate across providers and applications", async () => {
    mount();
    expect(await screen.findByLabelText("系统提示词注入")).toHaveValue(
      "prompt a",
    );
    expect(screen.getByRole("button", { name: "保存路由配置" })).toBeDisabled();
    fireEvent.change(screen.getByLabelText("系统提示词注入"), {
      target: { value: "draft a" },
    });
    fireEvent.change(screen.getByLabelText("路由供应商"), {
      target: { value: "b" },
    });
    expect(screen.getByLabelText("系统提示词注入")).toHaveValue("prompt b");
    fireEvent.change(screen.getByLabelText("所属应用"), {
      target: { value: "codex" },
    });
    await waitFor(() =>
      expect(screen.getByLabelText("系统提示词注入")).toHaveValue(
        "codex prompt",
      ),
    );
    fireEvent.change(screen.getByLabelText("所属应用"), {
      target: { value: "claude" },
    });
    await screen.findByRole("option", { name: "Relay b" });
    fireEvent.change(screen.getByLabelText("路由供应商"), {
      target: { value: "a" },
    });
    expect(screen.getByLabelText("系统提示词注入")).toHaveValue("draft a");
    expect(localRelayApi.save).not.toHaveBeenCalled();
    expect(hasUnsavedChanges()).toBe(true);
  });
  it("saves independently and preserves unrelated provider data in the cache", async () => {
    const client = mount();
    fireEvent.change(await screen.findByLabelText("系统提示词注入"), {
      target: { value: "saved independently" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存路由配置" }));
    await screen.findByText("已保存 Relay a 的路由配置");
    expect(localRelayApi.save).toHaveBeenCalledWith(
      "claude",
      "a",
      expect.objectContaining({ systemPromptAppend: "saved independently" }),
    );
    const cached = client.getQueryData<Record<string, Provider>>([
      "localRelay",
      "providers",
      "claude",
    ])!;
    expect(cached.a.settingsConfig).toEqual(a.settingsConfig);
    expect(cached.a.meta?.isPartner).toBe(true);
    expect(cached.b).toEqual(b);
    expect(hasUnsavedChanges()).toBe(false);
  });
  it("saves the current draft before starting the native relay", async () => {
    mount();
    fireEvent.change(await screen.findByLabelText("系统提示词注入"), {
      target: { value: "start prompt" },
    });
    fireEvent.click(screen.getByRole("button", { name: "启动本地中转" }));
    await screen.findByText("http://127.0.0.1:15721/relay/claude/a/v1");
    expect(localRelayApi.save).toHaveBeenCalledWith(
      "claude",
      "a",
      expect.objectContaining({ systemPromptAppend: "start prompt" }),
    );
    expect(
      vi.mocked(localRelayApi.save).mock.invocationCallOrder[0],
    ).toBeLessThan(
      vi.mocked(proxyApi.startProxyServer).mock.invocationCallOrder[0],
    );
  });
  it("retains a failed save and does not start the listener", async () => {
    vi.mocked(localRelayApi.save).mockRejectedValue(new Error("disk failure"));
    mount();
    fireEvent.change(await screen.findByLabelText("系统提示词注入"), {
      target: { value: "unsaved" },
    });
    fireEvent.click(screen.getByRole("button", { name: "启动本地中转" }));
    await waitFor(() =>
      expect(
        screen
          .getAllByRole("alert")
          .some((node) => node.textContent?.includes("disk failure")),
      ).toBe(true),
    );
    expect(proxyApi.startProxyServer).not.toHaveBeenCalled();
    expect(screen.getByLabelText("系统提示词注入")).toHaveValue("unsaved");
    expect(hasUnsavedChanges()).toBe(true);
  });
  it("handles an empty provider list", async () => {
    vi.mocked(providersApi.getAll).mockResolvedValue({});
    mount();
    await screen.findByText(/此应用还没有供应商/);
    expect(screen.queryByLabelText("系统提示词注入")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "保存路由配置" })).toBeDisabled();
  });
  it("shows a fetch error with a retry action", async () => {
    vi.mocked(providersApi.getAll).mockRejectedValue(new Error("fetch failed"));
    mount();
    expect(await screen.findByRole("alert")).toHaveTextContent("fetch failed");
    vi.mocked(providersApi.getAll).mockResolvedValue({ a });
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(await screen.findByLabelText("系统提示词注入")).toHaveValue(
      "prompt a",
    );
  });
  it("restores the independent navigation entry after restart", () => {
    expect(parseView("localRelay")).toBe("localRelay");
    storeView("localRelay");
    expect(readStoredView()).toBe("localRelay");
  });
});

// Register real relay translations; the global test setup intentionally starts with empty resources.
beforeEach(() => {
  i18n.addResourceBundle(
    "zh",
    "translation",
    { localRelay: zh.localRelay, nav: { localRelay: zh.nav.localRelay } },
    true,
    true,
  );
});
