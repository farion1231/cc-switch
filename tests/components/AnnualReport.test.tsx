import { QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AnnualReportModal } from "@/components/usage/annual-report/AnnualReportModal";
import { isAnnualReportShortcutHidden } from "@/components/usage/annual-report/annualReportShortcut";
import {
  buildAnnualReportData,
  getPreviousYearTimestampBounds,
  getYearTimestampBounds,
  resolveDefaultYear,
  resolveSelectableYears,
} from "@/components/usage/annual-report/annualReportModel";
import type {
  DailyStats,
  ModelStats,
  ProviderStats,
  UsageSummaryByApp,
} from "@/types/usage";
import { emitTauriEvent } from "../msw/tauriMocks";
import { createTestQueryClient } from "../utils/testQueryClient";

const usageApiMock = vi.hoisted(() => ({
  getUsageFirstDate: vi.fn(),
  getUsageSummaryByApp: vi.fn(),
  getUsageTrends: vi.fn(),
  getModelStats: vi.fn(),
  getProviderStats: vi.fn(),
  getUsageHourDistribution: vi.fn(),
  getAgentActivitySummary: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: Record<string, unknown>) => {
      if (!options) return key;
      const suffix = Object.entries(options)
        .filter(([name]) => name !== "defaultValue")
        .map(([name, value]) => `${name}=${String(value)}`)
        .join(",");
      return suffix ? `${key}:${suffix}` : key;
    },
    i18n: {
      resolvedLanguage: "en",
      language: "en",
    },
  }),
}));

vi.mock("@/lib/toast", () => ({
  toast: { success: vi.fn(), error: vi.fn(), warning: vi.fn() },
}));

vi.mock("@/lib/api/usage", () => ({ usageApi: usageApiMock }));

// 海报面板有自己的测试，这里只看能不能打开和返回
vi.mock("@/components/usage/annual-report/screens/PosterPanel", () => ({
  PosterPanel: (props: { headingId: string; onBack: () => void }) => (
    <>
      <h2 id={props.headingId} tabIndex={-1}>
        poster
      </h2>
      <button type="button" onClick={props.onBack}>
        back
      </button>
    </>
  ),
}));

vi.mock("@/hooks/useMoneyFormat", () => ({
  useMoneyFormat: () => ({
    currency: "USD",
    rate: 1,
    money: (usd: unknown) => `$${Number(usd ?? 0).toFixed(2)}`,
    moneyCompact: (usd: number) => `$${usd.toFixed(2)}`,
    moneyShort: (usd: unknown) => `$${Math.round(Number(usd ?? 0))}`,
    moneyTick: (value: unknown) => `$${String(value)}`,
    usdHint: () => undefined,
  }),
}));

function makeSummaryByApp(
  appType: string,
  requests: number,
  input: number,
  output: number,
  cacheRead: number,
  cost = "100.000000",
): UsageSummaryByApp {
  const cacheable = input + cacheRead;
  return {
    appType,
    summary: {
      totalRequests: requests,
      totalCost: cost,
      totalInputTokens: input,
      totalOutputTokens: output,
      totalCacheCreationTokens: 0,
      totalCacheReadTokens: cacheRead,
      successRate: 99,
      realTotalTokens: input + output + cacheRead,
      cacheHitRate: cacheable > 0 ? cacheRead / cacheable : 0,
    },
  };
}

const sampleSummaryByApp: UsageSummaryByApp[] = [
  makeSummaryByApp("claude", 2000, 10_000_000, 5_000_000, 85_000_000, "240"),
  makeSummaryByApp("codex", 1000, 8_000_000, 2_000_000, 30_000_000, "110"),
];

const samplePrevSummaryByApp: UsageSummaryByApp[] = [
  makeSummaryByApp("claude", 1000, 5_000_000, 2_000_000, 43_000_000, "100"),
];

