import type { TFunction } from "i18next";
import type { QuotaDisplay, QuotaLine } from "./quotaRules";

export type QuotaPaceStatus = "behind" | "on_pace" | "ahead" | "fast";

/** 判断消耗节奏是否超出时间线（包含偏快与极快两档） */
export function isOverPace(status: QuotaPaceStatus): boolean {
  return status === "ahead" || status === "fast";
}

export interface QuotaPace {
  /** 进度条上时间基准线（闸刀）的位置（0–100）：已用模式为已过时间比例，剩余模式为剩余时间比例 */
  markerPercent: number;
  /** 基准线取整百分比（0–100）：已用模式 = 已过时间%，剩余模式 = 剩余时间% */
  markerRounded: number;
  /** 对应的展示口径（剩余或已用） */
  display: QuotaDisplay;
  /** 周期时间已过比例（0–100，浮点数） */
  elapsedPercent: number;
  /** 周期时间已过整数百分比（0–100），用于提示文案 */
  elapsedRounded: number;
  /** 周期总时长（毫秒） */
  windowMs: number;
  /** 截至计算基准时刻（`min(now, queriedAt)` 或 `now`）距离重置的剩余时长（毫秒） */
  remainingMs: number;
  /** 已用整数百分比减去已过时间整数百分比：>0 超出进度，<0 低于进度，0 持平 */
  deltaPercent: number;
  /** 与平均进度的等效时间差（毫秒）：>0 超支/超前，<0 富余 */
  deltaMs: number;
  /** 到重置前平均每天可用百分比（仅 windowMs >= 2 天且 remainingMs >= 1 天时计算） */
  dailyBudgetPercent: number | null;
  /** 按周期均速每天应消耗百分比（与 dailyBudgetPercent 同条件） */
  evenDailyPercent: number | null;
  /** 消耗节奏状态：宽裕（behind）/ 正常（on_pace）/ 偏快（ahead）/ 极快（fast） */
  status: QuotaPaceStatus;
}

const MINUTE_MS = 60 * 1000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;
const TWO_DAY_MS = 2 * DAY_MS;
const FIVE_HOUR_MS = 5 * HOUR_MS;
const SEVEN_DAY_MS = 7 * DAY_MS;
const THIRTY_DAY_MS = 30 * DAY_MS;

/** 固定周期的档位时长（毫秒） */
const FIXED_TIER_WINDOW_MS: Record<string, number> = {
  five_hour: FIVE_HOUR_MS,
  agy_gemini_five_hour: FIVE_HOUR_MS,
  agy_third_party_five_hour: FIVE_HOUR_MS,
  gemini_pro: DAY_MS,
  gemini_flash: DAY_MS,
  gemini_flash_lite: DAY_MS,
  seven_day: SEVEN_DAY_MS,
  seven_day_fable: SEVEN_DAY_MS,
  seven_day_opus: SEVEN_DAY_MS,
  seven_day_sonnet: SEVEN_DAY_MS,
  weekly_limit: SEVEN_DAY_MS,
  agy_gemini_weekly: SEVEN_DAY_MS,
  agy_gemini_argon_weekly: SEVEN_DAY_MS,
  agy_third_party_weekly: SEVEN_DAY_MS,
  "30_day": THIRTY_DAY_MS,
};

/** 按自然月重置的档位：由重置时间倒推上月同日，得到当月准确天数（28–31 天） */
const CALENDAR_MONTH_TIERS = new Set([
  "monthly",
  "kimi_monthly_total",
  "kimi_monthly_code",
  "premium",
  "completions",
  "chat",
]);

/** 从 RFC3339 / ISO 8601 字符串中提取原时区日期部分（保留账单原时区，避免转 UTC 跨日） */
const ISO_DATE_PREFIX = /^(\d{4})-(\d{2})-(\d{2})(?:$|T)/;

