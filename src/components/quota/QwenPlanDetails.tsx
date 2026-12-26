import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import type { UsageData } from "@/types";
import { tierLabel } from "@/components/SubscriptionQuotaFooter";
import { QuotaMeter } from "./QuotaMeter";
import { TONE_FILL } from "./QuotaLines";
import { useQuotaDisplay } from "./useQuotaDisplay";
import { tierLine } from "./quotaRules";

export function qwenError(t: TFunction, error: unknown) {
  const key =
    typeof error === "string" && /^qwen[A-Za-z]+$/.test(error)
      ? error
      : "qwenNetwork";
  return t("usageScript." + key, { defaultValue: t("usage.queryFailed") });
}

function readPlan(data: UsageData) {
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

/** Account quota, separate from the provider's inference key and local usage. */
export function QwenPlanDetails({ data }: { data: UsageData[] }) {
  const { t, i18n } = useTranslation();
  const display = useQuotaDisplay();
  const locale = i18n?.language;
  return (
    <>
      {data.map((item) => {
        const plan = readPlan(item);
        if (
          !plan ||
          item.used == null ||
          !Number.isFinite(item.used) ||
          item.used < 0 ||
          item.used > 100
        )
          return null;
        const name = item.planName || "";
        const label = tierLabel(t, name, false);
        const line = tierLine(
          t,
          {
            name,
            utilization: item.used,
            resetsAt: plan.reset?.toISOString() ?? null,
          },
          label,
          { display, fractional: true },
        );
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
