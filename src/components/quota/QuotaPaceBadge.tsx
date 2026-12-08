import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import { formatQuotaPaceHint, type QuotaPace } from "./quotaPace";

/**
 * 额度相对时间进度的轻量节奏徽标（用于不画进度条/闸刀的卡片额度列与「各档额度」明细弹窗）：
 * - behind（低于时间进度/有余量）：柔和绿色；
 * - ahead（超出时间进度/消耗偏快）：琥珀橙色；
 * - on_pace（与时间进度持平）：中性浅灰。
 */
export function QuotaPaceBadge({
  pace,
  showDiff = false,
  className,
}: {
  pace: QuotaPace | null | undefined;
  /** true 时展示具体差值（「低于 23%」/「超出 25%」），用于明细弹窗；false 为紧凑标签（「低于」/「超出」） */
  showDiff?: boolean;
  className?: string;
}) {
  const { t } = useTranslation();
  if (!pace) return null;

  const diff = Math.abs(pace.deltaPercent);
  const label = showDiff
    ? pace.status === "ahead"
      ? t("quota.pace.diffAhead", { diff })
      : pace.status === "behind"
        ? t("quota.pace.diffBehind", { diff })
        : t("quota.pace.diffOnPace")
    : pace.status === "ahead"
      ? t("quota.pace.badgeAhead")
      : pace.status === "behind"
        ? t("quota.pace.badgeBehind")
        : t("quota.pace.badgeOnPace");

  return (
    <span
      data-pace-badge={pace.status}
      title={formatQuotaPaceHint(t, pace) ?? undefined}
      className={cn(
        "inline-flex shrink-0 items-center rounded px-1 py-px text-[10px] font-medium leading-[14px] tabular-nums whitespace-nowrap",
        pace.status === "ahead"
          ? "bg-amber-500/15 text-amber-600 dark:bg-amber-400/15 dark:text-amber-400"
          : pace.status === "behind"
            ? "bg-emerald-500/12 text-emerald-600 dark:bg-emerald-400/15 dark:text-emerald-400"
            : "bg-black/[0.06] text-fg-3 dark:bg-white/[0.08]",
        className,
      )}
    >
      {label}
    </span>
  );
}
