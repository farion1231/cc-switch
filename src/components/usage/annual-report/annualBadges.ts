import type {
  AnnualBadge,
  AnnualBadgeCondition,
  AnnualBadgeId,
  AnnualBadges,
  AnnualBadgeTier,
  AnnualLevel,
  AnnualLevelTitleId,
  AnnualMetricId,
  AnnualValueUnit,
} from "./annualReportTypes";

/** null = 这项数据还没开始累计 */
export type AnnualFacts = Record<AnnualMetricId, number | null>;

const TIERS: readonly Exclude<AnnualBadgeTier, "locked">[] = [
  "bronze",
  "silver",
  "gold",
  "prismatic",
];
const TIER_XP: Record<AnnualBadgeTier, number> = {
  locked: 0,
  bronze: 10,
  silver: 25,
  gold: 50,
  prismatic: 100,
};
const SHOWCASE_SIZE = 12;
/** 没达标时进度条最多画到这里，避免看着像满了 */
const MAX_PENDING_PROGRESS = 0.95;

interface BadgeMetric {
  metric: AnnualMetricId;
  unit: AnnualValueUnit;
  /** 铜、银、金、炫彩的门槛；null = 这一档不看这项 */
  targets: readonly [
    number | null,
    number | null,
    number | null,
    number | null,
  ];
  /** 只作门槛，不在当前值里显示 */
  gateOnly?: boolean;
}

interface BadgeRule {
  id: AnnualBadgeId;
  /** 第一项没有数据时，整枚徽章算没有数据 */
  metrics: readonly BadgeMetric[];
}

const WAN = 10_000;
const YI = 100_000_000;

// 每枚徽章四档门槛：铜、银、金、炫彩
const ANNUAL_BADGE_RULES: readonly BadgeRule[] = [
  {
    id: "token_whale",
    metrics: [
      {
        metric: "totalTokens",
        unit: "tokens",
        targets: [10 * YI, 60 * YI, 120 * YI, 240 * YI],
      },
    ],
  },
  {
    id: "active_days",
    metrics: [
      { metric: "activeDays", unit: "days", targets: [60, 120, 180, 260] },
    ],
  },
  {
    id: "daily_streak",
    metrics: [
      { metric: "longestStreak", unit: "days", targets: [7, 14, 30, 60] },
    ],
  },
  {
    id: "week_regular",
    metrics: [
      { metric: "activeWeeks", unit: "weeks", targets: [12, 20, 30, 44] },
    ],
  },
  {
    id: "output_master",
    metrics: [
      {
        metric: "outputTokens",
        unit: "tokens",
        targets: [2000 * WAN, 6000 * WAN, YI, 3 * YI],
      },
    ],
  },
  {
    id: "cache_master",
    metrics: [
      {
        metric: "cacheHitRate",
        unit: "ratio",
        targets: [0.7, 0.85, 0.92, 0.96],
      },
      {
        metric: "totalTokens",
        unit: "tokens",
        targets: [null, 2 * YI, 20 * YI, 100 * YI],
        gateOnly: true,
      },
    ],
  },
  {
    id: "peak_day",
    metrics: [
      {
        metric: "peakDayTokens",
        unit: "tokens",
        targets: [5000 * WAN, 2 * YI, 4 * YI, 7 * YI],
      },
    ],
  },
  {
    id: "model_sommelier",
    metrics: [
      { metric: "regularModels", unit: "count", targets: [3, 6, 10, 15] },
    ],
  },
  {
    id: "model_taster",
    metrics: [
      { metric: "usedModels", unit: "count", targets: [5, 12, 25, 40] },
    ],
  },
  {
    id: "tool_hopper",
    metrics: [{ metric: "regularTools", unit: "count", targets: [2, 4, 6, 8] }],
  },
  {
    id: "multi_tool_day",
    metrics: [
      { metric: "multiToolDays", unit: "days", targets: [6, 20, 40, 100] },
    ],
  },
  {
    id: "frugal_mix",
    metrics: [
      {
        metric: "lightModelShare",
        unit: "ratio",
        targets: [0.05, 0.1, 0.2, 0.35],
      },
      {
        metric: "totalTokens",
        unit: "tokens",
        targets: [2 * YI, 2 * YI, 2 * YI, 2 * YI],
        gateOnly: true,
      },
    ],
  },
  {
    id: "weekend_warrior",
    metrics: [
      {
        metric: "weekendShare",
        unit: "ratio",
        targets: [0.1, 0.2, 0.3, 0.4],
      },
    ],
  },
  {
    id: "night_owl",
    metrics: [
      {
        metric: "nightShare",
        unit: "ratio",
        targets: [0.05, 0.12, 0.2, 0.3],
      },
    ],
  },
  {
    id: "early_bird",
    metrics: [
      {
        metric: "morningShare",
        unit: "ratio",
        targets: [0.03, 0.08, 0.15, 0.25],
      },
    ],
  },
  {
    id: "terminal_ninja",
    metrics: [
      {
        metric: "commands",
        unit: "count",
        targets: [WAN, 3 * WAN, 6 * WAN, 16 * WAN],
      },
    ],
  },
  {
    id: "commit_crafter",
    metrics: [
      { metric: "commits", unit: "count", targets: [100, 400, 1200, 3000] },
    ],
  },
  {
    id: "test_runner",
    metrics: [
      { metric: "buildTests", unit: "count", targets: [400, 1600, 4000, WAN] },
    ],
  },
  {
    id: "steady_hand",
    metrics: [
      {
        metric: "commandSuccessRate",
        unit: "ratio",
        targets: [0.85, 0.9, 0.93, 0.96],
      },
      {
        metric: "commands",
        unit: "count",
        targets: [2000, WAN, 4 * WAN, 10 * WAN],
      },
    ],
  },
  {
    id: "green_build",
    metrics: [
      {
        metric: "buildTestPassRate",
        unit: "ratio",
        targets: [0.55, 0.62, 0.7, 0.8],
      },
      { metric: "buildTests", unit: "count", targets: [200, 1000, 4000, WAN] },
    ],
  },
  {
    id: "hive_mind",
    metrics: [
      { metric: "subagents", unit: "count", targets: [100, 400, 800, 2000] },
    ],
  },
  {
    id: "skill_collector",
    metrics: [
      { metric: "skills", unit: "count", targets: [10, 20, 50, 80] },
      { metric: "skillCalls", unit: "count", targets: [null, 400, 2000, 4000] },
    ],
  },
  {
    id: "mcp_conductor",
    metrics: [
      { metric: "mcpServers", unit: "count", targets: [2, 5, 10, 20] },
      {
        metric: "mcpCalls",
        unit: "count",
        targets: [400, 2000, 6000, 2 * WAN],
      },
      {
        metric: "mcpSuccessRate",
        unit: "ratio",
        targets: [null, null, 0.92, 0.96],
      },
    ],
  },
];

