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
  /** 已用整数百分比减去已过时间整数百分比：>0 超出进度，<0 低于进度，0 持平 */
  deltaPercent: number;
  /** 消耗节奏状态：宽裕（behind）/ 正常（on_pace）/ 偏快（ahead）/ 极快（fast） */
  status: QuotaPaceStatus;
  /** 按周期内平均消耗速度推算的额度用完时刻（毫秒时间戳）；撑得到重置或尚未消耗时为 null */
  runsOutAt: number | null;
  /** 周期还没开始（没有重置时间、额度一点没用）：只出「宽裕」徽标，不画闸刀 */
  notStarted?: boolean;
}

const HOUR_MS = 60 * 60 * 1000;
const DAY_MS = 24 * HOUR_MS;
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

/** 用量与时间进度相差在此百分点以内视为正常/持平，避免 5 小时窗口每 3 分钟来回跳态 */
const PACE_ON_PACE_TOLERANCE = 2;
/** 实际已用超出时间进度达到此百分点视为「极快」 */
const PACE_FAST_THRESHOLD = 20;

/**
 * 计算当前用量相对周期时间进度的基准线（闸刀）：
 * - 周期未开始（无 resetsAt）、已用完（left <= 0 或四舍五入后已用 100%）、已过重置点（按 now 判断）或剩余时间超出周期总长时不显示（返回 null）；
 * - 传入 queriedAt 时，已过时间只算至查询那一刻（min(now, queriedAt)），避免旧快照随时间漂移把「超出」变成「低于」；
 * - 「已用」模式下闸刀位于已过时间比例，「剩余」模式下位于剩余时间比例；
 * - 两种模式下 `status` 一致反映真实消耗速度（behind=宽裕，±2% 为 on_pace=正常，+3%~+19% 为 ahead=偏快，≥+20% 为 fast=极快）。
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
  const usedRounded = Math.max(0, Math.min(100, Math.round(100 - left)));
  if (usedRounded >= 100) {
    return null;
  }
  const trimmedResetsAt = resetsAt?.trim();
  if (
    !trimmedResetsAt ||
    !windowMs ||
    !Number.isFinite(windowMs) ||
    windowMs <= 0
  ) {
    return null;
  }
  const resetMs = Date.parse(trimmedResetsAt);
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
    elapsedPercent >= 100
  ) {
    return null;
  }

  const elapsedRounded = Math.max(0, Math.min(100, Math.round(elapsedPercent)));
  const deltaPercent = usedRounded - elapsedRounded;
  const status: QuotaPaceStatus =
    Math.abs(deltaPercent) <= PACE_ON_PACE_TOLERANCE
      ? "on_pace"
      : deltaPercent >= PACE_FAST_THRESHOLD
        ? "fast"
        : deltaPercent > 0
          ? "ahead"
          : "behind";
  const markerPercent =
    display === "used" ? elapsedPercent : 100 - elapsedPercent;
  const markerRounded =
    display === "used" ? elapsedRounded : 100 - elapsedRounded;

  // 平均速度 = 已用 / 已过时间；剩余额度按此速度耗尽的时刻早于重置才有意义
  const elapsedMs = windowMs - remainingMs;
  const used = 100 - left;
  const exhaustMs = used > 0 ? (left / used) * elapsedMs : Infinity;
  const runsOutAt = exhaustMs < remainingMs ? asOf + exhaustMs : null;

  return {
    markerPercent,
    markerRounded,
    display,
    elapsedPercent,
    elapsedRounded,
    deltaPercent,
    status,
    runsOutAt,
  };
}

/** 额度进度和周期用量共用同一个窗口，接口给出的精确时长优先。 */
export function quotaWindowMs(
  line: Pick<
    QuotaLine,
    "key" | "tierName" | "paceWindow" | "paceDisabled" | "resetsAt"
  >,
  resetMs: number,
): number | null {
  if (line.paceDisabled || line.paceWindow === "unknown") return null;
  return typeof line.paceWindow === "object" && line.paceWindow !== null
    ? line.paceWindow.seconds * 1000
    : tierWindowMs(line.tierName ?? line.key, resetMs, line.resetsAt?.trim());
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
  if (line.paceDisabled || line.paceWindow === "unknown") return null;
  const resetsAt = line.resetsAt?.trim();
  if (!resetsAt) return notStartedPace(line);
  const resetMs = Date.parse(resetsAt);
  if (!Number.isFinite(resetMs)) return null;
  const now =
    typeof options === "number" ? options : (options.now ?? Date.now());
  const queriedAt = typeof options === "number" ? undefined : options.queriedAt;
  const windowMs = quotaWindowMs(line, resetMs);
  return computeQuotaPace({
    left: line.left,
    resetsAt,
    windowMs,
    now,
    queriedAt,
    display: line.display ?? "left",
  });
}

/**
 * 一点没用、接口也没给重置时间的档（周期要等第一次使用才开始计时，如 Antigravity 的 Claude 档）：
 * 额度是满的，算「宽裕」；时间还没开始走，闸刀和用完预估都无从谈起。认不出周期长短的档不算。
 */
function notStartedPace(
  line: Pick<QuotaLine, "key" | "tierName" | "left" | "display" | "paceWindow">,
): QuotaPace | null {
  if (line.left !== 100) return null;
  const tier = line.tierName ?? line.key;
  const windowKnown =
    (typeof line.paceWindow === "object" && line.paceWindow !== null) ||
    CALENDAR_MONTH_TIERS.has(tier) ||
    tierWindowMs(tier, Number.NaN) !== null;
  if (!windowKnown) return null;
  const display = line.display ?? "left";
  const marker = display === "used" ? 0 : 100;
  return {
    markerPercent: marker,
    markerRounded: marker,
    display,
    elapsedPercent: 0,
    elapsedRounded: 0,
    deltaPercent: 0,
    status: "behind",
    runsOutAt: null,
    notStarted: true,
  };
}

/** 生成主界面悬停提示中的时间进度说明 */
export function formatQuotaPaceHint(
  t: TFunction,
  pace: QuotaPace | null,
): string | null {
  if (!pace) return null;
  if (pace.notStarted) return t("quota.pace.notStarted");
  if (pace.status === "fast") {
    return t("quota.pace.fast", {
      elapsed: pace.elapsedRounded,
      diff: pace.deltaPercent,
    });
  }
  if (pace.status === "ahead") {
    return t("quota.pace.ahead", {
      elapsed: pace.elapsedRounded,
      diff: pace.deltaPercent,
    });
  }
  if (pace.status === "behind") {
    return t("quota.pace.behind", {
      elapsed: pace.elapsedRounded,
      diff: Math.abs(pace.deltaPercent),
    });
  }
  return t("quota.pace.onPace", { elapsed: pace.elapsedRounded });
}