/** 根据重置时间计算所属自然月周期的长度（毫秒）；传入原始 ISO 串时保留原时区日期 */
export function calendarMonthWindowMs(
  resetMs: number,
  resetsAt?: string | null,
): number | null {
  if (!Number.isFinite(resetMs)) return null;
  const matched = resetsAt ? ISO_DATE_PREFIX.exec(resetsAt.trim()) : null;
  const reset = new Date(resetMs);
  const year = matched ? Number(matched[1]) : reset.getUTCFullYear();
  const month = matched ? Number(matched[2]) - 1 : reset.getUTCMonth();
  const day = matched ? Number(matched[3]) : reset.getUTCDate();
  const daysInMonth = new Date(Date.UTC(year, month + 1, 0)).getUTCDate();
  const daysInPrevMonth = new Date(Date.UTC(year, month, 0)).getUTCDate();
  // 2 月 28 日续期，可能从 1 月 28–31 日的任一天开始。
  if (day === daysInMonth && day < daysInPrevMonth) return null;
  return Math.max(daysInPrevMonth, day) * DAY_MS;
}

/** 根据档位标识推导周期总时长（毫秒）；非周期或未知档位返回 null */
export function tierWindowMs(
  tierKey: string,
  resetMs: number,
  resetsAt?: string | null,
): number | null {
  if (tierKey in FIXED_TIER_WINDOW_MS) {
    return FIXED_TIER_WINDOW_MS[tierKey];
  }
  if (CALENDAR_MONTH_TIERS.has(tierKey)) {
    return calendarMonthWindowMs(resetMs, resetsAt);
  }
  const hourMatch = /^(\d+)_hour$/.exec(tierKey);
  if (hourMatch) {
    const hours = Number(hourMatch[1]);
    return hours > 0 ? hours * HOUR_MS : null;
  }
  const dayMatch = /^(\d+)_day$/.exec(tierKey);
  if (dayMatch) {
    const days = Number(dayMatch[1]);
    return days > 0 ? days * DAY_MS : null;
  }
  return null;
}

/** 用量与时间进度相差在此百分点以内视为正常/持平，避免短窗口频繁跳态 */
const PACE_ON_PACE_TOLERANCE = 5;
/** 实际已用超出时间进度达到此百分点视为「极快」 */
const PACE_FAST_THRESHOLD = 20;
/** 实际剩余不足应剩比例的此倍数时也视为「极快/偏紧」（兜底接近重置时的急剧耗尽） */
const PACE_FAST_LEFT_RATIO = 0.5;
/** 窗口刚启动且尚未消耗时的隐藏阈值（%） */
const PACE_MIN_ELAPSED_PERCENT = 0.5;
/** 窗口即将重置时的隐藏阈值（%），避免末段 expectedLeft 趋近 0 造成比例抖动 */
const PACE_MAX_ELAPSED_PERCENT = 99.5;

/**
 * 计算当前用量相对周期时间进度的基准线（闸刀）：
 * - 周期未开始（无 resetsAt）、已用完（left <= 0 或四舍五入后剩余为 0%）、已过重置点（按 now 判断）、
 *   剩余时间超出周期总长、即将重置（elapsed >= 99.5%）或刚启动且未消耗（elapsed < 0.5% && used === 0）时返回 null；
 * - 传入 queriedAt 时，已过时间与派生指标锚定至查询时刻（min(now, queriedAt)），避免旧快照随时间漂移把「偏快/极快」翻转成「宽裕」；
 * - 「已用」模式下闸刀位于已过时间比例，「剩余」模式下位于剩余时间比例；
 * - 4 档分级：|delta| <= 5 → on_pace；delta < -5 → behind；delta >= 20 或 left / expectedLeft < 0.5 → fast；其余 → ahead。
 */
