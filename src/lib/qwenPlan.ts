import type { TFunction } from "i18next";
import type { UsageData } from "@/types";
import type { QuotaTier } from "@/types/subscription";

export function qwenErrorKey(error: unknown) {
  return typeof error === "string" && /^qwen[A-Za-z]+$/.test(error)
    ? error
    : "qwenNetwork";
}

export function qwenError(t: TFunction, error: unknown) {
  const key = qwenErrorKey(error);
  return t("usageScript." + key, { defaultValue: t("usage.queryFailed") });
}

function isQwenQuota(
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

// Only a percentage and an optional ISO reset belong to a Qwen window.
// A cached balance or another plan's JSON metadata must never reach the card.
export function qwenTiers(data: UsageData[]): QuotaTier[] {
  return data
    .filter(isQwenQuota)
    .map(({ planName, used, extra, paceWindow }) => {
      const reset =
        extra && /^\d{4}-\d{2}-\d{2}T/.test(extra) ? Date.parse(extra) : NaN;
      return {
        name: planName,
        utilization: used,
        resetsAt: Number.isFinite(reset) ? new Date(reset).toISOString() : null,
        paceWindow,
      };
    });
}
