import { aggregateSummaries } from "../UsageHero";
import {
  getAggregateTokensPerSecond,
  parseFiniteNumber,
  formatTokensPerSecond,
} from "../format";
import type {
  DailyStats,
  ModelStats,
  ProviderStats,
  UsageSummary,
  UsageSummaryByApp,
} from "@/types/usage";

const DAY_MS = 24 * 60 * 60 * 1000;
const TOKENS_PER_BOOK = 400_000;

export type AnnualPersonaId =
  | "cacheAlchemist"
  | "polyglotConductor"
  | "marathonBuilder"
  | "weekendMaverick"
  | "hyperscaleArchitect"
  | "sparkExplorer";

export type AnnualPosterThemeId = "ember" | "acid" | "aurora";

export interface AnnualMonthPoint {
  monthIndex: number; // 0..11
  tokens: number;
  requests: number;
  costUsd: number;
  activeDays: number;
  ratio: number; // 0..1 relative to peak month
}

export interface AnnualWeekdayPoint {
  weekdayIndex: number; // 0 = Monday .. 6 = Sunday
  tokens: number;
  requests: number;
  activeDays: number;
  ratio: number; // 0..1 relative to peak weekday
}

export interface AnnualPeakDay {
  dateKey: string; // YYYY-MM-DD
  dateLabel: string; // YYYY.MM.DD
  shortDateLabel: string; // MM.DD
  tokens: number;
  requests: number;
}

export interface AnnualTopModel {
  model: string;
  tokens: number;
  requests: number;
  share: number; // 0..1 share of total model tokens
  barRatio: number; // 0..1 relative to #1 model
  tps: string | null;
}

export interface AnnualTopApp {
  appType: string;
  tokens: number;
  requests: number;
  share: number; // 0..1 share of total app tokens
}

export interface AnnualPersonaTrait {
  key:
    | "cacheHit"
    | "modelVariety"
    | "streak"
    | "weekend"
    | "scale"
    | "activeDays"
    | "topApp";
  value: string;
}

export interface AnnualReportData {
  year: number;
  isEmpty: boolean;
  summary: UsageSummary;
  prevSummary: UsageSummary;
  yoyTokensPercent: number | null;
  equivalentBooks: number;
  firstActiveDate: string | null; // YYYY.MM.DD
  activeDays: number;
  longestStreak: number;
  currentStreak: number;
  monthly: AnnualMonthPoint[];
  peakMonth: AnnualMonthPoint | null;
  peakDay: AnnualPeakDay | null;
  weekdays: AnnualWeekdayPoint[];
  peakWeekday: AnnualWeekdayPoint | null;
  weekendShare: number; // 0..1
  topModels: AnnualTopModel[];
  distinctModelCount: number;
  topApps: AnnualTopApp[];
  distinctProviderCount: number;
  topProviderName: string | null;
  personaId: AnnualPersonaId;
  personaTraits: AnnualPersonaTrait[];
}

export interface BuildAnnualReportInput {
  year: number;
  nowMs?: number;
  summaryByApp: UsageSummaryByApp[];
  prevSummaryByApp: UsageSummaryByApp[];
  dailyTrends: DailyStats[];
  modelStats: ModelStats[];
  providerStats: ProviderStats[];
}

interface ParsedLocalDate {
  year: number;
  monthIndex: number; // 0..11
  day: number; // 1..31
  key: string; // YYYY-MM-DD
  label: string; // YYYY.MM.DD
  shortLabel: string; // MM.DD
  weekdayIndex: number; // 0 = Mon .. 6 = Sun
  utcMidnightMs: number;
}

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

function parseDailyDate(raw: string): ParsedLocalDate | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})/.exec(raw.trim());
  if (!match) return null;
  const year = Number(match[1]);
  const month = Number(match[2]);
  const day = Number(match[3]);
  if (
    !Number.isInteger(year) ||
    !Number.isInteger(month) ||
    !Number.isInteger(day) ||
    month < 1 ||
    month > 12 ||
    day < 1 ||
    day > 31
  ) {
    return null;
  }
  const localDate = new Date(year, month - 1, day);
  if (
    localDate.getFullYear() !== year ||
    localDate.getMonth() !== month - 1 ||
    localDate.getDate() !== day
  ) {
    return null;
  }
  const mm = pad2(month);
  const dd = pad2(day);
  return {
    year,
    monthIndex: month - 1,
    day,
    key: `${year}-${mm}-${dd}`,
    label: `${year}.${mm}.${dd}`,
    shortLabel: `${mm}.${dd}`,
    weekdayIndex: (localDate.getDay() + 6) % 7,
    utcMidnightMs: Date.UTC(year, month - 1, day),
  };
}