export function computeQuotaPace({
  left,
  resetsAt,
  windowMs,
  now = Date.now(),
  queriedAt,
  display = "left",
}: {
  left: number | null | undefined;
  resetsAt: string | null | undefined;
  windowMs: number | null | undefined;
  now?: number;
  queriedAt?: number | null;
  display?: QuotaDisplay;
}): QuotaPace | null {
  if (
    typeof left !== "number" ||
    !Number.isFinite(left) ||
    left <= 0 ||
    left > 100
  ) {
    return null;
  }
  if (!resetsAt || !windowMs || !Number.isFinite(windowMs) || windowMs <= 0) {
    return null;
  }
  const resetMs = Date.parse(resetsAt.trim());
  if (!Number.isFinite(resetMs)) return null;
  // 是否过了重置点仍按当前时间 now 判断
  if (resetMs <= now) return null;

  const asOf =
    typeof queriedAt === "number" && Number.isFinite(queriedAt) && queriedAt > 0
      ? Math.min(now, queriedAt)
      : now;
  const remainingMs = resetMs - asOf;
  if (remainingMs <= 0 || remainingMs >= windowMs) return null;

  const elapsedPercent = ((windowMs - remainingMs) / windowMs) * 100;
  if (
    !Number.isFinite(elapsedPercent) ||
    elapsedPercent <= 0 ||
    elapsedPercent >= PACE_MAX_ELAPSED_PERCENT
  ) {
    return null;
  }

  const usedRounded = Math.max(0, Math.min(100, Math.round(100 - left)));
  if (usedRounded >= 100) {
    return null;
  }
  if (elapsedPercent < PACE_MIN_ELAPSED_PERCENT && usedRounded === 0) {
    return null;
  }

  const elapsedRounded = Math.max(0, Math.min(100, Math.round(elapsedPercent)));
  const deltaPercent = usedRounded - elapsedRounded;
  const expectedLeft = 100 - elapsedPercent;
  const status: QuotaPaceStatus =
    Math.abs(deltaPercent) <= PACE_ON_PACE_TOLERANCE
      ? "on_pace"
      : deltaPercent < -PACE_ON_PACE_TOLERANCE
        ? "behind"
        : deltaPercent >= PACE_FAST_THRESHOLD ||
            left / expectedLeft < PACE_FAST_LEFT_RATIO
          ? "fast"
          : "ahead";
  const markerPercent =
    display === "used" ? elapsedPercent : 100 - elapsedPercent;
  const markerRounded =
    display === "used" ? elapsedRounded : 100 - elapsedRounded;
  const deltaMs = ((100 - left - elapsedPercent) / 100) * windowMs;
  const hasDailyBudget = windowMs >= TWO_DAY_MS && remainingMs >= DAY_MS;
  const dailyBudgetPercent = hasDailyBudget
    ? left / (remainingMs / DAY_MS)
    : null;
  const evenDailyPercent = hasDailyBudget ? 100 / (windowMs / DAY_MS) : null;

  return {
    markerPercent,
    markerRounded,
    display,
    elapsedPercent,
    elapsedRounded,
    windowMs,
    remainingMs,
    deltaPercent,
    deltaMs,
    dailyBudgetPercent,
    evenDailyPercent,
    status,
  };
}

/** 从 QuotaLine 直接推算时间进度基准线 */
export function quotaLinePace(
  line: Pick<
    QuotaLine,
    | "key"
    | "tierName"
    | "left"
    | "resetsAt"
    | "display"
    | "paceDisabled"
    | "paceWindow"
  >,
  options: number | { now?: number; queriedAt?: number | null } = Date.now(),
): QuotaPace | null {
  if (line.paceDisabled || line.paceWindow === "unknown" || !line.resetsAt)
    return null;
  const resetMs = Date.parse(line.resetsAt.trim());
  if (!Number.isFinite(resetMs)) return null;
  const now =
    typeof options === "number" ? options : (options.now ?? Date.now());
  const queriedAt = typeof options === "number" ? undefined : options.queriedAt;
  const windowMs =
    typeof line.paceWindow === "object" && line.paceWindow !== null
      ? line.paceWindow.seconds * 1000
      : tierWindowMs(line.tierName ?? line.key, resetMs, line.resetsAt);
  return computeQuotaPace({
    left: line.left,
    resetsAt: line.resetsAt,
    windowMs,
    now,
    queriedAt,
    display: line.display ?? "left",
  });
}

