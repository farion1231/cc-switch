import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ArrowDown, ArrowUp } from "lucide-react";
import { HelpTip } from "@/components/ui/help-tip";
import { MetricHelpBody } from "./MetricHelpBody";
import { cn } from "@/lib/utils";
import {
  fmtInt,
  formatFirstTokenSeconds,
  formatTokensPerSecond,
  getAggregateTokensPerSecond,
  getLocaleFromLanguage,
  getResolvedLang,
} from "./format";
import { usageTable } from "./usageTable";
import { formatHitPercent } from "./RequestLogTable";
import type { StatsSort, StatsSortKey } from "./statsSort";

/** 可排序表头要的两样：当前排序、点表头的回调 */
export interface StatsSortProps {
  sort: StatsSort;
  onSort: (key: StatsSortKey) => void;
}

/**
 * 可点击排序的表头：列名做成按钮，点一下按该列排，再点反过来。
 * 只有当前排序列带 ↓ / ↑（箭头就是排序说明，不另写文字）；其他列不预留箭头位置，
 * 免得列名和说明「?」之间空出一块，悬停时列名变深、指针变手形，提示可以点。
 * 说明「?」放在按钮外面，免得按钮里套按钮。
 */
export function SortableHeader({
  sortKey,
  sort,
  onSort,
  className,
  help,
  children,
}: StatsSortProps & {
  sortKey: StatsSortKey;
  className?: string;
  help?: ReactNode;
  children: ReactNode;
}) {
  const active = sort.key === sortKey;
  const Icon = sort.direction === "asc" ? ArrowUp : ArrowDown;
  return (
    <th
      className={cn(usageTable.th, className)}
      aria-sort={
        active
          ? sort.direction === "asc"
            ? "ascending"
            : "descending"
          : undefined
      }
    >
      <span className="inline-flex items-center gap-0.5">
        <button
          type="button"
          onClick={() => onSort(sortKey)}
          className="-mx-1 inline-flex cursor-pointer items-center gap-1 rounded-[4px] px-1 font-medium transition-colors hover:text-fg-1 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          {children}
          {active && (
            <Icon
              aria-hidden="true"
              className="h-3 w-3 text-fg-3"
              strokeWidth={2}
            />
          )}
        </button>
        {help}
      </span>
    </th>
  );
}

/** 供应商 / 模型统计行共有的命中率分子分母，口径同指标卡。 */
export interface CacheTotals {
  cacheReadTokens: number;
  cacheableInputTokens: number;
}

/** 「命中率」列表头，文案和说明沿用请求日志的命中率列。 */
export function CacheHitRateHeader(props: StatsSortProps) {
  const { t } = useTranslation();
  return (
    <SortableHeader
      {...props}
      sortKey="hitRate"
      help={
        <HelpTip title={t("usage.metrics.hitRateHelpTitle")} align="end">
          {t("usage.metrics.hitRateHelp")}
        </HelpTip>
      }
    >
      {t("usage.logColumns.hitRate")}
    </SortableHeader>
  );
}

/** 「命中率」单元格：没有可缓存的输入时写「—」，悬停显示分子分母。 */
export function CacheHitRateCell({
  stat,
  locale,
}: {
  stat: CacheTotals;
  locale: string;
}) {
  const { t } = useTranslation();
  const known = stat.cacheableInputTokens > 0;
  return (
    <td
      className={cn(usageTable.td, !known && usageTable.muted)}
      title={
        known
          ? t("usage.logColumns.hitRateTip", {
              read: fmtInt(stat.cacheReadTokens, locale),
              total: fmtInt(stat.cacheableInputTokens, locale),
            })
          : undefined
      }
    >
      {known
        ? formatHitPercent(stat.cacheReadTokens / stat.cacheableInputTokens)
        : "—"}
    </td>
  );
}

/** 供应商 / 模型统计行共有的速度分子分母与首字中位数（后端只统计满足条件的明细请求）。 */
export interface SpeedTotals {
  speedOutputTokens?: number;
  speedGenerationMs?: number;
  estSpeedOutputTokens?: number;
  estSpeedDurationMs?: number;
  firstTokenMedianMs?: number | null;
  estFirstTokenMedianMs?: number | null;
}

/** 一行的汇总速度：Σ输出 ÷ Σ生成时间。 */
export function getStatsSpeed(stat: SpeedTotals): string | null {
  return formatTokensPerSecond(
    getAggregateTokensPerSecond(stat.speedOutputTokens, stat.speedGenerationMs),
  );
}

/**
 * 会话日志导入的请求的汇总估算速度：Σ输出 ÷ Σ估算耗时（含首字等待）。
 * 没有精确速度时才拿它顶上，显示时前面带 ≈。
 */
