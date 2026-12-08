import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import {
  formatQuotaPaceHint,
  type QuotaPace,
  type QuotaPaceStatus,
} from "./quotaPace";

const BADGE_KEY: Record<QuotaPaceStatus, string> = {
  behind: "quota.pace.badgeRoomy",
  on_pace: "quota.pace.badgeNormal",
  ahead: "quota.pace.badgeAhead",
  fast: "quota.pace.badgeFast",
};

const TARGET_KEY: Record<QuotaPaceStatus, string> = {
  behind: "quota.pace.targetRoomy",
  on_pace: "quota.pace.targetNormal",
  ahead: "quota.pace.targetAhead",
  fast: "quota.pace.targetFast",
};

const BADGE_TONE: Record<QuotaPaceStatus, string> = {
  // 三色节奏信号：宽裕/正常柔和绿、偏快琥珀橙、极快警戒红
  behind:
    "bg-emerald-500/15 text-emerald-600 dark:bg-emerald-400/15 dark:text-emerald-400",
  on_pace:
    "bg-emerald-500/15 text-emerald-600 dark:bg-emerald-400/15 dark:text-emerald-400",
  ahead:
    "bg-amber-500/15 text-amber-600 dark:bg-amber-400/15 dark:text-amber-400",
  fast: "bg-red-500/15 text-red-600 dark:bg-red-400/15 dark:text-red-400",
};

/**
 * 额度相对时间进度的轻量速率徽标（用于不画进度条/闸刀的卡片额度列与「各档额度」明细弹窗）：
 * - 库存数字表达「还剩多少」，本徽标统一用速度词表达「烧得快不快」，彻底消除「绿字剩余 + 橙字低于」的语义冲突；
 * - 宽裕 / 正常标柔和绿，偏快标琥珀橙，极快（超前 ≥ 20%）标警戒红；
 * - `showTarget` 为 true 时附带对应展示模式的时间基准百分比（如「偏快 · 32%」），用于明细弹窗。
 */
export function QuotaPaceBadge({
  pace,
  showTarget = false,
  className,
}: {
  pace: QuotaPace | null | undefined;
  /** true 时展示对应的时间线基准百分比（如「宽裕 · 32%」），用于明细弹窗；false 为卡片紧凑标签 */
  showTarget?: boolean;
  className?: string;
}) {
  const { t } = useTranslation();
  if (!pace) return null;

  const label = showTarget
    ? t(TARGET_KEY[pace.status], { target: pace.markerRounded })
    : t(BADGE_KEY[pace.status]);

  return (
    <span
      data-pace-badge={pace.status}
      title={formatQuotaPaceHint(t, pace) ?? undefined}
      className={cn(
        "inline-flex shrink-0 items-center rounded px-1 py-px text-[10px] font-medium leading-[14px] tabular-nums whitespace-nowrap",
        BADGE_TONE[pace.status],
        className,
      )}
    >
      {label}
    </span>
  );
}