function conditionsAt(
  rule: BadgeRule,
  facts: AnnualFacts,
  tier: number,
): AnnualBadgeCondition[] {
  return rule.metrics.flatMap(({ metric, unit, targets }) => {
    const target = targets[tier];
    if (target == null) return [];
    const value = facts[metric] ?? 0;
    return [{ metric, unit, value, target, gap: Math.max(0, target - value) }];
  });
}

const isMet = (condition: AnnualBadgeCondition) =>
  condition.value >= condition.target;
const ratioOf = (condition: AnnualBadgeCondition) =>
  condition.value / condition.target;

function evaluateBadge(rule: BadgeRule, facts: AnnualFacts): AnnualBadge {
  if (facts[rule.metrics[0].metric] == null) {
    return {
      id: rule.id,
      tier: "locked",
      tierIndex: 0,
      xp: 0,
      available: false,
      current: [],
      next: null,
    };
  }

  // 逐档通过：前一档没过，后面不算
  let tierIndex: AnnualBadge["tierIndex"] = 0;
  while (tierIndex < 4 && conditionsAt(rule, facts, tierIndex).every(isMet)) {
    tierIndex = (tierIndex + 1) as AnnualBadge["tierIndex"];
  }

  let next: AnnualBadge["next"] = null;
  const nextTier = TIERS[tierIndex as number];
  if (nextTier) {
    const conditions = conditionsAt(rule, facts, tierIndex);
    const worst = conditions.reduce((a, b) =>
      ratioOf(b) < ratioOf(a) ? b : a,
    );
    next = {
      tier: nextTier,
      progress: Math.min(MAX_PENDING_PROGRESS, Math.max(0, ratioOf(worst))),
      conditions,
      worst,
    };
  }

  const tier = tierIndex === 0 ? "locked" : TIERS[tierIndex - 1];
  return {
    id: rule.id,
    tier,
    tierIndex,
    xp: TIER_XP[tier],
    available: true,
    current: rule.metrics.flatMap(({ metric, unit, gateOnly }) => {
      const value = facts[metric];
      return gateOnly || value == null ? [] : [{ metric, unit, value }];
    }),
    next,
  };
}

/** 全部徽章，按规则表的顺序 */
export function evaluateBadges(facts: AnnualFacts): AnnualBadge[] {
  return ANNUAL_BADGE_RULES.map((rule) => evaluateBadge(rule, facts));
}

const LEVEL_TITLES: readonly [number, AnnualLevelTitleId][] = [
  [13, "legend"],
  [11, "grandmaster"],
  [9, "master"],
  [7, "expert"],
  [5, "artisan"],
  [3, "apprentice"],
];

function titleOf(level: number): AnnualLevelTitleId {
  return LEVEL_TITLES.find(([from]) => level >= from)?.[1] ?? "trainee";
}

/** 升到 Lv.N 累计需要的 XP */
const xpForLevel = (level: number) => 15 * level * (level - 1);

export function resolveAnnualLevel(xp: number): AnnualLevel {
  let level = 1;
  while (xp >= xpForLevel(level + 1)) level += 1;
  const start = xpForLevel(level);
  const end = xpForLevel(level + 1);
  return {
    level,
    titleId: titleOf(level),
    xp,
    xpToNext: end - xp,
    nextTitleId: titleOf(level + 1),
    progress: (xp - start) / (end - start),
  };
}

export function summarizeBadges(badges: AnnualBadge[]): AnnualBadges {
  const tierCounts: Record<AnnualBadgeTier, number> = {
    locked: 0,
    bronze: 0,
    silver: 0,
    gold: 0,
    prismatic: 0,
  };
  for (const badge of badges) tierCounts[badge.tier] += 1;

  // 先按档位，再按离下一档的进度；没有数据的排在最后
  const showcase = [...badges]
    .sort(
      (a, b) =>
        b.tierIndex - a.tierIndex ||
        Number(b.available) - Number(a.available) ||
        (b.next?.progress ?? 0) - (a.next?.progress ?? 0),
    )
    .slice(0, SHOWCASE_SIZE);

  return {
    showcase,
    total: badges.length,
    lit: badges.length - tierCounts.locked,
    tierCounts,
    level: resolveAnnualLevel(badges.reduce((sum, b) => sum + b.xp, 0)),
  };
}
