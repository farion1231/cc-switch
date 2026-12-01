import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import "@testing-library/jest-dom";
import { QueryClientProvider } from "@tanstack/react-query";
import { createTestQueryClient } from "../utils/testQueryClient";
import { RectifierConfigPanel } from "@/components/settings/RectifierConfigPanel";
import { AboutSection } from "@/components/settings/AboutSection";
import { RoutingSection } from "@/components/settings/sections/RoutingSection";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string) => key,
    i18n: { language: "zh" },
  }),
}));

vi.mock("sonner", () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
    info: vi.fn(),
  },
}));

const getRectifierConfigMock = vi.fn();
const getOptimizerConfigMock = vi.fn();
const getPrivacyFilterConfigMock = vi.fn();

vi.mock("@/lib/api", () => ({
  providersApi: {
    getAll: vi.fn().mockResolvedValue({}),
    updateTrayMenu: vi.fn().mockResolvedValue(undefined),
  },
  settingsApi: {
    openExternal: vi.fn().mockResolvedValue(undefined),
    checkUpdates: vi.fn().mockResolvedValue(undefined),
    installUpdateAndRestart: vi.fn().mockResolvedValue(true),
    openPortableUpdateDownload: vi.fn().mockResolvedValue(undefined),
  },
}));

vi.mock("@/lib/api/settings", () => ({
  settingsApi: {
    getRectifierConfig: (...args: unknown[]) => getRectifierConfigMock(...args),
    setRectifierConfig: vi.fn().mockResolvedValue(undefined),
    getOptimizerConfig: (...args: unknown[]) => getOptimizerConfigMock(...args),
    setOptimizerConfig: vi.fn().mockResolvedValue(undefined),
    getPrivacyFilterConfig: (...args: unknown[]) =>
      getPrivacyFilterConfigMock(...args),
    setPrivacyFilterConfig: vi.fn().mockResolvedValue(undefined),
  },
}));

vi.mock("@tauri-apps/api/app", () => ({
  getVersion: vi.fn().mockResolvedValue("4.0.46"),
}));

vi.mock("@/contexts/UpdateContext", () => ({
  useUpdate: () => ({
    hasUpdate: false,
    updateInfo: null,
    checkUpdate: vi.fn().mockResolvedValue(false),
    resetDismiss: vi.fn(),
    isChecking: false,
    autoUpdateSupported: false,
    autoUpdateDownloading: false,
    readyUpdate: null,
    refreshAutoUpdate: vi.fn().mockResolvedValue(undefined),
    startAutoDownload: vi.fn().mockResolvedValue(undefined),
  }),
}));

vi.mock("@/lib/api/proxy", () => ({
  proxyApi: {
    getAppMode: vi.fn().mockResolvedValue({ mode: "direct" }),
  },
}));

vi.mock("@/lib/query", () => ({
  useProvidersQuery: () => ({ data: { providers: {} } }),
}));

const updateGlobalProxyMutateAsync = vi.fn();
const setClientHostMutateAsync = vi.fn();
const updateAppProxyMutateAsync = vi.fn();

let mockProxyStatus = {
  running: false,
  uptime_seconds: 0,
  total_requests: 0,
  success_rate: 100,
  active_connections: 0,
};

const mockGlobalConfig = {
  proxyEnabled: false,
  listenAddress: "127.0.0.1",
  listenPort: 15721,
  enableLogging: true,
};

const mockAppProxyConfig = {
  appType: "claude",
  enabled: true,
  autoFailoverEnabled: false,
  maxRetries: 3,
  streamingFirstByteTimeout: 60,
  streamingIdleTimeout: 120,
  nonStreamingTimeout: 600,
  circuitFailureThreshold: 5,
  circuitSuccessThreshold: 2,
  circuitTimeoutSeconds: 60,
  circuitErrorRateThreshold: 0.5,
  circuitMinRequests: 10,
};

vi.mock("@/lib/query/proxy", () => ({
  useProxyStatusQuery: () => ({ data: mockProxyStatus }),
  useGlobalProxyConfig: () => ({ data: mockGlobalConfig }),
  useUpdateGlobalProxyConfig: () => ({
    mutateAsync: updateGlobalProxyMutateAsync,
    isPending: false,
  }),
  useProxyClientHost: () => ({ data: "" }),
  useSetProxyClientHost: () => ({
    mutateAsync: setClientHostMutateAsync,
    isPending: false,
  }),
  useAppProxyConfig: () => ({
    data: mockAppProxyConfig,
    isLoading: false,
    error: null,
  }),
  useUpdateAppProxyConfig: () => ({
    mutateAsync: updateAppProxyMutateAsync,
    isPending: false,
  }),
}));

vi.mock("@/hooks/useProxyStatus", () => ({
  useProxyStatus: () => ({
    startProxyServer: vi.fn(),
    stopProxyServer: vi.fn(),
    stopWithRestore: vi.fn(),
    isPending: false,
  }),
}));