function utcDaysBetween(fromUtcMs: number, toUtcMs: number): number {
  return Math.round((toUtcMs - fromUtcMs) / DAY_MS);
}

/** 按本地日历计算指定年份的秒级时间戳起止范围（当年截断到当前时刻）。 */
export function getYearTimestampBounds(
  year: number,
  nowMs: number = Date.now(),
): { startDate: number; endDate: number } {
  const start = new Date(year, 0, 1, 0, 0, 0, 0);
  const endOfYear = new Date(year, 11, 31, 23, 59, 59, 999);
  const startDate = Math.floor(start.getTime() / 1000);
  const endOfYearSec = Math.floor(endOfYear.getTime() / 1000);
  const nowDate = new Date(nowMs);
  const endDate =
    year === nowDate.getFullYear()
      ? Math.max(startDate, Math.min(endOfYearSec, Math.floor(nowMs / 1000)))
      : endOfYearSec;
  return { startDate, endDate };
}

/** 计算对比上一年（year - 1）的秒级时间戳起止范围：查看当年时截断到上一年同月同日同时刻（闰日回落到 2 月 28 日），查看往年时取去年全年。 */
export function getPreviousYearTimestampBounds(
  year: number,
  nowMs: number = Date.now(),
): { startDate: number; endDate: number } {
  const prevYear = year - 1;
  const nowDate = new Date(nowMs);
  if (year !== nowDate.getFullYear()) {
    return getYearTimestampBounds(prevYear, nowMs);
  }
  const start = new Date(prevYear, 0, 1, 0, 0, 0, 0);
  const endOfPrevYear = new Date(prevYear, 11, 31, 23, 59, 59, 999);
  const daysInPrevMonth = new Date(
    prevYear,
    nowDate.getMonth() + 1,
    0,
  ).getDate();
  const clampedDay = Math.min(nowDate.getDate(), daysInPrevMonth);
  const sameMoment = new Date(
    prevYear,
    nowDate.getMonth(),
    clampedDay,
    nowDate.getHours(),
    nowDate.getMinutes(),
    nowDate.getSeconds(),
    nowDate.getMilliseconds(),
  );
  const startDate = Math.floor(start.getTime() / 1000);
  const endDate = Math.max(
    startDate,
    Math.min(
      Math.floor(endOfPrevYear.getTime() / 1000),
      Math.floor(sameMoment.getTime() / 1000),
    ),
  );
  return { startDate, endDate };
}

/** 基于最早记录日期生成可选年份（降序，至少包含当年）。 */
export function resolveSelectableYears(
  firstDate: string | null | undefined,
  nowMs: number = Date.now(),
): number[] {
  const currentYear = new Date(nowMs).getFullYear();
  const parsed = firstDate ? parseDailyDate(firstDate) : null;
  const earliestYear = parsed
    ? Math.min(parsed.year, currentYear)
    : currentYear;
  const years: number[] = [];
  for (let y = currentYear; y >= earliestYear; y -= 1) {
    years.push(y);
  }
  return years;
}

/**
 * 默认打开哪一年：1 月里上一年有记录就先看上一年（新一年才几天数据，
 * 而年度报告正是在这时候被打开），其余时候看最新一年。
 */
export function resolveDefaultYear(
  years: number[],
  nowMs: number = Date.now(),
): number {
  const now = new Date(nowMs);
  const currentYear = now.getFullYear();
  if (now.getMonth() === 0 && years.includes(currentYear - 1)) {
    return currentYear - 1;
  }
  return years[0] ?? currentYear;
}

// get_usage_trends 返回的 totalTokens 只含新鲜输入 + 输出，不含缓存读写；
// 这里与 UsageTrendChart 保持一致，始终累加四项以对齐年度总量、模型与 CLI 排行口径。
function dailyTokensOf(stat: DailyStats): number {
  return (
    (stat.totalInputTokens || 0) +
    (stat.totalOutputTokens || 0) +
    (stat.totalCacheCreationTokens || 0) +
    (stat.totalCacheReadTokens || 0)
  );
}

