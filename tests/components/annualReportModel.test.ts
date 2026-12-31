import { describe, expect, it } from "vitest";
import {
  buildAnnualReportData,
  isLightModel,
  type BuildAnnualReportInput,
} from "@/components/usage/annual-report/annualReportModel";
import type {
  AgentActivitySummary,
  DailyStats,
  ModelStats,
  UsageHourDistribution,
  UsageSummaryByApp,
} from "@/types/usage";

const YI = 100_000_000;
const NOON_DEC_31 = new Date(2026, 11, 31, 12).getTime();

/** tokens 平分到四项，totalTokens 照后端只含输入 + 输出 */
function day(date: string, tokens: number, requests = 1): DailyStats {
  const part = tokens / 4;
  return {
    date,
    requestCount: requests,
    totalCost: "0",
    totalTokens: part * 2,
    totalInputTokens: part,
    totalOutputTokens: part,
    totalCacheCreationTokens: part,
    totalCacheReadTokens: part,
  };
}

function app(
  appType: string,
  tokens: number,
  requests = 100,
): UsageSummaryByApp {
  return {
    appType,
    summary: {
      totalRequests: requests,
      totalCost: "1",
      totalInputTokens: tokens * 0.1,
      totalOutputTokens: 0,
      totalCacheCreationTokens: 0,
      totalCacheReadTokens: tokens * 0.9,
      successRate: 100,
      realTotalTokens: tokens,
      cacheHitRate: 0.9,
    },
  };
}

function model(name: string, totalTokens: number): ModelStats {
  return {
    model: name,
    requestCount: 1,
    totalTokens,
    totalCost: "0",
    avgCostPerRequest: "0",
    successRate: 100,
    cacheReadTokens: 0,
    cacheableInputTokens: 0,
  };
}

function hoursOf(tokensByHour: Record<number, number>): UsageHourDistribution {
  return {
    from: "2026-12-01",
    hours: Array.from({ length: 24 }, (_, hour) => ({
      hour,
      tokens: tokensByHour[hour] ?? 0,
      requests: 1,
    })),
    nights: [],
  };
}

const noActivity: AgentActivitySummary = {
  from: null,
  totals: [],
  mcpServers: 0,
  mcpTotal: 0,
  skills: 0,
  skillsUsedOnceOrTwice: 0,
};

function build(input: Partial<BuildAnnualReportInput> = {}) {
  return buildAnnualReportData({
    year: 2026,
    nowMs: NOON_DEC_31,
    summaryByApp: [],
    prevSummaryByApp: [],
    dailyTrends: [],
    modelStats: [],
    providerStats: [],
    dailyTrendsByApp: [],
    hourDistribution: { from: null, hours: [], nights: [] },
    activitySummary: noActivity,
    ...input,
  });
}

describe("annual heatmap", () => {
  it("lays out every day of the year in Monday-first columns with quartile levels", () => {
    const { heatmap } = build({
      dailyTrends: [
        day("2026-01-01", 400),
        day("2026-01-02", 800),
        day("2026-01-03", 1200),
        day("2026-01-05", 1600),
      ],
    });
    expect(heatmap.days).toHaveLength(365);
    // 2026-01-01 是周四，1 月 5 日是下一个周一
    expect(heatmap.days[0]).toMatchObject({
      dateKey: "2026-01-01",
      weekIndex: 0,
      weekdayIndex: 3,
      tokens: 400,
    });
    expect(heatmap.days[4]).toMatchObject({ weekIndex: 1, weekdayIndex: 0 });
    // 四分位与用量统计页同一套：阈值取第 2、3、4 个值
    expect(heatmap.days.slice(0, 5).map((d) => d.level)).toEqual([
      1, 1, 2, 0, 3,
    ]);
    expect(heatmap.weekCount).toBe(53);
    expect(heatmap.monthStarts).toHaveLength(12);
    expect(heatmap.monthStarts[1]).toEqual({ monthIndex: 1, weekIndex: 4 });
  });

  it("needs 54 columns for a leap year starting on Sunday and marks days still to come", () => {
    const leap = build({ year: 2012 }).heatmap;
    expect(leap.days).toHaveLength(366);
    expect(leap.weekCount).toBe(54);

    const now = new Date(2026, 5, 10, 8).getTime();
    const { heatmap, elapsedDays } = build({ nowMs: now });
    expect(heatmap.days.filter((d) => d.future)[0].dateKey).toBe("2026-06-11");
    expect(elapsedDays).toBe(161);
  });
});

