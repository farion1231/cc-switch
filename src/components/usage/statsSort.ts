import { useCallback, useMemo, useState } from "react";
import { getAggregateTokensPerSecond, parseFiniteNumber } from "./format";
import {
  CODEX_SPEED_TIERS,
  type CodexSpeedTier,
  type ModelStats,
} from "@/types/usage";
import type { CacheTotals, SpeedTotals } from "./statsColumns";

/**
 * 供应商 / 模型统计表的表头排序（两张表共用，交互一致）。
 * 只在界面里记着：每次进页面都回到默认的「请求数从多到少」，不写 localStorage。
 */
export type StatsSortKey =
  | "name"
  | "requests"
  | "cost"
  | "tokens"
  | "hitRate"
  | "successRate"
  | "speed"
  | CodexSpeedTier
  | "firstToken";

export type StatsSortDirection = "asc" | "desc";

export interface StatsSort {
  key: StatsSortKey;
  direction: StatsSortDirection;
}

export const DEFAULT_STATS_SORT: StatsSort = {
  key: "requests",
  direction: "desc",
};

/** 两张统计表的行都有的字段 */
export type StatsSortRow = CacheTotals &
  SpeedTotals &
  Pick<ModelStats, "codexSpeeds"> & {
    requestCount: number;
    totalTokens: number;
    totalCost: string;
    successRate: number;
  };

/**
 * 头一次点某列时的方向：「好的在前」。
 * 数量类（请求数、费用、Tokens、命中率、成功率、速度）多的在前；首字越快越好，小的在前；名称 A→Z。
 */
const FIRST_DIRECTION: Record<StatsSortKey, StatsSortDirection> = {
  name: "asc",
  requests: "desc",
  cost: "desc",
  tokens: "desc",
  hitRate: "desc",
  successRate: "desc",
  speed: "desc",
  standard: "desc",
  fast: "desc",
  ultrafast: "desc",
  firstToken: "asc",
};

/** 点了某列之后的排序：换列按该列的首次方向，点同一列就反过来。 */
export function nextStatsSort(
  current: StatsSort,
  key: StatsSortKey,
): StatsSort {
  if (current.key !== key) {
    return { key, direction: FIRST_DIRECTION[key] };
  }
  return {
    key,
    direction: current.direction === "asc" ? "desc" : "asc",
  };
}

function nonNegative(value: unknown): number | null {
  const num = parseFiniteNumber(value);
  return num != null && num >= 0 ? num : null;
}

/**
 * 某列用来比较的数值，口径和单元格显示一致；单元格显示「—」的返回 null。
 * 速度、首字：有精确值用精确值，否则用会话日志的估算值（显示时带 ≈ 的那个）。
 */
export function getStatsSortValue(
  stat: StatsSortRow,
  key: Exclude<StatsSortKey, "name">,
): number | null {
  switch (key) {
    case "requests":
      return stat.requestCount;
    case "cost":
      return parseFiniteNumber(stat.totalCost);
    case "tokens":
      return stat.totalTokens;
    case "hitRate":
      return stat.cacheableInputTokens > 0
        ? stat.cacheReadTokens / stat.cacheableInputTokens
        : null;
    case "successRate":
      return stat.successRate;
    case "speed":
    case "standard":
    case "fast":
    case "ultrafast": {
      const totals = key === "speed" ? stat : stat.codexSpeeds?.[key];
      if (!totals) return null;
      return (
        getAggregateTokensPerSecond(
          totals.speedOutputTokens,
          totals.speedGenerationMs,
        ) ??
        getAggregateTokensPerSecond(
          totals.estSpeedOutputTokens,
          totals.estSpeedDurationMs,
        )
      );
    }
    case "firstToken":
      return (
        nonNegative(stat.firstTokenMedianMs) ??
        nonNegative(stat.estFirstTokenMedianMs)
      );
  }
}

const nameCollator = new Intl.Collator(undefined, {
  numeric: true,
  sensitivity: "base",
});

/**
 * 排好序的新数组（不动传进来的数组，它是查询缓存里的数据）。
 * 没有值（显示「—」）的行不论升序降序都排在最后；值相同时按请求数从多到少、再按名称，顺序稳定。
 */
export function sortStatsRows<T extends StatsSortRow>(
  rows: readonly T[],
  sort: StatsSort,
  getName: (row: T) => string,
): T[] {
  const sign = sort.direction === "asc" ? 1 : -1;
  const byName = (a: T, b: T) => nameCollator.compare(getName(a), getName(b));
  const tieBreak = (a: T, b: T) =>
    b.requestCount - a.requestCount || byName(a, b);

  return [...rows].sort((a, b) => {
    if (sort.key === "name") {
      return sign * byName(a, b) || b.requestCount - a.requestCount;
    }
    const va = getStatsSortValue(a, sort.key);
    const vb = getStatsSortValue(b, sort.key);
    if (va == null || vb == null) {
      if (va == null && vb == null) return tieBreak(a, b);
      return va == null ? 1 : -1;
    }
    return sign * (va - vb) || tieBreak(a, b);
  });
}

/** 表格用：当前排序、排好的行、点表头的回调。getName 要是稳定的引用（useCallback）。 */
export function useStatsSort<T extends StatsSortRow>(
  stats: readonly T[] | undefined,
  getName: (row: T) => string,
  codexTiers: readonly CodexSpeedTier[] = [],
) {
  const [selected, setSort] = useState<StatsSort>(DEFAULT_STATS_SORT);
  // 筛选或刷新后原来排序的速度档可能消失，不能按看不见的列排序。
  const sort = CODEX_SPEED_TIERS.some(
    (tier) => selected.key === tier && !codexTiers.includes(tier),
  )
    ? DEFAULT_STATS_SORT
    : selected;
  const rows = useMemo(
    () => sortStatsRows(stats ?? [], sort, getName),
    [stats, sort, getName],
  );
  const onSort = useCallback(
    (key: StatsSortKey) => setSort(nextStatsSort(sort, key)),
    [sort],
  );
  return { sort, rows, onSort };
}
