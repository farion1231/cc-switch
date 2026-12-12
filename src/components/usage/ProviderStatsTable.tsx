import { Fragment, useCallback, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, ChevronRight } from "lucide-react";
import { useProviderStats } from "@/lib/query/usage";
import { TablePagination, useClientPagination } from "./TablePagination";
import { cn } from "@/lib/utils";
import {
  fmtInt,
  formatTokensCompact,
  getLocaleFromLanguage,
  getResolvedLang,
} from "./format";
import { usageTable } from "./usageTable";
import { getUsageProviderLabel, usageProviderTitle } from "./providerLabel";
import {
  CacheHitRateCell,
  CacheHitRateHeader,
  PerformanceCells,
  PerformanceHeaders,
  SortableHeader,
} from "./statsColumns";
import { ProviderUsageBreakdown } from "./ProviderUsageBreakdown";
import { useStatsSort } from "./statsSort";
import type { ProviderStats, UsageRangeSelection } from "@/types/usage";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";

interface ProviderStatsTableProps {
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

export function ProviderStatsTable({
  range,
  appType,
  providerAppType,
  providerId,
  providerName,
  projectKey,
  projectKeys,
  model,
  refreshIntervalMs,
}: ProviderStatsTableProps) {
  const { t, i18n } = useTranslation();
  const { money, moneyTitle } = useMoneyFormat();
  const locale = getLocaleFromLanguage(getResolvedLang(i18n));
  const {
    data: stats,
    isLoading,
    isPlaceholderData,
  } = useProviderStats(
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

  // 画板：默认按请求数排序（后端按成本排）；点表头换列、再点反过来。名称按界面上显示的标签排
  const getName = useCallback(
    (stat: ProviderStats) => getUsageProviderLabel(stat.providerName, t).label,
    [t],
  );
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
  const [expanded, setExpanded] = useState<Set<string>>(new Set());

  const toggle = (key: string) => {
    setExpanded((previous) => {
      const next = new Set(previous);
      if (next.has(key)) {
        next.delete(key);
      } else {
        next.add(key);
      }
      return next;
    });
  };

  if (isLoading || isPlaceholderData) {
    return <div className={usageTable.skeleton} />;
  }

  return (
    <div className="flex flex-col">
      <div className={usageTable.scroller}>
        {/* 和请求日志同一套列组与取宽：按内容取宽、至少铺满面板，放不下横向滚动 */}
        <table
          className={cn(usageTable.table, "w-max min-w-full")}
          aria-label={t("usage.providerStats")}
        >
          <thead>
            <tr className={usageTable.headRow}>
              <SortableHeader sortKey="name" sort={sort} onSort={onSort}>
                {t("usage.provider")}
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
              pagination.pageRows.map((stat) => {
                const provider = getUsageProviderLabel(stat.providerName, t);
                const rowKey = JSON.stringify([stat.appType, stat.providerId]);
                const isExpanded = expanded.has(rowKey);
                return (
                  <Fragment key={rowKey}>
                    <tr className={usageTable.row}>
                      <td className={usageTable.td}>
                        <span className="inline-flex max-w-[260px] items-center gap-1">
                          <button
                            type="button"
                            className="grid size-5 shrink-0 place-items-center rounded-[4px] text-fg-2 hover:bg-subtle focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                            aria-label={t("usage.providers.expandModels")}
                            aria-expanded={isExpanded}
                            onClick={() => toggle(rowKey)}
                          >
                            {isExpanded ? (
                              <ChevronDown className="size-3.5" />
                            ) : (
                              <ChevronRight className="size-3.5" />
                            )}
                          </button>
                          <span
                            className="truncate"
                            title={usageProviderTitle(provider)}
                          >
                            {provider.label}
                          </span>
                        </span>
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
                        title={moneyTitle(stat.totalCost, 6)}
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
                    {isExpanded ? (
                      <ProviderUsageBreakdown
                        providerId={stat.providerId}
                        providerAppType={stat.appType}
                        providerName={stat.providerName}
                        projectKey={projectKey}
                        projectKeys={projectKeys}
                        model={model}
                        range={range}
                        refreshIntervalMs={refreshIntervalMs}
                        colSpan={8}
                      />
                    ) : null}
                  </Fragment>
                );
              })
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
