import type { UsageRangePreset, UsageRangeSelection } from "@/types/usage";

const DAY_SECONDS = 24 * 60 * 60;
const DAY_MS = DAY_SECONDS * 1000;

/** 后端 `rollup_and_prune(30)` 会在 30 天后合并原始请求明细并仅保留每日汇总 */
export const USAGE_RAW_RETENTION_DAYS = 30;
/** 按小时查看趋势允许的最长范围：7 天（与后端 USAGE_HOURLY_MAX_RANGE_SECONDS 一致） */
const USAGE_HOURLY_MAX_RANGE_SECONDS = 7 * DAY_SECONDS;

export interface ResolvedUsageRange {
  startDate: number;
  endDate: number;
}

function getStartOfLocalDayDate(nowMs: number): Date {
  const date = new Date(nowMs);
  return new Date(date.getFullYear(), date.getMonth(), date.getDate());
}

function getPresetLookbackStart(
  preset: Exclude<UsageRangePreset, "today" | "1d" | "all" | "custom">,
  nowMs: number,
): number {
  const dayCount = preset === "7d" ? 7 : preset === "14d" ? 14 : 30;
  // 按本地日历往前数天：直接减 N×24h 跨夏令时切换会落到相邻日期。
  // 用年月日重新构造，目标日的午夜也按当天日首算（午夜被夏令时跳过的时区不带上今天的时分）
  const now = new Date(nowMs);
  const start = new Date(
    now.getFullYear(),
    now.getMonth(),
    now.getDate() - (dayCount - 1),
  );
  return Math.floor(start.getTime() / 1000);
}

export function resolveUsageRange(
  selection: UsageRangeSelection,
  nowMs: number = Date.now(),
): ResolvedUsageRange {
  const endDate = Math.floor(nowMs / 1000);

  switch (selection.preset) {
    case "today":
      return {
        startDate: Math.floor(getStartOfLocalDayDate(nowMs).getTime() / 1000),
        endDate,
      };
    case "1d":
      return {
        startDate: endDate - DAY_SECONDS,
        endDate,
      };
    case "7d":
    case "14d":
    case "30d":
      return {
        startDate: getPresetLookbackStart(selection.preset, nowMs),
        endDate,
      };
    // 全部：从最早的记录算起，汇总和明细表按全量统计
    case "all":
      return { startDate: 0, endDate };
    case "custom": {
      const startDate = selection.customStartDate ?? endDate - DAY_SECONDS;
      const customEndDate = selection.liveEndTime
        ? endDate
        : (selection.customEndDate ?? endDate);
      return {
        startDate,
        endDate: customEndDate,
      };
    }
  }
}

export function getUsageRangePresetLabel(
  preset: UsageRangePreset,
  t: (key: string, options?: { defaultValue?: string }) => string,
): string {
  switch (preset) {
    case "today":
      return t("usage.presetToday", { defaultValue: "当天" });
    case "1d":
      return t("usage.preset1d", { defaultValue: "1d" });
    case "7d":
      return t("usage.preset7d", { defaultValue: "7d" });
    case "14d":
      return t("usage.preset14d", { defaultValue: "14d" });
    case "30d":
      return t("usage.preset30d", { defaultValue: "30d" });
    case "all":
      return t("usage.presetAll", { defaultValue: "全部" });
    case "custom":
      return t("usage.customRange", { defaultValue: "日历筛选" });
  }
}

/** 区间起点所在本地自然日是否还在最近 30 个本地自然日的原始明细保留期内 */
export function isWithinUsageRawRetention(
  startDateSeconds: number,
  nowMs: number = Date.now(),
): boolean {
  const start = new Date(startDateSeconds * 1000);
  const now = new Date(nowMs);
  const days = Math.round(
    (Date.UTC(now.getFullYear(), now.getMonth(), now.getDate()) -
      Date.UTC(start.getFullYear(), start.getMonth(), start.getDate())) /
      DAY_MS,
  );
  return days < USAGE_RAW_RETENTION_DAYS;
}

/**
 * 是否展示「按小时 / 按天」切换：
 * 范围在 24 小时以上、7 天以内，且区间完全落在最近 30 天原始明细保留期内。
 * 后端还会在范围触及已归档的每日汇总时自动回退按天并返回实际粒度。
 */
export function canToggleUsageTrendGranularity(
  startDateSeconds: number,
  endDateSeconds: number,
  nowMs: number = Date.now(),
): boolean {
  const duration = endDateSeconds - startDateSeconds;
  return (
    duration > DAY_SECONDS &&
    duration <= USAGE_HOURLY_MAX_RANGE_SECONDS &&
    isWithinUsageRawRetention(startDateSeconds, nowMs)
  );
}