describe("Settings UX polish", () => {
  beforeEach(() => {
    localStorage.clear();
    getRectifierConfigMock.mockReset().mockResolvedValue({
      enabled: true,
      requestThinkingSignature: true,
      requestThinkingBudget: true,
      requestMediaFallback: true,
      requestMediaHeuristic: true,
    });
    getOptimizerConfigMock.mockReset().mockResolvedValue({
      enabled: false,
      thinkingOptimizer: true,
      cacheInjection: true,
    });
    getPrivacyFilterConfigMock.mockReset().mockResolvedValue({
      enabled: false,
      filterToolResults: false,
    });
    updateGlobalProxyMutateAsync.mockReset().mockResolvedValue(undefined);
    setClientHostMutateAsync.mockReset().mockResolvedValue(undefined);
    updateAppProxyMutateAsync.mockReset().mockResolvedValue(undefined);
    mockProxyStatus = {
      running: false,
      uptime_seconds: 0,
      total_requests: 0,
      success_rate: 100,
      active_connections: 0,
    };
  });

  it("exposes accessible names for all rectifier and optimizer switches", async () => {
    render(<RectifierConfigPanel />);

    const expectedSwitchNames = [
      "settings.advanced.rectifier.enabled",
      "settings.advanced.rectifier.thinkingSignature",
      "settings.advanced.rectifier.thinkingBudget",
      "settings.advanced.rectifier.mediaFallback",
      "settings.advanced.rectifier.mediaHeuristic",
      "settings.advanced.optimizer.enabled",
      "settings.advanced.optimizer.thinkingOptimizer",
      "settings.advanced.optimizer.cacheInjection",
    ];

    for (const name of expectedSwitchNames) {
      expect(await screen.findByRole("switch", { name })).toBeInTheDocument();
    }
  });

  it("uses a semantic dismiss label on the About star prompt button", async () => {
    render(<AboutSection isPortable={false} />);

    const dismissButton = await screen.findByRole("button", {
      name: "settings.dismissStarPrompt",
    });
    expect(
      screen.queryByRole("button", { name: "common.close" }),
    ).not.toBeInTheDocument();

    fireEvent.click(dismissButton);

    await waitFor(() =>
      expect(screen.queryByText("settings.starPrompt")).not.toBeInTheDocument(),
    );
  });

  it("unifies save controls and hosts privacy filter inside RoutingSection", async () => {
    mockProxyStatus = { ...mockProxyStatus, running: true };
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <RoutingSection onOpenApp={vi.fn()} />
      </QueryClientProvider>,
    );

    // 隐私过滤器随路由转发逻辑移入本地路由页
    expect(
      await screen.findByRole("switch", {
        name: "settings.advanced.privacyFilter.enabled",
      }),
    ).toBeInTheDocument();

    // 干净状态下没有分散的局部保存按钮，也没有吸底未保存栏
    expect(
      screen.queryByRole("button", { name: "common.save" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "routingSettings.saveAndRestart" }),
    ).not.toBeInTheDocument();

    // 修改连接地址后出现统一保存栏；点击「放弃」恢复原值并收起保存栏
    const clientHostInput = screen.getByRole("textbox", {
      name: "routingSettings.clientHost",
    });
    fireEvent.change(clientHostInput, { target: { value: "172.20.0.1" } });
    expect(
      screen.getByRole("region", { name: "settings.unsavedBar.message" }),
    ).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "settings.unsavedBar.discard" }),
    );
    expect(clientHostInput).toHaveValue("");
    expect(
      screen.queryByRole("region", { name: "settings.unsavedBar.message" }),
    ).not.toBeInTheDocument();

    // 运行中修改监听地址并修改超时参数，只提交脏区块
    const addressInput = screen.getByRole("textbox", {
      name: /routingSettings\.address/,
    });
    fireEvent.change(addressInput, { target: { value: "0.0.0.0" } });
    fireEvent.change(screen.getByLabelText("proxy.autoFailover.maxRetries"), {
      target: { value: "5" },
    });

    expect(
      screen.getByRole("region", {
        name: "settings.unsavedBar.routingRestartMessage",
      }),
    ).toBeInTheDocument();

    fireEvent.click(
      screen.getByRole("button", { name: "routingSettings.saveAndRestart" }),
    );

    await waitFor(() =>
      expect(updateGlobalProxyMutateAsync).toHaveBeenCalledWith({
        ...mockGlobalConfig,
        listenAddress: "0.0.0.0",
        listenPort: 15721,
      }),
    );
    expect(updateAppProxyMutateAsync).toHaveBeenCalledWith(
      expect.objectContaining({
        appType: "claude",
        maxRetries: 5,
      }),
    );
    expect(setClientHostMutateAsync).not.toHaveBeenCalled();
  });
});