describe("annual calendar numbers", () => {
  it("makes the twelve month percentages add up to exactly 100", () => {
    const { monthly } = build({
      dailyTrends: [
        day("2026-01-10", 100),
        day("2026-02-10", 100),
        day("2026-03-10", 100),
      ],
    });
    const percents = monthly.map((m) => m.sharePercent);
    expect(percents.slice(0, 3).sort()).toEqual([33.3, 33.3, 33.4]);
    expect(percents.reduce((sum, p) => sum + p, 0)).toBeCloseTo(100, 6);
    expect(monthly[0].share).toBeCloseTo(1 / 3, 6);
  });

  it("reports when the longest streak started and ended", () => {
    const { longestStreakRange } = build({
      dailyTrends: [
        day("2026-03-01", 4),
        day("2026-03-30", 4),
        day("2026-03-31", 4),
        day("2026-04-01", 4),
        day("2026-05-01", 4),
      ],
    });
    expect(longestStreakRange).toEqual({
      days: 3,
      startKey: "2026-03-30",
      endKey: "2026-04-01",
    });
  });

  it("picks the quietest month between first use and the last finished month", () => {
    const dailyTrends = [
      day("2026-03-10", 400),
      day("2026-04-10", 40),
      day("2026-05-10", 400),
      day("2026-06-02", 4),
    ];
    // 6 月还没过完，不参与比较；1、2 月还没开始用，也不算
    const midYear = build({
      dailyTrends,
      nowMs: new Date(2026, 5, 10).getTime(),
    });
    expect(midYear.quietestMonth?.monthIndex).toBe(3);
    // 全年过完：7 月起一天都没用，取最早的那个月
    expect(build({ dailyTrends }).quietestMonth).toMatchObject({
      monthIndex: 6,
      activeDays: 0,
    });
    expect(
      build({ dailyTrends, nowMs: new Date(2026, 2, 20).getTime() })
        .quietestMonth,
    ).toBeNull();
  });
});

describe("annual nights", () => {
  it("gives null before the hourly data starts, zero or the night total after", () => {
    const { heatmap } = build({
      nowMs: new Date(2026, 11, 30, 12).getTime(),
      dailyTrends: [
        day("2026-11-30", 500),
        day("2026-12-01", 100),
        day("2026-12-02", 100),
      ],
      hourDistribution: {
        ...hoursOf({}),
        nights: [
          { date: "2026-12-01", tokens: 40 },
          // 超过当天总量时封顶
          { date: "2026-12-02", tokens: 130 },
        ],
      },
    });
    const nightOf = (key: string) =>
      heatmap.days.find((d) => d.dateKey === key)?.nightTokens;
    expect(heatmap.hourlyFrom).toBe("2026-12-01");
    expect(nightOf("2026-11-30")).toBeNull();
    expect(nightOf("2026-12-01")).toBe(40);
    expect(nightOf("2026-12-02")).toBe(100);
    expect(nightOf("2026-12-03")).toBe(0);
    expect(nightOf("2026-12-31")).toBeNull();
  });

  it("has no night data when the year has no hourly data", () => {
    const { heatmap } = build({ dailyTrends: [day("2026-12-01", 100)] });
    expect(heatmap.hourlyFrom).toBeNull();
    expect(heatmap.days.every((d) => d.nightTokens === null)).toBe(true);
  });
});

describe("annual hours and activity", () => {
  it("counts night as 0-5 and morning as 5-9, excluding the end hour", () => {
    const { hours } = build({
      hourDistribution: hoursOf({ 0: 10, 4: 10, 5: 20, 8: 5, 9: 15, 22: 40 }),
    });
    expect(hours?.from).toBe("2026-12-01");
    expect(hours?.nightShare).toBeCloseTo(0.2, 9);
    expect(hours?.morningShare).toBeCloseTo(0.25, 9);
    expect(hours?.busiest).toMatchObject({ hour: 22, share: 0.4 });
  });

  it("drops both screens and keeps their badges unlit when nothing was collected", () => {
    const report = build({ summaryByApp: [app("claude", 50 * YI)] });
    expect(report.hours).toBeNull();
    expect(report.activity).toBeNull();
    const collected = report.badges.showcase.map((b) => b.id);
    expect(collected).not.toContain("night_owl");
    expect(collected).not.toContain("terminal_ninja");
  });

  it("leaves unknown results out of the success rate", () => {
    const { activity } = build({
      activitySummary: {
        from: "2026-12-01",
        totals: [
          { kind: "command", total: 100, succeeded: 60, failed: 20 },
          { kind: "mcp", total: 5, succeeded: 0, failed: 0 },
        ],
        mcpServers: 1,
        mcpTotal: 5,
        skills: 0,
        skillsUsedOnceOrTwice: 0,
      },
    });
    expect(activity?.commands).toEqual({
      total: 100,
      succeeded: 60,
      failed: 20,
      successRate: 0.75,
    });
    expect(activity?.mcp.successRate).toBeNull();
    expect(activity?.commits.total).toBe(0);
  });
});