// 与后端 get_usage_trends 保持真实口径一致：totalTokens 只含新鲜输入 + 输出，不含缓存读写
const sampleDailyTrends: DailyStats[] = [
  {
    date: "2026-08-18T00:00:00+08:00",
    requestCount: 120,
    totalCost: "12.5",
    totalTokens: 2_000_000,
    totalInputTokens: 1_000_000,
    totalOutputTokens: 1_000_000,
    totalCacheCreationTokens: 0,
    totalCacheReadTokens: 10_000_000,
  },
  {
    date: "2026-08-19",
    requestCount: 340,
    totalCost: "32.0",
    totalTokens: 4_000_000,
    totalInputTokens: 2_000_000,
    totalOutputTokens: 2_000_000,
    totalCacheCreationTokens: 0,
    totalCacheReadTokens: 24_000_000,
  },
  // Saturday & Sunday entries for weekendShare
  {
    date: "2026-12-26",
    requestCount: 100,
    totalCost: "10.0",
    totalTokens: 2_000_000,
    totalInputTokens: 1_000_000,
    totalOutputTokens: 1_000_000,
    totalCacheCreationTokens: 0,
    totalCacheReadTokens: 8_000_000,
  },
  {
    date: "2026-12-30",
    requestCount: 80,
    totalCost: "8.0",
    totalTokens: 1_000_000,
    totalInputTokens: 500_000,
    totalOutputTokens: 500_000,
    totalCacheCreationTokens: 0,
    totalCacheReadTokens: 4_000_000,
  },
];

const sampleModelStats: ModelStats[] = [
  {
    model: "claude-sonnet-4-5",
    requestCount: 1800,
    totalTokens: 90_000_000,
    totalCost: "200",
    avgCostPerRequest: "0.11",
    successRate: 99.5,
    cacheReadTokens: 75_000_000,
    cacheableInputTokens: 85_000_000,
    speedOutputTokens: 86_000,
    speedGenerationMs: 1_000_000,
  },
  {
    model: "   ",
    requestCount: 300,
    totalTokens: 20_000_000,
    totalCost: "40",
    avgCostPerRequest: "0.13",
    successRate: 98,
    cacheReadTokens: 10_000_000,
    cacheableInputTokens: 18_000_000,
  },
  {
    model: "unknown",
    requestCount: 100,
    totalTokens: 5_000_000,
    totalCost: "10",
    avgCostPerRequest: "0.10",
    successRate: 97,
    cacheReadTokens: 2_000_000,
    cacheableInputTokens: 4_000_000,
  },
];

const sampleProviderStats: ProviderStats[] = [
  {
    providerId: "p1",
    appType: "claude",
    providerName: "Anthropic",
    requestCount: 2000,
    totalTokens: 100_000_000,
    totalCost: "240",
    successRate: 99,
    avgLatencyMs: 1500,
    cacheReadTokens: 85_000_000,
    cacheableInputTokens: 95_000_000,
  },
  {
    providerId: "p2",
    appType: "codex",
    providerName: "OpenAI",
    requestCount: 1000,
    totalTokens: 40_000_000,
    totalCost: "110",
    successRate: 99,
    avgLatencyMs: 1200,
    cacheReadTokens: 30_000_000,
    cacheableInputTokens: 38_000_000,
  },
];

const noHabitData = {
  dailyTrendsByApp: [],
  hourDistribution: { from: null, hours: [], nights: [] },
  activitySummary: {
    from: null,
    totals: [],
    mcpServers: 0,
    mcpTotal: 0,
    skills: 0,
    skillsUsedOnceOrTwice: 0,
    scanning: false,
  },
};

