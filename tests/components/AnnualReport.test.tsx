import { QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AnnualReportModal } from "@/components/usage/annual-report/AnnualReportModal";
import {
  buildAnnualReportData,
  deriveAnnualPersona,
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
import { createTestQueryClient } from "../utils/testQueryClient";

const usageApiMock = vi.hoisted(() => ({
  getUsageFirstDate: vi.fn(),
  getUsageSummaryByApp: vi.fn(),
  getUsageTrends: vi.fn(),
  getModelStats: vi.fn(),
  getProviderStats: vi.fn(),
  getUsageHourDistribution: vi.fn(),
  getAgentActivitySummary: vi.fn(),
  saveUsagePoster: vi.fn(),
}));

const renderPosterMock = vi.hoisted(() => vi.fn());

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

vi.mock("@/components/usage/annual-report/annualPosterCanvas", () => ({
  renderAnnualPosterPng: (...args: unknown[]) => renderPosterMock(...args),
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
  hourDistribution: { from: null, hours: [] },
  activitySummary: {
    from: null,
    totals: [],
    mcpServers: 0,
    mcpTotal: 0,
    skills: 0,
    skillsUsedOnceOrTwice: 0,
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

  it("derives all six coding personas cleanly", () => {
    expect(
      deriveAnnualPersona({
        cacheHitRate: 0.85,
        distinctModelCount: 3,
        longestStreak: 10,
        weekendShare: 0.1,
        totalTokens: 2_000_000,
        activeDays: 20,
      }),
    ).toBe("cacheAlchemist");

    expect(
      deriveAnnualPersona({
        cacheHitRate: 0.4,
        distinctModelCount: 2,
        longestStreak: 5,
        weekendShare: 0.4,
        totalTokens: 500_000,
        activeDays: 12,
      }),
    ).toBe("weekendMaverick");

    expect(
      deriveAnnualPersona({
        cacheHitRate: 0.5,
        distinctModelCount: 2,
        longestStreak: 25,
        weekendShare: 0.1,
        totalTokens: 500_000,
        activeDays: 30,
      }),
    ).toBe("marathonBuilder");

    expect(
      deriveAnnualPersona({
        cacheHitRate: 0.5,
        distinctModelCount: 6,
        longestStreak: 5,
        weekendShare: 0.1,
        totalTokens: 500_000,
        activeDays: 8,
      }),
    ).toBe("polyglotConductor");

    expect(
      deriveAnnualPersona({
        cacheHitRate: 0.5,
        distinctModelCount: 2,
        longestStreak: 5,
        weekendShare: 0.1,
        totalTokens: 60_000_000,
        activeDays: 8,
      }),
    ).toBe("hyperscaleArchitect");

    expect(
      deriveAnnualPersona({
        cacheHitRate: 0.2,
        distinctModelCount: 1,
        longestStreak: 2,
        weekendShare: 0.1,
        totalTokens: 50_000,
        activeDays: 3,
      }),
    ).toBe("sparkExplorer");
  });
});

describe("AnnualReportModal", () => {
  beforeEach(() => {
    vi.clearAllMocks();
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
    usageApiMock.saveUsagePoster.mockResolvedValue("/tmp/wrapped.png");
    renderPosterMock.mockResolvedValue({
      blob: new Blob(["png"], { type: "image/png" }),
      dataUrl: "data:image/png;base64,iVBORw0KGgo=",
      base64: "iVBORw0KGgo=",
    });
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("does not fetch any usage data while closed", () => {
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <AnnualReportModal open={false} onOpenChange={() => {}} />
      </QueryClientProvider>,
    );
    expect(usageApiMock.getUsageFirstDate).not.toHaveBeenCalled();
    expect(usageApiMock.getUsageSummaryByApp).not.toHaveBeenCalled();
    expect(usageApiMock.getUsageTrends).not.toHaveBeenCalled();
    client.clear();
  });

  it("navigates across all 6 slides, switches poster theme, and saves PNG", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(2026, 11, 31, 12, 0, 0));
    const user = userEvent.setup();
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <AnnualReportModal open={true} onOpenChange={() => {}} />
      </QueryClientProvider>,
    );

    // Slide 01: Cover
    expect(
      await screen.findByText("usage.annualReport.startButton"),
    ).toBeInTheDocument();

    // Go to Slide 02 via start button
    await user.click(screen.getByText("usage.annualReport.startButton"));
    expect(
      await screen.findByText("usage.annualReport.scale.chapter"),
    ).toBeInTheDocument();

    // Go to Slide 03 via ArrowRight
    await user.keyboard("{ArrowRight}");
    expect(
      await screen.findByText("usage.annualReport.rhythm.chapter"),
    ).toBeInTheDocument();
    expect(
      screen.getByText("usage.annualReport.rhythm.weeklyRhythm"),
    ).toBeInTheDocument();
    expect(screen.getByText("2026.08.19")).toBeInTheDocument();

    // Jump to Slide 04 via progress tab
    await user.click(
      screen.getByRole("tab", {
        name: "usage.annualReport.goToSlide:index=4,total=6",
      }),
    );
    expect(
      await screen.findByText("usage.annualReport.stack.chapter"),
    ).toBeInTheDocument();
    expect(
      screen.getAllByText("claude-sonnet-4-5").length,
    ).toBeGreaterThanOrEqual(1);

    // Slide 05: Persona
    await user.keyboard("{ArrowRight}");
    expect(
      await screen.findByText("usage.annualReport.persona.chapter"),
    ).toBeInTheDocument();

    // Slide 06: Poster Studio
    await user.click(screen.getByText("usage.annualReport.persona.toPoster"));
    expect(
      await screen.findByText("usage.annualReport.poster.saveButton"),
    ).toBeInTheDocument();

    // Switch theme to Spotify Acid and save poster
    await user.click(
      screen.getByRole("button", {
        name: /usage\.annualReport\.poster\.themes\.acid/,
      }),
    );
    await user.click(
      screen.getByRole("button", {
        name: "usage.annualReport.poster.saveButton",
      }),
    );

    await waitFor(() => {
      expect(renderPosterMock).toHaveBeenCalledWith(
        expect.objectContaining({ theme: "acid" }),
      );
      expect(usageApiMock.saveUsagePoster).toHaveBeenCalledWith(
        expect.stringMatching(/^cc-switch-\d{4}-wrapped\.png$/),
        "iVBORw0KGgo=",
      );
    });

    client.clear();
  });

  it("calls clipboard.write synchronously with a PNG blob promise before poster rendering resolves", async () => {
    let resolvePoster!: (value: {
      blob: Blob;
      dataUrl: string;
      base64: string;
    }) => void;
    renderPosterMock.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolvePoster = resolve;
        }),
    );

    const capturedItems: Record<string, unknown>[] = [];
    const originalClipboardItem = globalThis.ClipboardItem;
    const originalClipboard = navigator.clipboard;
    class MockClipboardItem {
      constructor(public data: Record<string, unknown>) {
        capturedItems.push(data);
      }
    }
    const writeMock = vi.fn(async (items: MockClipboardItem[]) => {
      const pngEntry = items[0]?.data?.["image/png"];
      expect(pngEntry).toBeInstanceOf(Promise);
      return undefined;
    });
    try {
      const user = userEvent.setup();
      Object.defineProperty(globalThis, "ClipboardItem", {
        value: MockClipboardItem,
        configurable: true,
      });
      Object.defineProperty(navigator, "clipboard", {
        value: { write: writeMock },
        configurable: true,
      });

      const client = createTestQueryClient();
      render(
        <QueryClientProvider client={client}>
          <AnnualReportModal open={true} onOpenChange={() => {}} />
        </QueryClientProvider>,
      );

      expect(
        await screen.findByText("usage.annualReport.startButton"),
      ).toBeInTheDocument();
      await user.click(
        screen.getByRole("tab", {
          name: "usage.annualReport.goToSlide:index=6,total=6",
        }),
      );
      await user.click(
        await screen.findByRole("button", {
          name: "usage.annualReport.poster.copyButton",
        }),
      );

      // clipboard.write 必须在 renderAnnualPosterPng Promise resolve 之前就已调用
      expect(renderPosterMock).toHaveBeenCalledTimes(1);
      expect(writeMock).toHaveBeenCalledTimes(1);
      expect(capturedItems[0]?.["image/png"]).toBeInstanceOf(Promise);

      const expectedBlob = new Blob(["png"], { type: "image/png" });
      resolvePoster({
        blob: expectedBlob,
        dataUrl: "data:image/png;base64,iVBORw0KGgo=",
        base64: "iVBORw0KGgo=",
      });
      await expect(capturedItems[0]?.["image/png"]).resolves.toBe(expectedBlob);
      client.clear();
    } finally {
      Object.defineProperty(globalThis, "ClipboardItem", {
        value: originalClipboardItem,
        configurable: true,
      });
      Object.defineProperty(navigator, "clipboard", {
        value: originalClipboard,
        configurable: true,
      });
    }
  });

  it("opens on last year in January without fetching the new year first", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(2027, 0, 3, 9, 0, 0));
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <AnnualReportModal open={true} onOpenChange={() => {}} />
      </QueryClientProvider>,
    );

    expect(
      await screen.findByText("usage.annualReport.startButton"),
    ).toBeInTheDocument();
    const { startDate, endDate } = getYearTimestampBounds(2026);
    expect(usageApiMock.getUsageTrends).toHaveBeenCalledTimes(1);
    expect(usageApiMock.getUsageTrends).toHaveBeenCalledWith(
      startDate,
      endDate,
    );
    client.clear();
  });

  it("renders empty state when the selected year has no usage", async () => {
    usageApiMock.getUsageSummaryByApp.mockResolvedValue([]);
    usageApiMock.getUsageTrends.mockResolvedValue([]);
    usageApiMock.getModelStats.mockResolvedValue([]);
    usageApiMock.getProviderStats.mockResolvedValue([]);

    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <AnnualReportModal open={true} onOpenChange={() => {}} />
      </QueryClientProvider>,
    );

    expect(
      await screen.findByText(/usage\.annualReport\.emptyTitle/),
    ).toBeInTheDocument();
    client.clear();
  });

  it("progresses the top bar gradually from 0% to 100%, auto-advances, and supports pause/resume", async () => {
    vi.useFakeTimers();
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <AnnualReportModal open={true} onOpenChange={() => {}} />
      </QueryClientProvider>,
    );

    await act(async () => {
      await Promise.resolve();
      await vi.advanceTimersByTimeAsync(10);
    });
    // 可选年份先查到，报告随后才取：再等一轮，报告才算加载完
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10);
    });

    const bar0 = screen.getByTestId("annual-progress-fill-0");
    expect(parseFloat(bar0.style.width)).toBe(0);

    // 即使鼠标进入模态框内也不会把进度锁死在 100%
    fireEvent.mouseEnter(screen.getByRole("dialog"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3750);
    });
    const midWidth = parseFloat(
      screen.getByTestId("annual-progress-fill-0").style.width,
    );
    expect(midWidth).toBeGreaterThan(40);
    expect(midWidth).toBeLessThan(60);

    // 暂停后进度冻结在当前百分比，不会跳满
    fireEvent.click(
      screen.getByRole("button", { name: "usage.annualReport.pauseAutoplay" }),
    );
    const pausedWidth = parseFloat(
      screen.getByTestId("annual-progress-fill-0").style.width,
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(
      parseFloat(screen.getByTestId("annual-progress-fill-0").style.width),
    ).toBe(pausedWidth);

    // 恢复播放后继续推进直至自动翻到第 2 章，且新章节进度从 0% 开始
    fireEvent.click(
      screen.getByRole("button", { name: "usage.annualReport.resumeAutoplay" }),
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(4000);
    });
    const bar1 = screen.getByTestId("annual-progress-fill-1");
    expect(parseFloat(bar1.style.width)).toBeLessThan(20);
    client.clear();
  });
});
