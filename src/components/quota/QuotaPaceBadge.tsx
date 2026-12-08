import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import { formatQuotaPaceHint, type QuotaPace } from "./quotaPace";

/**
 * 额度相对时间进度的轻量节奏徽标（用于不画进度条/闸刀的卡片额度列与「各档额度」明细弹窗）：
 * - 颜色一律表示消耗节奏：低于时间线（有余量）柔和绿、超出时间线（偏快）琥珀橙、持平中性灰；
 * - 文案方向跟着展示口径走，确保左侧数值与右侧基准线一眼可读：
 *   - 「已用」模式：低于 32% / 超出 32% / 持平 32%（卡片简写：低于 / 超出 / 持平）
 *   - 「剩余」模式：高于 68% / 低于 68% / 持平 68%（卡片简写：高于 / 低于 / 持平）
 */
export function QuotaPaceBadge({
  pace,
  showTarget = false,
  className,
}: {
  pace: QuotaPace | null | undefined;
  /** true 时展示对应的时间线基准百分比（「低于 32%」/「高于 68%」），用于明细弹窗；false 为紧凑标签 */
  showTarget?: boolean;
  className?: string;
}) {
  const { t } = useTranslation();
  if (!pace) return null;

  const isUsed = pace.display === "used";
  const target = pace.markerRounded;
  const label = showTarget
    ? pace.status === "on_pace"
      ? t("quota.pace.targetAt", { target })
      : isUsed
        ? t(
            pace.status === "ahead"
              ? "quota.pace.targetOver"
              : "quota.pace.targetUnder",
            { target },
          )
        : t(
            pace.status === "ahead"
              ? "quota.pace.targetBelow"
              : "quota.pace.targetAbove",
            { target },
          )
    : pace.status === "on_pace"
      ? t("quota.pace.badgeOnPace")
      : isUsed
        ? t(
            pace.status === "ahead"
              ? "quota.pace.badgeOver"
              : "quota.pace.badgeUnder",
          )
        : t(
            pace.status === "ahead"
              ? "quota.pace.badgeBelow"
              : "quota.pace.badgeAbove",
          );

  return (
    <span
      data-pace-badge={pace.status}
      title={formatQuotaPaceHint(t, pace) ?? undefined}
      className={cn(
        "inline-flex shrink-0 items-center rounded px-1 py-px text-[10px] font-medium leading-[14px] tabular-nums whitespace-nowrap",
        pace.status === "ahead"
          ? "bg-amber-500/15 text-amber-600 dark:bg-amber-400/15 dark:text-amber-400"
          : pace.status === "behind"
            ? "bg-emerald-500/15 text-emerald-600 dark:bg-emerald-400/15 dark:text-emerald-400"
            : "bg-black/[0.06] text-fg-3 dark:bg-white/[0.08]",
        className,
      )}
    >
      {label}
    </span>
  );
}