describe("annual lineup", () => {
  it("merges tools from the fourth row on when there are more than four", () => {
    const four = [app("claude", 40), app("codex", 30), app("gemini", 20)];
    four.push(app("pi", 10));
    expect(
      build({ summaryByApp: four }).toolRows.map((r) => r.appType),
    ).toEqual(["claude", "codex", "gemini", "pi"]);

    const rows = build({ summaryByApp: [...four, app("omp", 100)] }).toolRows;
    expect(rows.map((r) => r.appType)).toEqual([
      "omp",
      "claude",
      "codex",
      null,
    ]);
    expect(rows[3]).toMatchObject({ toolCount: 2, tokens: 30, share: 0.15 });
  });

  it("does not take gemini or minimax for a light model", () => {
    for (const name of [
      "claude-haiku-5-5",
      "gpt-5-mini",
      "gemini-3-flash",
      "gemini-2.5-flash-lite",
      "gpt-5-nano",
    ]) {
      expect(isLightModel(name), name).toBe(true);
    }
    for (const name of ["gemini-3-pro", "MiniMax-M2", "claude-opus-5-6"]) {
      expect(isLightModel(name), name).toBe(false);
    }
  });

  it("counts a day once three different tools were used on it", () => {
    const days = ["2026-01-01", "2026-01-02", "2026-01-03"];
    days.push("2026-01-04", "2026-01-05", "2026-01-06");
    const everyDay = days.map((d) => day(d, 4));
    const badge = (byApp: DailyStats[][]) =>
      build({ dailyTrendsByApp: byApp }).badges.tierCounts.bronze;
    // 6 天都用 3 个工具：多工具日点亮铜；少一天就不亮
    expect(badge([everyDay, everyDay, everyDay])).toBe(1);
    expect(badge([everyDay, everyDay, everyDay.slice(1)])).toBe(0);
  });
});

describe("annual persona", () => {
  it("joins one habit and one rhythm with their numbers, and backs every advice with evidence", () => {
    const { persona } = build({
      summaryByApp: [app("claude", 30 * YI)],
      dailyTrends: [day("2026-03-02", 30 * YI)],
      modelStats: [model("claude-opus-5-6", 30 * YI)],
      hourDistribution: hoursOf({ 1: 18, 14: 82 }),
      activitySummary: {
        from: "2026-12-01",
        totals: [
          { kind: "command", total: 3000, succeeded: 2400, failed: 600 },
          { kind: "git_commit", total: 60, succeeded: 60, failed: 0 },
          { kind: "build_test", total: 500, succeeded: 350, failed: 150 },
          { kind: "skill", total: 40, succeeded: 40, failed: 0 },
        ],
        mcpServers: 0,
        mcpTotal: 0,
        skills: 12,
        skillsUsedOnceOrTwice: 5,
      },
    });
    expect(persona.clauses.map((c) => c.id)).toEqual([
      "cacheSaver",
      "nightShift",
    ]);
    expect(persona.clauses[0].headline.roast).toEqual({
      key: "usage.annualReport.persona.clauses.cacheSaver.roast.headline",
      params: {
        value: { metric: "cacheHitRate", unit: "ratio", value: 0.9 },
        cost: { metric: "cost", unit: "usd", value: 1 },
      },
    });
    expect(persona.evidence.map((e) => e.metric)).toEqual([
      "cacheHitRate",
      "nightShare",
      "cost",
    ]);
    expect(persona.dos.map((a) => [a.id, a.evidence[0].value])).toEqual([
      ["minimalTestCommand", 0.7],
      ["lightModelForSmallTasks", 0],
      ["nightIdeasToTodo", 0.18],
    ]);
    expect(persona.donts.map((a) => [a.id, a.evidence[0].value])).toEqual([
      ["retryWithoutReading", 600],
      ["hoardSkills", 5],
    ]);
  });

  it("gives no advice when there is nothing to base it on", () => {
    const { persona } = build({
      summaryByApp: [app("claude", 1000)],
      dailyTrends: [day("2026-03-02", 1000)],
      modelStats: [model("claude-opus-5-6", 1000)],
    });
    expect(persona.clauses.map((c) => c.id)).toEqual(["daysLogged"]);
    expect(persona.dos).toEqual([]);
    expect(persona.donts).toEqual([]);
  });
});