function formatOneDecimal(value: number): string {
  const rounded = Math.round(value * 10) / 10;
  return Number.isInteger(rounded) ? String(rounded) : rounded.toFixed(1);
}

/**
 * 格式化与平均进度的等效时间差：
 * - <1h：整数分钟（如 `35m`，最小 `1m`）
 * - 1h..24h：至多 1 位小数的小时（如 `1.3h`、`6h`）
 * - ≥24h：至多 1 位小数的天数（如 `1.8天`、`2天`）
 */
export function formatPaceDeltaDuration(
  t: TFunction,
  pace: Pick<QuotaPace, "deltaMs">,
): string {
  const absMs = Math.abs(pace.deltaMs);
  const minutes = Math.round(absMs / MINUTE_MS);
  if (minutes < 60) {
    return `${Math.max(1, minutes)}m`;
  }
  const hoursRounded = Math.round((absMs / HOUR_MS) * 10) / 10;
  if (hoursRounded < 24) {
    return `${formatOneDecimal(absMs / HOUR_MS)}h`;
  }
  return t("quota.pace.durationDays", {
    value: formatOneDecimal(absMs / DAY_MS),
  });
}

/** 格式化日均百分比：≥10% 取整，0.1%..10% 至多保留 1 位小数，避免 30 天月窗口四舍五入失真 */
export function formatDailyPercent(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return "0";
  if (value >= 10) return String(Math.round(value));
  if (value < 0.1) return "<0.1";
  return formatOneDecimal(value);
}

const ISO_DATE_ONLY = /^\d{4}-\d{2}-\d{2}$/;

/** 格式化具体重置时刻（纯日期串保留日期不补时区小时；同年省年份，跨年带年份） */
export function formatResetDateTime(
  resetsAt: string,
  locale: string,
  now = Date.now(),
): string | null {
  const trimmed = resetsAt.trim();
  const resetMs = Date.parse(trimmed);
  if (!Number.isFinite(resetMs)) return null;
  const date = new Date(resetMs);
  const nowDate = new Date(now);
  if (ISO_DATE_ONLY.test(trimmed)) {
    const sameYear = date.getUTCFullYear() === nowDate.getFullYear();
    try {
      return new Intl.DateTimeFormat(locale, {
        ...(sameYear ? {} : { year: "numeric" }),
        month: "short",
        day: "numeric",
        timeZone: "UTC",
      }).format(date);
    } catch {
      return trimmed;
    }
  }
  const sameYear = date.getFullYear() === nowDate.getFullYear();
  try {
    return new Intl.DateTimeFormat(locale, {
      ...(sameYear ? {} : { year: "numeric" }),
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
      hourCycle: "h23",
    }).format(date);
  } catch {
    return date.toLocaleString();
  }
}

/** 生成主界面单行时间进度提示（按剩余 / 已用双口径区分文案） */
export function formatQuotaPaceHint(
  t: TFunction,
  pace: QuotaPace | null,
): string | null {
  if (!pace) return null;
  const diff = Math.abs(pace.deltaPercent);
  if (pace.display === "used") {
    if (pace.status === "fast") {
      return t("quota.pace.usedFast", { elapsed: pace.elapsedRounded, diff });
    }
    if (pace.status === "ahead") {
      return t("quota.pace.usedAhead", { elapsed: pace.elapsedRounded, diff });
    }
    if (pace.status === "behind") {
      return t("quota.pace.usedBehind", { elapsed: pace.elapsedRounded, diff });
    }
    return t("quota.pace.usedOnPace", { elapsed: pace.elapsedRounded });
  }
  if (pace.status === "fast") {
    return t("quota.pace.leftFast", { target: pace.markerRounded, diff });
  }
  if (pace.status === "ahead") {
    return t("quota.pace.leftAhead", { target: pace.markerRounded, diff });
  }
  if (pace.status === "behind") {
    return t("quota.pace.leftBehind", { target: pace.markerRounded, diff });
  }
  return t("quota.pace.leftOnPace", { target: pace.markerRounded });
}
