import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import {
  formatQuotaPaceHint,
  isOverPace,
  type QuotaPace,
  type QuotaPaceStatus,
} from "./quotaPace";
import { durationStr } from "./quotaRules";

const BADGE_KEY: Record<QuotaPaceStatus, string> = {
  behind: "quota.pace.badgeRoomy",
  on_pace: "quota.pace.badgeNormal",
  ahead: "quota.pace.badgeAhead",
  fast: "quota.pace.badgeFast",
};

const BADGE_BASE =
  "inline-flex shrink-0 items-center rounded px-1 py-px text-[10px] font-medium leading-[14px] tabular-nums whitespace-nowrap";

const BADGE_TONE: Record<QuotaPaceStatus, string> = {
  // 三色节奏信号：宽裕/正常柔和绿、偏快琥珀橙、极快警戒红
  behind: "bg-success-soft text-success-text",
  on_pace: "bg-success-soft text-success-text",
  ahead: "bg-warning-soft text-warning-text",
  fast: "bg-danger-soft text-danger-text",
};

/** 预计用完剩余不足 1 分钟时退回状态词，避免显示「约 0m 用完」 */
const MIN_RUN_OUT_DISPLAY_MS = 60_000;

/**
 * 额度相对时间进度的轻量速率徽标（用于不画进度条/闸刀的卡片额度列与「各档额度」明细弹窗）：
 * - 库存数字表达「还剩多少」，本徽标统一用速度词表达「烧得快不快」，彻底消除「绿字剩余 + 橙字低于」的语义冲突；
 * - 宽裕 / 正常标柔和绿，偏快标琥珀橙，极快（超前 ≥ 20%）标警戒红；
 * - `showRunOut` 为 true 时，偏快 / 极快改写成按平均速度推算的「约 40m 用完」（颜色仍区分两档），用于明细弹窗；
 *   宽裕 / 正常按平均速度撑得到重置，只留状态词。
 */
export function QuotaPaceBadge({
  pace,
  showRunOut = false,
  now = Date.now(),
  className,
}: {
  pace: QuotaPace | null | undefined;
  /** true 时偏快 / 极快显示预计用完的倒计时，用于明细弹窗；false 为卡片紧凑标签 */
  showRunOut?: boolean;
  /** 倒计时的参照时刻，默认当前时间 */
  now?: number;
  className?: string;
}) {
  const { t } = useTranslation();
  if (!pace) return null;

  const runOutMs =
    showRunOut && isOverPace(pace.status) && pace.runsOutAt !== null
      ? pace.runsOutAt - now
      : null;
  const runOut =
    runOutMs !== null && runOutMs >= MIN_RUN_OUT_DISPLAY_MS
      ? durationStr(runOutMs)
      : null;
  const label = runOut
    ? t("quota.pace.runsOutIn", { time: runOut })
    : t(BADGE_KEY[pace.status]);

  return (
    <span
      data-pace-badge={pace.status}
      title={formatQuotaPaceHint(t, pace) ?? undefined}
      className={cn(BADGE_BASE, BADGE_TONE[pace.status], className)}
    >
      {label}
    </span>
  );
}

/**
 * 卡片额度列里一行的徽标格：同一列别行出现的徽标隐形叠在同一格里撑宽，格子取全列最宽的那个；
 * 没有徽标的行也留出同样宽的空位，几行的百分比竖着对齐（和定宽的倒计时格同理）。
 * 整列都没有徽标时不占位。
 */
export function QuotaPaceSlot({
  pace,
  columnStatuses,
  className,
}: {
  pace: QuotaPace | null | undefined;
  /** 这一列各行徽标的状态（去重） */
  columnStatuses: readonly QuotaPaceStatus[];
  className?: string;
}) {
  const { t } = useTranslation();
  if (columnStatuses.length === 0) {
    return pace ? <QuotaPaceBadge pace={pace} className={className} /> : null;
  }
  return (
    <span className={cn("grid shrink-0 justify-items-start", className)}>
      {columnStatuses
        .filter((status) => status !== pace?.status)
        .map((status) => (
          <span
            key={status}
            aria-hidden
            className={cn(BADGE_BASE, "invisible [grid-area:1/1]")}
          >
            {t(BADGE_KEY[status])}
          </span>
        ))}
      {pace && <QuotaPaceBadge pace={pace} className="[grid-area:1/1]" />}
    </span>
  );
}
