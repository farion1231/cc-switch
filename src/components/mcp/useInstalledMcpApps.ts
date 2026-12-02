import { useEffect, useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { appHas, type AppIdWith } from "@/config/appSpecs";
import { settingsApi, type AppId } from "@/lib/api";
import {
  ensureToolInstallReports,
  TOOL_APP_IDS,
  useToolInstallSnapshot,
  type ToolName,
} from "@/components/apps/useToolManagement";

const MCP_APP_TO_TOOL_NAME = Object.fromEntries(
  (Object.entries(TOOL_APP_IDS) as [ToolName, AppId][])
    .filter(([, app]) => appHas(app, "mcp"))
    .map(([tool, app]) => [app, tool]),
) as Partial<Record<AppIdWith<"mcp">, ToolName>>;

/**
 * 判断「写入到」列表里哪些 MCP 应用在本机已安装。
 * 复用「应用」页的模块级缓存与 React Query key，避免重复探测。
 */
export function useInstalledMcpApps(
  visibleAppIds: readonly AppIdWith<"mcp">[],
  enabled = true,
): { installedAppIds: AppIdWith<"mcp">[] | undefined; isLoading: boolean } {
  const { installReports, toolVersions } = useToolInstallSnapshot();
  const [cliLoadSettled, setCliLoadSettled] = useState(
    () => installReports !== null,
  );

  useEffect(() => {
    if (!enabled) return;
    if (installReports !== null) {
      setCliLoadSettled(true);
      return;
    }
    let cancelled = false;
    setCliLoadSettled(false);
    void ensureToolInstallReports().finally(() => {
      if (!cancelled) setCliLoadSettled(true);
    });
    return () => {
      cancelled = true;
    };
  }, [enabled, installReports]);

  const workbuddyEnabled = enabled && visibleAppIds.includes("workbuddy");
  const zcodeEnabled = enabled && visibleAppIds.includes("zcode");
  const agyEnabled = enabled && visibleAppIds.includes("agy");

  const workbuddyQuery = useQuery({
    queryKey: ["config-status", "workbuddy"],
    queryFn: () => settingsApi.getConfigStatus("workbuddy"),
    staleTime: 30_000,
    enabled: workbuddyEnabled,
  });

  const zcodeQuery = useQuery({
    queryKey: ["config-status", "zcode"],
    queryFn: () => settingsApi.getConfigStatus("zcode"),
    staleTime: 30_000,
    enabled: zcodeEnabled,
  });

  const agyQuery = useQuery({
    queryKey: ["agy-desktop-status"],
    queryFn: () => settingsApi.getAgyDesktopStatus(),
    staleTime: 30_000,
    enabled: agyEnabled,
  });

  const cliLoading = enabled && installReports === null && !cliLoadSettled;
  const desktopLoading =
    (workbuddyEnabled && workbuddyQuery.isPending) ||
    (zcodeEnabled && zcodeQuery.isPending) ||
    (agyEnabled && agyQuery.isPending);
  const isLoading = cliLoading || desktopLoading;

  const workbuddyExists = Boolean(workbuddyQuery.data?.exists);
  const zcodeExists = Boolean(zcodeQuery.data?.exists);
  const agyInstalled = Boolean(agyQuery.data?.installed);

  const installedAppIds = useMemo(() => {
    if (!enabled || isLoading) return undefined;
    if (installReports === null && toolVersions.length === 0) return undefined;

    const versionByTool = new Map(
      toolVersions.map((tool) => [tool.name, tool]),
    );

    return visibleAppIds.filter((app) => {
      if (app === "workbuddy") return workbuddyExists;
      if (app === "zcode") return zcodeExists;

      const tool = MCP_APP_TO_TOOL_NAME[app];
      const info = tool ? versionByTool.get(tool) : undefined;
      const report = tool ? installReports?.[tool] : undefined;
      const cliPresent = Boolean(
        info?.version ||
          info?.installed_but_broken ||
          (report?.installs?.length ?? 0) > 0 ||
          (report?.is_wsl && !info),
      );

      if (app === "agy") return cliPresent || agyInstalled;
      return cliPresent;
    });
  }, [
    agyInstalled,
    enabled,
    installReports,
    isLoading,
    toolVersions,
    visibleAppIds,
    workbuddyExists,
    zcodeExists,
  ]);

  return { installedAppIds, isLoading };
}
