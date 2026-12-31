import { aggregateSummaries } from "../UsageHero";
import {
  getAggregateTokensPerSecond,
  parseFiniteNumber,
  formatTokensPerSecond,
} from "../format";
import { buildHeatThresholds, heatLevelOf, weekdayIndex } from "../heatLevels";
import {
  evaluateBadges,
  summarizeBadges,
  type AnnualFacts,
} from "./annualBadges";
import { buildAnnualPersona } from "./annualPersona";
import type {
  AnnualActivity,
  AnnualActivityCount,
  AnnualHeatmap,
  AnnualHourPoint,
  AnnualHours,
  AnnualMonthPoint,
  AnnualPeakDay,
  AnnualPersonaId,
  AnnualPersonaTrait,
  AnnualReportData,
  AnnualStreakRange,
  AnnualTokenPart,
  AnnualToolRow,
  AnnualTopApp,
  AnnualTopModel,
  AnnualWeekdayPoint,
} from "./annualReportTypes";
import type {
  AgentActivityKind,
  AgentActivitySummary,
  DailyStats,
  ModelStats,
  ProviderStats,
  UsageHourDistribution,
  UsageSummaryByApp,
} from "@/types/usage";

// 旧界面从这里取类型，T04、T06 换掉后删
export type {
  AnnualPersonaId,
  AnnualPosterThemeId,
  AnnualReportData,
} from "./annualReportTypes";

const DAY_MS = 24 * 60 * 60 * 1000;
const TOKENS_PER_BOOK = 400_000;
const REGULAR_MODEL_MIN_TOKENS = 10_000_000;
const REGULAR_TOOL_MIN_REQUESTS = 20;
/** 一天用到这么多个工具才算「多工具日」 */
export const MULTI_TOOL_DAY_MIN_TOOLS = 3;
const MAX_TOOL_ROWS = 4;
const UNKNOWN_MODEL = "unknown";