export function getStatsEstimatedSpeed(stat: SpeedTotals): string | null {
  return formatTokensPerSecond(
    getAggregateTokensPerSecond(
      stat.estSpeedOutputTokens,
      stat.estSpeedDurationMs,
    ),
  );
}

/** 「成功率」「速度」「首字」三列的表头，供应商和模型统计共用；成功率是性能组的第一列，前面多留组间距。 */
export function PerformanceHeaders(props: StatsSortProps) {
  const { t } = useTranslation();
  return (
    <>
      <SortableHeader
        {...props}
        sortKey="successRate"
        className={usageTable.groupGap}
      >
        {t("usage.successRate")}
      </SortableHeader>
      <SortableHeader
        {...props}
        sortKey="speed"
        help={
          <HelpTip title={t("usage.speedSumHelpTitle")} align="end">
            <MetricHelpBody
              summary={t("usage.speedSumHelp")}
              routedLabel={t("usage.metricHelpRoutedLabel")}
              routed={t("usage.speedSumHelpRouted")}
              estimatedLabel={t("usage.metricHelpEstimatedLabel")}
              estimated={t("usage.speedSumHelpEstimated")}
            />
          </HelpTip>
        }
      >
        {t("usage.speed")}
      </SortableHeader>
      <SortableHeader
        {...props}
        sortKey="firstToken"
        help={
          <HelpTip title={t("usage.firstTokenSumHelpTitle")} align="end">
            <MetricHelpBody
              summary={t("usage.firstTokenSumHelp")}
              routedLabel={t("usage.metricHelpRoutedLabel")}
              routed={t("usage.firstTokenSumHelpRouted")}
              estimatedLabel={t("usage.metricHelpEstimatedLabel")}
              estimated={t("usage.firstTokenSumHelpEstimated")}
            />
          </HelpTip>
        }
      >
        {t("usage.firstToken")}
      </SortableHeader>
    </>
  );
}

function formatAggregateSeconds(
  ms: number | undefined,
  locale: string,
): string {
  return new Intl.NumberFormat(locale, {
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  }).format((ms ?? 0) / 1000);
}

/** 「成功率」「速度」「首字」三列的单元格；精确值缺失时用会话日志的估算值，带 ≈。 */
export function PerformanceCells({
  stat,
  locale,
}: {
  stat: SpeedTotals & { successRate: number };
  locale?: string;
}) {
  const { t, i18n } = useTranslation();
  const resolvedLocale = locale ?? getLocaleFromLanguage(getResolvedLang(i18n));
  const exactSpeed = getStatsSpeed(stat);
  const estimatedSpeed =
    exactSpeed == null ? getStatsEstimatedSpeed(stat) : null;
  const speed = exactSpeed ?? estimatedSpeed;
  const exactFirstToken = formatFirstTokenSeconds(stat.firstTokenMedianMs);
  const estimatedFirstToken =
    exactFirstToken == null
      ? formatFirstTokenSeconds(stat.estFirstTokenMedianMs)
      : null;
  const firstToken = exactFirstToken ?? estimatedFirstToken;
  const speedTitle =
    exactSpeed != null
      ? t("usage.statsSpeedTip", {
          tokens: fmtInt(stat.speedOutputTokens, resolvedLocale),
          duration: formatAggregateSeconds(
            stat.speedGenerationMs,
            resolvedLocale,
          ),
        })
      : estimatedSpeed != null
        ? t("usage.statsSpeedEstimatedTip", {
            tokens: fmtInt(stat.estSpeedOutputTokens, resolvedLocale),
            duration: formatAggregateSeconds(
              stat.estSpeedDurationMs,
              resolvedLocale,
            ),
          })
        : undefined;
  const firstTokenTitle =
    exactFirstToken != null
      ? t("usage.statsFirstTokenTip", {
          ms: fmtInt(stat.firstTokenMedianMs, resolvedLocale),
        })
      : estimatedFirstToken != null
        ? t("usage.statsFirstTokenEstimatedTip", {
            ms: fmtInt(stat.estFirstTokenMedianMs, resolvedLocale),
          })
        : undefined;
  return (
    <>
      <td className={cn(usageTable.td, usageTable.groupGap)}>
        {stat.successRate.toFixed(stat.successRate >= 99.95 ? 0 : 1)}%
      </td>
      <td
        className={cn(usageTable.td, speed == null && usageTable.muted)}
        title={speedTitle}
      >
        {speed == null ? (
          "—"
        ) : (
          <>
            {estimatedSpeed != null && "≈"}
            {speed}
            <span className="ms-0.5 text-badge font-normal text-fg-3">
              tok/s
            </span>
          </>
        )}
      </td>
      <td
        className={cn(usageTable.td, firstToken == null && usageTable.muted)}
        title={firstTokenTitle}
      >
        {estimatedFirstToken != null && "≈"}
        {firstToken ?? "—"}
      </td>
    </>
  );
}
