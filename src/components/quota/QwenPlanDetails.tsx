import { useTranslation } from "react-i18next";
import { RefreshCw } from "lucide-react";
import { cn } from "@/lib/utils";
import type { TFunction } from "i18next";
import type { UsageData } from "@/types";
import { tierLabel } from "@/components/SubscriptionQuotaFooter";
import { QuotaMeter } from "./QuotaMeter";
import { TONE_FILL, useNow } from "./QuotaLines";
import { useQuotaDisplay } from "./useQuotaDisplay";
import { formatRelativeTime, toneForLeft } from "./quotaRules";

export function qwenError(t: TFunction, error: unknown) {
  const key =
    typeof error === "string" && /^qwen[A-Za-z]+$/.test(error)
      ? error
      : "qwenNetwork";
  return t("usageScript." + key, { defaultValue: t("usage.queryFailed") });
}

export function isQwenQuota(
  data: UsageData,
): data is UsageData & { used: number; planName: string } {
  return (
    data.unit === "%" &&
    data.isValid !== false &&
    ["five_hour", "weekly_limit", "monthly"].includes(data.planName ?? "") &&
    data.used != null &&
    Number.isFinite(data.used) &&
    data.used >= 0 &&
    data.used <= 100
  );
}

export function QwenPlanRefresh({
  queriedAt,
  loading,
  onRefresh,
}: {
  queriedAt: number | null;
  loading: boolean;
  onRefresh: () => void;
}) {
  const { t } = useTranslation();
  const now = useNow(Boolean(queriedAt));
  return (
    <button
      type="button"
      className="flex items-center gap-1.5 rounded-control p-1 text-caption text-fg-3 hover:bg-subtle hover:text-fg-1 disabled:opacity-50"
      title={
        queriedAt
          ? t("quota.updatedAt", {
              time: formatRelativeTime(queriedAt, now, t),
            })
          : t("subscription.refresh")
      }
      aria-label={t("subscription.refresh")}
      disabled={loading}
      onClick={(event) => {
        event.stopPropagation();
        onRefresh();
      }}
    >
      <RefreshCw
        className={cn("h-3.5 w-3.5 shrink-0", loading && "animate-spin")}
      />
    </button>
  );
}

/** Both Qwen sign-in methods return percentages and an optional ISO reset. */
export function QwenPlanDetails({ data }: { data: UsageData[] }) {
  const { t, i18n } = useTranslation();
  const display = useQuotaDisplay();
  return (
    <>
      {data.filter(isQwenQuota).map((item) => {
        const left = 100 - item.used;
        const percent = display === "used" ? item.used : left;
        // Keep small non-zero balances distinguishable from exhaustion.
        const rounded = Number(percent.toFixed(1));
        const value =
          percent > 0 && rounded === 0
            ? "<0.1"
            : percent < 100 && rounded === 100
              ? ">99.9"
              : rounded;
        const label = tierLabel(t, item.planName);
        const text = t(display === "used" ? "quota.used" : "quota.left", {
          value,
        });
        const reset =
          item.extra && /^\d{4}-\d{2}-\d{2}T/.test(item.extra)
            ? new Date(item.extra)
            : null;
        return (
          <div
            key={item.planName}
            className="mx-4 mb-3 space-y-1.5 border-t border-border pt-2.5 text-caption tabular-nums"
          >
            <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
              <span className="font-medium text-fg-1">
                {label} · <span>{text}</span>
              </span>
              {reset && Number.isFinite(reset.getTime()) && (
                <time dateTime={reset.toISOString()} className="text-fg-3">
                  {t("usageScript.resetDate")}{" "}
                  {reset.toLocaleString(i18n.language, { hour12: false })}
                </time>
              )}
            </div>
            <div
              role="meter"
              aria-label={label}
              aria-valuenow={percent}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuetext={text}
            >
              <QuotaMeter
                percent={percent}
                fillClassName={TONE_FILL[toneForLeft(left)]}
              />
            </div>
          </div>
        );
      })}
    </>
  );
}
