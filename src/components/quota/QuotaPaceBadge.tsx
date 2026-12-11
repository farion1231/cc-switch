import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import type { QuotaPace, QuotaPaceStatus } from "./quotaPace";

const BADGE_KEY: Record<QuotaPaceStatus, string> = {
  behind: "quota.pace.badgeRoomy",
  on_pace: "quota.pace.badgeNormal",
  ahead: "quota.pace.badgeAhead",
  fast: "quota.pace.badgeFast",
};

const TARGET_LEFT_KEY: Record<QuotaPaceStatus, string> = {
  behind: "quota.pace.targetLeftRoomy",
  on_pace: "quota.pace.targetLeftNormal",
  ahead: "quota.pace.targetLeftAhead",
  fast: "quota.pace.targetLeftFast",
};

const TARGET_USED_KEY: Record<QuotaPaceStatus, string> = {
  behind: "quota.pace.targetUsedRoomy",
  on_pace: "quota.pace.targetUsedNormal",
  ahead: "quota.pace.targetUsedAhead",
  fast: "quota.pace.targetUsedFast",
};

const BADGE_TONE: Record<QuotaPaceStatus, string> = {
  // 三色节奏信号：宽裕/正常柔和绿、偏快琥珀橙、极快警戒红
  behind: "bg-success-soft text-success-text",
  on_pace: "bg-success-soft text-success-text",
  ahead: "bg-warning-soft text-warning-text",
  fast: "bg-danger-soft text-danger-text",
};

/**
 * 额度相对时间进度的轻量速率徽标（用于不画进度条/闸刀的卡片额度列与「各档额度」明细弹窗）：
 * - 库存数字表达「还剩多少」，本徽标统一用速度词表达「烧得快不快」，彻底消除「绿字剩余 + 橙字低于」的语义冲突；
 * - 宽裕 / 正常标柔和绿，偏快标琥珀橙，极快（超前 ≥ 20% 或剩余不足应剩一半）标警戒红；
 * - `showTarget` 为 true 时附带对应展示模式的时间基准百分比（剩余「宽裕 · 应剩 36%」/ 已用「宽裕 · 进度 64%」）；
 * - 徽标自身不设原生 `title`，避免遮挡外层卡片列或明细行的完整悬停说明。
 */
export function QuotaPaceBadge({
  pace,
  showTarget = false,
  className,
}: {
  pace: QuotaPace | null | undefined;
  /** true 时展示带口径前缀的时间线基准百分比，用于明细弹窗；false 为紧凑标签 */
  showTarget?: boolean;
  className?: string;
}) {
  const { t } = useTranslation();
  if (!pace) return null;

  const label = showTarget
    ? pace.display === "used"
      ? t(TARGET_USED_KEY[pace.status], { elapsed: pace.elapsedRounded })
      : t(TARGET_LEFT_KEY[pace.status], { target: pace.markerRounded })
    : t(BADGE_KEY[pace.status]);

  return (
    <span
      data-pace-badge={pace.status}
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