describe("annualReportModel", () => {
  it("resolves selectable years descending from current year", () => {
    const nowMs = new Date(2026, 11, 31, 12, 0, 0).getTime();
    expect(resolveSelectableYears(null, nowMs)).toEqual([2026]);
    expect(resolveSelectableYears("2024-05-12", nowMs)).toEqual([
      2026, 2025, 2024,
    ]);
    expect(resolveSelectableYears("2027-01-01", nowMs)).toEqual([2026]);
  });

  it("defaults to last year in January when it has records, and to the latest year otherwise", () => {
    const january = new Date(2027, 0, 3, 9, 0, 0).getTime();
    expect(resolveDefaultYear([2027, 2026, 2025], january)).toBe(2026);
    // 上一年没有记录：只能看今年
    expect(resolveDefaultYear([2027], january)).toBe(2027);
    // 出了 1 月就看最新一年
    const february = new Date(2027, 1, 1, 9, 0, 0).getTime();
    expect(resolveDefaultYear([2027, 2026], february)).toBe(2027);
    const december = new Date(2026, 11, 31, 12, 0, 0).getTime();
    expect(resolveDefaultYear([2026, 2025], december)).toBe(2026);
    expect(resolveDefaultYear([], december)).toBe(2026);
  });

  it("aggregates monthly peaks, weekday rhythm, YoY, streaks, and merges empty model names", () => {
    const nowMs = new Date(2026, 11, 31, 12, 0, 0).getTime();
    const report = buildAnnualReportData({
      ...noHabitData,
      year: 2026,
      nowMs,
      summaryByApp: sampleSummaryByApp,
      prevSummaryByApp: samplePrevSummaryByApp,
      dailyTrends: sampleDailyTrends,
      modelStats: sampleModelStats,
      providerStats: sampleProviderStats,
    });

    expect(report.isEmpty).toBe(false);
    expect(report.summary.realTotalTokens).toBe(140_000_000);
    expect(report.yoyTokensPercent).toBe(180);
    expect(report.equivalentBooks).toBe(350);
    expect(report.activeDays).toBe(4);
    expect(report.firstActiveDate).toBe("2026.08.18");
    expect(report.longestStreak).toBe(2);
    // Last active day is 2026-12-30 (yesterday relative to 2026-12-31)
    expect(report.currentStreak).toBe(1);
    expect(report.peakMonth?.monthIndex).toBe(7); // August (0-indexed)
    expect(report.peakDay?.dateLabel).toBe("2026.08.19");
    expect(report.peakDay?.requests).toBe(340);
    expect(report.weekdays).toHaveLength(7);
    expect(report.weekendShare).toBeCloseTo(10_000_000 / 55_000_000, 4);

    // Empty model name merged into "unknown"
    expect(report.topModels).toHaveLength(2);
    expect(report.topModels[0].model).toBe("claude-sonnet-4-5");
    expect(report.topModels[0].tps).toBe("86");
    expect(report.topModels[1].model).toBe("unknown");
    expect(report.topModels[1].tokens).toBe(25_000_000);
    expect(report.topModels[1].requests).toBe(400);

    expect(report.topApps.map((a) => a.appType)).toEqual(["claude", "codex"]);
    expect(report.distinctProviderCount).toBe(2);
    expect(report.topProviderName).toBe("Anthropic");
  });

  it("includes cache tokens when picking peak day and summing monthly totals", () => {
    const nowMs = new Date(2026, 11, 31, 12, 0, 0).getTime();
    const report = buildAnnualReportData({
      ...noHabitData,
      year: 2026,
      nowMs,
      summaryByApp: [
        makeSummaryByApp("claude", 100, 5_000_000, 4_000_000, 91_000_000),
      ],
      prevSummaryByApp: [],
      dailyTrends: [
        {
          // 后端 totalTokens=8M（无缓存），实际总量 8M
          date: "2026-03-10",
          requestCount: 50,
          totalCost: "10",
          totalTokens: 8_000_000,
          totalInputTokens: 4_000_000,
          totalOutputTokens: 4_000_000,
          totalCacheCreationTokens: 0,
          totalCacheReadTokens: 0,
        },
        {
          // 后端 totalTokens=1M（仅新鲜输入+输出），加上缓存读写后实际总量 92M
          date: "2026-09-15",
          requestCount: 50,
          totalCost: "10",
          totalTokens: 1_000_000,
          totalInputTokens: 500_000,
          totalOutputTokens: 500_000,
          totalCacheCreationTokens: 1_000_000,
          totalCacheReadTokens: 90_000_000,
        },
      ],
      modelStats: [],
      providerStats: [],
    });

    const monthlySum = report.monthly.reduce((sum, m) => sum + m.tokens, 0);
    expect(monthlySum).toBe(100_000_000);
    expect(report.peakDay?.dateLabel).toBe("2026.09.15");
    expect(report.peakDay?.tokens).toBe(92_000_000);
    expect(report.peakMonth?.monthIndex).toBe(8); // September
  });

  it("truncates previous year YoY bounds to the same moment for current year and uses full year for past years", () => {
    const jan10Now = new Date(2027, 0, 10, 14, 30, 0).getTime();
    const ytdBounds = getPreviousYearTimestampBounds(2027, jan10Now);
    expect(ytdBounds.startDate).toBe(
      Math.floor(new Date(2026, 0, 1, 0, 0, 0).getTime() / 1000),
    );
    expect(ytdBounds.endDate).toBe(
      Math.floor(new Date(2026, 0, 10, 14, 30, 0).getTime() / 1000),
    );

    const leapDayNow = new Date(2028, 1, 29, 9, 15, 0).getTime();
    const leapBounds = getPreviousYearTimestampBounds(2028, leapDayNow);
    expect(leapBounds.endDate).toBe(
      Math.floor(new Date(2027, 1, 28, 9, 15, 0).getTime() / 1000),
    );

    const pastYearBounds = getPreviousYearTimestampBounds(2025, jan10Now);
    expect(pastYearBounds.startDate).toBe(
      Math.floor(new Date(2024, 0, 1, 0, 0, 0).getTime() / 1000),
    );
    expect(pastYearBounds.endDate).toBe(
      Math.floor(new Date(2024, 11, 31, 23, 59, 59, 999).getTime() / 1000),
    );
  });

  it("resets currentStreak to 0 for past years or stale activity", () => {
    const pastReport = buildAnnualReportData({
      ...noHabitData,
      year: 2025,
      nowMs: new Date(2026, 11, 31, 12, 0, 0).getTime(),
      summaryByApp: sampleSummaryByApp,
      prevSummaryByApp: [],
      dailyTrends: [
        {
          date: "2025-12-31",
          requestCount: 5,
          totalCost: "1",
          totalTokens: 1000,
          totalInputTokens: 500,
          totalOutputTokens: 500,
          totalCacheCreationTokens: 0,
          totalCacheReadTokens: 0,
        },
      ],
      modelStats: [],
      providerStats: [],
    });
    expect(pastReport.currentStreak).toBe(0);
    expect(pastReport.longestStreak).toBe(1);

    const staleReport = buildAnnualReportData({
      ...noHabitData,
      year: 2026,
      nowMs: new Date(2026, 11, 31, 12, 0, 0).getTime(),
      summaryByApp: sampleSummaryByApp,
      prevSummaryByApp: [],
      dailyTrends: [
        {
          date: "2026-12-20",
          requestCount: 5,
          totalCost: "1",
          totalTokens: 1000,
          totalInputTokens: 500,
          totalOutputTokens: 500,
          totalCacheCreationTokens: 0,
          totalCacheReadTokens: 0,
        },
      ],
      modelStats: [],
      providerStats: [],
    });
    expect(staleReport.currentStreak).toBe(0);
  });
});