export interface BuildAnnualReportInput {
  year: number;
  nowMs?: number;
  summaryByApp: UsageSummaryByApp[];
  prevSummaryByApp: UsageSummaryByApp[];
  dailyTrends: DailyStats[];
  modelStats: ModelStats[];
  providerStats: ProviderStats[];
  /** 每个工具各自的按天数据，用来数多工具日；工具不足 3 个时可以为空 */
  dailyTrendsByApp: DailyStats[][];
  hourDistribution: UsageHourDistribution;
  activitySummary: AgentActivitySummary;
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
    weekdayIndex: weekdayIndex(localDate),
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

const shareOf = (part: number, whole: number) => (whole > 0 ? part / whole : 0);

/** 换成一位小数的百分比；最大余数法分配尾差，合计正好 100 */
function toPercentsSummingTo100(shares: number[]): number[] {
  const exact = shares.map((share) => share * 1000);
  const units = exact.map(Math.floor);
  const total = Math.round(exact.reduce((sum, v) => sum + v, 0));
  const missing = total - units.reduce((sum, v) => sum + v, 0);
  exact
    .map((value, index) => ({ index, rest: value - units[index] }))
    .sort((a, b) => b.rest - a.rest)
    .slice(0, missing)
    .forEach(({ index }) => {
      units[index] += 1;
    });
  return units.map((unit) => unit / 10);
}

function dayKeyOf(date: Date): string {
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`;
}

function daysInYear(year: number): number {
  return new Date(year, 1, 29).getMonth() === 1 ? 366 : 365;
}

/** 这一年到 now 为止过了几天（含今天）；往年是全年 */
function elapsedDaysOf(year: number, now: Date): number {
  if (year !== now.getFullYear()) return daysInYear(year);
  return (
    utcDaysBetween(
      Date.UTC(year, 0, 1),
      Date.UTC(year, now.getMonth(), now.getDate()),
    ) + 1
  );
}

function buildHeatmap(
  year: number,
  now: Date,
  activeDayMap: ReadonlyMap<string, { tokens: number; requests: number }>,
): AnnualHeatmap {
  const leading = weekdayIndex(new Date(year, 0, 1));
  const todayKey = dayKeyOf(now);
  const thresholds = buildHeatThresholds(
    Array.from(activeDayMap.values(), (day) =>
      day.tokens > 0 ? day.tokens : null,
    ),
  );
  const days = Array.from({ length: daysInYear(year) }, (_, index) => {
    const date = new Date(year, 0, 1 + index);
    const dateKey = dayKeyOf(date);
    const day = activeDayMap.get(dateKey);
    const tokens = day?.tokens ?? 0;
    return {
      dateKey,
      monthIndex: date.getMonth(),
      weekIndex: Math.floor((leading + index) / 7),
      weekdayIndex: weekdayIndex(date),
      tokens,
      requests: day?.requests ?? 0,
      level: heatLevelOf(tokens > 0 ? tokens : null, thresholds),
      future: dateKey > todayKey,
    };
  });
  return {
    days,
    weekCount: days[days.length - 1].weekIndex + 1,
    monthStarts: days
      .filter((day) => day.dateKey.endsWith("-01"))
      .map(({ monthIndex, weekIndex }) => ({ monthIndex, weekIndex })),
  };
}

/** 从首次使用的月份起、已经过完的月份里用量最少的；不足两个月时没有可比的 */
function findQuietestMonth(
  monthly: AnnualMonthPoint[],
  year: number,
  now: Date,
): AnnualMonthPoint | null {
  const first = monthly.findIndex((month) => month.activeDays > 0);
  if (first === -1) return null;
  let end = 12;
  if (year === now.getFullYear()) {
    const tomorrow = new Date(year, now.getMonth(), now.getDate() + 1);
    const monthDone = tomorrow.getMonth() !== now.getMonth();
    end = now.getMonth() + (monthDone ? 1 : 0);
  }
  const candidates = monthly.slice(first, end);
  if (candidates.length < 2) return null;
  return candidates.reduce((best, cur) =>
    cur.tokens < best.tokens ||
    (cur.tokens === best.tokens && cur.activeDays < best.activeDays)
      ? cur
      : best,
  );
}

function buildHours(distribution: UsageHourDistribution): AnnualHours | null {
  const total = distribution.hours.reduce((sum, h) => sum + h.tokens, 0);
  if (!distribution.from || total <= 0) return null;
  const points: AnnualHourPoint[] = Array.from({ length: 24 }, (_, hour) => {
    const row = distribution.hours.find((h) => h.hour === hour);
    const tokens = row?.tokens ?? 0;
    return {
      hour,
      tokens,
      requests: row?.requests ?? 0,
      share: tokens / total,
    };
  });
  // 含起点、不含终点
  const shareBetween = (from: number, to: number) =>
    points.slice(from, to).reduce((sum, p) => sum + p.tokens, 0) / total;
  return {
    from: distribution.from,
    points,
    busiest: points.reduce((best, cur) =>
      cur.tokens > best.tokens ? cur : best,
    ),
    nightShare: shareBetween(0, 5),
    morningShare: shareBetween(5, 9),
  };
}

function buildActivity(summary: AgentActivitySummary): AnnualActivity | null {
  if (!summary.from || !summary.totals.some((row) => row.total > 0)) {
    return null;
  }
  const countOf = (kind: AgentActivityKind): AnnualActivityCount => {
    const row = summary.totals.find((item) => item.kind === kind);
    const succeeded = row?.succeeded ?? 0;
    const failed = row?.failed ?? 0;
    const known = succeeded + failed;
    return {
      total: row?.total ?? 0,
      succeeded,
      failed,
      successRate: known > 0 ? succeeded / known : null,
    };
  };
  return {
    from: summary.from,
    commands: countOf("command"),
    commits: countOf("git_commit"),
    buildTests: countOf("build_test"),
    mcp: countOf("mcp"),
    mcpServers: summary.mcpServers,
    skill: countOf("skill"),
    skills: summary.skills,
    skillsUsedOnceOrTwice: summary.skillsUsedOnceOrTwice,
    subagents: countOf("subagent"),
  };
}

/** 轻量模型：名字含 haiku、mini、flash、lite、nano；gemini、minimax 里的 mini 不算 */
export function isLightModel(model: string): boolean {
  return /haiku|mini|flash|lite|nano/.test(
    model.toLowerCase().replace(/gemini|minimax/g, ""),
  );
}

function buildToolRows(topApps: AnnualTopApp[]): AnnualToolRow[] {
  const toRow = (app: AnnualTopApp): AnnualToolRow => ({
    ...app,
    toolCount: 1,
  });
  if (topApps.length <= MAX_TOOL_ROWS) return topApps.map(toRow);
  const rest = topApps.slice(MAX_TOOL_ROWS - 1);
  const restTokens = rest.reduce((sum, app) => sum + app.tokens, 0);
  const totalTokens = topApps.reduce((sum, app) => sum + app.tokens, 0);
  return [
    ...topApps.slice(0, MAX_TOOL_ROWS - 1).map(toRow),
    {
      appType: null,
      toolCount: rest.length,
      tokens: restTokens,
      requests: rest.reduce((sum, app) => sum + app.requests, 0),
      share: shareOf(restTokens, totalTokens),
    },
  ];
}

function countMultiToolDays(year: number, byApp: DailyStats[][]): number {
  const toolsPerDay = new Map<string, number>();
  for (const trends of byApp) {
    const used = new Set<string>();
    for (const row of trends) {
      const date = parseDailyDate(row.date);
      if (!date || date.year !== year) continue;
      if (dailyTokensOf(row) > 0 || row.requestCount > 0) used.add(date.key);
    }
    for (const key of used) {
      toolsPerDay.set(key, (toolsPerDay.get(key) ?? 0) + 1);
    }
  }
  return Array.from(toolsPerDay.values()).filter(
    (count) => count >= MULTI_TOOL_DAY_MIN_TOOLS,
  ).length;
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
    dailyTrendsByApp,
    hourDistribution,
    activitySummary,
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
  let longestStreakRange: AnnualStreakRange | null = null;
  let runningStreak = 0;
  let runningStartKey = "";
  let prevUtcMs: number | null = null;
  for (const day of activeDaysSorted) {
    if (
      prevUtcMs != null &&
      utcDaysBetween(prevUtcMs, day.date.utcMidnightMs) === 1
    ) {
      runningStreak += 1;
    } else {
      runningStreak = 1;
      runningStartKey = day.date.key;
    }
    if (runningStreak > longestStreak) {
      longestStreak = runningStreak;
      longestStreakRange = {
        days: runningStreak,
        startKey: runningStartKey,
        endKey: day.date.key,
      };
    }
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
  const monthPercents = toPercentsSummingTo100(
    monthlyRaw.map((m) => shareOf(m.tokens, totalDailyTokens)),
  );
  const monthly: AnnualMonthPoint[] = monthlyRaw.map((m) => ({
    ...m,
    share: shareOf(m.tokens, totalDailyTokens),
    sharePercent: monthPercents[m.monthIndex],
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
    share: shareOf(w.tokens, totalDailyTokens),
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
    const normalized = row.model.trim() || UNKNOWN_MODEL;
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

  const elapsedDays = elapsedDaysOf(year, nowDate);
  const totalCostUsd = parseFiniteNumber(summary.totalCost) ?? 0;
  const tokenParts: AnnualTokenPart[] = (
    [
      ["cacheRead", summary.totalCacheReadTokens],
      ["cacheWrite", summary.totalCacheCreationTokens],
      ["input", summary.totalInputTokens],
      ["output", summary.totalOutputTokens],
    ] as const
  ).map(([id, tokens]) => ({
    id,
    tokens,
    share: shareOf(tokens, summary.realTotalTokens),
  }));
  const lightModelShare = shareOf(
    modelsSorted
      .filter((m) => isLightModel(m.model))
      .reduce((sum, m) => sum + m.tokens, 0),
    totalModelTokens,
  );
  const hours = buildHours(hourDistribution);
  const activity = buildActivity(activitySummary);
  const heatmap = buildHeatmap(year, nowDate, activeDayMap);
  const activeWeeks = new Set(
    heatmap.days
      .filter((day) => activeDayMap.has(day.dateKey))
      .map((day) => day.weekIndex),
  ).size;
  const namedModels = modelsSorted.filter((m) => m.model !== UNKNOWN_MODEL);

  const facts: AnnualFacts = {
    totalTokens: summary.realTotalTokens,
    outputTokens: summary.totalOutputTokens,
    peakDayTokens: peakDay?.tokens ?? 0,
    activeDays,
    longestStreak,
    activeWeeks,
    cacheHitRate: summary.cacheHitRate,
    regularModels: namedModels.filter(
      (m) => m.tokens >= REGULAR_MODEL_MIN_TOKENS,
    ).length,
    usedModels: namedModels.length,
    regularTools: topApps.filter(
      (app) => app.requests >= REGULAR_TOOL_MIN_REQUESTS,
    ).length,
    multiToolDays: countMultiToolDays(year, dailyTrendsByApp),
    lightModelShare,
    topModelShare: topModels[0]?.share ?? 0,
    weekendShare,
    nightShare: hours?.nightShare ?? null,
    morningShare: hours?.morningShare ?? null,
    commands: activity?.commands.total ?? null,
    commandFailures: activity?.commands.failed ?? null,
    commandSuccessRate: activity?.commands.successRate ?? null,
    commits: activity?.commits.succeeded ?? null,
    buildTests: activity?.buildTests.total ?? null,
    buildTestPassRate: activity?.buildTests.successRate ?? null,
    subagents: activity?.subagents.total ?? null,
    skills: activity?.skills ?? null,
    skillCalls: activity?.skill.total ?? null,
    rarelyUsedSkills: activity?.skillsUsedOnceOrTwice ?? null,
    mcpServers: activity?.mcpServers ?? null,
    mcpCalls: activity?.mcp.total ?? null,
    mcpSuccessRate: activity?.mcp.successRate ?? null,
    peakToAverage: shareOf(
      (peakDay?.tokens ?? 0) * activeDays,
      totalDailyTokens,
    ),
    cost: totalCostUsd,
  };
  const badgeList = evaluateBadges(facts);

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
    heatmap,
    elapsedDays,
    outputPerDay: summary.totalOutputTokens / elapsedDays,
    totalCostUsd,
    tokenParts,
    longestStreakRange,
    quietestMonth: findQuietestMonth(monthly, year, nowDate),
    hours,
    toolRows: buildToolRows(topApps),
    lightModelShare,
    activity,
    badges: summarizeBadges(badgeList),
    persona: buildAnnualPersona(facts, badgeList),
  };
}
