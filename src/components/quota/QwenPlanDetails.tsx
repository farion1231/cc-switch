import { useTranslation } from "react-i18next";
import { RefreshCw } from "lucide-react";
import { cn } from "@/lib/utils";
import type { TFunction } from "i18next";
import type { UsageData } from "@/types";
import { tierLabel } from "@/components/SubscriptionQuotaFooter";
import { QuotaMeter } from "./QuotaMeter";
import { QuotaPaceBadge } from "./QuotaPaceBadge";
import { quotaLinePace } from "./quotaPace";
import { useShowQuotaPace } from "./useQuotaPaceDisplay";
import { TONE_FILL, useNow } from "./QuotaLines";
import { useQuotaDisplay } from "./useQuotaDisplay";
import { formatRelativeTime, tierLine } from "./quotaRules";

export function qwenError(t: TFunction, error: unknown) {
  const key =
    typeof error === "string" && /^qwen[A-Za-z]+$/.test(error)
      ? error
      : "qwenNetwork";
  return t("usageScript." + key, { defaultValue: t("usage.queryFailed") });
}

export function readQwenPlan(data: UsageData) {
  if (
    data.used == null ||
    !Number.isFinite(data.used) ||
    data.used < 0 ||
    data.used > 100
  )
    return null;
  if (data.unit !== "%" || !data.extra?.startsWith("{")) return null;
  try {
    const extra = JSON.parse(data.extra);
    if (typeof extra.planLabel !== "string" || !("qwenPlanCredits" in extra))
      return null;
    const total = extra.qwenPlanCredits;
    const reset = new Date(extra.resetsAt ?? "");
    return {
      label: extra.planLabel as string,
      total:
        typeof total === "number" && Number.isFinite(total) && total > 0
          ? total
          : null,
      reset: Number.isFinite(reset.getTime()) ? reset : null,
    };
  } catch {
    return null;
  }
}

/** The full meter below the card already contains the percentage and pace. */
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
      title={t("subscription.refresh")}
      aria-label={t("subscription.refresh")}
      disabled={loading}
      onClick={(event) => {
        event.stopPropagation();
        onRefresh();
      }}
    >
      {queriedAt &&
        t("quota.updatedAt", { time: formatRelativeTime(queriedAt, now, t) })}
      <RefreshCw
        className={cn("h-3.5 w-3.5 shrink-0", loading && "animate-spin")}
      />
    </button>
  );
}

/** Account quota, separate from the provider's inference key and local usage. */
export function QwenPlanDetails({
  data,
  queriedAt,
}: {
  data: UsageData[];
  queriedAt?: number | null;
}) {
  const showPace = useShowQuotaPace();
  const now = useNow(showPace);
  const { t, i18n } = useTranslation();
  const display = useQuotaDisplay();
  const locale = i18n?.language;
  return (
    <>
      {data.map((item) => {
        const plan = readQwenPlan(item);
        if (!plan || item.used == null) return null;
        const name = item.planName || "";
        const label = tierLabel(t, name, false);
        const line = tierLine(
          t,
          {
            name,
            utilization: item.used,
            paceWindow: item.paceWindow,
            resetsAt: plan.reset?.toISOString() ?? null,
          },
          label,
          { display, fractional: true },
        );
        const pace = showPace ? quotaLinePace(line, { now, queriedAt }) : null;
        const percent = line.bar ?? 0;
        const amount =
          plan.total === null ? null : plan.total * (percent / 100);
        return (
          <div
            key={name}
            className="mx-4 mb-3 space-y-1.5 border-t border-border pt-2.5 text-caption text-fg-2"
          >
            <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
              <span className="font-medium text-fg-1">
                {plan.label} · {label}
              </span>
              <div className="flex flex-wrap items-baseline gap-x-2 tabular-nums">
                <QuotaPaceBadge pace={pace} />
                <span className="font-medium text-fg-1">{line.value}</span>
                {amount !== null && plan.total !== null && (
                  <span title={t("usageScript.qwenEstimate")}>
                    ≈{" "}
                    {amount.toLocaleString(locale, {
                      minimumFractionDigits: 2,
                      maximumFractionDigits: 2,
                    })}{" "}
                    / {plan.total.toLocaleString(locale)} Credits
                  </span>
                )}
              </div>
            </div>
            <QuotaMeter
              percent={percent}
              pace={pace}
              fillClassName={TONE_FILL[line.tone]}
              display={display}
              tone={line.tone}
              ariaLabel={line.text}
            />
            <div className="flex flex-wrap justify-between gap-x-3 gap-y-1 text-fg-3">
              {plan.reset && (
                <time dateTime={plan.reset.toISOString()}>
                  {t("usageScript.resetDate")}{" "}
                  {plan.reset.toLocaleString(locale, { hour12: false })}
                </time>
              )}
              {amount !== null && <span>{t("usageScript.qwenEstimate")}</span>}
            </div>
          </div>
        );
      })}
    </>
  );
}
