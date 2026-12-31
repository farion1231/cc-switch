import { Fragment, useCallback, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ChevronRight } from "lucide-react";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import type { AppId } from "@/lib/api";
import { useModelStats, useProviderStats } from "@/lib/query/usage";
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
import { getUsageProviderLabel, usageProviderTitle } from "./providerLabel";
import { sortStatsRows, useStatsSort, type StatsSort } from "./statsSort";
import type {
  ModelStats,
  ProviderStats,
  UsageRangeSelection,
} from "@/types/usage";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";

interface ModelStatsTableProps {
  range: UsageRangeSelection;
  appType?: string;
  providerName?: string;
  model?: string;
  refreshIntervalMs: number;
}

export function ModelStatsTable({
  range,
  appType,
  providerName,
  model,
  refreshIntervalMs,
}: ModelStatsTableProps) {
  const { t, i18n } = useTranslation();
  const { money, moneyTitle } = useMoneyFormat();
  const locale = getLocaleFromLanguage(getResolvedLang(i18n));
  const [expandedModel, setExpandedModel] = useState<string | null>(null);
  const {
    data: stats,
    isLoading,
    isPlaceholderData,
  } = useModelStats(
    range,
    { appType, providerName, model },
    {
      refetchInterval: refreshIntervalMs > 0 ? refreshIntervalMs : false,
    },
  );

  // 默认按请求数从多到少；点表头换列、再点反过来
  const getName = useCallback((stat: ModelStats) => stat.model, []);
  const { sort, rows, onSort } = useStatsSort(stats, getName);
  const pagination = useClientPagination(
    rows,
    JSON.stringify([range, appType, providerName, model, sort]),
  );

  if (isLoading) {
    return <div className={usageTable.skeleton} />;
  }

  const renderMetrics = (stat: ModelStats | ProviderStats) => {
    const cost = moneyTitle(stat.totalCost, 6);
    return (
      <>
        <td className={usageTable.td}>{fmtInt(stat.requestCount, locale)}</td>
        <td
          className={cn(usageTable.td, usageTable.groupGap, "font-medium")}
          title={
            "avgCostPerRequest" in stat
              ? `${cost} · ${t("usage.avgCost")} ${money(stat.avgCostPerRequest, 4)}`
              : cost
          }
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
      </>
    );
  };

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
              <th className={usageTable.th}>{t("usage.provider")}</th>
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
                <td colSpan={9} className={usageTable.empty}>
                  {t("usage.noData")}
                </td>
              </tr>
            ) : (
              pagination.pageRows.map((stat) => {
                const expanded =
                  expandedModel === stat.model && !isPlaceholderData;
                const action = expanded
                  ? t("usage.collapse")
                  : t("usage.expand");
                return (
                  <Fragment key={stat.model}>
                    <tr className={usageTable.row}>
                      <td className={cn(usageTable.td, usageTable.mono)}>
                        <span title={stat.model}>{stat.model}</span>
                      </td>
                      <td className={usageTable.td}>
                        <button
                          type="button"
                          aria-expanded={expanded}
                          aria-label={`${action} · ${stat.model} · ${t("usage.provider")}`}
                          disabled={isPlaceholderData}
                          className="inline-flex h-7 items-center gap-1 rounded-control text-caption text-fg-2 hover:text-fg-1 focus-visible:ring-2 focus-visible:ring-ring"
                          onClick={() =>
                            setExpandedModel(expanded ? null : stat.model)
                          }
                        >
                          <ChevronRight
                            aria-hidden="true"
                            className={cn("size-3.5", expanded && "rotate-90")}
                          />
                          {action}
                        </button>
                      </td>
                      {renderMetrics(stat)}
                    </tr>
                    {expanded && (
                      <ModelProviderRows
                        range={range}
                        appType={appType}
                        providerName={providerName}
                        model={stat.model}
                        refreshIntervalMs={refreshIntervalMs}
                        sort={sort}
                        renderMetrics={renderMetrics}
                      />
                    )}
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

// 只挂载展开的那一行，避免每个模型都单独查询和轮询。
function ModelProviderRows({
  range,
  appType,
  providerName,
  model,
  refreshIntervalMs,
  sort,
  renderMetrics,
}: ModelStatsTableProps & {
  model: string;
  sort: StatsSort;
  renderMetrics: (stat: ProviderStats) => ReactNode;
}) {
  const { t } = useTranslation();
  const { data, isPlaceholderData, isError } = useProviderStats(
    range,
    { appType, providerName, model },
    { refetchInterval: refreshIntervalMs > 0 ? refreshIntervalMs : false },
  );
  if (isPlaceholderData || !data?.length) {
    return (
      <tr className={cn(usageTable.row, "bg-subtle")}>
        <td />
        <td colSpan={8} className={cn(usageTable.td, usageTable.muted)}>
          {isError
            ? t("usage.queryFailed")
            : isPlaceholderData || !data
              ? t("common.loading")
              : t("usage.noData")}
        </td>
      </tr>
    );
  }

  return sortStatsRows(
    data,
    sort,
    (stat) => getUsageProviderLabel(stat.providerName, t).label,
  ).map((stat) => {
    const provider = getUsageProviderLabel(stat.providerName, t);
    return (
      <tr
        key={JSON.stringify([stat.appType, stat.providerId])}
        className={cn(usageTable.row, "bg-subtle")}
      >
        <td />
        <td className={usageTable.td}>
          <span title={usageProviderTitle(provider)}>{provider.label}</span>
          <span className="ms-2 text-caption text-fg-3">
            {APP_DISPLAY_NAME[stat.appType as AppId] ?? stat.appType}
          </span>
        </td>
        {renderMetrics(stat)}
      </tr>
    );
  });
}
