import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";
import type {
  AnnualBadgeCondition,
  AnnualCopy,
  AnnualMetricId,
  AnnualMetricValue,
} from "../../annualReportTypes";
import { useAnnualFormat } from "./useAnnualFormat";

/** unit 为 count 时用哪个量词；没列出的按「个」 */
const COUNT_UNITS: Partial<
  Record<AnnualMetricId, "commands" | "calls" | "kinds">
> = {
  commands: "commands",
  commandFailures: "commands",
  commits: "calls",
  buildTests: "calls",
  subagents: "calls",
  skillCalls: "calls",
  mcpCalls: "calls",
  skills: "kinds",
  rarelyUsedSkills: "kinds",
};

/** 指标的统一写法：徽章、画像和海报里同一个数字写得一样 */
export function useAnnualMetrics() {
  const { t } = useTranslation();
  const { locale, int, compact, percent } = useAnnualFormat();
  const { moneyShort } = useMoneyFormat();

  return useMemo(() => {
    const decimal = (value: number) =>
      new Intl.NumberFormat(locale, { maximumFractionDigits: 1 }).format(value);
    /** 单复数交给 Intl；中文在数字和单位之间留空格，和「149 亿」一致 */
    const duration = (value: number, unit: "day" | "week") => {
      const text = new Intl.NumberFormat(locale, {
        style: "unit",
        unit,
        unitDisplay: "long",
      }).format(Math.round(value));
      return locale.startsWith("zh")
        ? text.replace(/(\d)\s*(\D+)$/, "$1 $2")
        : text;
    };
    const withUnit = (unit: string, value: string) =>
      t(`usage.annualReport.metrics.units.${unit}`, { value });

    /** 带单位的值：149 亿 Token、234 天、92.8% */
    const metricValue = ({
      metric,
      unit,
      value,
    }: AnnualMetricValue): string => {
      switch (unit) {
        case "tokens":
          return withUnit("tokens", compact(value));
        case "days":
          return duration(value, "day");
        case "weeks":
          return duration(value, "week");
        case "ratio":
          return percent(value, 1);
        case "times":
          return withUnit("times", decimal(value));
        case "usd":
          return moneyShort(value);
        case "count":
          return withUnit(COUNT_UNITS[metric] ?? "items", int(value));
      }
    };

    return {
      metricValue,
      /** 带名字的值：缓存命中 92.8% */
      metricText: (item: AnnualMetricValue) =>
        t(`usage.annualReport.metrics.${item.metric}`, {
          value: metricValue(item),
        }),
      /** 离目标还差多少；比例按百分点，向上取到 0.1，免得写成还差 0 */
      metricGap: ({ metric, unit, gap }: AnnualBadgeCondition) =>
        unit === "ratio"
          ? withUnit("points", decimal(Math.ceil(gap * 1000 - 1e-6) / 10))
          : metricValue({ metric, unit, value: gap }),
      /** 画像文案：参数按同一写法代入 */
      copyText: ({ key, params }: AnnualCopy) =>
        t(
          key,
          Object.fromEntries(
            Object.entries(params).map(([name, item]) => [
              name,
              metricValue(item),
            ]),
          ),
        ),
    };
  }, [compact, int, locale, moneyShort, percent, t]);
}
