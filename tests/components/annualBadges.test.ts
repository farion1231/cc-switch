import { describe, expect, it } from "vitest";
import {
  evaluateBadges,
  resolveAnnualLevel,
  summarizeBadges,
  type AnnualFacts,
} from "@/components/usage/annual-report/annualBadges";
import type {
  AnnualBadgeId,
  AnnualMetricId,
} from "@/components/usage/annual-report/annualReportTypes";

const YI = 100_000_000;

const zeroFacts: AnnualFacts = {
  totalTokens: 0,
  outputTokens: 0,
  peakDayTokens: 0,
  activeDays: 0,
  longestStreak: 0,
  activeWeeks: 0,
  cacheHitRate: 0,
  regularModels: 0,
  usedModels: 0,
  regularTools: 0,
  multiToolDays: 0,
  lightModelShare: 0,
  topModelShare: 0,
  weekendShare: 0,
  nightShare: 0,
  morningShare: 0,
  commands: 0,
  commandFailures: 0,
  commandSuccessRate: 0,
  commits: 0,
  buildTests: 0,
  buildTestPassRate: 0,
  subagents: 0,
  skills: 0,
  skillCalls: 0,
  rarelyUsedSkills: 0,
  mcpServers: 0,
  mcpCalls: 0,
  mcpSuccessRate: 0,
  peakToAverage: 0,
  cost: 0,
};

function badgeOf(id: AnnualBadgeId, facts: Partial<AnnualFacts>) {
  const badge = evaluateBadges({ ...zeroFacts, ...facts }).find(
    (b) => b.id === id,
  );
  if (!badge) throw new Error(`missing badge ${id}`);
  return badge;
}

type Row = [
  AnnualBadgeId,
  AnnualMetricId,
  [number, number, number, number],
  /** 「差一点」差多少 */
  number,
  Partial<AnnualFacts>?,
];

// 门槛照抄 spec「徽章」表，不从实现里取
const singleMetric: Row[] = [
  ["token_whale", "totalTokens", [10 * YI, 60 * YI, 120 * YI, 240 * YI], 1],
  ["active_days", "activeDays", [60, 120, 180, 260], 1],
  ["daily_streak", "longestStreak", [7, 14, 30, 60], 1],
  ["week_regular", "activeWeeks", [12, 20, 30, 44], 1],
  ["output_master", "outputTokens", [0.2 * YI, 0.6 * YI, YI, 3 * YI], 1],
  ["peak_day", "peakDayTokens", [0.5 * YI, 2 * YI, 4 * YI, 7 * YI], 1],
  ["model_sommelier", "regularModels", [3, 6, 10, 15], 1],
  ["model_taster", "usedModels", [5, 12, 25, 40], 1],
  ["tool_hopper", "regularTools", [2, 4, 6, 8], 1],
  ["multi_tool_day", "multiToolDays", [6, 20, 40, 100], 1],
  ["weekend_warrior", "weekendShare", [0.1, 0.2, 0.3, 0.4], 0.001],
  ["night_owl", "nightShare", [0.05, 0.12, 0.2, 0.3], 0.001],
  ["early_bird", "morningShare", [0.03, 0.08, 0.15, 0.25], 0.001],
  ["terminal_ninja", "commands", [10_000, 30_000, 60_000, 160_000], 1],
  ["commit_crafter", "commits", [100, 400, 1200, 3000], 1],
  ["test_runner", "buildTests", [400, 1600, 4000, 10_000], 1],
  ["hive_mind", "subagents", [100, 400, 800, 2000], 1],
];

type Tiers = [
  Partial<AnnualFacts>,
  Partial<AnnualFacts>,
  Partial<AnnualFacts>,
  Partial<AnnualFacts>,
];

const multiCondition: [AnnualBadgeId, Tiers][] = [
  [
    "cache_master",
    [
      { cacheHitRate: 0.7 },
      { cacheHitRate: 0.85, totalTokens: 2 * YI },
      { cacheHitRate: 0.92, totalTokens: 20 * YI },
      { cacheHitRate: 0.96, totalTokens: 100 * YI },
    ],
  ],
  [
    "frugal_mix",
    [
      { lightModelShare: 0.05, totalTokens: 2 * YI },
      { lightModelShare: 0.1, totalTokens: 2 * YI },
      { lightModelShare: 0.2, totalTokens: 2 * YI },
      { lightModelShare: 0.35, totalTokens: 2 * YI },
    ],
  ],
  [
    "steady_hand",
    [
      { commandSuccessRate: 0.85, commands: 2000 },
      { commandSuccessRate: 0.9, commands: 10_000 },
      { commandSuccessRate: 0.93, commands: 40_000 },
      { commandSuccessRate: 0.96, commands: 100_000 },
    ],
  ],
  [
    "green_build",
    [
      { buildTestPassRate: 0.55, buildTests: 200 },
      { buildTestPassRate: 0.62, buildTests: 1000 },
      { buildTestPassRate: 0.7, buildTests: 4000 },
      { buildTestPassRate: 0.8, buildTests: 10_000 },
    ],
  ],
  [
    "skill_collector",
    [
      { skills: 10 },
      { skills: 20, skillCalls: 400 },
      { skills: 50, skillCalls: 2000 },
      { skills: 80, skillCalls: 4000 },
    ],
  ],
  [
    "mcp_conductor",
    [
      { mcpServers: 2, mcpCalls: 400 },
      { mcpServers: 5, mcpCalls: 2000 },
      { mcpServers: 10, mcpCalls: 6000, mcpSuccessRate: 0.92 },
      { mcpServers: 20, mcpCalls: 20_000, mcpSuccessRate: 0.96 },
    ],
  ],
];

