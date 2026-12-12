import { QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ComponentProps } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import {
  UsageDashboard,
  resetUsageSyncClockForTests,
} from "@/components/usage/UsageDashboard";
import { APP_IDS } from "@/config/appSpecs";
import { writeInstalledAppsCache } from "@/hooks/useAppDisplayOrder";
import type { AppId } from "@/lib/api/types";
import type { VisibleApps } from "@/types";
import { KNOWN_APP_TYPES, type UsageRangeSelection } from "@/types/usage";
import { setSettings } from "../msw/state";
import { createTestQueryClient } from "../utils/testQueryClient";
import { waitForOverlayTransition } from "../utils/overlayTransition";

const useProviderStatsMock = vi.hoisted(() => vi.fn());
const useModelStatsMock = vi.hoisted(() => vi.fn());
const useSummaryByAppMock = vi.hoisted(() => vi.fn());
const usageHeroMock = vi.hoisted(() => vi.fn());
const requestLogTableMock = vi.hoisted(() => vi.fn());
const detailPanelMock = vi.hoisted(() => vi.fn());
const usageApiMock = vi.hoisted(() => ({
  getUsageSummary: vi.fn(),
  syncSessionUsage: vi.fn(),
  getSessionUsageLastSync: vi.fn(),
  rebuildCodexUsage: vi.fn(),
  getUsageProjects: vi.fn(),
  getProjectStats: vi.fn(),
  getUsageDataQuality: vi.fn(),
  getRequestLogs: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: unknown) => {
      if (typeof options === "string") return options;
      if (options && typeof options === "object") {
        const values = Object.entries(options as Record<string, unknown>)
          .filter(([name]) => name !== "defaultValue")
          .map(([, value]) => String(value));
        return values.length ? `${key}:${values.join(",")}` : key;
      }
      return key;
    },
    i18n: {
      resolvedLanguage: "en",
      language: "en",
    },
  }),
}));

vi.mock("sonner", () => ({
  toast: { success: vi.fn(), warning: vi.fn(), error: vi.fn() },
}));

vi.mock("@/hooks/useUsageEventBridge", () => ({
  useUsageEventBridge: () => {},
}));

vi.mock("@/lib/api/usage", () => ({ usageApi: usageApiMock }));

vi.mock("@/lib/query/usage", async () => {
  const actual =
    await vi.importActual<typeof import("@/lib/query/usage")>(
      "@/lib/query/usage",
    );
  return {
    ...actual,
    useProviderStats: (...args: unknown[]) => useProviderStatsMock(...args),
    useModelStats: (...args: unknown[]) => useModelStatsMock(...args),
    useUsageSummaryByApp: (...args: unknown[]) => useSummaryByAppMock(...args),
  };
});

vi.mock("@/components/usage/UsageHero", () => ({
  UsageHero: (props: unknown) => {
    usageHeroMock(props);
    return <div data-testid="usage-hero" />;
  },
}));

vi.mock("@/components/usage/UsageTrendChart", () => ({
  UsageTrendChart: () => <div data-testid="usage-trend" />,
}));

vi.mock("@/components/usage/UsageHeatmap", () => ({
  UsageHeatmap: () => <div data-testid="usage-heatmap" />,
}));

vi.mock("@/components/usage/RequestLogTable", () => ({
  RequestLogTable: (props: { onOpenDetail?: (id: string) => void }) => {
    requestLogTableMock(props);
    return (
      <button type="button" onClick={() => props.onOpenDetail?.("req-1")}>
        open-row
      </button>
    );
  },
}));

vi.mock("@/components/usage/RequestDetailPanel", () => ({
  RequestDetailPanel: (props: { requestId: string | null }) => {
    detailPanelMock(props);
    return props.requestId ? (
      <div data-testid="request-detail">{props.requestId}</div>
    ) : null;
  },
}));

vi.mock("@/components/usage/ProviderStatsTable", () => ({
  ProviderStatsTable: () => <div data-testid="provider-stats-table" />,
}));

vi.mock("@/components/usage/ModelStatsTable", () => ({
  ModelStatsTable: () => <div data-testid="model-stats-table" />,
}));

vi.mock("@/components/usage/PricingConfigPanel", () => ({
  PricingConfigPanel: () => <div data-testid="pricing-config-panel" />,
}));

vi.mock("@/components/usage/UsageDateRangePicker", () => ({
  UsageDateRangePicker: ({
    triggerLabel,
    onApply,
  }: {
    triggerLabel: string;
    onApply: (selection: UsageRangeSelection) => void;
  }) => (
    <>
      <button type="button">{triggerLabel}</button>
      <button type="button" onClick={() => onApply({ preset: "all" })}>
        pick-all
      </button>
      <button
        type="button"
        onClick={() =>
          onApply({
            preset: "custom",
            customStartDate: 1_700_000_000,
            customEndDate: 1_700_086_400,
          })
        }
      >
        pick-custom
      </button>
    </>
  ),
}));

vi.mock("@/lib/query/proxy", () => ({
  useGlobalProxyConfig: () => ({
    data: { enableLogging: true },
    isLoading: false,
  }),
}));

const renderDashboard = (props: ComponentProps<typeof UsageDashboard> = {}) => {
  const queryClient = createTestQueryClient();
  return {
    ...render(
      <QueryClientProvider client={queryClient}>
        <UsageDashboard {...props} />
      </QueryClientProvider>,
    ),
    queryClient,
  };
};

const openSettings = async (user: ReturnType<typeof userEvent.setup>) => {
  await user.click(
    screen.getByRole("button", { name: "usage.settings.title" }),
  );
};

const pickInterval = async (
  user: ReturnType<typeof userEvent.setup>,
  label: string,
) => {
  // jsdom 没有 scrollIntoView，下拉打开时会调
  Element.prototype.scrollIntoView = vi.fn();
  await user.click(
    await screen.findByRole("combobox", { name: "usage.refreshInterval" }),
  );
  await user.click(await screen.findByRole("option", { name: label }));
};

// 页头同步按钮：文字是上次同步的时间（没同步过时是「立即同步」）
const syncButton = () =>
  screen.getByRole("button", { name: /^usage\.(syncStatus|sessionSync)\./ });

