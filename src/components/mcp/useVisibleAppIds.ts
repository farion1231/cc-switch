import { useMemo } from "react";
import type { AppId } from "@/lib/api/types";
import { resolveVisibleApps } from "@/config/appConfig";
import { useSettingsQuery } from "@/lib/query";

/**
 * MCP / Skills 矩阵只列「应用」页里启用着、也没从侧栏隐藏的应用。从侧栏隐藏只影响界面，
 * 已经写进去的配置照常保留、照常同步；停用的应用则连同步也停掉。
 */
export function useVisibleAppIds<T extends AppId>(appIds: readonly T[]): T[] {
  const { data: settings } = useSettingsQuery();
  const visibleApps = settings?.visibleApps;
  const managedApps = settings?.managedApps;
  return useMemo(() => {
    const visible = resolveVisibleApps({ visibleApps, managedApps });
    return appIds.filter((app) => visible[app]);
  }, [appIds, visibleApps, managedApps]);
}