const isShare = (metric: string) => /Share|Rate/.test(metric);

describe("annual badges", () => {
  it("covers all 23 badges with threshold tests", () => {
    const covered = [
      ...singleMetric.map(([id]) => id),
      ...multiCondition.map(([id]) => id),
    ];
    expect(new Set(covered)).toEqual(
      new Set(evaluateBadges(zeroFacts).map((b) => b.id)),
    );
    expect(covered).toHaveLength(23);
  });

  it.each(singleMetric)(
    "%s lights each tier exactly at its threshold and not just below",
    (id, metric, targets, step) => {
      targets.forEach((target, index) => {
        expect(badgeOf(id, { [metric]: target }).tierIndex).toBe(index + 1);
        expect(badgeOf(id, { [metric]: target - step }).tierIndex).toBe(index);
      });
    },
  );

  it.each(multiCondition)("%s needs every condition of a tier", (id, tiers) => {
    tiers.forEach((facts, index) => {
      expect(badgeOf(id, facts).tierIndex).toBe(index + 1);
      for (const [metric, value] of Object.entries(facts)) {
        const step = isShare(metric) ? 0.001 : 1;
        expect(
          badgeOf(id, { ...facts, [metric]: (value ?? 0) - step }).tierIndex,
        ).toBeLessThan(index + 1);
      }
    });
  });

  // 某一项已经到炫彩，另一项只够低档：停在低档
  it.each<[AnnualBadgeId, Partial<AnnualFacts>, number]>([
    ["cache_master", { cacheHitRate: 0.99, totalTokens: 2 * YI - 1 }, 1],
    ["cache_master", { cacheHitRate: 0.86, totalTokens: 300 * YI }, 2],
    ["frugal_mix", { lightModelShare: 0.9, totalTokens: 2 * YI - 1 }, 0],
    ["steady_hand", { commandSuccessRate: 0.99, commands: 1999 }, 0],
    ["steady_hand", { commandSuccessRate: 0.91, commands: 200_000 }, 2],
    ["green_build", { buildTestPassRate: 0.9, buildTests: 999 }, 1],
    ["skill_collector", { skills: 90, skillCalls: 399 }, 1],
    ["skill_collector", { skills: 9, skillCalls: 9000 }, 0],
    [
      "mcp_conductor",
      { mcpServers: 30, mcpCalls: 30_000, mcpSuccessRate: 0.91 },
      2,
    ],
  ])("%s stops at the first tier that fails (%o)", (id, facts, tierIndex) => {
    expect(badgeOf(id, facts).tierIndex).toBe(tierIndex);
  });

  it("reports the furthest-away condition and caps the bar at 95%", () => {
    const mcp = badgeOf("mcp_conductor", {
      mcpServers: 9,
      mcpCalls: 3000,
      mcpSuccessRate: 0.95,
    });
    expect(mcp.next).toMatchObject({
      tier: "gold",
      progress: 0.5,
      worst: { metric: "mcpCalls", target: 6000, gap: 3000 },
    });
    expect(mcp.next?.conditions).toHaveLength(3);

    expect(badgeOf("active_days", { activeDays: 259 }).next?.progress).toBe(
      0.95,
    );
    expect(badgeOf("active_days", { activeDays: 260 }).next).toBeNull();
  });

  it("marks badges without collected data as locked and unavailable", () => {
    const badge = badgeOf("night_owl", { nightShare: null });
    expect(badge).toMatchObject({
      tier: "locked",
      available: false,
      current: [],
      next: null,
    });
  });

  it("changes level exactly at the cumulative XP threshold", () => {
    expect(resolveAnnualLevel(1079)).toMatchObject({
      level: 8,
      titleId: "expert",
      xpToNext: 1,
      nextTitleId: "master",
    });
    expect(resolveAnnualLevel(1080)).toMatchObject({
      level: 9,
      titleId: "master",
    });
    expect(resolveAnnualLevel(0)).toMatchObject({
      level: 1,
      titleId: "trainee",
      xpToNext: 30,
      progress: 0,
    });
  });

  it("showcases 12 badges by tier, then progress, with uncollected ones last", () => {
    const summary = summarizeBadges(
      evaluateBadges({
        ...zeroFacts,
        nightShare: null,
        morningShare: null,
        activeDays: 260, // 炫彩
        longestStreak: 30, // 金，进度 0.5
        totalTokens: 180 * YI, // 金，进度 0.75
        outputTokens: 0.2 * YI, // 铜
        usedModels: 4, // 待点亮，进度 0.8
      }),
    );
    expect(summary.total).toBe(23);
    expect(summary.showcase).toHaveLength(12);
    expect(summary.showcase.slice(0, 5).map((b) => b.id)).toEqual([
      "active_days",
      "token_whale",
      "daily_streak",
      "output_master",
      "model_taster",
    ]);
    expect(summary.showcase.every((b) => b.available)).toBe(true);
    expect(summary.lit).toBe(4);
    expect(summary.tierCounts).toEqual({
      locked: 19,
      bronze: 1,
      silver: 0,
      gold: 2,
      prismatic: 1,
    });
    expect(summary.level.xp).toBe(210);
  });
});