describe("UsageDashboard", () => {
  beforeEach(() => {
    resetUsageSyncClockForTests();
    useProviderStatsMock.mockReset();
    useModelStatsMock.mockReset();
    useSummaryByAppMock.mockReset();
    usageHeroMock.mockReset();
    requestLogTableMock.mockReset();
    detailPanelMock.mockReset();
    useProviderStatsMock.mockReturnValue({
      data: [
        {
          providerId: "p1",
          appType: "claude",
          providerName: "DeepSeek",
          requestCount: 12,
          totalTokens: 100,
          totalCost: "1",
          successRate: 100,
          avgLatencyMs: 0,
        },
      ],
    });
    useModelStatsMock.mockReturnValue({ data: [] });
    useSummaryByAppMock.mockReturnValue({ data: [] });
    usageApiMock.getUsageSummary.mockResolvedValue({ totalRequests: 5 });
    usageApiMock.getUsageProjects.mockReset().mockResolvedValue([]);
    usageApiMock.getProjectStats.mockReset().mockResolvedValue([]);
    usageApiMock.getUsageDataQuality.mockReset().mockResolvedValue({
      unknownProviderRequests: 0,
      unknownProjectRequests: 0,
    });
    usageApiMock.getRequestLogs
      .mockReset()
      .mockResolvedValue({ total: 5, data: [] });
    usageApiMock.getSessionUsageLastSync.mockReset().mockResolvedValue(null);
    usageApiMock.syncSessionUsage.mockResolvedValue({
      imported: 2,
      skipped: 0,
      filesScanned: 3,
      suspectedDuplicates: 0,
      deferredFiles: 0,
      errors: [],
    });
  });

  it("swaps the trend chart for the heatmap on the all-time range", async () => {
    const user = userEvent.setup();
    renderDashboard();

    expect(await screen.findByTestId("usage-trend")).toBeInTheDocument();
    expect(screen.queryByTestId("usage-heatmap")).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "pick-all" }));

    expect(await screen.findByTestId("usage-heatmap")).toBeInTheDocument();
    expect(screen.queryByTestId("usage-trend")).not.toBeInTheDocument();
    expect(usageHeroMock).toHaveBeenLastCalledWith(
      expect.objectContaining({ range: { preset: "all" } }),
    );
  });

  it("reopens on the last tab and preset range, but not on a custom range", async () => {
    const user = userEvent.setup();
    const first = renderDashboard();

    await user.click(screen.getByRole("button", { name: "pick-all" }));
    await user.click(screen.getByRole("tab", { name: /^usage\.tabs\.models/ }));
    first.unmount();

    const second = renderDashboard();
    expect(await screen.findByTestId("usage-heatmap")).toBeInTheDocument();
    expect(
      screen.getByRole("tab", { name: /^usage\.tabs\.models/ }),
    ).toHaveAttribute("aria-selected", "true");

    // 自定义范围不记：下次还是上一个预设
    await user.click(screen.getByRole("button", { name: "pick-custom" }));
    expect(usageHeroMock).toHaveBeenLastCalledWith(
      expect.objectContaining({
        range: expect.objectContaining({ preset: "custom" }),
      }),
    );
    second.unmount();

    renderDashboard();
    expect(usageHeroMock).toHaveBeenLastCalledWith(
      expect.objectContaining({ range: { preset: "all" } }),
    );
  });

  it("ignores a remembered tab or range it does not recognise", () => {
    // 「设置」页签已经并进用量设置抽屉
    localStorage.setItem("cc-switch.usage.tab", "settings");
    localStorage.setItem("cc-switch.usage.rangePreset", "custom");
    renderDashboard();

    expect(
      screen.getByRole("tab", { name: /^usage\.requestLogs/ }),
    ).toHaveAttribute("aria-selected", "true");
    expect(usageHeroMock).toHaveBeenLastCalledWith(
      expect.objectContaining({ range: { preset: "today" } }),
    );
  });

  it("shows the saved refresh interval in the settings drawer", async () => {
    const user = userEvent.setup();
    renderDashboard({ refreshIntervalMs: 5000 });

    await openSettings(user);
    expect(
      await screen.findByRole("combobox", { name: "usage.refreshInterval" }),
    ).toHaveTextContent("usage.refreshMenu.label:5");
  });

  it("treats a legacy 'off' interval as the 60 second default", async () => {
    const user = userEvent.setup();
    renderDashboard({ refreshIntervalMs: 0 });

    await openSettings(user);
    expect(
      await screen.findByRole("combobox", { name: "usage.refreshInterval" }),
    ).toHaveTextContent("usage.refreshMenu.label:60");
  });

  it("defaults to today", () => {
    renderDashboard();

    expect(usageHeroMock).toHaveBeenLastCalledWith(
      expect.objectContaining({ metric: "tokens" }),
    );
    expect(
      screen.getByRole("button", { name: "usage.presetToday" }),
    ).toBeInTheDocument();
    expect(usageHeroMock).toHaveBeenLastCalledWith(
      expect.objectContaining({ range: { preset: "today" } }),
    );
  });

  it("filters usage queries to an app from its icon chip", async () => {
    const user = userEvent.setup();
    renderDashboard();

    await user.click(screen.getByRole("button", { name: "Pi" }));

    await waitFor(() =>
      expect(useProviderStatsMock).toHaveBeenLastCalledWith(
        expect.anything(),
        { appType: "pi" },
        expect.anything(),
      ),
    );
    expect(useModelStatsMock).toHaveBeenLastCalledWith(
      expect.anything(),
      { appType: "pi", providerName: undefined },
      expect.anything(),
    );
    expect(usageHeroMock).toHaveBeenLastCalledWith(
      expect.objectContaining({ appType: "pi" }),
    );
    // 芯片只有图标，名字由 aria-label 提供
    expect(
      screen.getByRole("button", { name: "Pi", pressed: true }),
    ).toBeInTheDocument();
  });

  it("filters to Oh My Pi separately from Pi", async () => {
    const user = userEvent.setup();
    renderDashboard();

    // Two products, two filters: the chip must query appType "omp" and must
    // not be confused with Pi's.
    await user.click(screen.getByRole("button", { name: "Oh My Pi" }));

    await waitFor(() =>
      expect(useProviderStatsMock).toHaveBeenLastCalledWith(
        expect.anything(),
        { appType: "omp" },
        expect.anything(),
      ),
    );
    expect(usageHeroMock).toHaveBeenLastCalledWith(
      expect.objectContaining({ appType: "omp" }),
    );
    expect(screen.getByRole("button", { name: "Pi" })).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Oh My Pi", pressed: true }),
    ).toBeInTheDocument();
  });

  it("starts with the app filter passed in from an app page", () => {
    renderDashboard({ initialAppType: "codex" });

    expect(
      screen.getByRole("button", { name: /Codex/, pressed: true }),
    ).toBeInTheDocument();
    expect(usageHeroMock).toHaveBeenLastCalledWith(
      expect.objectContaining({ appType: "codex" }),
    );
  });

  it("lists only the apps shown on the Apps page, keeping the selected one", async () => {
    setSettings({
      visibleApps: {
        claude: false,
        "claude-desktop": true,
        codex: true,
        gemini: false,
        grokbuild: false,
        opencode: false,
        openclaw: true,
        hermes: true,
        pi: false,
        mcode: false,
        kimi: false,
        dsh: false,
        agy: false,
        omp: false,
        copilot: false,
        workbuddy: false,
        codebuddy: false,
        zcode: false,
        qoder: false,
      },
    });
    renderDashboard({ initialAppType: "gemini" });

    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "Pi" }),
      ).not.toBeInTheDocument(),
    );
    // Claude Desktop 显示时 Claude Code 的用量也列；选中的 Gemini 虽被隐藏也留着
    expect(
      screen.getByRole("button", { name: "Claude Code" }),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Codex/ })).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: /Gemini/, pressed: true }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /Grok/ }),
    ).not.toBeInTheDocument();
  });

  const onlyVisibleApps = (...shown: AppId[]): VisibleApps =>
    Object.fromEntries(
      APP_IDS.map((id) => [id, shown.includes(id)]),
    ) as VisibleApps;

  const appFilterNames = () => {
    const group = screen.getByRole("group", { name: "usage.appFilter.label" });
    return within(group)
      .getAllByRole("button")
      .slice(1)
      .map((button) => button.getAttribute("aria-label"));
  };

  it("orders app filter chips in the default sidebar order before appOrder is customized", async () => {
    setSettings({
      visibleApps: onlyVisibleApps(
        "claude",
        "codex",
        "grokbuild",
        "opencode",
        "agy",
        "omp",
        "workbuddy",
        "codebuddy",
      ),
    });
    renderDashboard();

    const expectedAll = APP_IDS.filter((id) =>
      (KNOWN_APP_TYPES as readonly string[]).includes(id),
    ).map((id) => APP_DISPLAY_NAME[id]);
    expect(appFilterNames()).toEqual(expectedAll);

    await waitFor(() =>
      expect(appFilterNames()).toEqual([
        "Claude Code",
        "Codex",
        "Grok Build",
        "OpenCode",
        "Antigravity",
        "Oh My Pi",
        "WorkBuddy",
        "CodeBuddy CLI",
      ]),
    );
  });

  it("follows the app order dragged on the Apps page", async () => {
    const moved = new Set(["agy", "workbuddy", "codebuddy", "claude"]);
    setSettings({
      visibleApps: onlyVisibleApps(
        "claude",
        "codex",
        "grokbuild",
        "opencode",
        "agy",
        "omp",
        "workbuddy",
        "codebuddy",
      ),
      appOrder: [
        "future-app",
        "agy",
        "workbuddy",
        "codebuddy",
        ...APP_IDS.filter((app) => !moved.has(app)),
        "claude",
      ],
    });
    renderDashboard();

    // Claude Desktop 已隐藏时，Claude Code 跟着自己被拖到的末尾位置走，不被隐藏的 Claude Desktop 钉在前面
    await waitFor(() =>
      expect(appFilterNames()).toEqual([
        "Antigravity",
        "WorkBuddy",
        "CodeBuddy CLI",
        "Codex",
        "Grok Build",
        "OpenCode",
        "Oh My Pi",
        "Claude Code",
      ]),
    );
  });

  it("places the folded Claude chip at the visible Claude Desktop position when Claude Code is hidden", async () => {
    setSettings({
      visibleApps: onlyVisibleApps("claude-desktop", "codex", "agy"),
      appOrder: [
        "claude",
        "codex",
        "agy",
        "claude-desktop",
        ...APP_IDS.filter(
          (app) => !["claude", "codex", "agy", "claude-desktop"].includes(app),
        ),
      ],
    });
    renderDashboard();

    await waitFor(() =>
      expect(appFilterNames()).toEqual(["Codex", "Antigravity", "Claude Code"]),
    );
  });

  it("places the folded Claude chip at the earlier visible Claude entry when both are shown", async () => {
    setSettings({
      visibleApps: onlyVisibleApps("claude", "claude-desktop", "codex", "agy"),
      appOrder: [
        "codex",
        "claude-desktop",
        "agy",
        "claude",
        ...APP_IDS.filter(
          (app) => !["codex", "claude-desktop", "agy", "claude"].includes(app),
        ),
      ],
    });
    renderDashboard();

    await waitFor(() =>
      expect(appFilterNames()).toEqual(["Codex", "Claude Code", "Antigravity"]),
    );
  });

  it("keeps a hidden folded Claude selection at its earliest configured Claude position", async () => {
    setSettings({
      visibleApps: onlyVisibleApps("codex", "agy"),
      appOrder: [
        "codex",
        "claude-desktop",
        "agy",
        "claude",
        ...APP_IDS.filter(
          (app) => !["codex", "claude-desktop", "agy", "claude"].includes(app),
        ),
      ],
    });
    renderDashboard({ initialAppType: "claude" });

    await waitFor(() =>
      expect(appFilterNames()).toEqual(["Codex", "Claude Code", "Antigravity"]),
    );
    expect(
      screen.getByRole("button", { name: "Claude Code", pressed: true }),
    ).toBeInTheDocument();
  });

  it("renders only the All chip when no usage apps are visible", async () => {
    setSettings({
      visibleApps: onlyVisibleApps("openclaw", "hermes"),
    });
    renderDashboard();

    await waitFor(() => expect(appFilterNames()).toEqual([]));
    expect(
      screen.getByRole("button", {
        name: "usage.appFilter.all",
        pressed: true,
      }),
    ).toBeInTheDocument();
  });

  it("re-measures the sliding indicator when appOrder moves the active chip", async () => {
    const offsetLeftSpy = vi
      .spyOn(HTMLElement.prototype, "offsetLeft", "get")
      .mockImplementation(function (this: HTMLElement) {
        if (this.tagName !== "BUTTON" || !this.parentElement) return 0;
        const buttons = Array.from(
          this.parentElement.querySelectorAll("button"),
        );
        const index = buttons.indexOf(this as HTMLButtonElement);
        return index >= 0 ? index * 32 : 0;
      });
    try {
      setSettings({
        appOrder: ["agy", ...APP_IDS.filter((app) => app !== "agy")],
      });
      const { queryClient } = renderDashboard({ initialAppType: "agy" });

      const group = screen.getByRole("group", {
        name: "usage.appFilter.label",
      });
      const thumb = () => group.querySelector("span[aria-hidden='true']");
      const defaultAgyLeft = (KNOWN_APP_TYPES.indexOf("agy") + 1) * 32;
      // settings 未回来前 agy 处于默认顺序位置；
      // settings 回来后 agy 移到紧跟「全部」的第 1 个（1 * 32 = 32px），滑块需同步更新
      expect(thumb()).toHaveStyle({ left: `${defaultAgyLeft}px` });
      await waitFor(() => {
        expect(appFilterNames()[0]).toBe("Antigravity");
        expect(thumb()).toHaveStyle({ left: "32px" });
      });

      // 挂载后 appOrder 再次变化（如设置刷新），滑块也要跟着重算到第 2 个（2 * 32 = 64px）
      setSettings({
        appOrder: [
          "codex",
          "agy",
          ...APP_IDS.filter((app) => app !== "codex" && app !== "agy"),
        ],
      });
      await act(() =>
        queryClient.invalidateQueries({ queryKey: ["settings"] }),
      );
      await waitFor(() => {
        expect(appFilterNames().slice(0, 2)).toEqual(["Codex", "Antigravity"]);
        expect(thumb()).toHaveStyle({ left: "64px" });
      });
    } finally {
      offsetLeftSpy.mockRestore();
    }
  });

  const installedAppsMap = (...installed: AppId[]): Record<AppId, boolean> =>
    Object.fromEntries(
      APP_IDS.map((id) => [id, installed.includes(id)]),
    ) as Record<AppId, boolean>;

  it("orders installed visible apps before uninstalled ones, preserving appOrder within each group", async () => {
    writeInstalledAppsCache(installedAppsMap("pi", "codex"));
    setSettings({
      visibleApps: onlyVisibleApps("claude", "codex", "agy", "pi"),
      appOrder: [
        "agy",
        "pi",
        "claude",
        "codex",
        ...APP_IDS.filter(
          (app) => !["agy", "pi", "claude", "codex"].includes(app),
        ),
      ],
    });
    renderDashboard();

    await waitFor(() =>
      expect(appFilterNames()).toEqual([
        "Pi",
        "Codex",
        "Antigravity",
        "Claude Code",
      ]),
    );
  });

  it("places the folded Claude chip in the installed group when only Claude Desktop is visible and installed", async () => {
    writeInstalledAppsCache(installedAppsMap("claude-desktop"));
    setSettings({
      visibleApps: onlyVisibleApps("claude-desktop", "codex", "agy"),
      appOrder: [
        "codex",
        "agy",
        "claude-desktop",
        "claude",
        ...APP_IDS.filter(
          (app) => !["codex", "agy", "claude-desktop", "claude"].includes(app),
        ),
      ],
    });
    renderDashboard();

    // Claude Code 本身未安装且隐藏，但 Claude Desktop 已安装且显示：
    // 折叠后的 Claude 芯片应跟侧栏一致排到已安装组（在未安装的 Codex / Antigravity 前面）
    await waitFor(() =>
      expect(appFilterNames()).toEqual(["Claude Code", "Codex", "Antigravity"]),
    );
  });

  it("places the folded Claude chip at the installed entry when both Claude apps are visible", async () => {
    writeInstalledAppsCache(installedAppsMap("claude-desktop", "codex"));
    setSettings({
      visibleApps: onlyVisibleApps("claude", "claude-desktop", "codex", "agy"),
      appOrder: [
        "agy",
        "claude",
        "codex",
        "claude-desktop",
        ...APP_IDS.filter(
          (app) => !["agy", "claude", "codex", "claude-desktop"].includes(app),
        ),
      ],
    });
    renderDashboard();

    // 已安装组内 Codex 在 Claude Desktop 前面；未安装的 Claude Code 和 Antigravity 排在后面
    await waitFor(() =>
      expect(appFilterNames()).toEqual(["Codex", "Claude Code", "Antigravity"]),
    );
  });

  it("places a hidden folded Claude selection in the installed group when Claude Desktop is installed", async () => {
    writeInstalledAppsCache(installedAppsMap("claude-desktop"));
    setSettings({
      visibleApps: onlyVisibleApps("codex", "agy"),
      appOrder: [
        "codex",
        "agy",
        "claude-desktop",
        "claude",
        ...APP_IDS.filter(
          (app) => !["codex", "agy", "claude-desktop", "claude"].includes(app),
        ),
      ],
    });
    renderDashboard({ initialAppType: "claude" });

    await waitFor(() =>
      expect(appFilterNames()).toEqual(["Claude Code", "Codex", "Antigravity"]),
    );
    expect(
      screen.getByRole("button", { name: "Claude Code", pressed: true }),
    ).toBeInTheDocument();
  });

  it("reactively reorders chips and re-measures the sliding indicator when installed apps cache updates", async () => {
    const offsetLeftSpy = vi
      .spyOn(HTMLElement.prototype, "offsetLeft", "get")
      .mockImplementation(function (this: HTMLElement) {
        if (this.tagName !== "BUTTON" || !this.parentElement) return 0;
        const buttons = Array.from(
          this.parentElement.querySelectorAll("button"),
        );
        const index = buttons.indexOf(this as HTMLButtonElement);
        return index >= 0 ? index * 32 : 0;
      });
    try {
      setSettings({
        visibleApps: onlyVisibleApps("claude", "codex", "pi"),
        appOrder: [
          "claude",
          "codex",
          "pi",
          ...APP_IDS.filter((app) => !["claude", "codex", "pi"].includes(app)),
        ],
      });
      renderDashboard({ initialAppType: "pi" });

      const group = screen.getByRole("group", {
        name: "usage.appFilter.label",
      });
      const thumb = () => group.querySelector("span[aria-hidden='true']");
      await waitFor(() => {
        expect(appFilterNames()).toEqual(["Claude Code", "Codex", "Pi"]);
        expect(thumb()).toHaveStyle({ left: "96px" });
      });

      act(() => {
        writeInstalledAppsCache(installedAppsMap("pi"));
      });

      await waitFor(() => {
        expect(appFilterNames()).toEqual(["Pi", "Claude Code", "Codex"]);
        expect(thumb()).toHaveStyle({ left: "32px" });
      });
    } finally {
      offsetLeftSpy.mockRestore();
    }
  });

  it("applies the cached installed-first order before settings finish loading, then refines with appOrder", async () => {
    writeInstalledAppsCache(installedAppsMap("pi", "codex"));
    setSettings({
      visibleApps: onlyVisibleApps("claude", "codex", "pi"),
      appOrder: [
        "pi",
        "codex",
        "claude",
        ...APP_IDS.filter((app) => !["pi", "codex", "claude"].includes(app)),
      ],
    });
    renderDashboard();

    // settings 还没回来时，已先按缓存把已安装应用（Codex、Pi）排在默认顺序最前面
    const expectedCachedBeforeSettings = [
      "Codex",
      "Pi",
      ...APP_IDS.filter(
        (id) =>
          (KNOWN_APP_TYPES as readonly string[]).includes(id) &&
          id !== "codex" &&
          id !== "pi",
      ).map((id) => APP_DISPLAY_NAME[id]),
    ];
    expect(appFilterNames()).toEqual(expectedCachedBeforeSettings);

    // settings 回来后，在已安装组内切到自定义 appOrder（Pi 在 Codex 前）并过滤隐藏项
    await waitFor(() =>
      expect(appFilterNames()).toEqual(["Pi", "Codex", "Claude Code"]),
    );
  });

  const scopeTrigger = () =>
    screen.getByRole("button", {
      name: /^(usage\.providerFilter\.label|DeepSeek) \/ /,
    });

  it("filters by provider and lists request counts", async () => {
    const user = userEvent.setup();
    renderDashboard();

    await user.click(scopeTrigger());
    const item = await screen.findByRole("menuitem", { name: /DeepSeek/ });
    expect(item).toHaveTextContent("12");
    await user.click(item);

    await waitFor(() =>
      expect(usageHeroMock).toHaveBeenLastCalledWith(
        expect.objectContaining({ providerName: "DeepSeek", model: undefined }),
      ),
    );
    expect(scopeTrigger()).toHaveTextContent(
      "DeepSeek / usage.modelFilter.label",
    );
  });

  it("picks a model from the provider's submenu", async () => {
    const user = userEvent.setup();
    useModelStatsMock.mockImplementation(
      (
        _range: unknown,
        filters: { providerId?: string; providerAppType?: string },
      ) => ({
        data:
          filters.providerId === "p1" && filters.providerAppType === "claude"
            ? [{ model: "deepseek-chat", requestCount: 7 }]
            : [],
      }),
    );
    renderDashboard();

    await user.click(scopeTrigger());
    const provider = await screen.findByRole("menuitem", { name: /DeepSeek/ });
    provider.focus();
    await user.keyboard("{ArrowRight}");
    await user.click(
      await screen.findByRole("menuitem", { name: /deepseek-chat/ }),
    );

    await waitFor(() =>
      expect(usageHeroMock).toHaveBeenLastCalledWith(
        expect.objectContaining({
          providerName: "DeepSeek",
          model: "deepseek-chat",
        }),
      ),
    );
    expect(scopeTrigger()).toHaveTextContent("DeepSeek / deepseek-chat");
  });

  it("links app and multiple projects through provider and model candidates", async () => {
    const user = userEvent.setup();
    const projects = ["alpha", "beta"].map((name) => ({
      projectKey: `synthetic-${name}`,
      projectName: `Synthetic Project ${name}`,
      projectPath: `synthetic-path/${name}`,
      requestCount: 17,
    }));
    usageApiMock.getUsageProjects.mockImplementation((...args: unknown[]) =>
      Promise.resolve(args[4] ? [] : projects),
    );
    useProviderStatsMock.mockReturnValue({
      data: [
        {
          providerId: "synthetic-provider-id",
          appType: "codex",
          providerName: "Synthetic Provider",
          requestCount: 12,
        },
      ],
    });
    useModelStatsMock.mockImplementation(
      (
        _range: unknown,
        filters: {
          providerId?: string;
          providerAppType?: string;
          projectKeys?: string[];
        },
      ) => ({
        data:
          filters.providerId === "synthetic-provider-id" &&
          filters.providerAppType === "codex" &&
          filters.projectKeys?.length === 2
            ? [{ model: "synthetic-model", requestCount: 5 }]
            : [],
      }),
    );
    renderDashboard();
    await user.click(screen.getByRole("button", { name: "Codex" }));
    await user.click(
      screen.getByRole("button", { name: "usage.projectFilter.label" }),
    );
    await user.click(
      await screen.findByRole("menuitemcheckbox", {
        name: /Synthetic Project alpha/,
      }),
    );
    await user.click(
      screen.getByRole("menuitemcheckbox", {
        name: /Synthetic Project beta/,
      }),
    );
    await user.keyboard("{Escape}");
    expect(
      screen.getByRole("button", { name: "usage.projectFilter.selected:2" }),
    ).toBeInTheDocument();
    await user.click(scopeTrigger());
    await user.click(
      await screen.findByRole("menuitem", {
        name: /Synthetic Provider/,
      }),
    );
    await waitFor(() =>
      expect(usageApiMock.getUsageProjects).toHaveBeenCalledWith(
        expect.any(Number),
        expect.any(Number),
        "codex",
        "codex",
        "synthetic-provider-id",
        "Synthetic Provider",
        undefined,
      ),
    );
    await waitForOverlayTransition();
    await user.click(
      screen.getByRole("button", {
        name: "Synthetic Provider / usage.modelFilter.label",
      }),
    );
    const provider = await screen.findByRole("menuitem", {
      name: /Synthetic Provider/,
    });
    provider.focus();
    await user.keyboard("{ArrowRight}");
    expect(useModelStatsMock.mock.calls.map((call) => call[1])).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          appType: "codex",
          providerId: "synthetic-provider-id",
          providerAppType: "codex",
          projectKeys: expect.arrayContaining([
            "synthetic-alpha",
            "synthetic-beta",
          ]),
        }),
      ]),
    );
    await user.keyboard("{Escape}");
    await waitFor(() =>
      expect(usageHeroMock).toHaveBeenLastCalledWith(
        expect.objectContaining({
          providerId: "synthetic-provider-id",
          providerAppType: "codex",
          projectKeys: expect.arrayContaining([
            "synthetic-alpha",
            "synthetic-beta",
          ]),
          model: undefined,
        }),
      ),
    );
    expect(requestLogTableMock).toHaveBeenLastCalledWith(
      expect.objectContaining({
        providerId: "synthetic-provider-id",
        providerAppType: "codex",
        projectKeys: expect.arrayContaining([
          "synthetic-alpha",
          "synthetic-beta",
        ]),
        model: undefined,
      }),
    );
    await user.click(
      screen.getByRole("button", { name: "usage.projectFilter.selected:2" }),
    );
    expect(
      await screen.findByRole("menuitemcheckbox", {
        name: "Synthetic Project alpha 0",
      }),
    ).toBeInTheDocument();
  });

  it("supports project unions, unknown projects, clearing, and scoped results", async () => {
    const user = userEvent.setup();
    const projects = [
      { key: "synthetic-alpha", name: "Synthetic Alpha" },
      { key: "synthetic-beta", name: "Synthetic Beta" },
      { key: "", name: "" },
    ].map(({ key, name }) => ({
      projectKey: key,
      projectName: name,
      projectPath: key ? `synthetic-path/${key}` : "",
      requestCount: 1,
      totalTokens: 100,
      totalCost: "0.1",
      freshInputTokens: 10,
      cacheCreationTokens: 0,
      cacheReadTokens: 90,
      cacheableInputTokens: 100,
      cacheHitRate: 0.9,
      appCount: 1,
      providerCount: 1,
      lastActiveAt: 1,
    }));
    usageApiMock.getUsageProjects.mockImplementation((...args: unknown[]) =>
      Promise.resolve(args[6] ? [] : projects),
    );
    usageApiMock.getProjectStats.mockImplementation((...args: unknown[]) => {
      const keys = args[7] as string[] | undefined;
      return Promise.resolve(
        projects.filter((p) => !keys?.length || keys.includes(p.projectKey)),
      );
    });
    usageApiMock.getUsageDataQuality.mockResolvedValue({
      unknownProviderRequests: 3,
      unknownProjectRequests: 2,
    });
    renderDashboard();
    await user.click(screen.getByRole("button", { name: "Codex" }));
    await user.click(
      screen.getByRole("tab", { name: /^usage\.tabs\.projects/ }),
    );
    await screen.findByRole("button", { name: "Synthetic Beta" });
    await user.click(
      screen.getByRole("button", { name: "usage.projectFilter.label" }),
    );
    await user.click(
      screen.getByRole("menuitemcheckbox", { name: /Synthetic Alpha/ }),
    );
    expect(screen.getByRole("menu")).toBeInTheDocument();
    await user.keyboard("{Escape}");
    const singleProjectButtons = screen.getAllByRole("button", {
      name: "Synthetic Alpha",
    });
    expect(singleProjectButtons).toHaveLength(2);
    await waitForOverlayTransition();
    await user.click(singleProjectButtons[0]);
    await user.click(
      screen.getByRole("menuitemcheckbox", {
        name: "usage.projectFilter.unknown 1",
      }),
    );
    await user.keyboard("{Escape}");
    expect(
      screen.getByRole("button", { name: "usage.projectFilter.selected:2" }),
    ).toBeInTheDocument();
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "Synthetic Beta" }),
      ).not.toBeInTheDocument(),
    );
    expect(
      screen.getByRole("button", {
        name: "usage.projectFilter.unknown",
      }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("tab", { name: "usage.tabs.projects 2" }),
    ).toBeInTheDocument();
    await waitFor(() =>
      expect(usageApiMock.getUsageDataQuality).toHaveBeenCalledWith(
        expect.any(Number),
        expect.any(Number),
        "codex",
        undefined,
        undefined,
        undefined,
        undefined,
        expect.arrayContaining(["synthetic-alpha", ""]),
      ),
    );
    expect(screen.getByText("usage.quality.summary:3,2")).toBeInTheDocument();

    await waitForOverlayTransition();
    await user.click(
      screen.getByRole("button", {
        name: "usage.projectFilter.selected:2",
      }),
    );
    await user.click(
      screen.getByRole("menuitem", { name: /usage.projectFilter.all/ }),
    );
    expect(
      screen.getByRole("button", { name: "usage.projectFilter.label" }),
    ).toBeInTheDocument();
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Synthetic Beta" }),
      ).toBeInTheDocument(),
    );
  });

  it("hides old data quality counts while a new project scope is pending", async () => {
    const user = userEvent.setup();
    usageApiMock.getUsageProjects.mockResolvedValue([
      {
        projectKey: "synthetic-project",
        projectName: "Synthetic Project",
        projectPath: "synthetic-path/project",
        requestCount: 1,
      },
    ]);
    let resolveScopedQuality:
      | ((value: {
          unknownProviderRequests: number;
          unknownProjectRequests: number;
        }) => void)
      | undefined;
    usageApiMock.getUsageDataQuality.mockImplementation(
      (...args: unknown[]) => {
        const projectKeys = args[7] as string[] | undefined;
        if (projectKeys?.length) {
          return new Promise((resolve) => {
            resolveScopedQuality = resolve;
          });
        }
        return Promise.resolve({
          unknownProviderRequests: 0,
          unknownProjectRequests: 6,
        });
      },
    );
    renderDashboard();
    expect(
      await screen.findByText("usage.quality.summary:0,6"),
    ).toBeInTheDocument();

    await user.click(
      screen.getByRole("button", { name: "usage.projectFilter.label" }),
    );
    await user.click(
      await screen.findByRole("menuitemcheckbox", {
        name: "Synthetic Project 1",
      }),
    );
    await user.keyboard("{Escape}");
    await waitFor(() => expect(resolveScopedQuality).toBeDefined());
    expect(
      screen.queryByText("usage.quality.summary:0,6"),
    ).not.toBeInTheDocument();

    await act(async () => {
      resolveScopedQuality?.({
        unknownProviderRequests: 2,
        unknownProjectRequests: 0,
      });
    });
    expect(
      await screen.findByText("usage.quality.summary:2,0"),
    ).toBeInTheDocument();
  });

  it("shows the project count before opening the project tab", async () => {
    renderDashboard();
    expect(
      await screen.findByRole("tab", { name: "usage.tabs.projects 0" }),
    ).toHaveAttribute("aria-selected", "false");
  });

  it("keeps tab counts visible until the new filter results arrive", async () => {
    const user = userEvent.setup();
    renderDashboard();
    await screen.findByRole("tab", { name: "usage.requestLogs 5" });
    await screen.findByRole("tab", { name: "usage.tabs.projects 0" });

    let resolveLogs!: (result: { total: number; data: never[] }) => void;
    let resolveProjects!: (result: []) => void;
    usageApiMock.getRequestLogs.mockReturnValue(
      new Promise((resolve) => {
        resolveLogs = resolve;
      }),
    );
    usageApiMock.getProjectStats.mockReturnValue(
      new Promise((resolve) => {
        resolveProjects = resolve;
      }),
    );
    useProviderStatsMock.mockReturnValue({
      ...useProviderStatsMock.mock.results.at(-1)?.value,
      isPlaceholderData: true,
    });
    useModelStatsMock.mockReturnValue({
      data: [],
      isPlaceholderData: true,
    });
    await user.click(screen.getByRole("button", { name: "pick-custom" }));
    expect(
      screen.getByRole("tab", { name: "usage.requestLogs 5" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("tab", { name: "usage.tabs.projects 0" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("tab", { name: "usage.tabs.providers 1" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("tab", { name: "usage.tabs.models 0" }),
    ).toBeInTheDocument();

    await act(async () => {
      resolveLogs({ total: 8, data: [] });
      resolveProjects([]);
    });
    expect(
      await screen.findByRole("tab", { name: "usage.requestLogs 8" }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("tab", { name: "usage.requestLogs 5" }),
    ).not.toBeInTheDocument();
  });

  it("persists refresh interval changes", async () => {
    const user = userEvent.setup();
    const onRefreshIntervalChange = vi.fn().mockResolvedValue(true);
    renderDashboard({ onRefreshIntervalChange });

    await openSettings(user);
    await pickInterval(user, "usage.refreshMenu.label:5");

    await waitFor(() =>
      expect(onRefreshIntervalChange).toHaveBeenCalledWith(5000),
    );
    expect(
      screen.getByRole("combobox", { name: "usage.refreshInterval" }),
    ).toHaveTextContent("usage.refreshMenu.label:5");
  });

  it("rolls back optimistic interval changes when persistence fails", async () => {
    const user = userEvent.setup();
    const onRefreshIntervalChange = vi.fn().mockResolvedValue(false);
    renderDashboard({ onRefreshIntervalChange });

    await openSettings(user);
    await pickInterval(user, "usage.refreshMenu.label:5");

    await waitFor(() =>
      expect(onRefreshIntervalChange).toHaveBeenCalledWith(5000),
    );
    await waitFor(() =>
      expect(
        screen.getByRole("combobox", { name: "usage.refreshInterval" }),
      ).toHaveTextContent("usage.refreshMenu.label:60"),
    );
  });

  it("syncs session logs from the header and shows when it last synced", async () => {
    const user = userEvent.setup();
    renderDashboard();

    // 还没同步过时按钮写「立即同步」
    expect(syncButton()).toHaveTextContent("usage.sessionSync.syncNow");
    // 打开页面会先自动扫一次，等它结束后再手动同步
    await waitFor(() =>
      expect(usageApiMock.syncSessionUsage).toHaveBeenCalledTimes(1),
    );
    await user.click(syncButton());

    await waitFor(() =>
      expect(usageApiMock.syncSessionUsage).toHaveBeenCalledTimes(2),
    );
    await waitFor(() =>
      expect(syncButton()).toHaveTextContent("usage.syncStatus.justNow"),
    );
  });

  it("shows when the background scan last finished", async () => {
    usageApiMock.getSessionUsageLastSync.mockResolvedValue(
      Date.now() - 5 * 60_000 - 1_000,
    );
    renderDashboard();

    await waitFor(() =>
      expect(syncButton()).toHaveTextContent("usage.syncStatus.minutesAgo:5"),
    );
  });

  it("prefers a manual sync that is newer than the last background scan", async () => {
    const user = userEvent.setup();
    usageApiMock.getSessionUsageLastSync.mockResolvedValue(
      Date.now() - 30 * 60_000,
    );
    renderDashboard();
    await waitFor(() =>
      expect(syncButton()).toHaveTextContent("usage.syncStatus.minutesAgo:30"),
    );

    await user.click(syncButton());

    await waitFor(() =>
      expect(syncButton()).toHaveTextContent("usage.syncStatus.justNow"),
    );
  });

  it("does not scan until settings load, and never once they say scanning is off", async () => {
    const client = createTestQueryClient();
    const view = render(
      <QueryClientProvider client={client}>
        <UsageDashboard settingsReady={false} />
      </QueryClientProvider>,
    );
    await act(async () => {});
    expect(usageApiMock.syncSessionUsage).not.toHaveBeenCalled();
    view.rerender(
      <QueryClientProvider client={client}>
        <UsageDashboard settingsReady sessionAutoSyncEnabled={false} />
      </QueryClientProvider>,
    );
    await act(async () => {});
    expect(usageApiMock.syncSessionUsage).not.toHaveBeenCalled();
  });

  it("keeps the sync button about sync time when scanning is off, and hides the scan interval", async () => {
    const user = userEvent.setup();
    renderDashboard({ sessionAutoSyncEnabled: false });

    // 自动扫描开没开不写在同步按钮上
    expect(syncButton()).toHaveTextContent("usage.sessionSync.syncNow");
    expect(syncButton()).not.toHaveTextContent(/usage\.syncStatus\.off/);
    await openSettings(user);
    await screen.findByRole("switch", { name: "usage.sources.scanTitle" });
    expect(
      screen.queryByRole("combobox", { name: "usage.refreshInterval" }),
    ).not.toBeInTheDocument();
    expect(usageApiMock.syncSessionUsage).not.toHaveBeenCalled();
  });

  it("opens the request detail drawer from a log row", async () => {
    const user = userEvent.setup();
    renderDashboard();

    await user.click(screen.getByRole("button", { name: "open-row" }));

    expect(await screen.findByTestId("request-detail")).toHaveTextContent(
      "req-1",
    );
  });

  it("switches tabs and filters logs by status code", async () => {
    const user = userEvent.setup();
    renderDashboard({ onUsageDisplayChange: vi.fn() });

    await user.click(
      screen.getByRole("button", {
        name: "usage.statusCode: usage.statusFilter.all",
      }),
    );
    await user.click(await screen.findByRole("menuitem", { name: "429" }));
    await waitFor(() =>
      expect(requestLogTableMock).toHaveBeenLastCalledWith(
        expect.objectContaining({ statusCode: 429 }),
      ),
    );

    // 状态筛选和「显示的列」只在请求日志页签的工具栏里
    expect(
      screen.getByRole("button", { name: "usage.display.logColumns" }),
    ).toBeInTheDocument();
    await user.click(
      screen.getByRole("tab", { name: /^usage\.tabs\.providers/ }),
    );
    expect(screen.getByTestId("provider-stats-table")).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /^usage\.statusCode/ }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("tab", { name: "usage.tabs.settings" }),
    ).not.toBeInTheDocument();
  });

  it("draws the request log with the columns picked in settings", () => {
    renderDashboard({
      usageDisplay: { currency: "CNY", requestLogColumns: { app: false } },
    });

    // 改过的列按设置走，没改过的按默认（新列默认不显示），时间列总在
    const columns = requestLogTableMock.mock.lastCall?.[0].columns;
    expect(columns).toContain("time");
    expect(columns).not.toContain("app");
    expect(columns).not.toContain("statusCode");
  });

  it("puts display settings above the pricing entry in the settings drawer", async () => {
    const user = userEvent.setup();
    renderDashboard({
      usageDisplay: { currency: "CNY" },
      onUsageDisplayChange: vi.fn(),
    });

    await openSettings(user);
    const display = await screen.findByRole("heading", {
      name: "usage.display.title",
    });
    const pricing = screen.getByRole("heading", { name: "usage.tabs.pricing" });
    expect(
      display.compareDocumentPosition(pricing) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(screen.getByRole("textbox")).toHaveValue("6.8");

    // 定价表是单独的二级页，打开时抽屉先关
    expect(
      screen.queryByTestId("pricing-config-panel"),
    ).not.toBeInTheDocument();
    await user.click(
      screen.getByRole("button", { name: "usage.settings.managePricing" }),
    );
    expect(
      await screen.findByTestId("pricing-config-panel"),
    ).toBeInTheDocument();
    // 不是模态框：新增 / 编辑定价的二级页叠在上面也要能点（模态框会把 body 设成不接指针事件）
    await waitFor(() =>
      expect(document.body.style.pointerEvents).not.toBe("none"),
    );
  });

  it("wires the tabs to the tabpanel and supports arrow / Home / End keys", async () => {
    const user = userEvent.setup();
    renderDashboard();

    const logsTab = screen.getByRole("tab", { name: /^usage\.requestLogs/ });
    expect(logsTab).toHaveAttribute("id", "usage-tab-logs");
    expect(logsTab).toHaveAttribute("aria-controls", "usage-tabpanel");
    expect(screen.getByRole("tabpanel")).toHaveAttribute(
      "aria-labelledby",
      "usage-tab-logs",
    );

    logsTab.focus();
    await user.keyboard("{ArrowRight}");
    const projectsTab = screen.getByRole("tab", {
      name: /^usage\.tabs\.projects/,
    });
    expect(projectsTab).toHaveAttribute("aria-selected", "true");
    expect(projectsTab).toHaveFocus();
    expect(screen.getByRole("tabpanel")).toHaveAttribute(
      "aria-labelledby",
      "usage-tab-projects",
    );

    await user.keyboard("{ArrowRight}");
    const providersTab = screen.getByRole("tab", {
      name: /^usage\.tabs\.providers/,
    });
    expect(providersTab).toHaveAttribute("aria-selected", "true");
    expect(providersTab).toHaveFocus();
    expect(screen.getByRole("tabpanel")).toHaveAttribute(
      "aria-labelledby",
      "usage-tab-providers",
    );

    await user.keyboard("{End}");
    expect(
      screen.getByRole("tab", { name: /^usage\.tabs\.models/ }),
    ).toHaveFocus();
    await user.keyboard("{ArrowRight}");
    expect(logsTab).toHaveAttribute("aria-selected", "true");
    await user.keyboard("{ArrowLeft}");
    expect(
      screen.getByRole("tab", { name: /^usage\.tabs\.models/ }),
    ).toHaveAttribute("aria-selected", "true");
    await user.keyboard("{Home}");
    expect(logsTab).toHaveFocus();
  });

  it("toggles session scanning and links to routing settings from the settings drawer", async () => {
    const user = userEvent.setup();
    const onSessionAutoSyncEnabledChange = vi.fn();
    const onOpenRoutingSettings = vi.fn();
    renderDashboard({ onSessionAutoSyncEnabledChange, onOpenRoutingSettings });

    await openSettings(user);
    await user.click(
      await screen.findByRole("switch", { name: "usage.sources.scanTitle" }),
    );
    expect(onSessionAutoSyncEnabledChange).toHaveBeenCalledWith(false);

    await user.click(
      screen.getByRole("button", { name: /usage.sources.editLogging/ }),
    );
    expect(onOpenRoutingSettings).toHaveBeenCalledTimes(1);
  });

  it("shows the empty state when there is no usage at all", async () => {
    usageApiMock.getUsageSummary.mockResolvedValue({ totalRequests: 0 });
    renderDashboard();

    expect(await screen.findByText("usage.empty.title")).toBeInTheDocument();
    expect(screen.queryByTestId("usage-hero")).not.toBeInTheDocument();
  });

  it("still lets pricing be opened from the empty state", async () => {
    usageApiMock.getUsageSummary.mockResolvedValue({ totalRequests: 0 });
    const user = userEvent.setup();
    renderDashboard();

    await screen.findByText("usage.empty.title");
    expect(
      screen.queryByTestId("pricing-config-panel"),
    ).not.toBeInTheDocument();
    await user.click(
      screen.getByRole("button", { name: "usage.empty.configurePricing" }),
    );
    expect(
      await screen.findByTestId("pricing-config-panel"),
    ).toBeInTheDocument();
    // 空库里没有可看的概览，不画全是 0 的卡
    expect(screen.queryByTestId("usage-hero")).not.toBeInTheDocument();
  });
});