const hourDistribution = {
  from: "2026-12-01",
  hours: Array.from({ length: 24 }, (_, hour) => ({
    hour,
    tokens: hour === 22 ? 900 : 100,
    requests: 1,
  })),
  nights: [{ date: "2026-12-01", tokens: 500 }],
};

const activitySummary = {
  ...noHabitData.activitySummary,
  from: "2026-12-01",
  totals: [
    { kind: "command" as const, total: 100, succeeded: 94, failed: 6 },
    { kind: "git_commit" as const, total: 10, succeeded: 9, failed: 1 },
  ],
};

const TITLE = {
  cover: /^usage\.annualReport\.cover\.title/,
  volume: /^usage\.annualReport\.volume\.title/,
  calendar: /^usage\.annualReport\.calendar\.title/,
  lineup: /^usage\.annualReport\.lineup\.title/,
};

describe("AnnualReportModal", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(2026, 11, 31, 12, 0, 0));
    usageApiMock.getUsageFirstDate.mockResolvedValue("2025-02-01");
    usageApiMock.getUsageSummaryByApp.mockResolvedValue(sampleSummaryByApp);
    usageApiMock.getUsageTrends.mockResolvedValue(sampleDailyTrends);
    usageApiMock.getModelStats.mockResolvedValue(sampleModelStats);
    usageApiMock.getProviderStats.mockResolvedValue(sampleProviderStats);
    usageApiMock.getUsageHourDistribution.mockResolvedValue(
      noHabitData.hourDistribution,
    );
    usageApiMock.getAgentActivitySummary.mockResolvedValue(
      noHabitData.activitySummary,
    );
  });

  afterEach(() => {
    vi.useRealTimers();
    localStorage.clear();
  });

  function renderModal(open = true) {
    const onOpenChange = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <AnnualReportModal open={open} onOpenChange={onOpenChange} />
      </QueryClientProvider>,
    );
    return { user: userEvent.setup(), onOpenChange };
  }

  const heading = (name: string | RegExp) =>
    screen.findByRole("heading", { level: 2, name });

  const chapterNames = () =>
    within(screen.getByRole("navigation"))
      .getAllByRole("button")
      .map((button) => button.getAttribute("aria-label"));

  it("retires the update summary shortcut once opened", () => {
    renderModal(false);
    expect(isAnnualReportShortcutHidden()).toBe(false);
    cleanup();
    renderModal(true);
    expect(isAnnualReportShortcutHidden()).toBe(true);
  });

  it("does not fetch any usage data while closed", () => {
    renderModal(false);
    expect(usageApiMock.getUsageFirstDate).not.toHaveBeenCalled();
    expect(usageApiMock.getUsageSummaryByApp).not.toHaveBeenCalled();
    expect(usageApiMock.getUsageTrends).not.toHaveBeenCalled();
  });

  it("pages with buttons and arrow keys, stops at the first screen, and moves focus to each title", async () => {
    const { user } = renderModal();
    expect(await heading(TITLE.cover)).toHaveFocus();

    await user.keyboard("{ArrowLeft}");
    expect(await heading(TITLE.cover)).toHaveFocus();

    await user.click(
      screen.getByRole("button", { name: "usage.annualReport.shell.start" }),
    );
    expect(await heading(TITLE.volume)).toHaveFocus();

    await user.keyboard("{ArrowRight}");
    expect(await heading(TITLE.calendar)).toHaveFocus();

    await user.click(
      screen.getByRole("button", {
        name: /^usage\.annualReport\.shell\.previous/,
      }),
    );
    expect(await heading(TITLE.volume)).toHaveFocus();
  });

  it("jumps with number keys and chapter buttons and marks the current chapter", async () => {
    const { user } = renderModal();
    await heading(TITLE.cover);

    await user.keyboard("3");
    expect(await heading(TITLE.calendar)).toHaveFocus();
    expect(
      screen.getByRole("button", {
        name: "03 usage.annualReport.shell.screens.calendar",
      }),
    ).toHaveAttribute("aria-current", "page");

    // 只有 6 屏：超出的数字不动
    await user.keyboard("8");
    expect(await heading(TITLE.calendar)).toBeInTheDocument();

    await user.click(
      screen.getByRole("button", {
        name: "04 usage.annualReport.shell.screens.lineup",
      }),
    );
    expect(await heading(TITLE.lineup)).toHaveFocus();
  });

  it("tells the stylesheet which screen is showing", async () => {
    usageApiMock.getUsageHourDistribution.mockResolvedValue(hourDistribution);
    usageApiMock.getAgentActivitySummary.mockResolvedValue(activitySummary);
    const { user } = renderModal();
    const dialog = screen.getByRole("dialog");
    expect(dialog).toHaveAttribute("data-screen", "status");
    await heading(TITLE.cover);

    for (const [index, id] of [
      "cover",
      "volume",
      "calendar",
      "clock",
      "lineup",
      "craft",
      "seals",
      "portrait",
    ].entries()) {
      await user.keyboard(String(index + 1));
      expect(dialog).toHaveAttribute("data-screen", id);
    }
    await user.click(
      screen.getByRole("button", {
        name: "usage.annualReport.shell.makePoster",
      }),
    );
    expect(dialog).toHaveAttribute("data-screen", "poster");
  });

  it("shows each screen at once when chapters are clicked in quick succession", async () => {
    renderModal();
    await heading(TITLE.cover);
    const dialog = screen.getByRole("dialog");

    for (const [index, title] of [
      [1, TITLE.volume],
      [2, TITLE.calendar],
      [3, TITLE.lineup],
      [0, TITLE.cover],
      [2, TITLE.calendar],
    ] as const) {
      fireEvent.click(
        within(screen.getByRole("navigation")).getAllByRole("button")[index],
      );
      // 不等待：内容必须立刻在，而且从标题到弹窗没有要播完才看得见的进场动画
      const current = screen.getByRole("heading", { level: 2, name: title });
      expect(current).toBeVisible();
      for (
        let node = current as HTMLElement | null;
        node && node !== dialog;
        node = node.parentElement
      ) {
        expect(node.className).not.toMatch(/animate-|opacity-0|fade-/);
      }
    }
  });

  it("leaves out screens without data and numbers the rest in order", async () => {
    renderModal();
    await heading(TITLE.cover);
    expect(chapterNames()).toEqual([
      "01 usage.annualReport.shell.screens.cover",
      "02 usage.annualReport.shell.screens.volume",
      "03 usage.annualReport.shell.screens.calendar",
      "04 usage.annualReport.shell.screens.lineup",
      "05 usage.annualReport.shell.screens.seals",
      "06 usage.annualReport.shell.screens.portrait",
    ]);
  });

  it("shows all eight screens once hour and activity data exist", async () => {
    usageApiMock.getUsageHourDistribution.mockResolvedValue(hourDistribution);
    usageApiMock.getAgentActivitySummary.mockResolvedValue(activitySummary);
    renderModal();
    await heading(TITLE.cover);
    expect(chapterNames()).toHaveLength(8);
    expect(chapterNames()[3]).toBe("04 usage.annualReport.shell.screens.clock");
    expect(chapterNames()[5]).toBe("06 usage.annualReport.shell.screens.craft");
  });

  it("stays on the loading page until the background scan finishes", async () => {
    usageApiMock.getUsageHourDistribution.mockResolvedValue(hourDistribution);
    usageApiMock.getAgentActivitySummary.mockResolvedValue({
      ...activitySummary,
      scanning: true,
    });
    renderModal();
    await screen.findByText("usage.annualReport.shell.loadingActivity");
    // 扫描没完的那份报告少一屏、等级偏低，不拿出来
    expect(screen.queryByRole("navigation")).not.toBeInTheDocument();

    usageApiMock.getAgentActivitySummary.mockResolvedValue(activitySummary);
    emitTauriEvent("agent-activity-scanned", null);
    await heading(TITLE.cover);
    expect(chapterNames()).toHaveLength(8);
    expect(
      screen.queryByText("usage.annualReport.shell.activityPending"),
    ).not.toBeInTheDocument();

    // 取数时没赶上扫描的报告，之后每轮扫描结束都不再重查
    const calls = usageApiMock.getAgentActivitySummary.mock.calls.length;
    emitTauriEvent("agent-activity-scanned", null);
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(usageApiMock.getAgentActivitySummary).toHaveBeenCalledTimes(calls);
  });

  it("lets the report through with a notice when the scan takes over a minute", async () => {
    // 先撤掉 beforeEach 里只接管日期的那份，否则这次设置不生效
    vi.useRealTimers();
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    vi.setSystemTime(new Date(2026, 11, 31, 12, 0, 0));
    usageApiMock.getUsageHourDistribution.mockResolvedValue(hourDistribution);
    usageApiMock.getAgentActivitySummary.mockResolvedValue({
      ...activitySummary,
      scanning: true,
    });
    renderModal();
    // 先让几次查询落地，一分钟从看到「还在扫描」算起
    const waiting = () =>
      screen.queryByText("usage.annualReport.shell.loadingActivity");
    for (let i = 0; i < 200 && !waiting(); i += 1) {
      await act(() => vi.advanceTimersByTimeAsync(10));
    }
    await act(() => vi.advanceTimersByTimeAsync(59_000));
    expect(
      screen.getByText("usage.annualReport.shell.loadingActivity"),
    ).toBeInTheDocument();

    await act(() => vi.advanceTimersByTimeAsync(2_000));
    expect(chapterNames()).toHaveLength(7);
    expect(
      screen.getByText("usage.annualReport.shell.activityPending"),
    ).toBeInTheDocument();

    // 扫描终于结束：补上手艺屏，提示消失
    usageApiMock.getAgentActivitySummary.mockResolvedValue(activitySummary);
    emitTauriEvent("agent-activity-scanned", null);
    await act(() => vi.advanceTimersByTimeAsync(100));
    expect(chapterNames()).toHaveLength(8);
    expect(
      screen.queryByText("usage.annualReport.shell.activityPending"),
    ).not.toBeInTheDocument();
  });

  it("opens the poster from the last screen and returns to it", async () => {
    const { user } = renderModal();
    await heading(TITLE.cover);
    await user.keyboard("6");
    await user.click(
      screen.getByRole("button", {
        name: "usage.annualReport.shell.makePoster",
      }),
    );
    expect(await heading("poster")).toHaveFocus();

    await user.click(screen.getByRole("button", { name: "back" }));
    expect(
      await screen.findByRole("button", {
        name: "usage.annualReport.shell.makePoster",
      }),
    ).toBeInTheDocument();
    expect(document.activeElement?.tagName).toBe("H2");
  });

  it("closes with Escape and with the close button", async () => {
    const { user, onOpenChange } = renderModal();
    await heading(TITLE.cover);
    await user.keyboard("{Escape}");
    expect(onOpenChange).toHaveBeenLastCalledWith(false);

    onOpenChange.mockClear();
    await user.click(
      screen.getByRole("button", { name: "usage.annualReport.shell.close" }),
    );
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("switches year from the cover and keeps focus on the year button", async () => {
    const { user, onOpenChange } = renderModal();
    await heading(TITLE.cover);

    await user.click(
      screen.getByRole("button", { name: /shell\.pickYear:year=2026/ }),
    );
    // 菜单开着时方向键归菜单
    await screen.findByRole("menu");
    await user.keyboard("{ArrowRight}");
    expect(screen.getByText(TITLE.cover)).toBeInTheDocument();

    await user.click(screen.getByRole("menuitem", { name: "2025" }));
    await heading("usage.annualReport.cover.title:year=2025");
    const { startDate, endDate } = getYearTimestampBounds(2025);
    expect(usageApiMock.getUsageTrends).toHaveBeenCalledWith(
      startDate,
      endDate,
    );
    expect(
      screen.getByRole("button", { name: /shell\.pickYear:year=2025/ }),
    ).toHaveFocus();
    expect(onOpenChange).not.toHaveBeenCalled();
  });

  it("opens on last year in January without fetching the new year first", async () => {
    vi.setSystemTime(new Date(2027, 0, 3, 9, 0, 0));
    renderModal();
    await heading("usage.annualReport.cover.title:year=2026");
    const { startDate, endDate } = getYearTimestampBounds(2026);
    expect(usageApiMock.getUsageTrends).toHaveBeenCalledTimes(1);
    expect(usageApiMock.getUsageTrends).toHaveBeenCalledWith(
      startDate,
      endDate,
    );
  });

  it("renders empty state when the selected year has no usage", async () => {
    usageApiMock.getUsageSummaryByApp.mockResolvedValue([]);
    usageApiMock.getUsageTrends.mockResolvedValue([]);
    usageApiMock.getModelStats.mockResolvedValue([]);
    usageApiMock.getProviderStats.mockResolvedValue([]);
    renderModal();

    expect(
      await heading("usage.annualReport.shell.emptyTitle:year=2026"),
    ).toBeInTheDocument();
    expect(screen.queryByRole("navigation")).not.toBeInTheDocument();
    // 别的年份可能有记录，仍能换
    expect(
      screen.getByRole("button", { name: /shell\.pickYear/ }),
    ).toBeInTheDocument();
  });

  it("shows why loading failed and recovers on retry", async () => {
    usageApiMock.getModelStats.mockRejectedValueOnce("database is locked");
    const { user } = renderModal();

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "database is locked",
    );
    await user.click(
      screen.getByRole("button", { name: "usage.annualReport.shell.retry" }),
    );
    expect(await heading(TITLE.cover)).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });
});
