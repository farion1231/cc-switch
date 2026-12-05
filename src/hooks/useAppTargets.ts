import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback } from "react";
import type { TFunction } from "i18next";
import { useTauriEvent } from "@/hooks/useTauriEvent";
import {
  appTargetsApi,
  distroOf,
  type AppTargetsOverview,
  type TargetKey,
} from "@/lib/api/appTargets";

export const APP_TARGETS_QUERY_KEY = ["appTargets", "overview"] as const;
export const WSL_ROUTE_INFO_QUERY_KEY = ["appTargets", "wslRouteInfo"] as const;

export interface AppTargetsOverviewOptions {
  /** 设置页多环境/路由配置打开时为 true，按较短周期跟踪 WSL 启停。 */
  watchRunning?: boolean;
}

/** 设置页 / 主页的多环境概览。不会为它启动停止的发行版。 */
export function useAppTargetsOverview(
  enabled = true,
  options: AppTargetsOverviewOptions = {},
) {
  const watchRunning = options.watchRunning ?? false;
  return useQuery<AppTargetsOverview>({
    queryKey: APP_TARGETS_QUERY_KEY,
    queryFn: () => appTargetsApi.overview(false),
    enabled,
    // 非 Windows 宿主没有 WSL，不需要后台轮询或窗口聚焦刷新。
    // Windows 仅在打开设置多环境界面或已启用 WSL 同步目标时按低频刷新，避免空跑 wsl.exe。
    staleTime: (query) => {
      const data = query.state.data;
      if (data?.inventory.hostWindows === false) return Infinity;
      const hasEnabledWsl =
        data?.apps.some(
          (item) =>
            item.source === "saved" && item.config.wsl.some((w) => w.enabled),
        ) ?? false;
      return watchRunning || hasEnabledWsl ? 15_000 : 60_000;
    },
    refetchInterval: (query) => {
      if (!enabled) return false;
      const data = query.state.data;
      if (data?.inventory.hostWindows === false) return false;
      const hasEnabledWsl =
        data?.apps.some(
          (item) =>
            item.source === "saved" && item.config.wsl.some((w) => w.enabled),
        ) ?? false;
      return watchRunning || hasEnabledWsl ? 15_000 : false;
    },
    refetchOnWindowFocus: (query) =>
      query.state.data?.inventory.hostWindows === false ? false : true,
  });
}

/** 订阅后端后台跟随同步完成事件，及时刷新多环境状态指示。 */
export function useAppTargetsEvents() {
  const queryClient = useQueryClient();
  useTauriEvent<string>("app-targets-updated", () => {
    void queryClient.invalidateQueries({ queryKey: APP_TARGETS_QUERY_KEY });
    void queryClient.invalidateQueries({ queryKey: WSL_ROUTE_INFO_QUERY_KEY });
  });
}

export function useInvalidateAppTargets() {
  const queryClient = useQueryClient();
  return useCallback(
    () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: APP_TARGETS_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: ["settings"] }),
      ]),
    [queryClient],
  );
}

/** 环境名称：`Windows` / `WSL · Ubuntu` */
export const targetLabel = (key: TargetKey) => {
  const distro = distroOf(key);
  return distro ? `WSL · ${distro}` : "Windows";
};

/** 状态文字（与原型一致）。 */
export const statusLabel = (t: TFunction, status: string) =>
  t(`appTargets.status.${status}`, { defaultValue: status });

/** 原因代码的说明；未知代码原样显示。 */
export const reasonLabel = (t: TFunction, reason?: string) =>
  reason ? t(`appTargets.reason.${reason}`, { defaultValue: reason }) : "";

export const syncFailureWarnings = (warnings: string[] = []) =>
  warnings.filter((warning) =>
    ["mcp_failed:", "prompt_failed:", "skills_failed:"].some((prefix) =>
      warning.startsWith(prefix),
    ),
  );

export function syncWarningLabel(t: TFunction, warning: string): string {
  const separator = warning.indexOf(":");
  return t(`appTargets.syncFailure.${warning.slice(0, separator)}`, {
    detail: warning.slice(separator + 1),
  });
}
