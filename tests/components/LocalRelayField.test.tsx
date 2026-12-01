import i18n from "i18next";
import zh from "@/i18n/locales/zh.json";
import en from "@/i18n/locales/en.json";
import { useState } from "react";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { LocalRelayField } from "@/components/local-relay/LocalRelayField";
import {
  localRelayApi,
  localRelayDefaults,
  localRelayUrl,
} from "@/lib/api/localRelay";
import { proxyApi } from "@/lib/api/proxy";
import type { LocalRelayConfig } from "@/types";

vi.mock("@/lib/api/proxy", () => ({
  proxyApi: { getProxyStatus: vi.fn(), startProxyServer: vi.fn() },
}));
vi.mock("@/lib/api/localRelay", async (original) => ({
  ...(await original<typeof import("@/lib/api/localRelay")>()),
  localRelayApi: { discover: vi.fn(), probe: vi.fn() },
}));
const config = () =>
  localRelayDefaults({
    enabled: true,
    chatBaseUrl: "https://example.com/v1",
    apiKey: "upstream",
    localKey: "local-key-123456789",
    models: ["first"],
    systemPromptAppend: "original append",
  });
function Harness({
  initial = config(),
  providerId = "provider-a",
}: {
  initial?: LocalRelayConfig;
  providerId?: string;
}) {
  const [value, setValue] = useState(initial);
  return (
    <>
      <LocalRelayField
        appId="claude"
        providerId={providerId || undefined}
        value={value}
        onChange={setValue}
      />
      <div data-testid="state">{JSON.stringify(value)}</div>
    </>
  );
}
const state = () => JSON.parse(screen.getByTestId("state").textContent!);
beforeEach(() => {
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
describe("provider local relay settings", () => {
  it("keeps append mode and edits profile without changing existing instructions", () => {
    render(<Harness />);
    expect(screen.getByText("固定追加")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("系统提示词注入"), {
      target: { value: "append changed" },
    });
    fireEvent.change(screen.getByLabelText("模拟客户端"), {
      target: { value: "claude-desktop" },
    });
    expect(state().systemPromptAppend).toBe("append changed");
    expect(state().clientProfile).toBe("claude-desktop");
    expect(state().apiKey).toBe("upstream");
  });
  it("discovers and selects models while retaining selected manual models", async () => {
    vi.mocked(localRelayApi.discover).mockResolvedValue({
      catalog: { second: ["chat"], third: ["responses"] },
      errors: {},
    });
    render(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "发现模型" }));
    await screen.findByText("second");
    fireEvent.click(screen.getByText("second"));
    expect(state().models).toEqual(["first", "second"]);
    expect(state().catalog.third).toEqual(["responses"]);
  });
  it("reports discovery failure without discarding settings", async () => {
    vi.mocked(localRelayApi.discover).mockRejectedValue(
      new Error("fixture failure"),
    );
    render(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "发现模型" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "fixture failure",
    );
    expect(state().models).toEqual(["first"]);
  });
  it("tests the selected model with the draft append settings", async () => {
    vi.mocked(localRelayApi.probe).mockResolvedValue({
      ok: true,
      status: 200,
      message: "请求成功",
    });
    render(<Harness />);
    fireEvent.change(screen.getByLabelText("测试协议"), {
      target: { value: "responses" },
    });
    fireEvent.click(screen.getByRole("button", { name: "测试请求" }));
    await screen.findByText(/请求成功/);
    expect(localRelayApi.probe).toHaveBeenCalledWith(
      expect.objectContaining({ systemPromptAppend: "original append" }),
      "responses",
      "first",
    );
  });
  it("starts the existing server and shows a standard client URL", async () => {
    render(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "启动本地中转" }));
    expect(
      await screen.findByText("http://127.0.0.1:15721/v1"),
    ).toBeInTheDocument();
    expect(proxyApi.startProxyServer).toHaveBeenCalledOnce();
  });
  it("does not require or start a second server when the listener is already running", async () => {
    vi.mocked(proxyApi.getProxyStatus).mockResolvedValue({
      running: true,
      address: "::",
      port: 18222,
    } as Awaited<ReturnType<typeof proxyApi.getProxyStatus>>);
    render(<Harness />);
    await screen.findByText("http://[::1]:18222/v1");
    fireEvent.click(screen.getByRole("button", { name: "启动本地中转" }));
    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent("本地代理已启动"),
    );
    expect(proxyApi.startProxyServer).not.toHaveBeenCalled();
  });
  it("requires saving a new provider before starting", () => {
    render(<Harness providerId="" />);
    expect(screen.getByRole("button", { name: "启动本地中转" })).toBeDisabled();
    expect(screen.getByText(/选择一个已保存的供应商/)).toBeInTheDocument();
  });
  it("keeps disabled settings for later restoration", () => {
    render(<Harness />);
    fireEvent.click(screen.getByLabelText("启用本地中转"));
    expect(state().enabled).toBe(false);
    expect(state().systemPromptAppend).toBe("original append");
  });
  it("creates an independent local key when enabling", () => {
    render(<Harness initial={localRelayDefaults()} />);
    fireEvent.click(screen.getByLabelText("启用本地中转"));
    expect(state().localKey).toMatch(/^ccs-[a-f0-9]{48}$/);
  });
  it("encodes provider identifiers and keeps namespaces separate", () => {
    expect(localRelayUrl("claude", "a b", 15721)).toBe(
      "http://127.0.0.1:15721/v1",
    );
    expect(localRelayUrl("claude", "a b", 15721, "127.0.0.1", true)).toBe(
      "http://127.0.0.1:15721/relay/claude/a%20b/v1",
    );
    expect(localRelayUrl("codex", "a b", 15721, "127.0.0.1", true)).not.toBe(
      localRelayUrl("claude", "a b", 15721, "127.0.0.1", true),
    );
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

it("renders the relay controls in the selected language", async () => {
  i18n.addResourceBundle(
    "en",
    "translation",
    { localRelay: en.localRelay },
    true,
    true,
  );
  await i18n.changeLanguage("en");
  try {
    render(<Harness />);
    expect(screen.getByLabelText("Client header preset")).toBeInTheDocument();
    expect(
      screen.getByLabelText("System prompt injection"),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Start local relay" }),
    ).toBeInTheDocument();
    expect(screen.getByText("Append only")).toBeInTheDocument();
  } finally {
    await i18n.changeLanguage("zh");
  }
});
