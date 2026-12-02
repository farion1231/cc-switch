import { useMemo } from "react";
import type { AppId } from "@/lib/api/types";
import { DEFAULT_VISIBLE_APPS, orderAppIds } from "@/config/appConfig";
import { useSettingsQuery } from "@/lib/query";

const EMPTY_APP_IDS: AppId[] = [];

/**
 * MCP / Skills 矩阵只列「应用」页里设为显示的应用，并沿用「应用」页的排列顺序。
 * 隐藏只影响界面，已经写进隐藏应用的配置照常保留、照常同步。
 */
export function useVisibleAppIds<T extends AppId>(appIds: readonly T[]): T[] {
  const { data: settings, isPending } = useSettingsQuery();
  const visibleApps = settings?.visibleApps;
  const appOrder = settings?.appOrder;
  return useMemo(() => {
    if (isPending && !settings) return EMPTY_APP_IDS as T[];
    const visible = { ...DEFAULT_VISIBLE_APPS, ...visibleApps };
    const allowed = new Set<AppId>(appIds);
    return orderAppIds(appOrder).filter(
      (app): app is T => allowed.has(app) && visible[app],
    );
  }, [appIds, appOrder, isPending, settings, visibleApps]);
}
