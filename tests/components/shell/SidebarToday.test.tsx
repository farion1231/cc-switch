import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { Sidebar } from "@/components/shell/Sidebar";
import type { Settings, VisibleApps } from "@/types";
import { createTestQueryClient } from "../../utils/testQueryClient";

const status = vi.hoisted(() => ({
  todayCost: 47.2,
  todayTokens: 120_400_000,
  todayRequests: 663,
  todayHitRate: 0.986,
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: { value?: string }) =>
      options?.value != null ? `${key}:${options.value}` : key,
    i18n: { resolvedLanguage: "en" },
  }),
}));

vi.mock("@/contexts/UpdateContext", () => ({
  useUpdate: () => ({ hasUpdate: false, updateInfo: null }),
}));

const useSidebarStatus = vi.hoisted(() => vi.fn());
vi.mock("@/hooks/useSidebarStatus", () => ({ useSidebarStatus }));
useSidebarStatus.mockImplementation(({ usage = true } = {}) =>
  // 和真的一样：用量统计功能关着时各项都是 0
  usage
    ? {
        appStatus: () => ({ mode: "direct", alert: false }),
        todayCost: status.todayCost,
        todayTokens: status.todayTokens,
        todayRequests: status.todayRequests,
        todayHitRate: status.todayHitRate,
        authNeedsAttention: false,
      }
    : {
        appStatus: () => ({ mode: "direct", alert: false }),
        todayCost: 0,
        todayTokens: 0,
        todayRequests: 0,
        todayHitRate: 0,
        authNeedsAttention: false,
      },
);

const renderSidebar = (settings: Partial<Settings>) => {
  const client = createTestQueryClient();
  // 不让设置查询回头去 mock 后端重取，盖掉这里给的值
  client.setQueryDefaults(["settings"], { staleTime: Infinity });
  client.setQueryData(["settings"], settings);
  render(
    <QueryClientProvider client={client}>
      <Sidebar
        activeApp="claude"
        view="usage"
        visibleApps={{} as VisibleApps}
        settingsSection="general"
        onSelectApp={vi.fn()}
        onSelectPage={vi.fn()}
        onSelectSettingsSection={vi.fn()}
        onExitSettings={vi.fn()}
      />
    </QueryClientProvider>,
  );
};

describe("sidebar Today label", () => {
  it.each([
    [undefined, "nav.today:$47.20"],
    [["tokens"], "nav.today:120M"],
    [["requests"], "nav.today:nav.todayRequests:663"],
    [["hitRate"], "nav.today:nav.todayHitRate:98.6%"],
  ])("shows %s", (items, label) => {
    status.todayCost = 47.2;
    status.todayTokens = 120_400_000;
    status.todayRequests = 663;
    renderSidebar({ usageDisplay: { sidebarTodayItems: items } });
    expect(screen.getByText(label)).toBeInTheDocument();
  });

  it("stacks only the numbers when showing two items", async () => {
    // 带上「今日」一行放不下长币种，会挤掉「用量统计」；完整说法在读屏名字和悬停里
    status.todayCost = 47.2;
    status.todayTokens = 120_400_000;
    renderSidebar({ usageDisplay: { sidebarTodayItems: ["cost", "tokens"] } });
    expect(screen.getByText("$47.20")).toBeInTheDocument();
    expect(screen.getByText("120M")).toBeInTheDocument();
    expect(
      screen.getByRole("button", {
        name: "nav.usage · nav.today:$47.20 · 120M",
      }),
    ).toBeInTheDocument();

    // 「今日」只在悬停提示里
    await userEvent.hover(screen.getByText("$47.20"));
    expect(await screen.findByRole("tooltip")).toHaveTextContent(
      "nav.usage · nav.today:$47.20 · 120M",
    );
  });

  it("shows nothing when hidden", () => {
    renderSidebar({ usageDisplay: { sidebarTodayItems: [] } });
    expect(screen.queryByText(/^nav\.today/)).not.toBeInTheDocument();
  });

  it("skips the parts that are zero", () => {
    // 没配定价时金额是 0：金额 + Token 只剩 Token，只勾金额就整个不显示
    status.todayCost = 0;
    status.todayTokens = 5_000;
    renderSidebar({ usageDisplay: { sidebarTodayItems: ["cost", "tokens"] } });
    expect(screen.getByText("nav.today:5,000")).toBeInTheDocument();
  });

  it("leaves out the hit rate before the first request of the day", () => {
    status.todayRequests = 0;
    status.todayTokens = 0;
    status.todayCost = 0;
    renderSidebar({ usageDisplay: { sidebarTodayItems: ["hitRate"] } });
    expect(screen.queryByText(/^nav\.today/)).not.toBeInTheDocument();
  });

  it("leaves out the entries of features that are turned off", () => {
    status.todayCost = 47.2;
    renderSidebar({ disabledFeatures: ["mcp", "sessions", "usage"] });
    const labels = screen
      .getAllByRole("button")
      .map((button) => button.textContent);
    expect(labels).toEqual(
      expect.arrayContaining(["nav.skills", "nav.plugins", "nav.prompts"]),
    );
    expect(screen.queryByRole("button", { name: "MCP" })).toBeNull();
    expect(screen.queryByRole("button", { name: "nav.sessions" })).toBeNull();
    expect(screen.queryByRole("button", { name: /nav\.usage/ })).toBeNull();
    // 用量统计关着：今日用量也不查
    expect(useSidebarStatus).toHaveBeenLastCalledWith({ usage: false });
    expect(screen.queryByText(/^nav\.today/)).not.toBeInTheDocument();
  });

  it("hides the cost-only label while nothing is priced", () => {
    status.todayCost = 0;
    status.todayTokens = 5_000;
    renderSidebar({});
    expect(screen.queryByText(/^nav\.today/)).not.toBeInTheDocument();
  });
});