export function deriveAnnualPersona(params: {
  cacheHitRate: number;
  distinctModelCount: number;
  longestStreak: number;
  weekendShare: number;
  totalTokens: number;
  activeDays: number;
}): AnnualPersonaId {
  const {
    cacheHitRate,
    distinctModelCount,
    longestStreak,
    weekendShare,
    totalTokens,
    activeDays,
  } = params;

  if (cacheHitRate >= 0.72 && totalTokens >= 1_000_000) {
    return "cacheAlchemist";
  }
  if (weekendShare >= 0.34 && activeDays >= 10) {
    return "weekendMaverick";
  }
  if (longestStreak >= 21) {
    return "marathonBuilder";
  }
  if (distinctModelCount >= 5) {
    return "polyglotConductor";
  }
  if (totalTokens >= 50_000_000) {
    return "hyperscaleArchitect";
  }
  return "sparkExplorer";
}

function formatCompactPercent(ratio: number): string {
  const pct = Math.max(0, Math.min(100, ratio * 100));
  return `${pct.toFixed(pct >= 99.95 ? 0 : 1)}%`;
}

export function buildAnnualReportData(
  input: BuildAnnualReportInput,
): AnnualReportData {
  const {
    year,
    nowMs = Date.now(),
    summaryByApp,
    prevSummaryByApp,
    dailyTrends,
    modelStats,
    providerStats,
  } = input;

  const summary = aggregateSummaries(summaryByApp.map((item) => item.summary));
  const prevSummary = aggregateSummaries(
    prevSummaryByApp.map((item) => item.summary),
  );

  const yoyTokensPercent =
    prevSummary.realTotalTokens > 0 && summary.realTotalTokens > 0
      ? Math.round(
          ((summary.realTotalTokens - prevSummary.realTotalTokens) /
            prevSummary.realTotalTokens) *
            100,
        )
      : null;

  const equivalentBooks =
    summary.realTotalTokens > 0
      ? Math.max(1, Math.round(summary.realTotalTokens / TOKENS_PER_BOOK))
      : 0;

  // 合并同一天可能重复出现的记录，并仅纳入当前年份且真正活跃的日期
  const activeDayMap = new Map<
    string,
    {
      date: ParsedLocalDate;
      tokens: number;
      requests: number;
      costUsd: number;
    }
  >();

  for (const row of dailyTrends) {
    const parsed = parseDailyDate(row.date);
    if (!parsed || parsed.year !== year) continue;
    const tokens = dailyTokensOf(row);
    const requests = Number.isFinite(row.requestCount) ? row.requestCount : 0;
    const costUsd = parseFiniteNumber(row.totalCost) ?? 0;
    if (tokens <= 0 && requests <= 0) continue;

    const existing = activeDayMap.get(parsed.key);
    if (existing) {
      existing.tokens += tokens;
      existing.requests += requests;
      existing.costUsd += costUsd;
    } else {
      activeDayMap.set(parsed.key, {
        date: parsed,
        tokens,
        requests,
        costUsd,
      });
    }
  }

  const activeDaysSorted = Array.from(activeDayMap.values()).sort(
    (a, b) => a.date.utcMidnightMs - b.date.utcMidnightMs,
  );

  const activeDays = activeDaysSorted.length;
  const firstActiveDate =
    activeDaysSorted.length > 0 ? activeDaysSorted[0].date.label : null;

  // 计算最长连续天数
  let longestStreak = 0;
  let runningStreak = 0;
  let prevUtcMs: number | null = null;
  for (const day of activeDaysSorted) {
    if (
      prevUtcMs != null &&
      utcDaysBetween(prevUtcMs, day.date.utcMidnightMs) === 1
    ) {
      runningStreak += 1;
    } else {
      runningStreak = 1;
    }
    if (runningStreak > longestStreak) longestStreak = runningStreak;
    prevUtcMs = day.date.utcMidnightMs;
  }

  // 计算当前连续天数：仅当所看年份为当年且末次活跃为今天或昨天时才计入
  const nowDate = new Date(nowMs);
  const currentYear = nowDate.getFullYear();
  let currentStreak = 0;
  if (year === currentYear && activeDaysSorted.length > 0) {
    const todayUtcMs = Date.UTC(
      nowDate.getFullYear(),
      nowDate.getMonth(),
      nowDate.getDate(),
    );
    const lastDay = activeDaysSorted[activeDaysSorted.length - 1];
    const gapToToday = utcDaysBetween(lastDay.date.utcMidnightMs, todayUtcMs);
    if (gapToToday === 0 || gapToToday === 1) {
      currentStreak = 1;
      for (let i = activeDaysSorted.length - 2; i >= 0; i -= 1) {
        const diff = utcDaysBetween(
          activeDaysSorted[i].date.utcMidnightMs,
          activeDaysSorted[i + 1].date.utcMidnightMs,
        );
        if (diff === 1) {
          currentStreak += 1;
        } else {
          break;
        }
      }
    }
  }

  // 12 个月聚合与星期节律（Mon..Sun）聚合
  const monthlyRaw = Array.from({ length: 12 }, (_, monthIndex) => ({
    monthIndex,
    tokens: 0,
    requests: 0,
    costUsd: 0,
    activeDays: 0,
  }));
  const weekdaysRaw = Array.from({ length: 7 }, (_, weekdayIndex) => ({
    weekdayIndex,
    tokens: 0,
    requests: 0,
    activeDays: 0,
  }));

  let peakDayRaw: (typeof activeDaysSorted)[number] | null = null;
  let totalDailyTokens = 0;
  let weekendTokens = 0;

  for (const day of activeDaysSorted) {
    const monthBucket = monthlyRaw[day.date.monthIndex];
    monthBucket.tokens += day.tokens;
    monthBucket.requests += day.requests;
    monthBucket.costUsd += day.costUsd;
    monthBucket.activeDays += 1;

    const weekBucket = weekdaysRaw[day.date.weekdayIndex];
    weekBucket.tokens += day.tokens;
    weekBucket.requests += day.requests;
    weekBucket.activeDays += 1;

    totalDailyTokens += day.tokens;
    if (day.date.weekdayIndex >= 5) {
      weekendTokens += day.tokens;
    }

    if (
      !peakDayRaw ||
      day.tokens > peakDayRaw.tokens ||
      (day.tokens === peakDayRaw.tokens && day.requests > peakDayRaw.requests)
    ) {
      peakDayRaw = day;
    }
  }

  const maxMonthTokens = Math.max(0, ...monthlyRaw.map((m) => m.tokens));
  const maxMonthRequests = Math.max(0, ...monthlyRaw.map((m) => m.requests));
  const monthly: AnnualMonthPoint[] = monthlyRaw.map((m) => ({
    ...m,
    ratio:
      maxMonthTokens > 0
        ? m.tokens / maxMonthTokens
        : maxMonthRequests > 0
          ? m.requests / maxMonthRequests
          : 0,
  }));

  const peakMonth =
    activeDays > 0
      ? monthly.reduce((best, cur) => {
          if (cur.tokens > best.tokens) return cur;
          if (cur.tokens === best.tokens && cur.requests > best.requests) {
            return cur;
          }
          return best;
        }, monthly[0])
      : null;

  const maxWeekdayTokens = Math.max(0, ...weekdaysRaw.map((w) => w.tokens));
  const maxWeekdayRequests = Math.max(0, ...weekdaysRaw.map((w) => w.requests));
  const weekdays: AnnualWeekdayPoint[] = weekdaysRaw.map((w) => ({
    ...w,
    ratio:
      maxWeekdayTokens > 0
        ? w.tokens / maxWeekdayTokens
        : maxWeekdayRequests > 0
          ? w.requests / maxWeekdayRequests
          : 0,
  }));

  const peakWeekday =
    activeDays > 0
      ? weekdays.reduce((best, cur) => {
          if (cur.tokens > best.tokens) return cur;
          if (cur.tokens === best.tokens && cur.requests > best.requests) {
            return cur;
          }
          return best;
        }, weekdays[0])
      : null;

  const weekendShare =
    totalDailyTokens > 0 ? weekendTokens / totalDailyTokens : 0;

  const peakDay: AnnualPeakDay | null = peakDayRaw
    ? {
        dateKey: peakDayRaw.date.key,
        dateLabel: peakDayRaw.date.label,
        shortDateLabel: peakDayRaw.date.shortLabel,
        tokens: peakDayRaw.tokens,
        requests: peakDayRaw.requests,
      }
    : null;

  // 合并模型统计（空模型名归一为 "unknown"）
  const modelMap = new Map<
    string,
    {
      model: string;
      tokens: number;
      requests: number;
      speedOutputTokens: number;
      speedGenerationMs: number;
      estSpeedOutputTokens: number;
      estSpeedDurationMs: number;
    }
  >();

  for (const row of modelStats) {
    const normalized = row.model.trim() || "unknown";
    if (row.requestCount <= 0 && row.totalTokens <= 0) continue;
    const existing = modelMap.get(normalized);
    if (existing) {
      existing.tokens += row.totalTokens || 0;
      existing.requests += row.requestCount || 0;
      existing.speedOutputTokens += row.speedOutputTokens ?? 0;
      existing.speedGenerationMs += row.speedGenerationMs ?? 0;
      existing.estSpeedOutputTokens += row.estSpeedOutputTokens ?? 0;
      existing.estSpeedDurationMs += row.estSpeedDurationMs ?? 0;
    } else {
      modelMap.set(normalized, {
        model: normalized,
        tokens: row.totalTokens || 0,
        requests: row.requestCount || 0,
        speedOutputTokens: row.speedOutputTokens ?? 0,
        speedGenerationMs: row.speedGenerationMs ?? 0,
        estSpeedOutputTokens: row.estSpeedOutputTokens ?? 0,
        estSpeedDurationMs: row.estSpeedDurationMs ?? 0,
      });
    }
  }

  const modelsSorted = Array.from(modelMap.values()).sort((a, b) =>
    b.tokens !== a.tokens ? b.tokens - a.tokens : b.requests - a.requests,
  );
  const totalModelTokens = modelsSorted.reduce((sum, m) => sum + m.tokens, 0);
  const topModelTokens = modelsSorted[0]?.tokens ?? 0;
  const distinctModelCount = modelsSorted.length;

  const topModels: AnnualTopModel[] = modelsSorted.slice(0, 5).map((m) => {
    const exactTps = getAggregateTokensPerSecond(
      m.speedOutputTokens,
      m.speedGenerationMs,
    );
    const estTps = getAggregateTokensPerSecond(
      m.estSpeedOutputTokens,
      m.estSpeedDurationMs,
    );
    const tps = formatTokensPerSecond(exactTps ?? estTps);
    return {
      model: m.model,
      tokens: m.tokens,
      requests: m.requests,
      share: totalModelTokens > 0 ? m.tokens / totalModelTokens : 0,
      barRatio: topModelTokens > 0 ? m.tokens / topModelTokens : 0,
      tps,
    };
  });

  // 按应用统计 Top 工具
  const activeApps = summaryByApp
    .filter(
      (item) =>
        item.summary.totalRequests > 0 || item.summary.realTotalTokens > 0,
    )
    .sort((a, b) =>
      b.summary.realTotalTokens !== a.summary.realTotalTokens
        ? b.summary.realTotalTokens - a.summary.realTotalTokens
        : b.summary.totalRequests - a.summary.totalRequests,
    );
  const totalAppTokens = activeApps.reduce(
    (sum, item) => sum + item.summary.realTotalTokens,
    0,
  );
  const topApps: AnnualTopApp[] = activeApps.map((item) => ({
    appType: item.appType,
    tokens: item.summary.realTotalTokens,
    requests: item.summary.totalRequests,
    share:
      totalAppTokens > 0 ? item.summary.realTotalTokens / totalAppTokens : 0,
  }));

  // 活跃供应商去重统计
  const providerTotals = new Map<string, number>();
  for (const row of providerStats) {
    if (row.requestCount <= 0 && row.totalTokens <= 0) continue;
    const name = row.providerName.trim() || "Unknown";
    providerTotals.set(
      name,
      (providerTotals.get(name) ?? 0) + (row.totalTokens || 0),
    );
  }
  const distinctProviderCount = providerTotals.size;
  const topProviderName =
    Array.from(providerTotals.entries()).sort((a, b) => b[1] - a[1])[0]?.[0] ??
    null;

  const personaId = deriveAnnualPersona({
    cacheHitRate: summary.cacheHitRate,
    distinctModelCount,
    longestStreak,
    weekendShare,
    totalTokens: summary.realTotalTokens,
    activeDays,
  });

  const personaTraits: AnnualPersonaTrait[] = [
    {
      key: "cacheHit",
      value: formatCompactPercent(summary.cacheHitRate),
    },
    {
      key: "modelVariety",
      value: String(distinctModelCount),
    },
    {
      key: "streak",
      value: String(longestStreak),
    },
  ];

  const isEmpty =
    summary.totalRequests === 0 &&
    summary.realTotalTokens === 0 &&
    activeDays === 0;

  return {
    year,
    isEmpty,
    summary,
    prevSummary,
    yoyTokensPercent,
    equivalentBooks,
    firstActiveDate,
    activeDays,
    longestStreak,
    currentStreak,
    monthly,
    peakMonth,
    peakDay,
    weekdays,
    peakWeekday,
    weekendShare,
    topModels,
    distinctModelCount,
    topApps,
    distinctProviderCount,
    topProviderName,
    personaId,
    personaTraits,
  };
}
