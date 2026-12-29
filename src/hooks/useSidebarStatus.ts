import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useQueries } from "@tanstack/react-query";
import type { AppId } from "@/lib/api";
import * as authApi from "@/lib/api/auth";
import type { ManagedAuthProvider } from "@/lib/api/auth";
import { useVisibleApps } from "@/hooks/useVisibleApps";
import { useAppModes, useProxyStatusQuery } from "@/lib/query/proxy";
import { useSettingsQuery } from "@/lib/query";
import { useUsageSummary } from "@/lib/query/usage";
import { resolveAuthSections } from "@/components/settings/auth/authSectionOrder";
import { parseFiniteNumber } from "@/components/usage/format";
import type { UsageRangeSelection } from "@/types/usage";
import type { AppMode } from "@/types/proxy";

export interface AppNavStatus {
  mode: AppMode;
  /** 需要处理：在路由 / 聚合，但路由服务没在运行 */
  alert: boolean;
}

const TODAY: UsageRangeSelection = { preset: "today" };
const MANAGED_AUTH_PROVIDERS: ManagedAuthProvider[] = [
  "github_copilot",
  "codex_oauth",
  "xai_oauth",
];

/**
 * 侧栏需要的状态：每个应用的模式标签和提醒、今日花费与 Token、授权中心是否有账号要重新登录。
 */
export function useSidebarStatus({
  usage = true,
}: {
  /** 用量统计功能开着才查今日用量；关着时各项都是 0 */
  usage?: boolean;
} = {}) {
  const { i18n } = useTranslation();
  const { data: settings } = useSettingsQuery();
  const { visibleApps } = useVisibleApps(settings, i18n?.language);
  const { data: proxyStatus } = useProxyStatusQuery();
  const visibleAuthTargets = useMemo(() => {
    const { visibleSections } = resolveAuthSections({
      visibleApps,
      managedApps: settings?.managedApps,
      appOrder: settings?.appOrder,
      authSectionOrder: settings?.authSectionOrder,
      hiddenAuthSections: settings?.hiddenAuthSections,
    });
    return new Set<string>(visibleSections.map((section) => section.target));
  }, [
    visibleApps,
    settings?.managedApps,
    settings?.appOrder,
    settings?.authSectionOrder,
    settings?.hiddenAuthSections,
  ]);
  // 和应用页的模式行同一份数据（["providers", app, "mode"]），进出模式时一起刷新
  const modes = useAppModes();
  const { data: cachedTodaySummary } = useUsageSummary(TODAY, undefined, {
    enabled: usage,
    refetchInterval: 60_000,
  });
  // 查询停了缓存还在：功能关着时不拿旧数显示
  const todaySummary = usage ? cachedTodaySummary : undefined;

  const authStatuses = useQueries({
    queries: MANAGED_AUTH_PROVIDERS.map((provider) => ({
      queryKey: ["managed-auth-status", provider],
      queryFn: () => authApi.authGetStatus(provider),
      staleTime: 60_000,
      enabled: visibleAuthTargets.has(provider),
    })),
  });

  const serviceRunning = proxyStatus?.running ?? false;
  const appStatus = useMemo(() => {
    return (app: AppId): AppNavStatus => {
      const mode = modes[app] ?? "direct";
      return {
        mode,
        alert:
          mode !== "direct" && proxyStatus !== undefined && !serviceRunning,
      };
    };
  }, [proxyStatus, serviceRunning, modes]);

  const todayCost = parseFiniteNumber(todaySummary?.totalCost) ?? 0;
  // 和用量页「真实消耗 Tokens」同口径
  const todayTokens = todaySummary?.realTotalTokens ?? 0;
  const todayRequests = todaySummary?.totalRequests ?? 0;
  const todayHitRate = todaySummary?.cacheHitRate ?? 0;

  const authNeedsAttention = authStatuses.some(
    (query, index) =>
      visibleAuthTargets.has(MANAGED_AUTH_PROVIDERS[index]) &&
      Boolean(
        query.data?.accounts.some(
          (account) =>
            account.requires_reauth || account.reauth_required === true,
        ),
      ),
  );

  return {
    appStatus,
    todayCost,
    todayTokens,
    todayRequests,
    todayHitRate,
    authNeedsAttention,
  };
}
