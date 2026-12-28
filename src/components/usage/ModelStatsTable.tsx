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
import { stickyCol, usageTable, useScrolledFromStart } from "./usageTable";
import {
  CacheHitRateCell,
  CacheHitRateHeader,
  PerformanceCells,
  PerformanceHeaders,
  SortableHeader,
} from "./statsColumns";
import { useStatsSort } from "./statsSort";
import {
  CODEX_SPEED_TIERS,
  type ModelStats,
  type UsageRangeSelection,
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
  const { data: stats, isLoading } = useModelStats(
    range,
    { appType, providerName, model },
    {
      refetchInterval: refreshIntervalMs > 0 ? refreshIntervalMs : false,
    },
  );

  // 默认按请求数从多到少；点表头换列、再点反过来
  const getName = useCallback((stat: ModelStats) => stat.model, []);
  // 按全部筛选结果决定列，翻页时保持位置。只有一档时不重复展示整体速度。
  const available = CODEX_SPEED_TIERS.filter((tier) =>
    stats?.some((stat) => stat.codexSpeeds?.[tier]),
  );
  const codexTiers = available.length > 1 ? available : [];
  const { sort, rows, onSort } = useStatsSort(stats, getName, codexTiers);
  const [scrollRef, scrolled] = useScrolledFromStart<HTMLDivElement>();
  const pinned =
    codexTiers.length > 0 &&
    cn(stickyCol.start, "start-0", scrolled && stickyCol.startEdge);
  const pagination = useClientPagination(
    rows,
    JSON.stringify([range, appType, providerName, model, sort]),
  );

  if (isLoading) {
    return <div className={usageTable.skeleton} />;
  }

  return (
    <div className="flex flex-col">
      <div ref={scrollRef} className={cn(usageTable.scroller, "relative")}>
        {/* 和请求日志同一套列组与取宽：按内容取宽、至少铺满面板，放不下横向滚动 */}
        <table
          className={cn(usageTable.table, "w-max min-w-full")}
          aria-label={t("usage.modelStats")}
        >
          <thead>
            <tr className={usageTable.headRow}>
              <SortableHeader
                sortKey="name"
                sort={sort}
                onSort={onSort}
                className={cn(pinned, pinned && stickyCol.head)}
              >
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
              <PerformanceHeaders
                sort={sort}
                onSort={onSort}
                codexTiers={codexTiers}
              />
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
                  <td
                    className={cn(
                      usageTable.td,
                      usageTable.mono,
                      pinned,
                      pinned && stickyCol.body,
                    )}
                  >
                    <span
                      className={cn(
                        pinned && "block max-w-[min(32vw,18rem)] truncate",
                      )}
                      title={stat.model}
                    >
                      {stat.model}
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
                  <PerformanceCells stat={stat} codexTiers={codexTiers} />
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
