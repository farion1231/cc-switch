import { useTranslation } from "react-i18next";
import { SegmentedControl } from "@/components/ui/segmented-control";
import type { UsageBreakdown, UsageMetric } from "./rememberedChoice";

/** 选了但当前画不出来的拆分按合计画：命中率没有按模型的数据，只看一个应用时不用按应用拆 */
export function effectiveBreakdown(
  breakdown: UsageBreakdown,
  metric: UsageMetric,
  appType?: string,
): UsageBreakdown {
  if (breakdown === "model" && metric === "hitRate") return "total";
  if (breakdown === "app" && appType) return "total";
  return breakdown;
}

export function UsageBreakdownControl({
  value,
  onValueChange,
  metric,
  appType,
}: {
  value: UsageBreakdown;
  onValueChange: (value: UsageBreakdown) => void;
  metric: UsageMetric;
  appType?: string;
}) {
  const { t } = useTranslation();
  return (
    <SegmentedControl<UsageBreakdown>
      aria-label={t("usage.trend.breakdown")}
      size="sm"
      items={[
        { value: "total", label: t("usage.trend.total") },
        {
          value: "model",
          label: t("usage.trend.byModel"),
          disabled: metric === "hitRate",
        },
        ...(appType
          ? []
          : [{ value: "app" as const, label: t("usage.trend.byApp") }]),
      ]}
      value={value}
      onValueChange={onValueChange}
    />
  );
}
