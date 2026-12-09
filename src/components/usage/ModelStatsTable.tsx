import { useCallback } from "react";
import { useTranslation } from "react-i18next";
import { useModelStats } from "@/lib/query/usage";
import { TablePagination, useClientPagination } from "./TablePagination";
import { cn } from "@/lib/utils";
import {
  fmtInt,
  formatTokensCompact,
  getLocaleFromLanguage,
  getResolvedLang,
} from "./format";
import { usageTable } from "./usageTable";
import {
  CacheHitRateCell,
  CacheHitRateHeader,
  PerformanceCells,
  PerformanceHeaders,
  SortableHeader,
} from "./statsColumns";
import { useStatsSort } from "./statsSort";
import type { ModelStats, UsageRangeSelection } from "@/types/usage";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";

interface ModelStatsTableProps {
  range: UsageRangeSelection;
  appType?: string;
  providerAppType?: string;
  providerId?: string;
  providerName?: string;
  projectKey?: string;
  projectKeys?: string[];
  model?: string;
  refreshIntervalMs: number;
}

export function ModelStatsTable({
  range,
  appType,
  providerAppType,
  providerId,
  providerName,
  projectKey,
  projectKeys,
  model,
  refreshIntervalMs,
}: ModelStatsTableProps) {
  const { t, i18n } = useTranslation();
  const { money, moneyTitle } = useMoneyFormat();
  const locale = getLocaleFromLanguage(getResolvedLang(i18n));
  const {
    data: stats,
    isLoading,
    isPlaceholderData,
  } = useModelStats(
    range,
    {
      appType,
      providerAppType,
      providerId,
      providerName,
      projectKey,
      projectKeys,
      model,
    },
    {
      refetchInterval: refreshIntervalMs > 0 ? refreshIntervalMs : false,
    },
  );

  // 默认按请求数从多到少；点表头换列、再点反过来
  const getName = useCallback((stat: ModelStats) => stat.model, []);
  const { sort, rows, onSort } = useStatsSort(stats, getName);
  const pagination = useClientPagination(
    rows,
    JSON.stringify([
      range,
      appType,
      providerAppType,
      providerId,
      providerName,
      projectKey,
      projectKeys,
      model,
      sort,
    ]),
  );

  if (isLoading || isPlaceholderData) {
    return <div className={usageTable.skeleton} />;
  }

  return (
    <div className="flex flex-col">
      <div className={usageTable.scroller}>
        {/* 和请求日志同一套列组与取宽：按内容取宽、至少铺满面板，放不下横向滚动 */}
        <table
          className={cn(usageTable.table, "w-max min-w-full")}
          aria-label={t("usage.modelStats")}
        >
          <thead>
            <tr className={usageTable.headRow}>
              <SortableHeader sortKey="name" sort={sort} onSort={onSort}>
                {t("usage.model")}
              </SortableHeader>
              <SortableHeader sortKey="requests" sort={sort} onSort={onSort}>
                {t("usage.requests")}
              </SortableHeader>
              <SortableHeader
                sortKey="cost"
                sort={sort}
                onSort={onSort}
                className={usageTable.groupGap}
              >
                {t("usage.cost")}
              </SortableHeader>
              <SortableHeader
                sortKey="tokens"
                sort={sort}
                onSort={onSort}
                className={usageTable.groupGap}
              >
                {t("usage.tokens")}
              </SortableHeader>
              <CacheHitRateHeader sort={sort} onSort={onSort} />
              <PerformanceHeaders sort={sort} onSort={onSort} />
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 ? (
              <tr>
                <td colSpan={8} className={usageTable.empty}>
                  {t("usage.noData")}
                </td>
              </tr>
            ) : (
              pagination.pageRows.map((stat) => (
                <tr key={stat.model} className={usageTable.row}>
                  <td className={cn(usageTable.td, usageTable.mono)}>
                    <span title={stat.model}>{stat.model}</span>
                  </td>
                  <td className={usageTable.td}>
                    {fmtInt(stat.requestCount, locale)}
                  </td>
                  <td
                    className={cn(
                      usageTable.td,
                      usageTable.groupGap,
                      "font-medium",
                    )}
                    title={`${moneyTitle(stat.totalCost, 6)} · ${t("usage.avgCost")} ${money(stat.avgCostPerRequest, 4)}`}
                  >
                    {money(stat.totalCost, 2)}
                  </td>
                  <td
                    className={cn(usageTable.td, usageTable.groupGap)}
                    title={fmtInt(stat.totalTokens, locale)}
                  >
                    {formatTokensCompact(stat.totalTokens, locale)}
                  </td>
                  <CacheHitRateCell stat={stat} locale={locale} />
                  <PerformanceCells stat={stat} />
                </tr>
              ))
            )}
          </tbody>
        </table>
      </div>
      <TablePagination
        page={pagination.page}
        totalPages={pagination.totalPages}
        total={pagination.total}
        onPageChange={pagination.setPage}
      />
    </div>
  );
}
