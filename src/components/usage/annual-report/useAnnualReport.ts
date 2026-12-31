import { useMemo } from "react";
import { useQuery } from "@tanstack/react-query";
import { usageApi } from "@/lib/api/usage";
import {
  buildAnnualReportData,
  getPreviousYearTimestampBounds,
  getYearTimestampBounds,
  resolveSelectableYears,
} from "./annualReportModel";

// 独立于 usageKeys.all：避免 useUsageEventBridge 在实时请求写入时高频重查整年聚合
export const annualReportKeys = {
  all: ["annual-report"] as const,
  firstDate: () => [...annualReportKeys.all, "first-date"] as const,
  year: (year: number) => [...annualReportKeys.all, "year", year] as const,
};

const REPORT_STALE_TIME_MS = 5 * 60_000;

export function useAnnualReportYears(open: boolean) {
  const query = useQuery({
    queryKey: annualReportKeys.firstDate(),
    queryFn: () => usageApi.getUsageFirstDate(),
    enabled: open,
    staleTime: REPORT_STALE_TIME_MS,
    refetchInterval: false,
    refetchOnWindowFocus: false,
  });

  const years = useMemo(() => resolveSelectableYears(query.data), [query.data]);

  return {
    years,
    isLoading: query.isLoading,
  };
}

export function useAnnualReportData(year: number, open: boolean) {
  return useQuery({
    queryKey: annualReportKeys.year(year),
    queryFn: async () => {
      const nowMs = Date.now();
      const { startDate, endDate } = getYearTimestampBounds(year, nowMs);
      const prevBounds = getPreviousYearTimestampBounds(year, nowMs);

      const [
        summaryByApp,
        prevSummaryByApp,
        dailyTrends,
        modelStats,
        providerStats,
      ] = await Promise.all([
        usageApi.getUsageSummaryByApp(startDate, endDate),
        usageApi.getUsageSummaryByApp(prevBounds.startDate, prevBounds.endDate),
        usageApi.getUsageTrends(startDate, endDate),
        usageApi.getModelStats(startDate, endDate),
        usageApi.getProviderStats(startDate, endDate),
      ]);

      return buildAnnualReportData({
        year,
        nowMs,
        summaryByApp,
        prevSummaryByApp,
        dailyTrends,
        modelStats,
        providerStats,
      });
    },
    enabled: open,
    staleTime: REPORT_STALE_TIME_MS,
    refetchInterval: false,
    refetchOnWindowFocus: false,
  });
}
