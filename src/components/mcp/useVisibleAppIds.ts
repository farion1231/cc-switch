import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import type { AppId } from "@/lib/api/types";
import { useVisibleApps } from "@/hooks/useVisibleApps";
import { useSettingsQuery } from "@/lib/query";

/**
 * MCP / Skills 矩阵只列「应用」页里启用着、也没从侧栏隐藏的应用。从侧栏隐藏只影响界面，
 * 已经写进去的配置照常保留、照常同步；停用的应用则连同步也停掉。
 */
export function useVisibleAppIds<T extends AppId>(appIds: readonly T[]): T[] {
  const { i18n } = useTranslation();
  const { data: settings } = useSettingsQuery();
  const { visibleApps } = useVisibleApps(settings, i18n?.language);
  return useMemo(
    () => appIds.filter((app) => visibleApps[app]),
    [appIds, visibleApps],
  );
}
