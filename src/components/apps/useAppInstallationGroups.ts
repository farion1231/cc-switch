import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { settingsApi, type AppId } from "@/lib/api";
import { providersApi } from "@/lib/api/providers";
import type { ToolInstallationOverview } from "@/lib/api/settings";
import { CLAUDE_DESKTOP_STATUS_QUERY_KEY } from "@/lib/query/queries";
import { orderAppIds } from "@/config/appConfig";
import {
  TOOL_APP_IDS,
  TOOL_NAMES,
  type QoderTool,
  type ToolName,
  type useToolManagement,
} from "./useToolManagement";

// WorkBuddy 是桌面应用、自己负责更新，这里和 Claude Desktop 一样只管侧栏显示
export type AppInstallationRow =
  | { kind: "tool"; tool: ToolName }
  | { kind: "desktop" }
  | { kind: "workbuddy" }
  | { kind: "zcode" };
type Row = AppInstallationRow;

const ROW_BY_APP = Object.fromEntries([
  ["claude-desktop", { kind: "desktop" }],
  ["workbuddy", { kind: "workbuddy" }],
  ["zcode", { kind: "zcode" }],
  ...TOOL_NAMES.map((tool) => [TOOL_APP_IDS[tool], { kind: "tool", tool }]),
]) as Record<AppId, Row>;

export type RowSection = {
  key: "all" | "installed" | "notInstalled";
  title: string;
  rows: Row[];
};

export const rowAppId = (row: Row): AppId =>
  row.kind === "desktop"
    ? "claude-desktop"
    : row.kind === "workbuddy"
      ? "workbuddy"
      : row.kind === "zcode"
        ? "zcode"
        : TOOL_APP_IDS[row.tool];

/** 本机有这个命令行应用：探到了版本、装了但跑不起来，或安装清单里有安装位置（和「卸载」出现的条件一致）。 */
export function isToolPresent(
  info: { version?: string | null; installed_but_broken?: boolean } | undefined,
  report: ToolInstallationOverview | undefined,
): boolean {
  return Boolean(
    info?.version ||
      info?.installed_but_broken ||
      (report?.installs?.length ?? 0) > 0,
  );
}

/**
 * 应用按「已安装 / 未安装」分组，应用页和复制供应商的目标列表共用。
 * `exclude` 从结果里去掉一个应用（复制时的源应用）。
 * `qoderTool`：设置里选的 Qoder CLI 版本，Qoder 这一行按它探测。
 */
export function useAppInstallationGroups(
  tools: ReturnType<typeof useToolManagement>,
  appOrderSetting: string[] | undefined,
  exclude?: AppId,
  qoderTool: QoderTool = "qoder",
) {
  const { t } = useTranslation();
  const { data: desktopStatus, isPending: isDesktopStatusPending } = useQuery({
    queryKey: CLAUDE_DESKTOP_STATUS_QUERY_KEY,
    queryFn: () => providersApi.getClaudeDesktopStatus(),
    staleTime: 30_000,
  });
  const { data: workbuddyStatus, isPending: isWorkbuddyStatusPending } =
    useQuery({
      queryKey: ["config-status", "workbuddy"],
      queryFn: () => settingsApi.getConfigStatus("workbuddy"),
      staleTime: 30_000,
    });
  // ZCode 是桌面应用，自己负责更新；用配置目录在不在判断「装没装」
  const { data: zcodeStatus, isPending: isZcodeStatusPending } = useQuery({
    queryKey: ["config-status", "zcode"],
    queryFn: () => settingsApi.getConfigStatus("zcode"),
    staleTime: 30_000,
  });
  const {
    data: agyDesktopStatus,
    isPending: isAgyDesktopStatusPending,
    refetch: refetchAgyDesktopStatus,
  } = useQuery({
    queryKey: ["agy-desktop-status"],
    queryFn: () => settingsApi.getAgyDesktopStatus(),
    staleTime: 30_000,
  });

  // 按「已安装 / 未安装」分两组。Claude Desktop 没有命令可探，用后端按数据目录 / 应用包推断的结果。
  // 首次探测还没出结果时不分组，免得各行探完一个跳一个；之后重新检查时沿用上次结果，位置不动。
  const rowInstalled = (row: Row): boolean | null => {
    if (row.kind === "desktop") {
      return isDesktopStatusPending ? null : Boolean(desktopStatus?.installed);
    }
    // WorkBuddy 同样没有命令可探，按配置目录（~/.workbuddy）在不在判断
    if (row.kind === "workbuddy") {
      return isWorkbuddyStatusPending ? null : Boolean(workbuddyStatus?.exists);
    }
    if (row.kind === "zcode") {
      return isZcodeStatusPending ? null : Boolean(zcodeStatus?.exists);
    }
    const info = tools.toolVersionByName.get(row.tool);
    const report = tools.installReports?.[row.tool];
    // 安装清单（本机定位、不跑命令，比版本探测快得多）先定分组：有安装 → 已安装；
    // 清单为空 → 未安装（清单含登录 shell 解析到的默认入口，和版本探测看到的是同一处），
    // 版本探到「装了但跑不起来」时再归回已安装。跑在 WSL 里的工具本机清单说明不了什么，
    // 照旧等版本探测。
    let cliInstalled: boolean | null;
    if (report && !report.is_wsl) {
      cliInstalled = report.installs.length > 0 || isToolPresent(info, report);
    } else if (!info && tools.isLoadingTools) {
      // 清单未回（或 WSL）：首次探测还没出结果时先不分组
      cliInstalled = null;
    } else {
      cliInstalled = isToolPresent(info, report);
    }
    // Antigravity Desktop 挂在 Antigravity CLI 下方共用一行：只要任一端已安装就归入「已安装」
    if (row.tool === "agy") {
      if (cliInstalled === true) return true;
      if (isAgyDesktopStatusPending || cliInstalled === null) return null;
      return Boolean(agyDesktopStatus?.installed);
    }
    return cliInstalled;
  };
  // 两组共用一份顺序（拖动后写进设置，侧栏也按它排），每组只是按装没装过滤
  const appOrder = orderAppIds(appOrderSetting).filter(
    (app) => app !== exclude,
  );
  const orderedRows = appOrder.map(
    (app): Row =>
      app === "qoder" ? { kind: "tool", tool: qoderTool } : ROW_BY_APP[app],
  );
  const rowStates = orderedRows.map((row) => ({
    row,
    installed: rowInstalled(row),
  }));
  const sections: RowSection[] = rowStates.some((s) => s.installed === null)
    ? [{ key: "all", title: t("appsPage.columnApp"), rows: orderedRows }]
    : (
        [
          { key: "installed", installed: true },
          { key: "notInstalled", installed: false },
        ] as const
      )
        .map(({ key, installed }) => {
          const rows = rowStates
            .filter((s) => s.installed === installed)
            .map((s) => s.row);
          return {
            key,
            title: t(
              installed
                ? "appsPage.sectionInstalled"
                : "appsPage.sectionNotInstalled",
              { count: rows.length },
            ),
            rows,
          };
        })
        .filter((section) => section.rows.length > 0);

  return {
    appOrder,
    sections,
    desktopStatus,
    workbuddyStatus,
    zcodeStatus,
    agyDesktopStatus,
    isAgyDesktopStatusPending,
    refetchAgyDesktopStatus,
  };
}
