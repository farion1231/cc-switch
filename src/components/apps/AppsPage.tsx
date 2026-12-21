import {
  createContext,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
} from "react";
import { useTranslation } from "react-i18next";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  closestCenter,
  DndContext,
  KeyboardSensor,
  PointerSensor,
  useSensor,
  useSensors,
  type DraggableAttributes,
  type DraggableSyntheticListeners,
  type DragEndEvent,
  type Modifier,
} from "@dnd-kit/core";
import {
  arrayMove,
  SortableContext,
  sortableKeyboardCoordinates,
  useSortable,
  verticalListSortingStrategy,
} from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import {
  AlertTriangle,
  ArrowUpCircle,
  Download,
  GripVertical,
  Info,
  LayoutGrid,
  Loader2,
  Monitor,
  MoreHorizontal,
  RefreshCw,
  Terminal,
  Trash2,
} from "lucide-react";
import { settingsApi, type AppId } from "@/lib/api";
import { providersApi } from "@/lib/api/providers";
import { CLAUDE_DESKTOP_STATUS_QUERY_KEY } from "@/lib/query/queries";
import { OPENCODE_DESKTOP_STATUS_QUERY_KEY } from "@/utils/opencodeDesktopHint";
import type {
  DesktopAppStatus,
  InstallMethod,
  ToolInstallation,
  ToolInstallationReport,
} from "@/lib/api/settings";
import type { VisibleApps } from "@/types";
import { DEFAULT_VISIBLE_APPS, orderAppIds } from "@/config/appConfig";
import {
  getDesktopAppStatus,
  isToolPresent,
  resolveCliInstalledStatus,
  useAppDisplayOrder,
  useWorkbuddyStatus,
} from "@/hooks/useAppDisplayOrder";
import { useSettings } from "@/hooks/useSettings";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { qoderEdition, qoderToolId, type QoderEdition } from "@/config/qoder";
import {
  workbuddyAppName,
  workbuddyEdition,
  type WorkBuddyEdition,
} from "@/config/workbuddy";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { isUpdateAvailable } from "@/lib/version";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { HelpTip } from "@/components/ui/help-tip";
import { HoverTip } from "@/components/ui/hover-tip";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { AppPageHeader } from "@/components/shell/AppPageHeader";
import { APP_DISPLAY_NAME, AppGlyph } from "@/components/shell/AppGlyph";
import { ToolUpgradeConfirmDialog } from "@/components/settings/ToolUpgradeConfirmDialog";
import { getToolInstallSourceLabel } from "@/components/settings/ToolInstallRow";
import { ToolErrorMessage } from "@/components/settings/ToolErrorMessage";
import { ToolUninstallConfirmDialog } from "./ToolUninstallConfirmDialog";
import {
  isDesktopInstallApp,
  type DesktopInstallApp,
  type InstallApp,
} from "./installCommands";
import { InstallCommandsDialog } from "./InstallCommandsDialog";
import { ManualUninstallDialog } from "./ManualUninstallDialog";
import {
  ENV_BADGE_CONFIG,
  TOOL_APP_IDS,
  TOOL_NAMES,
  toolDisplayName,
  availableInstallationUpdate,
  useToolManagement,
  isDesktopManagedTool,
  WSL_SHELL_FLAG_OPTIONS,
  WSL_SHELL_OPTIONS,
  type ToolLifecycleAction,
  type ToolName,
} from "./useToolManagement";

// WorkBuddy 是桌面应用、自己负责更新，这里和 Claude Desktop 一样只管侧栏显示
type Row =
  | { kind: "tool"; tool: ToolName }
  | { kind: "desktop" }
  | { kind: "workbuddy" }
  | { kind: "zcode" };

const ROW_BY_APP = Object.fromEntries([
  ["claude-desktop", { kind: "desktop" }],
  ["workbuddy", { kind: "workbuddy" }],
  ["zcode", { kind: "zcode" }],
  ...TOOL_NAMES.map((tool) => [TOOL_APP_IDS[tool], { kind: "tool", tool }]),
]) as Record<AppId, Row>;

const alphabeticalAppOrder = (Object.keys(ROW_BY_APP) as AppId[]).sort(
  (left, right) =>
    APP_DISPLAY_NAME[left].localeCompare(APP_DISPLAY_NAME[right], "en"),
);

type RowSection = {
  key: "all" | "installed" | "notInstalled";
  title: string;
  rows: Row[];
};

const rowKey = (row: Row): AppId =>
  row.kind === "desktop"
    ? "claude-desktop"
    : row.kind === "workbuddy"
      ? "workbuddy"
      : row.kind === "zcode"
        ? "zcode"
        : TOOL_APP_IDS[row.tool];

// 只上下拖，且停在本组的列表框里：列表框裁掉超出的部分，拖出去整行会看不见
const verticalDragModifiers: Modifier[] = [
  ({ transform, draggingNodeRect, containerNodeRect }) => {
    if (!draggingNodeRect || !containerNodeRect) return { ...transform, x: 0 };
    const minY = containerNodeRect.top - draggingNodeRect.top;
    const maxY = containerNodeRect.bottom - draggingNodeRect.bottom;
    return {
      ...transform,
      x: 0,
      y: Math.min(Math.max(transform.y, minY), maxY),
    };
  },
];

type DragHandle = {
  attributes: DraggableAttributes;
  listeners: DraggableSyntheticListeners;
  isDragging: boolean;
};

type CompanionDesktopInfo = {
  title: string;
  helpKey: string;
  status: DesktopAppStatus | undefined;
  isPending: boolean;
};

/** 可拖动的行把拖动把手交给里面的 `AppRow`（ToolRow 自己渲染 AppRow，不必逐层传参）。 */
const DragHandleContext = createContext<DragHandle | null>(null);

// 表头和应用行共用列宽；操作列宽取各行按钮和表头量宽按钮的最大值，最后一列是行尾的「⋯」菜单。
// 版本列按内容取宽、最多 168px：它靠右对齐、右边各列等宽，各行仍然对得齐，省下的宽度留给应用名称。
const APP_ROW_GRID =
  "grid grid-cols-[minmax(0,1fr)_fit-content(168px)_var(--apps-actions-width,0px)_56px_28px] items-center gap-x-4";

function formatCheckedAt(timestamp: number, locale: string): string {
  const date = new Date(timestamp);
  const now = new Date();
  const time = date.toLocaleTimeString(locale, {
    hour: "2-digit",
    minute: "2-digit",
  });
  return date.toDateString() === now.toDateString()
    ? time
    : `${date.toLocaleDateString(locale, { month: "numeric", day: "numeric" })} ${time}`;
}

/**
 * 「应用」页（v7）：每个应用一行 = 安装状态 / 版本 + 安装 / 升级 + 在侧栏显示的开关 + 「⋯」菜单（卸载）。
 * 隐藏一个应用只影响界面（侧栏、MCP / Skills 的列、提示词和会话的下拉），配置照常同步。
 */
export function AppsPage() {
  const { t, i18n } = useTranslation();
  const [desktopInstalling, setDesktopInstalling] = useState(false);
  const { settings, updateSettings, autoSaveSettings } = useSettings({
    loadDirectories: false,
    loadMetadata: false,
  });
  // Qoder CLI 的国际版 / 国内版是同一个应用，这里只显示设置里选的那个版本
  const edition = qoderEdition(settings, i18n.language);
  const qoderTool = qoderToolId(edition);
  const tools = useToolManagement(qoderTool);
  const [savingEdition, setSavingEdition] = useState(false);
  const changeQoderEdition = async (next: QoderEdition) => {
    if (!settings || savingEdition || next === edition) return;
    const previous = settings.qoderEdition;
    setSavingEdition(true);
    updateSettings({ qoderEdition: next });
    try {
      await autoSaveSettings({ qoderEdition: next });
    } catch {
      updateSettings({ qoderEdition: previous });
    } finally {
      setSavingEdition(false);
    }
  };
  const qoderEditionSubRow = (
    <div className="ms-9 mt-2">
      <SegmentedControl
        size="sm"
        aria-label={t("qoder.edition")}
        className="w-[260px] max-w-full [&>button]:flex-1"
        value={edition}
        onValueChange={(next) => void changeQoderEdition(next)}
        items={(["global", "cn"] as const).map((value) => ({
          value,
          label: t(
            value === "cn" ? "qoder.chinaEdition" : "qoder.globalEdition",
          ),
          disabled:
            !settings ||
            savingEdition ||
            tools.busyTools.has("qoder") ||
            tools.busyTools.has("qodercn"),
        }))}
      />
    </div>
  );
  const wbEdition = workbuddyEdition(settings, i18n.language);
  const [savingWorkBuddyEdition, setSavingWorkBuddyEdition] = useState(false);
  const changeWorkBuddyEdition = async (next: WorkBuddyEdition) => {
    if (!settings || savingWorkBuddyEdition || next === wbEdition) return;
    const previous = settings.workbuddyEdition;
    setSavingWorkBuddyEdition(true);
    updateSettings({ workbuddyEdition: next });
    try {
      await autoSaveSettings({ workbuddyEdition: next });
    } catch {
      updateSettings({ workbuddyEdition: previous });
    } finally {
      setSavingWorkBuddyEdition(false);
    }
  };
  const workbuddyEditionSubRow = (
    <div className="ms-9 mt-2">
      <SegmentedControl
        size="sm"
        aria-label={t("workbuddy.edition")}
        className="w-[260px] max-w-full [&>button]:flex-1"
        value={wbEdition}
        onValueChange={(next) => void changeWorkBuddyEdition(next)}
        items={(["global", "cn"] as const).map((value) => ({
          value,
          label: t(
            value === "cn"
              ? "workbuddy.chinaEdition"
              : "workbuddy.globalEdition",
          ),
          disabled: !settings || savingWorkBuddyEdition,
        }))}
      />
    </div>
  );
  const tableRef = useRef<HTMLDivElement>(null);
  const {
    data: desktopStatus,
    isPending: isDesktopStatusPending,
    refetch: refreshClaudeDesktop,
  } = useQuery({
    queryKey: CLAUDE_DESKTOP_STATUS_QUERY_KEY,
    queryFn: () => providersApi.getClaudeDesktopStatus(),
    staleTime: 30_000,
  });
  const { data: officialClaude, refetch: refreshOfficialClaude } = useQuery({
    queryKey: ["official-claude-desktop-installation"],
    queryFn: () => settingsApi.getOfficialClaudeDesktopInstallation(),
    staleTime: 30_000,
  });
  const workbuddyStatusEnabled = Boolean(settings) && !savingWorkBuddyEdition;
  const { data: workbuddyStatus, refetch: refreshWorkBuddy } =
    useWorkbuddyStatus(wbEdition, workbuddyStatusEnabled);
  const activeWorkbuddyStatus = workbuddyStatusEnabled
    ? workbuddyStatus
    : undefined;

  const installFromChannel = async (app: InstallApp, method: InstallMethod) => {
    if (app === "workbuddy" || app === "zcode") return;
    if (app !== "claude-desktop") {
      await tools.handleRunToolAction([app], "install", {
        installMethod: method,
      });
      return;
    }
    setDesktopInstalling(true);
    try {
      await settingsApi.runToolLifecycleAction(
        [app],
        "install",
        undefined,
        undefined,
        undefined,
        method,
      );
      const [{ data }, { data: official }] = await Promise.all([
        refreshClaudeDesktop(),
        refreshOfficialClaude(),
      ]);
      if (!data?.installed && !official) {
        toast.warning(t("settings.toolActionInstalledNotRunnable"));
        return;
      }
      toast.success(
        t("settings.toolActionDone", {
          count: 1,
          action: t("settings.toolInstall"),
        }),
      );
    } catch (error) {
      const detail = extractErrorMessage(error);
      if (detail === "TOOL_ACTION_IN_PROGRESS") {
        toast.info(t("settings.toolActionInProgress"));
      } else {
        toast.error(t("settings.toolActionFailed"), { description: detail });
      }
    } finally {
      setDesktopInstalling(false);
    }
  };
  const { data: zcodeStatus, isPending: isZcodeStatusPending } = useQuery({
    queryKey: ["config-status", "zcode"],
    queryFn: () => getDesktopAppStatus("zcode"),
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
  const {
    data: dshDesktopStatus,
    isPending: isDshDesktopStatusPending,
    refetch: refetchDshDesktopStatus,
  } = useQuery({
    queryKey: ["dsh-desktop-status"],
    queryFn: () => settingsApi.getDshDesktopStatus(),
    staleTime: 30_000,
  });
  const {
    data: opencodeDesktopStatus,
    isPending: isOpencodeDesktopStatusPending,
    refetch: refetchOpencodeDesktopStatus,
  } = useQuery({
    queryKey: OPENCODE_DESKTOP_STATUS_QUERY_KEY,
    queryFn: () => settingsApi.getOpencodeDesktopStatus(),
    staleTime: 30_000,
  });

  // 与侧栏、应用配置共用探测结果及冷启动缓存，避免查询尚未完成时顺序不同。
  const { orderedApps, installedApps, notInstalledApps, hasInstalledGrouping } =
    useAppDisplayOrder(settings, i18n.language, { workbuddyStatusEnabled });
  // 拖动仍更新完整的基准顺序，分组只影响展示。
  const appOrder = orderAppIds(settings?.appOrder);
  const toRow = (app: AppId): Row =>
    app === "qoder" ? { kind: "tool", tool: qoderTool } : ROW_BY_APP[app];
  const sections: RowSection[] = !hasInstalledGrouping
    ? [
        {
          key: "all",
          title: t("appsPage.columnApp"),
          rows: orderedApps.map(toRow),
        },
      ]
    : (
        [
          { key: "installed", apps: installedApps },
          { key: "notInstalled", apps: notInstalledApps },
        ] as const
      )
        .map(({ key, apps }) => ({
          key,
          title: t(
            key === "installed"
              ? "appsPage.sectionInstalled"
              : "appsPage.sectionNotInstalled",
            { count: apps.length },
          ),
          rows: apps.map(toRow),
        }))
        .filter((section) => section.rows.length > 0);
  // 行换组会重新挂载，操作列的量宽要跟着重新观察新节点
  const sectionLayoutKey = sections
    .map((section) => `${section.key}:${section.rows.map(rowKey).join(",")}`)
    .join("|");

  useLayoutEffect(() => {
    const table = tableRef.current;
    if (!table) return;
    let actions: HTMLElement[] = [];
    const updateActionWidth = () => {
      const width = Math.max(
        0,
        ...actions.map((action) => action.getBoundingClientRect().width),
      );
      table.style.setProperty("--apps-actions-width", `${Math.ceil(width)}px`);
    };
    const resizeObserver =
      typeof ResizeObserver !== "undefined"
        ? new ResizeObserver(updateActionWidth)
        : null;
    const observeActions = () => {
      resizeObserver?.disconnect();
      actions = Array.from(
        table.querySelectorAll<HTMLElement>("[data-tool-actions]"),
      );
      actions.forEach((action) => resizeObserver?.observe(action));
      updateActionWidth();
    };
    observeActions();
    // 异步探测后单行会切换为多安装树状子行，需重新观察新挂载的操作列
    const mutationObserver =
      typeof MutationObserver !== "undefined"
        ? new MutationObserver(observeActions)
        : null;
    mutationObserver?.observe(table, { childList: true, subtree: true });
    return () => {
      resizeObserver?.disconnect();
      mutationObserver?.disconnect();
    };
  }, [sectionLayoutKey]);

  const [installCommandsFor, setInstallCommandsFor] = useState<{
    tool: InstallApp;
    manualUpdate?: boolean;
  } | null>(null);
  const [uninstallCommandsFor, setUninstallCommandsFor] = useState<{
    tool: ToolName;
    qoderTool?: "qoder" | "qodercn";
  } | null>(null);
  const [pendingUninstall, setPendingUninstall] = useState<{
    tool: ToolName;
    path?: string;
  } | null>(null);

  const visibleApps: VisibleApps = {
    ...DEFAULT_VISIBLE_APPS,
    ...settings?.visibleApps,
  };
  const visibleCount = Object.values(visibleApps).filter(Boolean).length;

  const setVisible = (app: AppId, visible: boolean) => {
    if (!settings) return;
    // 至少留一个应用在侧栏
    if (!visible && visibleCount <= 1) return;
    const next = { ...visibleApps, [app]: visible };
    const previous = settings.visibleApps;
    updateSettings({ visibleApps: next });
    void autoSaveSettings({ visibleApps: next }).catch(() =>
      updateSettings({ visibleApps: previous }),
    );
  };

  const visibilitySwitch = (app: AppId) => (
    <Switch
      size="sm"
      checked={visibleApps[app]}
      disabled={!settings || (visibleApps[app] && visibleCount <= 1)}
      onCheckedChange={(checked) => setVisible(app, checked)}
      aria-label={t("appsPage.showInSidebar", { name: APP_DISPLAY_NAME[app] })}
    />
  );

  // 检查更新时各工具逐个进入加载，可升级列表会先清零再逐个回来；页头沿用检查前的数，
  // 检查完再一次性更新，免得「全部升级」闪没又出现、数字逐个跳。
  const settledUpdatableCount = useRef(0);
  if (!tools.isLoadingTools) {
    settledUpdatableCount.current = tools.updatableCount;
  }
  const updatableCount = tools.isLoadingTools
    ? settledUpdatableCount.current
    : tools.updatableCount;

  const lastChecked = tools.lastCheckedAt
    ? t("appsPage.lastChecked", {
        time: formatCheckedAt(tools.lastCheckedAt, i18n.language),
      })
    : t("appsPage.neverChecked");

  const dragSensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 8 } }),
    useSensor(KeyboardSensor, {
      coordinateGetter: sortableKeyboardCoordinates,
    }),
  );

  // 在整份顺序里移动：组内两行之间夹着的别组应用相对次序不变
  const handleDragEnd = ({ active, over }: DragEndEvent) => {
    if (!settings || !over || active.id === over.id) return;
    const oldIndex = appOrder.indexOf(active.id as AppId);
    const newIndex = appOrder.indexOf(over.id as AppId);
    if (oldIndex === -1 || newIndex === -1) return;
    saveAppOrder(arrayMove(appOrder, oldIndex, newIndex));
  };

  const saveAppOrder = (next: AppId[]) => {
    if (!settings) return;
    const previous = settings.appOrder;
    updateSettings({ appOrder: next });
    void autoSaveSettings({ appOrder: next }).catch(() =>
      updateSettings({ appOrder: previous }),
    );
  };

  const desktopInstallButton = (app: DesktopInstallApp) => (
    <Button
      variant="neutral"
      size="compact"
      disabled={app === "claude-desktop" && desktopInstalling}
      onClick={() => setInstallCommandsFor({ tool: app })}
    >
      {app === "claude-desktop" && desktopInstalling ? (
        <Loader2 className="size-3.5 motion-safe:animate-spin" />
      ) : (
        <Download className="size-3.5" />
      )}
      {t("settings.toolInstall")}
    </Button>
  );

  // 没接入时：应用在本机写「未接入」，应用和配置文件都没找到写「未检测到」，免得被当成检测到了
  const notConnectedLabel = (section: RowSection["key"]) =>
    t(
      section === "notInstalled"
        ? "appsPage.notDetected"
        : "appsPage.desktopNotConnected",
    );

  const renderRow = (row: Row, section: RowSection["key"]) =>
    row.kind === "zcode" ? (
      <AppRow
        key="zcode"
        app="zcode"
        name={<span className="truncate">{APP_DISPLAY_NAME.zcode}</span>}
        version={
          <span className="inline-flex items-center gap-1 text-caption text-fg-2">
            {zcodeStatus?.connected
              ? t("appsPage.desktopConnected")
              : notConnectedLabel(section)}
            <HelpTip title={APP_DISPLAY_NAME.zcode} align="end">
              {t("appsPage.zcodeHelp")}
            </HelpTip>
          </span>
        }
        visibility={visibilitySwitch("zcode")}
        action={
          !isZcodeStatusPending &&
          !zcodeStatus?.installed &&
          desktopInstallButton("zcode")
        }
      />
    ) : row.kind === "workbuddy" ? (
      <AppRow
        key="workbuddy"
        app="workbuddy"
        name={<span className="truncate">{workbuddyAppName(wbEdition)}</span>}
        version={
          activeWorkbuddyStatus?.official ? (
            <span className="font-mono text-body font-medium tabular-nums text-fg-1">
              {activeWorkbuddyStatus.official.version ??
                t("appsPage.detectedInstalled")}
            </span>
          ) : (
            <span className="inline-flex items-center gap-1 text-caption text-fg-2">
              {activeWorkbuddyStatus?.connected
                ? t("appsPage.desktopConnected")
                : notConnectedLabel(section)}
              <HelpTip title={workbuddyAppName(wbEdition)} align="end">
                {t("appsPage.workbuddyHelp")}
              </HelpTip>
            </span>
          )
        }
        action={
          activeWorkbuddyStatus?.appFound === false &&
          desktopInstallButton("workbuddy")
        }
        visibility={visibilitySwitch("workbuddy")}
        subRow={workbuddyEditionSubRow}
      />
    ) : row.kind === "desktop" ? (
      <AppRow
        key="claude-desktop"
        app="claude-desktop"
        name={
          <span className="truncate">{APP_DISPLAY_NAME["claude-desktop"]}</span>
        }
        meta={
          officialClaude && (
            <span className="truncate font-mono" title={officialClaude.path}>
              {officialClaude.path}
            </span>
          )
        }
        version={
          officialClaude ? (
            <span className="font-mono text-body font-medium tabular-nums text-fg-1">
              {officialClaude.version ?? t("appsPage.detectedInstalled")}
            </span>
          ) : (
            <span className="inline-flex items-center gap-1 text-caption text-fg-2">
              {desktopStatus?.supported === false
                ? t("appsPage.desktopUnsupported")
                : desktopStatus?.configured
                  ? t("appsPage.desktopConnected")
                  : notConnectedLabel(section)}
              <HelpTip title={APP_DISPLAY_NAME["claude-desktop"]} align="end">
                {t("appsPage.desktopHelp")}
              </HelpTip>
            </span>
          )
        }
        action={
          !officialClaude &&
          !isDesktopStatusPending &&
          !desktopStatus?.installed &&
          desktopInstallButton("claude-desktop")
        }
        visibility={visibilitySwitch("claude-desktop")}
      />
    ) : (
      <ToolRow
        key={rowKey(row)}
        tool={row.tool}
        tools={tools}
        onInstall={(manualUpdate) =>
          setInstallCommandsFor({ tool: row.tool, manualUpdate })
        }
        onUninstall={(tool, path) => setPendingUninstall({ tool, path })}
        visibility={visibilitySwitch(TOOL_APP_IDS[row.tool])}
        subRow={row.tool === qoderTool ? qoderEditionSubRow : undefined}
        companionDesktop={
          row.tool === "agy"
            ? {
                title: "Antigravity Desktop",
                helpKey: "appsPage.agyDesktopHelp",
                status: agyDesktopStatus,
                isPending: isAgyDesktopStatusPending,
              }
            : row.tool === "dsh"
              ? {
                  title: "DeepSeek Harness Desktop",
                  helpKey: "appsPage.dshDesktopHelp",
                  status: dshDesktopStatus,
                  isPending: isDshDesktopStatusPending,
                }
              : row.tool === "opencode"
                ? {
                    title: "OpenCode Desktop",
                    helpKey: "appsPage.opencodeDesktopHelp",
                    status: opencodeDesktopStatus,
                    isPending: isOpencodeDesktopStatusPending,
                  }
                : undefined
        }
      />
    );

  return (
    <>
      <AppPageHeader
        icon={<LayoutGrid className="h-5 w-5" strokeWidth={1.5} />}
        title={t("nav.apps")}
        titleExtra={
          <HelpTip title={t("appsPage.helpTitle")}>
            {t("appsPage.helpBody")}
          </HelpTip>
        }
        actions={
          <div data-tour="apps-actions" className="flex items-center gap-2">
            <span className="whitespace-nowrap text-caption text-fg-3">
              {lastChecked}
            </span>
            {(updatableCount > 0 || tools.batchAction) && (
              <Button
                variant="neutral"
                size="regular"
                disabled={
                  tools.isLoadingTools ||
                  tools.checkingIndependentUpdates ||
                  Boolean(tools.batchAction)
                }
                aria-busy={Boolean(tools.batchAction)}
                onClick={() =>
                  void tools.handleRunToolAction(
                    tools.updatableToolNames,
                    "update",
                    {
                      fromBatchEntry: true,
                      selectedPreviews: tools.batchPreviews,
                      defaultTools: tools.updatableDefaultToolNames,
                    },
                  )
                }
              >
                {tools.batchAction === "update" ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <ArrowUpCircle className="h-3.5 w-3.5" />
                )}
                {t("settings.updateAllTools", { count: updatableCount })}
              </Button>
            )}
            <Button
              variant="neutral"
              size="regular"
              disabled={tools.isLoadingTools || tools.isAnyBusy}
              onClick={() =>
                void Promise.all([
                  tools.checkForUpdates(),
                  refreshClaudeDesktop(),
                  refreshOfficialClaude(),
                  refreshWorkBuddy(),
                  refetchAgyDesktopStatus(),
                  refetchDshDesktopStatus(),
                  refetchOpencodeDesktopStatus(),
                ])
              }
            >
              <RefreshCw
                className={cn(
                  "h-3.5 w-3.5",
                  tools.isLoadingTools && "animate-spin",
                )}
              />
              {/* 两种文案叠在同一格，按钮按较宽的那个定宽，切换时不改变宽度 */}
              <span className="grid justify-items-center [&>*]:col-start-1 [&>*]:row-start-1">
                <span
                  aria-hidden={tools.isLoadingTools}
                  className={cn(tools.isLoadingTools && "invisible")}
                >
                  {t("appsPage.checkUpdates")}
                </span>
                <span
                  aria-hidden={!tools.isLoadingTools}
                  className={cn(!tools.isLoadingTools && "invisible")}
                >
                  {t("appsPage.checking")}
                </span>
              </span>
            </Button>
            <DropdownMenu>
              <HoverTip content={t("common.more")}>
                <DropdownMenuTrigger asChild>
                  <Button
                    variant="quiet"
                    size="icon-compact"
                    className="h-8 w-8"
                    aria-label={t("appsPage.moreActions")}
                  >
                    <MoreHorizontal className="h-4 w-4" />
                  </Button>
                </DropdownMenuTrigger>
              </HoverTip>
              <DropdownMenuContent align="end">
                <DropdownMenuItem
                  disabled={
                    tools.isLoadingTools ||
                    tools.isAnyBusy ||
                    tools.isDiagnosingAll
                  }
                  onSelect={() => void tools.handleDiagnoseAll()}
                >
                  {t("settings.toolDiagnose")}
                </DropdownMenuItem>
                <DropdownMenuItem
                  disabled={!settings}
                  onSelect={() => saveAppOrder(alphabeticalAppOrder)}
                >
                  {t("appsPage.sortByName")}
                </DropdownMenuItem>
                <DropdownMenuItem
                  onSelect={() => setInstallCommandsFor({ tool: "claude" })}
                >
                  {t("appsPage.manualCommands")}
                </DropdownMenuItem>
                <DropdownMenuItem
                  className="text-red-500 focus:text-red-500 dark:text-red-400 dark:focus:text-red-400"
                  onSelect={() => setUninstallCommandsFor({ tool: "claude" })}
                >
                  {t("settings.manualUninstallCommands")}
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          </div>
        }
      />

      <div
        id="main-content"
        className="min-h-0 flex-1 overflow-y-auto scroll-stable"
      >
        <div ref={tableRef} className="px-6 pb-10 pt-4">
          <div
            className={cn(
              APP_ROW_GRID,
              "mx-px h-8 px-4 text-caption font-medium text-fg-2",
            )}
          >
            <SectionTitle title={sections[0]?.title} />
            <span className="text-end">{t("appsPage.columnVersion")}</span>
            {/* 看不见的「安装 / 升级」按钮只用来量宽：操作列始终留出按钮的位置，
                版本号加载完或检查到新版本、按钮冒出来时，版本列不会被推开。 */}
            <div
              data-tool-actions
              aria-hidden
              className="invisible grid w-max justify-self-end [&>*]:col-start-1 [&>*]:row-start-1"
            >
              <Button variant="neutral" size="compact" tabIndex={-1}>
                <Download className="h-3.5 w-3.5" />
                {t("settings.toolInstall")}
              </Button>
              <Button variant="neutral" size="compact" tabIndex={-1}>
                <ArrowUpCircle className="h-3.5 w-3.5" />
                {t("settings.toolUpdate")}
              </Button>
              <Button variant="neutral" size="compact" tabIndex={-1}>
                {t("appsPage.repairInstallation")}
              </Button>
              <Button variant="neutral" size="compact" tabIndex={-1}>
                <ArrowUpCircle className="h-3.5 w-3.5" />
                {t("appsPage.manualUpdateGuide")}
              </Button>
            </div>
            <span className="flex items-center justify-end gap-0.5">
              {t("appsPage.columnVisible")}
              <HelpTip title={t("appsPage.columnVisible")} align="end">
                {t("appsPage.visibleHelp")}
              </HelpTip>
            </span>
            <span />
          </div>

          {sections.map((section, index) => (
            <section key={section.key} aria-label={section.title}>
              {index > 0 && (
                <div className="mx-px mt-4 flex h-8 items-center px-4">
                  <SectionTitle title={section.title} />
                </div>
              )}
              {section.key === "installed" ? (
                // 只有已安装的能拖：未安装的排在哪无所谓；首次探测时还不知道装没装，也先不给拖
                <DndContext
                  sensors={dragSensors}
                  modifiers={verticalDragModifiers}
                  collisionDetection={closestCenter}
                  onDragEnd={handleDragEnd}
                >
                  <SortableContext
                    items={section.rows.map(rowKey)}
                    strategy={verticalListSortingStrategy}
                  >
                    <div className="divide-y divide-border overflow-hidden rounded-panel border border-border bg-surface">
                      {section.rows.map((row) => (
                        <SortableAppRow key={rowKey(row)} id={rowKey(row)}>
                          {renderRow(row, section.key)}
                        </SortableAppRow>
                      ))}
                    </div>
                  </SortableContext>
                </DndContext>
              ) : (
                <div className="divide-y divide-border overflow-hidden rounded-panel border border-border bg-surface">
                  {section.rows.map((row) => renderRow(row, section.key))}
                </div>
              )}
            </section>
          ))}
        </div>
      </div>

      {installCommandsFor && (
        <InstallCommandsDialog
          initialTool={installCommandsFor.tool}
          qoderTool={qoderTool}
          workbuddyEdition={wbEdition}
          manualUpdateRequested={installCommandsFor.manualUpdate}
          preferredTerminal={
            settings ? settings.preferredTerminal?.trim() || "cmd" : null
          }
          onClose={() => setInstallCommandsFor(null)}
          toolVersionByName={tools.toolVersionByName}
          installationReports={tools.installReports}
          lastCheckedAt={tools.lastCheckedAt}
          officialClaudeDesktop={Boolean(officialClaude)}
          isAppInstalled={(app) => {
            if (app === "zcode") return false;
            if (app === "claude-desktop") {
              return Boolean(officialClaude || desktopStatus?.installed);
            }
            return (
              resolveCliInstalledStatus(app, {
                toolVersionByName: tools.toolVersionByName,
                overviews: tools.overviews,
                installReports: tools.installReports,
              }) === true
            );
          }}
          onInstall={installFromChannel}
          isInstallBusy={(app) =>
            app === "claude-desktop"
              ? desktopInstalling
              : !isDesktopInstallApp(app) && tools.busyTools.has(app)
          }
          isInstallQueued={(app) =>
            !isDesktopInstallApp(app) &&
            tools.toolProgress.get(app)?.stage === "queued"
          }
        />
      )}

      {uninstallCommandsFor && (
        <ManualUninstallDialog
          initialTool={uninstallCommandsFor.tool}
          qoderTool={uninstallCommandsFor.qoderTool ?? qoderTool}
          onClose={() => setUninstallCommandsFor(null)}
          toolVersionByName={tools.toolVersionByName}
        />
      )}

      {pendingUninstall && (
        <ToolUninstallConfirmDialog
          tool={pendingUninstall.tool}
          targetPath={pendingUninstall.path}
          wslShellByTool={tools.wslShellByTool}
          onConfirm={(uninstallPlan) => {
            void tools.handleRunToolAction(
              [pendingUninstall.tool],
              "uninstall",
              {
                uninstallPlan,
              },
            );
            setPendingUninstall(null);
          }}
          onCancel={() => setPendingUninstall(null)}
          onManualUninstall={() => {
            const { tool } = pendingUninstall;
            setPendingUninstall(null);
            setUninstallCommandsFor({
              tool,
              qoderTool:
                tool === "qoder" || tool === "qodercn" ? tool : undefined,
            });
          }}
        />
      )}

      <ToolUpgradeConfirmDialog
        isOpen={tools.pendingUpgrade !== null}
        plans={tools.pendingUpgrade?.plans ?? []}
        displayName={toolDisplayName}
        onConfirm={tools.handleConfirmUpgrade}
        onCancel={tools.handleCancelUpgrade}
      />
    </>
  );
}

function AppRow({
  app,
  name,
  meta,
  version,
  action,
  visibility,
  menu,
  footer,
  subRow,
  compactHeader,
}: {
  app: AppId;
  name: React.ReactNode;
  meta?: React.ReactNode;
  version?: React.ReactNode;
  action?: React.ReactNode;
  visibility: React.ReactNode;
  menu?: React.ReactNode;
  footer?: React.ReactNode;
  subRow?: React.ReactNode;
  compactHeader?: boolean;
}) {
  const { t } = useTranslation();
  const dragHandle = useContext(DragHandleContext);
  return (
    <div
      data-tool-row={app}
      data-tour="apps-row"
      className={cn("group relative px-4", compactHeader ? "py-2.5" : "py-3")}
    >
      {dragHandle && (
        // 放在行首的内边距里，不占列宽，表头和各列照旧对齐
        <button
          type="button"
          className={cn(
            "absolute start-0 flex w-4 cursor-grab items-center justify-center text-fg-3 opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100 active:cursor-grabbing",
            compactHeader ? "top-2.5 h-7" : "top-3 h-10",
            dragHandle.isDragging && "cursor-grabbing opacity-100",
          )}
          aria-label={t("appsPage.dragHandle", { name: APP_DISPLAY_NAME[app] })}
          {...dragHandle.attributes}
          {...dragHandle.listeners}
        >
          <GripVertical className="h-4 w-4" />
        </button>
      )}
      <div className={cn(APP_ROW_GRID, compactHeader ? "min-h-7" : "min-h-10")}>
        <div className="flex min-w-0 items-center gap-4">
          <AppGlyph app={app} size={20} badgeClassName="bg-surface" />
          <div className="min-w-0 flex-1">
            <div className="flex min-w-0 items-center gap-1.5 text-strong text-fg-1">
              {name}
            </div>
            {meta && (
              <div className="mt-0.5 flex min-w-0 items-center gap-1.5 text-caption text-fg-2">
                {meta}
              </div>
            )}
          </div>
        </div>
        <div className="text-end">{version}</div>
        <div
          data-tool-actions
          className="flex w-max items-center justify-self-end gap-2 [&>button]:shrink-0"
        >
          {action}
        </div>
        <div className="flex justify-end">{visibility}</div>
        <div className="flex justify-end">{menu}</div>
      </div>
      {footer && <div className="ms-9 mt-2">{footer}</div>}
      {subRow}
    </div>
  );
}

function Pill({ children }: { children: React.ReactNode }) {
  return (
    <span className="inline-flex h-[18px] shrink-0 items-center rounded-full border border-border-strong px-1.5 text-badge text-fg-2">
      {children}
    </span>
  );
}

function SubRowBadge({ children }: { children: React.ReactNode }) {
  return (
    <span className="inline-flex h-4 shrink-0 items-center rounded bg-subtle px-1.5 text-[11px] font-medium leading-none text-fg-2">
      {children}
    </span>
  );
}

function ToolRow({
  tool,
  tools,
  onInstall,
  onUninstall,
  visibility,
  subRow,
  companionDesktop,
}: {
  tool: ToolName;
  tools: ReturnType<typeof useToolManagement>;
  onInstall: (manualUpdate: boolean) => void;
  onUninstall: (tool: ToolName, path?: string) => void;
  visibility: React.ReactNode;
  subRow?: React.ReactNode;
  companionDesktop?: CompanionDesktopInfo;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const info = tools.toolVersionByName.get(tool);
  const report: ToolInstallationReport | undefined =
    tools.installReports?.[tool];
  const usesWsl = info?.env_type === "wsl";
  const preferenceKey = [
    "preferred-cli-installation",
    tool,
    info?.env_type,
    info?.wsl_distro,
    tools.lastCheckedAt,
    report?.installs.map(({ path, real_path }) => [path, real_path]),
  ] as const;
  const preferredEnabled = !usesWsl && isToolPresent(info, report);
  const preferred = useQuery({
    queryKey: preferenceKey,
    queryFn: () => settingsApi.getPreferredToolInstallation(tool),
    enabled: preferredEnabled,
    staleTime: 30_000,
    retry: false,
  });
  const selectPreferred = useMutation({
    mutationFn: ({
      path,
      enabled,
    }: {
      path: string | null;
      enabled?: boolean;
    }) => settingsApi.setPreferredToolInstallation(tool, path, enabled),
    onMutate: () =>
      queryClient.cancelQueries({ queryKey: preferenceKey, exact: true }),
    onSuccess: (policy) => {
      queryClient.setQueryData(preferenceKey, policy);
    },
    onError: (error) =>
      toast.error(t("appsPage.cliPreferenceFailed"), {
        description: extractErrorMessage(error),
      }),
  });
  const nativeReport = usesWsl ? undefined : report;
  const desktop = info?.desktop_installation;
  const {
    detectedInstalls,
    checkIndependentUpdates,
    updates: installationUpdates,
  } = tools.installationsByTool[tool];
  const reportedInstalls = usesWsl
    ? undefined
    : (nativeReport?.installs ?? detectedInstalls);
  const defaultInstall =
    reportedInstalls?.find((install) => install.is_path_default) ??
    reportedInstalls?.[0];
  const inspected =
    !usesWsl && installationUpdates.data?.length
      ? installationUpdates.data.map((row) => row.installation)
      : (detectedInstalls ?? []);
  const installs = desktop
    ? inspected.filter((install) => install.source !== "desktop")
    : inspected;
  const overviewDesktopCopies: ToolInstallation[] =
    companionDesktop &&
    !usesWsl &&
    inspected.length === 0 &&
    !tools.overviews?.[tool]?.is_wsl
      ? (tools.overviews?.[tool]?.installs ?? [])
          .filter((install) => install.source === "desktop")
          .map((install) => ({
            path: install.path,
            source: install.source,
            version: info?.version ?? null,
            runnable: !info?.installed_but_broken,
            error: info?.error ?? null,
            is_path_default: install.is_path_default,
          }))
      : [];
  const desktopCliCopies =
    companionDesktop && !usesWsl
      ? inspected.length > 0
        ? inspected.filter((install) => install.source === "desktop")
        : overviewDesktopCopies
      : [];
  const otherEdition =
    tool === "qoder" ? "qodercn" : tool === "qodercn" ? "qoder" : undefined;
  const otherGroup = otherEdition && tools.installationsByTool[otherEdition];
  const otherCopies = otherGroup?.usesWsl
    ? []
    : otherGroup?.updates.data?.length
      ? otherGroup.updates.data.map(({ installation }) => installation)
      : (otherGroup?.detectedInstalls ?? []);

  const detailsByPath = new Map(
    installationUpdates.data?.map((entry) => [entry.installation.path, entry]),
  );
  const rows: ToolInstallation[] = desktop
    ? [
        {
          path: desktop.path,
          source: "official",
          version: desktop.version,
          runnable: true,
          error: null,
          is_path_default: Boolean(
            installationUpdates.data?.some(
              ({ installation, real_path }) =>
                installation.source === "desktop" &&
                installation.is_path_default &&
                (real_path ?? installation.path).startsWith(`${desktop.path}/`),
            ),
          ),
        },
        ...installs,
      ]
    : installs;

  const policy = preferredEnabled ? preferred.data : undefined;
  const selectedCopy =
    rows.find((install) => install.path === policy?.selected_path) ??
    rows.find(
      (install) =>
        install.real_path && install.real_path === policy?.selected_real_path,
    );
  const desktopSourceLabel =
    tool === "opencode" || tool === "dsh"
      ? `${toolDisplayName(tool)} Desktop`
      : t("appsPage.desktopInstallation");
  const cliSourceLabel = (install: ToolInstallation) =>
    getToolInstallSourceLabel(install.source) ??
    t("appsPage.installSourceUnknown");
  const recognizedSourceLabel = (install: ToolInstallation) =>
    install.source === "official"
      ? "Official"
      : install.source === "desktop"
        ? desktopSourceLabel
        : getToolInstallSourceLabel(install.source);
  const cliCopies = rows.filter(
    (install) => install.source !== "official" && install.source !== "desktop",
  );
  const isCliDisabled = (install: ToolInstallation) =>
    Boolean(
      policy?.disabled_paths.includes(install.path) ||
        (install.real_path &&
          (policy?.disabled_paths.includes(install.real_path) ||
            policy?.disabled_real_paths?.includes(install.real_path))),
    );
  const eligibleCopies = cliCopies.filter(
    (install) => install.runnable && !isCliDisabled(install),
  );
  const bundledAvailable = Boolean(desktop && policy?.bundled_available);
  const automaticSelection =
    policy?.selection === "automatic" || policy?.selection === "bundled";
  const explicitSelection = policy?.selection === "explicit";
  const usingBundled =
    policy?.selection === "bundled" ||
    (explicitSelection && policy?.path === "bundled");

  const isVersionLoading =
    Boolean(tools.loadingTools[tool]) ||
    (tools.isLoadingTools && !tools.toolVersionByName.has(tool));
  const desktopManaged =
    usingBundled ||
    isDesktopManagedTool(tool, tools.overviews) ||
    Boolean(info?.desktop_managed) ||
    defaultInstall?.source === "desktop";
  const hasNewVersion = isUpdateAvailable(info?.version, info?.latest_version);
  const isOutdated =
    !desktopManaged && !nativeReport?.unmanaged && hasNewVersion;
  const copyNodeGap = installationUpdates.data?.find(
    ({ installation }) => installation.is_path_default,
  )?.update_blocked_by_node;
  const nodeGap = isOutdated
    ? (copyNodeGap ?? info?.update_blocked_by_node)
    : null;
  // DeepSeek Harness / OpenCode 桌面版自带的命令行跑不起来也要说出来，只是不在这里修
  const broken =
    Boolean(info?.installed_but_broken) &&
    (!desktopManaged || tool === "dsh" || tool === "opencode");
  const isBusy = tools.busyTools.has(tool);
  const busyAction = tools.busyTools.get(tool);
  const installed = isToolPresent(info, report);
  const canUninstall = !desktopManaged && installed;
  // 安装报告只枚举本机路径，不能据此判断 WSL 中是否已安装。
  const hasLocalInstall =
    Boolean(defaultInstall || tools.overviews?.[tool]?.installs?.length) &&
    info?.env_type !== "wsl";
  const primaryInstall = usingBundled
    ? undefined
    : (selectedCopy ?? defaultInstall);
  const primaryDetail = primaryInstall
    ? detailsByPath.get(primaryInstall.path)
    : undefined;
  const primaryCopyVersion =
    primaryInstall?.version ??
    primaryDetail?.package_version ??
    (primaryInstall && (primaryInstall.is_path_default || rows.length === 1)
      ? report?.package_version
      : undefined);
  const displayVersion = usesWsl
    ? info?.version
    : usingBundled
      ? (desktop?.version ?? info?.version)
      : (primaryCopyVersion ?? info?.version);
  const selectedIsNonDefault = Boolean(
    !usesWsl &&
      selectedCopy &&
      !selectedCopy.is_path_default &&
      rows.length > 1,
  );
  const manualUpdate =
    !selectedIsNonDefault && Boolean(info?.manual_update_only);
  const primaryUpdatePlan =
    !usesWsl && !usingBundled && primaryDetail
      ? availableInstallationUpdate(primaryDetail)
      : undefined;
  const displayLatestVersion =
    usingBundled || desktopManaged
      ? null
      : !usesWsl && primaryDetail?.latest_version
        ? isUpdateAvailable(displayVersion, primaryDetail.latest_version)
          ? primaryDetail.latest_version
          : null
        : selectedIsNonDefault
          ? null
          : hasNewVersion && info?.latest_version
            ? info.latest_version
            : null;
  const primaryNodeGap =
    !usesWsl && primaryDetail?.latest_version
      ? (primaryDetail.update_blocked_by_node ?? null)
      : selectedIsNonDefault
        ? null
        : nodeGap;
  const primaryOutdated = selectedIsNonDefault
    ? Boolean(primaryUpdatePlan)
    : Boolean(primaryUpdatePlan) || isOutdated;
  const primaryBroken =
    broken ||
    (!usesWsl &&
      Boolean(primaryInstall && !primaryInstall.runnable && !desktopManaged));
  const primaryUnmanaged = selectedIsNonDefault
    ? Boolean(primaryDetail && !primaryDetail.plan)
    : Boolean(nativeReport?.unmanaged) && !primaryUpdatePlan;
  const showManualUpdate =
    installed &&
    !desktopManaged &&
    !primaryNodeGap &&
    ((manualUpdate &&
      (Boolean(displayLatestVersion) ||
        (tool === "opencode" && !info?.latest_version))) ||
      (primaryUnmanaged && Boolean(displayLatestVersion)));
  // 离线报告不会钉版本，npm 预发布副本在那里一律算 unmanaged；查到钉死版本的计划就照常升级
  const reportUnmanaged =
    !selectedIsNonDefault &&
    Boolean(nativeReport?.unmanaged) &&
    !primaryUpdatePlan;
  const action:
    | Exclude<ToolLifecycleAction, "uninstall">
    | "manual-update"
    | null =
    (busyAction !== "uninstall" ? busyAction : undefined) ??
    (isVersionLoading ||
    primaryBroken ||
    desktopManaged ||
    (!info?.version && !desktop && !selectedCopy && hasLocalInstall)
      ? null
      : showManualUpdate
        ? "manual-update"
        : reportUnmanaged
          ? null
          : !installed
            ? "install"
            : primaryOutdated && !primaryNodeGap && !manualUpdate
              ? "update"
              : null);
  const sourceLabel = desktop
    ? "Official"
    : desktopManaged
      ? desktopSourceLabel
      : defaultInstall
        ? getToolInstallSourceLabel(defaultInstall.source)
        : undefined;
  const channels = [
    ...new Set(
      [
        sourceLabel,
        ...installs.map(({ source }) => getToolInstallSourceLabel(source)),
      ].filter(Boolean),
    ),
  ];
  const envBadge =
    info?.env_type === "wsl" && ENV_BADGE_CONFIG.wsl
      ? `${t(ENV_BADGE_CONFIG.wsl.labelKey)}${info.wsl_distro ? ` · ${info.wsl_distro}` : ""}`
      : null;

  const actionButton = action ? (
    <Button
      variant="neutral"
      size="compact"
      onClick={
        action === "install" || action === "manual-update"
          ? () => onInstall(action === "manual-update")
          : action === "update" && primaryUpdatePlan
            ? () =>
                tools.handleSelectInstallUpdate(tool, rows, primaryUpdatePlan)
            : () => void tools.handleRunToolAction([tool], action)
      }
      disabled={isVersionLoading || isBusy}
      aria-busy={isBusy}
    >
      {isBusy && busyAction !== "uninstall" ? (
        <Loader2 className="h-3.5 w-3.5 animate-spin" />
      ) : action === "install" ? (
        <Download className="h-3.5 w-3.5" />
      ) : (
        <ArrowUpCircle className="h-3.5 w-3.5" />
      )}
      {action === "install"
        ? t("settings.toolInstall")
        : action === "manual-update"
          ? t("appsPage.manualUpdateGuide")
          : t("settings.toolUpdate")}
    </Button>
  ) : null;

  const selectedChannel = usingBundled
    ? "Official"
    : selectedCopy && (automaticSelection || explicitSelection)
      ? recognizedSourceLabel(selectedCopy)
      : undefined;
  const summaryChannel =
    policy?.supported && policy.selection === "disabled"
      ? undefined
      : usingBundled ||
          (selectedCopy && (automaticSelection || explicitSelection))
        ? selectedChannel
        : channels.length === 1
          ? channels[0]
          : sourceLabel;
  let selectionMessage: string | null = null;
  if (
    policy?.supported &&
    !explicitSelection &&
    (!desktop || cliCopies.length > 0 || policy.selected_path)
  ) {
    if (automaticSelection) {
      if ((channels.length > 1 || policy.path) && selectedChannel) {
        selectionMessage = t("appsPage.cliUsingAutomatic", {
          channel: selectedChannel,
        });
      }
    } else if (policy.selection === "disabled") {
      selectionMessage = t(
        cliCopies.length > 1
          ? "appsPage.cliAllDisabled"
          : "appsPage.cliInstallationDisabled",
      );
    } else {
      selectionMessage = t(
        policy.selection === "ambiguous"
          ? "appsPage.cliSelectionAmbiguous"
          : policy.selection === "unavailable"
            ? "appsPage.cliSelectionUnavailable"
            : "appsPage.cliSelectionUnknown",
      );
    }
  }
  const preferredCopy = eligibleCopies.find(
    (install) => install.path === policy?.path,
  );
  const preferredBundled = bundledAvailable && policy?.path === "bundled";
  const selectedOptionLabel = preferredBundled
    ? "Official"
    : preferredCopy
      ? cliSourceLabel(preferredCopy)
      : policy?.path
        ? t("appsPage.cliDefaultUnavailable")
        : t("common.auto");
  const hasRepeatedChannel =
    new Set(eligibleCopies.map(cliSourceLabel)).size !== eligibleCopies.length;
  const hasUnknownEligible = eligibleCopies.some(
    (install) => !getToolInstallSourceLabel(install.source),
  );
  const versionSelector =
    policy?.supported &&
    (policy.path ||
      cliCopies.length > 1 ||
      (bundledAvailable && cliCopies.length > 0)) ? (
      <Select
        value={policy.path ?? "automatic"}
        disabled={isBusy || selectPreferred.isPending}
        onValueChange={(path) =>
          selectPreferred.mutate({ path: path === "automatic" ? null : path })
        }
      >
        <SelectTrigger
          aria-label={t("appsPage.cliVersionChoice")}
          title={selectedOptionLabel}
          className="h-7 w-max min-w-20 max-w-32 gap-1.5 px-2 text-caption [&>svg]:size-3 [&>svg]:shrink-0"
        >
          <SelectValue>{selectedOptionLabel}</SelectValue>
        </SelectTrigger>
        <SelectContent
          align="end"
          sideOffset={4}
          className={cn(
            "min-w-20",
            (hasRepeatedChannel || hasUnknownEligible) &&
              "w-[min(20rem,var(--radix-select-content-available-width))]",
          )}
        >
          <SelectItem value="automatic">{t("common.auto")}</SelectItem>
          {bundledAvailable && (
            <SelectItem value="bundled">Official</SelectItem>
          )}
          {policy.path &&
            !preferredBundled &&
            !eligibleCopies.some((install) => install.path === policy.path) && (
              <SelectItem value={policy.path} disabled>
                {t("appsPage.cliDefaultUnavailable")}
              </SelectItem>
            )}
          {eligibleCopies.map((install) => {
            const channel = cliSourceLabel(install);
            const showPathSubtitle =
              !getToolInstallSourceLabel(install.source) ||
              (hasRepeatedChannel &&
                eligibleCopies.some(
                  (other) =>
                    other.path !== install.path &&
                    cliSourceLabel(other) === channel,
                ));
            return (
              <SelectItem
                key={install.path}
                value={install.path}
                textValue={channel}
              >
                <span className="block min-w-0">
                  <span className="block truncate">{channel}</span>
                  {showPathSubtitle && (
                    <span
                      className="block truncate text-caption text-fg-2"
                      title={install.path}
                    >
                      {install.path}
                    </span>
                  )}
                </span>
              </SelectItem>
            );
          })}
        </SelectContent>
      </Select>
    ) : null;

  const nodeLine =
    !isVersionLoading && primaryNodeGap ? (
      <p className="flex items-start gap-1 text-caption text-warning-text">
        <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
        {t("appsPage.updateNeedsNode", {
          version: info?.latest_version ?? primaryDetail?.latest_version,
          required: primaryNodeGap.required,
          current: primaryNodeGap.current,
        })}
      </p>
    ) : null;
  const version = isVersionLoading ? (
    <span
      role="status"
      aria-label={t("common.loading")}
      className="inline-flex justify-end"
    >
      <Loader2 className="h-4 w-4 animate-spin text-fg-3" />
    </span>
  ) : desktopManaged && !selectedCopy && !broken ? (
    <div className="font-mono text-body font-medium tabular-nums text-fg-1">
      {desktop?.version ?? info?.version ?? t("appsPage.detectedInstalled")}
    </div>
  ) : primaryBroken ? (
    <div>
      {(primaryCopyVersion ?? report?.package_version) && (
        <div className="font-mono text-body font-medium tabular-nums text-fg-1">
          {primaryCopyVersion ?? report?.package_version}
        </div>
      )}
      <span className="inline-flex items-center gap-1 text-caption font-medium text-warning-text">
        <AlertTriangle className="h-3.5 w-3.5" />
        {t("appsPage.notRunnable")}
      </span>
    </div>
  ) : displayVersion ? (
    <div>
      <div className="font-mono text-body font-medium tabular-nums text-fg-1">
        {displayVersion}
      </div>
      {displayLatestVersion && (
        <div className="text-caption text-fg-2">
          {t("appsPage.newVersion", { version: displayLatestVersion })}
        </div>
      )}
    </div>
  ) : installed ? (
    <span className="text-caption text-fg-2">
      {t("appsPage.detectedInstalled")}
    </span>
  ) : (
    <span className="text-caption text-fg-2">{t("common.notInstalled")}</span>
  );
  const repairPlan = rows
    .filter(
      (install) =>
        !install.runnable && (install.is_path_default || rows.length === 1),
    )
    .map((install) => {
      const detail = detailsByPath.get(install.path);
      return detail?.package_version || report?.package_version
        ? (detail?.plan ??
            (report?.update_plan?.path === install.path
              ? report.update_plan
              : null))
        : null;
    })
    .find((plan) => plan?.source === "npm");

  // 执行期间副行换成进度：排队中，或已用时间 + 命令最新一行输出
  const progress = isBusy ? tools.toolProgress.get(tool) : undefined;
  const progressMeta =
    progress?.stage === "queued" ? (
      <span className="truncate">{t("appsPage.toolQueued")}</span>
    ) : progress?.stage === "running" ? (
      <>
        <ElapsedTime since={progress.startedAt} />
        {progress.line && (
          <span className="min-w-0 truncate font-mono" title={progress.line}>
            {progress.line}
          </span>
        )}
      </>
    ) : null;
  const wslControls =
    info?.env_type === "wsl" || tools.overviews?.[tool]?.is_wsl === true ? (
      <div className="flex items-center gap-2 text-caption text-fg-2">
        <span>Shell</span>
        <Select
          value={tools.wslShellByTool[tool]?.wslShell || "auto"}
          onValueChange={(value) =>
            void tools.handleToolShellChange(tool, value)
          }
          disabled={isVersionLoading || isBusy}
        >
          <SelectTrigger
            className="h-7 w-[82px] text-caption"
            aria-label={t("settings.wslShell")}
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="auto">{t("common.auto")}</SelectItem>
            {WSL_SHELL_OPTIONS.map((shell) => (
              <SelectItem key={shell} value={shell}>
                {shell}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <span>{t("appsPage.wslFlag")}</span>
        <Select
          value={tools.wslShellByTool[tool]?.wslShellFlag || "auto"}
          onValueChange={(value) =>
            void tools.handleToolShellFlagChange(tool, value)
          }
          disabled={isVersionLoading || isBusy}
        >
          <SelectTrigger
            className="h-7 w-[82px] text-caption"
            aria-label={t("appsPage.wslFlag")}
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="auto">{t("common.auto")}</SelectItem>
            {WSL_SHELL_FLAG_OPTIONS.map((flag) => (
              <SelectItem key={flag} value={flag}>
                {flag}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </div>
    ) : null;

  const errorLine =
    !isVersionLoading &&
    (!desktopManaged || broken) &&
    !info?.version &&
    info?.error ? (
      <ToolErrorMessage message={info.error} />
    ) : null;

  const shownPath = usesWsl
    ? undefined
    : usingBundled && desktop
      ? desktop.path
      : (primaryInstall?.path ?? desktop?.path);
  const selectionIssue =
    policy?.supported &&
    (!desktop || cliCopies.length > 0 || policy.selected_path) &&
    (policy.selection === "disabled" ||
      policy.selection === "ambiguous" ||
      (policy.selection === "unavailable" &&
        (cliCopies.length > 0 || Boolean(policy.path))))
      ? t(
          policy.selection === "disabled"
            ? cliCopies.length > 1
              ? "appsPage.cliAllDisabled"
              : "appsPage.cliInstallationDisabled"
            : policy.selection === "ambiguous"
              ? "appsPage.cliSelectionAmbiguous"
              : "appsPage.cliSelectionUnavailable",
        )
      : null;
  const rowMeta = progressMeta ? (
    progressMeta
  ) : policy?.supported && policy.selection === "disabled" ? (
    <span role="status" className="truncate text-warning-text">
      {selectionIssue}
    </span>
  ) : shownPath ? (
    <>
      <span className="min-w-0 truncate font-mono" title={shownPath}>
        {shownPath}
      </span>
      {selectionIssue && (
        <span
          role="status"
          className="shrink-0 truncate text-warning-text"
          title={selectionIssue}
        >
          {selectionIssue}
        </span>
      )}
    </>
  ) : null;

  const standaloneRows =
    companionDesktop && !usesWsl
      ? inspected.filter((install) => install.source !== "desktop")
      : rows;
  const installationGroups = [
    {
      owner: tool,
      copies: standaloneRows,
      details: detailsByPath,
      independent: checkIndependentUpdates,
    },
  ];
  if (otherEdition && otherGroup && otherCopies.length) {
    installationGroups.push({
      owner: otherEdition,
      copies: otherCopies,
      details: new Map(
        otherGroup.updates.data?.map((entry) => [
          entry.installation.path,
          entry,
        ]),
      ),
      independent: otherGroup.checkIndependentUpdates,
    });
  }
  const showDesktopBranch = Boolean(
    companionDesktop &&
      (companionDesktop.status?.installed || desktopCliCopies.length > 0),
  );
  const hasMultiInstall =
    !usesWsl && (standaloneRows.length > 1 || otherCopies.length > 0);
  const useTreeLayout = showDesktopBranch || hasMultiInstall;
  const showCliTerminalNote = Boolean(
    policy?.supported &&
      (versionSelector || selectionMessage || policy.disabled_paths.length > 0),
  );
  const controlsBar =
    versionSelector ||
    selectionMessage ||
    showCliTerminalNote ||
    installationUpdates.isError ? (
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-control border border-border/70 bg-subtle px-3 py-1.5">
        <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-caption">
          {selectionMessage ? (
            <span role="status" className="text-fg-2">
              {selectionMessage}
            </span>
          ) : (
            versionSelector && (
              <span className="font-medium text-fg-2">
                {t("appsPage.cliVersionChoice")}
              </span>
            )
          )}
        </div>
        <div className="ms-auto flex items-center gap-2">
          {versionSelector}
          {installationUpdates.isError && (
            <Button
              variant="quiet"
              size="compact"
              onClick={() => void installationUpdates.refetch()}
            >
              {t("common.retry")}
            </Button>
          )}
        </div>
        {showCliTerminalNote && (
          <p className="w-full text-caption text-fg-2">
            {t("appsPage.cliChoiceTerminalNote")}
          </p>
        )}
      </div>
    ) : null;

  const desktopLine =
    tool === "opencode" && desktopManaged && hasNewVersion ? (
      <p className="flex items-center gap-1 text-caption text-fg-2">
        <Info className="h-3.5 w-3.5" />
        {t("settings.toolUpgradeDesktopManagedDetail")}
      </p>
    ) : null;
  const footer =
    desktopLine ||
    wslControls ||
    errorLine ||
    nodeLine ||
    (!useTreeLayout && controlsBar) ? (
      <div className="space-y-2">
        {errorLine}
        {nodeLine}
        {desktopLine}
        {wslControls}
        {!useTreeLayout && controlsBar}
      </div>
    ) : undefined;

  const singleCopyDisabled =
    !hasMultiInstall &&
    rows.length === 1 &&
    Boolean(policy?.supported) &&
    isCliDisabled(rows[0]) &&
    rows[0].source !== "official" &&
    rows[0].source !== "desktop";
  const singleEnableButton = singleCopyDisabled ? (
    <Button
      size="compact"
      variant="neutral"
      disabled={isBusy || selectPreferred.isPending}
      onClick={() =>
        selectPreferred.mutate({
          path: rows[0].path,
          enabled: true,
        })
      }
    >
      {t("appsPage.cliEnable")}
    </Button>
  ) : null;

  const cliAction =
    repairPlan && !actionButton ? (
      <Button
        size="compact"
        variant="neutral"
        disabled={isBusy}
        onClick={() => tools.handleSelectInstallUpdate(tool, rows, repairPlan)}
      >
        {t("appsPage.repairInstallation")}
      </Button>
    ) : singleEnableButton ? (
      <>
        {actionButton}
        {singleEnableButton}
      </>
    ) : (
      actionButton
    );

  const menu = (canUninstall || busyAction === "uninstall") && (
    <DropdownMenu>
      <HoverTip content={t("common.more")}>
        <DropdownMenuTrigger asChild>
          <Button
            variant="quiet"
            size="icon-compact"
            aria-label={t("appPage.moreActions", {
              name: toolDisplayName(tool),
            })}
            disabled={isVersionLoading || isBusy}
            aria-busy={busyAction === "uninstall" || undefined}
          >
            {busyAction === "uninstall" ? (
              <Loader2 className="h-4 w-4 animate-spin" />
            ) : (
              <MoreHorizontal className="h-4 w-4" strokeWidth={1.5} />
            )}
          </Button>
        </DropdownMenuTrigger>
      </HoverTip>
      <DropdownMenuContent align="end" className="min-w-[160px]">
        <DropdownMenuItem
          onSelect={() => onUninstall(tool)}
          className="text-danger-text focus:text-danger-text"
        >
          <Trash2 className="h-3.5 w-3.5" />
          {t("settings.toolUninstall")}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );

  if (useTreeLayout) {
    const appId = TOOL_APP_IDS[tool];
    const branches: Array<{
      key: string;
      cliSubrow?: AppId;
      desktopSubrow?: AppId;
      installPath?: string;
      content: React.ReactNode;
      footer?: React.ReactNode;
    }> = [];

    if (!hasMultiInstall) {
      if (
        !companionDesktop ||
        standaloneRows.length > 0 ||
        desktopCliCopies.length === 0 ||
        usesWsl ||
        !desktopManaged
      ) {
        branches.push({
          key: `cli:${appId}`,
          cliSubrow: appId,
          content: (
            <div className={cn(APP_ROW_GRID, "py-1.5")}>
              <div className="flex min-w-0 items-start gap-2 ps-[38px]">
                <Terminal
                  className="mt-0.5 h-3.5 w-3.5 shrink-0 text-fg-3"
                  aria-hidden="true"
                />
                <div className="min-w-0 flex-1">
                  <div className="flex min-w-0 items-center gap-1.5 text-caption font-medium text-fg-1">
                    <span className="truncate">CLI</span>
                    {summaryChannel && (
                      <SubRowBadge>{summaryChannel}</SubRowBadge>
                    )}
                    {envBadge && <SubRowBadge>{envBadge}</SubRowBadge>}
                    {singleCopyDisabled && (
                      <SubRowBadge>{t("appsPage.cliDisabled")}</SubRowBadge>
                    )}
                  </div>
                  {rowMeta && (
                    <div className="mt-0.5 flex min-w-0 items-center gap-1.5 text-[11px] leading-4 text-fg-3">
                      {rowMeta}
                    </div>
                  )}
                </div>
              </div>
              <div className="text-end">{version}</div>
              <div
                data-tool-actions
                className="flex w-max items-center justify-self-end gap-2 [&>button]:shrink-0"
              >
                {cliAction}
              </div>
              <div />
              <div className="flex justify-end">{menu}</div>
            </div>
          ),
          footer,
        });
      }
    } else {
      for (const {
        owner,
        copies,
        details,
        independent,
      } of installationGroups) {
        if (!copies.length) continue;
        const editionPill =
          otherEdition && otherCopies.length > 0
            ? t(
                owner === "qoder"
                  ? "qoder.globalEdition"
                  : "qoder.chinaEdition",
              )
            : null;
        for (const install of copies) {
          const detail = details.get(install.path);
          const managedDesktop =
            install.source === "official" || install.source === "desktop";
          const isOfficialDesktop = install.source === "official";
          const disabled = owner === tool && isCliDisabled(install);
          const isPreferred =
            owner === tool &&
            explicitSelection &&
            (usingBundled
              ? install.source === "official"
              : selectedCopy?.path === install.path);
          const copyVersion =
            install.version ??
            detail?.package_version ??
            (install.is_path_default ? report?.package_version : undefined);
          const updatePlan =
            !managedDesktop && independent
              ? availableInstallationUpdate(detail)
              : undefined;
          const copyRepairPlan =
            !install.runnable && !managedDesktop
              ? [
                  detail?.package_version ||
                  (install.is_path_default && report?.package_version)
                    ? (detail?.plan ??
                      (report?.update_plan?.path === install.path
                        ? report.update_plan
                        : null))
                    : null,
                ].find((plan) => plan?.source === "npm")
              : undefined;
          const copyNodeGap =
            detail?.update_blocked_by_node ??
            (install.is_path_default && owner === tool
              ? info?.update_blocked_by_node
              : null);
          const copyLatestVersion = managedDesktop
            ? null
            : independent && detail?.latest_version
              ? isUpdateAvailable(copyVersion, detail.latest_version)
                ? detail.latest_version
                : null
              : !detail &&
                  owner === tool &&
                  install.is_path_default &&
                  !desktopManaged &&
                  hasNewVersion &&
                  info?.latest_version
                ? info.latest_version
                : null;
          const copyHasUpdate = Boolean(copyLatestVersion);
          const copyBusy = tools.busyTools.has(owner);
          const copyProgressMeta =
            copyBusy &&
            owner === tool &&
            (selectedCopy
              ? selectedCopy.path === install.path
              : install.is_path_default)
              ? progressMeta
              : null;
          const channelPill =
            install.source === "desktop"
              ? t("appsPage.desktopInstallation")
              : cliSourceLabel(install);
          const copyError =
            install.error && !install.runnable ? (
              <ToolErrorMessage message={install.error} />
            ) : null;
          const copyNodeLine = copyNodeGap ? (
            <p className="flex items-start gap-1 text-caption text-warning-text">
              <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
              {t("appsPage.updateNeedsNode", {
                version: detail?.latest_version ?? info?.latest_version,
                required: copyNodeGap.required,
                current: copyNodeGap.current,
              })}
            </p>
          ) : null;
          branches.push({
            key: `${owner}:${install.path}`,
            cliSubrow: isOfficialDesktop ? undefined : appId,
            installPath: install.path,
            content: (
              <div className={cn(APP_ROW_GRID, "py-1.5")}>
                <div className="flex min-w-0 items-start gap-2 ps-[38px]">
                  {isOfficialDesktop ? (
                    <Monitor
                      className="mt-0.5 h-3.5 w-3.5 shrink-0 text-fg-3"
                      aria-hidden="true"
                    />
                  ) : (
                    <Terminal
                      className="mt-0.5 h-3.5 w-3.5 shrink-0 text-fg-3"
                      aria-hidden="true"
                    />
                  )}
                  <div className="min-w-0 flex-1">
                    <div className="flex min-w-0 flex-wrap items-center gap-1.5 text-caption font-medium text-fg-1">
                      {isOfficialDesktop ? (
                        <span className="truncate">Official</span>
                      ) : (
                        <>
                          <span className="truncate">CLI</span>
                          <SubRowBadge>{channelPill}</SubRowBadge>
                          {editionPill && (
                            <SubRowBadge>{editionPill}</SubRowBadge>
                          )}
                        </>
                      )}
                      {isOfficialDesktop && desktop?.bundled_cli_version && (
                        <span className="shrink-0 text-[11px] font-normal text-fg-3">
                          {t("appsPage.bundledCliVersion", {
                            version: desktop.bundled_cli_version,
                          })}
                        </span>
                      )}
                      {managedDesktop && (
                        <>
                          <span
                            aria-hidden="true"
                            className="text-[11px] font-normal text-fg-3"
                          >
                            ·
                          </span>
                          <span
                            className="truncate text-[11px] font-normal text-fg-3"
                            title={t("appsPage.desktopSelfUpdates")}
                          >
                            {t("appsPage.desktopSelfUpdates")}
                          </span>
                        </>
                      )}
                      {isPreferred && (
                        <span className="inline-flex h-4 shrink-0 items-center rounded bg-primary/10 px-1.5 text-[11px] font-medium leading-none text-primary">
                          {t("appsPage.cliPreferred")}
                        </span>
                      )}
                      {disabled && (
                        <SubRowBadge>{t("appsPage.cliDisabled")}</SubRowBadge>
                      )}
                    </div>
                    <div className="mt-0.5 flex min-w-0 items-center gap-1.5 text-[11px] leading-4 text-fg-3">
                      {copyProgressMeta ?? (
                        <span
                          className="min-w-0 truncate font-mono"
                          title={install.path}
                        >
                          {install.path}
                        </span>
                      )}
                    </div>
                  </div>
                </div>
                <div className="text-end">
                  {!install.runnable ? (
                    <div>
                      {copyVersion && (
                        <div className="font-mono text-caption font-medium tabular-nums text-fg-1">
                          {copyVersion}
                        </div>
                      )}
                      <span className="inline-flex items-center gap-1 text-[11px] font-medium text-warning-text">
                        <AlertTriangle className="h-3 w-3" />
                        {t("appsPage.notRunnable")}
                      </span>
                    </div>
                  ) : copyVersion ? (
                    <div>
                      <div className="font-mono text-caption font-medium tabular-nums text-fg-1">
                        {copyVersion}
                      </div>
                      {copyLatestVersion && (
                        <div className="text-[11px] text-fg-2">
                          {t("appsPage.newVersion", {
                            version: copyLatestVersion,
                          })}
                        </div>
                      )}
                    </div>
                  ) : (
                    <span className="text-caption text-fg-2">
                      {t("appsPage.detectedInstalled")}
                    </span>
                  )}
                </div>
                <div
                  data-tool-actions
                  className="flex w-max items-center justify-self-end gap-2 [&>button]:shrink-0"
                >
                  {!managedDesktop && (
                    <>
                      {copyRepairPlan ? (
                        <Button
                          size="compact"
                          variant="neutral"
                          disabled={copyBusy}
                          onClick={() =>
                            tools.handleSelectInstallUpdate(
                              owner,
                              copies,
                              copyRepairPlan,
                            )
                          }
                        >
                          {t("appsPage.repairInstallation")}
                        </Button>
                      ) : updatePlan && !copyNodeGap ? (
                        <Button
                          size="compact"
                          variant="neutral"
                          disabled={copyBusy}
                          onClick={() =>
                            tools.handleSelectInstallUpdate(
                              owner,
                              copies,
                              updatePlan,
                            )
                          }
                        >
                          <ArrowUpCircle className="h-3.5 w-3.5" />
                          {t("settings.toolUpdate")}
                        </Button>
                      ) : !updatePlan && copyHasUpdate && !copyNodeGap ? (
                        <Button
                          size="compact"
                          variant="neutral"
                          disabled={copyBusy}
                          onClick={() => onInstall(true)}
                        >
                          <ArrowUpCircle className="h-3.5 w-3.5" />
                          {t("appsPage.manualUpdateGuide")}
                        </Button>
                      ) : null}
                      {policy?.supported && disabled && (
                        <Button
                          size="compact"
                          variant="neutral"
                          disabled={isBusy || selectPreferred.isPending}
                          onClick={() =>
                            selectPreferred.mutate({
                              path: install.path,
                              enabled: true,
                            })
                          }
                        >
                          {t("appsPage.cliEnable")}
                        </Button>
                      )}
                    </>
                  )}
                </div>
                <div />
                <div className="flex justify-end">
                  {!managedDesktop && (
                    <DropdownMenu>
                      <HoverTip content={t("common.more")}>
                        <DropdownMenuTrigger asChild>
                          <Button
                            variant="quiet"
                            size="icon-compact"
                            aria-label={t("appPage.moreActions", {
                              name: toolDisplayName(owner),
                            })}
                            disabled={isVersionLoading || copyBusy}
                            aria-busy={
                              (owner === tool && busyAction === "uninstall") ||
                              undefined
                            }
                          >
                            {owner === tool && busyAction === "uninstall" ? (
                              <Loader2 className="h-4 w-4 animate-spin" />
                            ) : (
                              <MoreHorizontal
                                className="h-4 w-4"
                                strokeWidth={1.5}
                              />
                            )}
                          </Button>
                        </DropdownMenuTrigger>
                      </HoverTip>
                      <DropdownMenuContent
                        align="end"
                        className="min-w-[160px]"
                      >
                        <DropdownMenuItem
                          onSelect={() => onUninstall(owner, install.path)}
                          className="text-danger-text focus:text-danger-text"
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                          {t("settings.toolUninstall")}
                        </DropdownMenuItem>
                      </DropdownMenuContent>
                    </DropdownMenu>
                  )}
                </div>
              </div>
            ),
            footer:
              copyError || copyNodeLine ? (
                <div className="space-y-2">
                  {copyError}
                  {copyNodeLine}
                </div>
              ) : undefined,
          });
        }
      }
    }

    if (showDesktopBranch && companionDesktop) {
      const { status, isPending, title, helpKey } = companionDesktop;
      const primaryDesktopCli =
        desktopCliCopies.find((copy) => copy.is_path_default) ??
        desktopCliCopies[0];
      const bundledVersion = primaryDesktopCli
        ? (primaryDesktopCli.version ??
          detailsByPath.get(primaryDesktopCli.path)?.package_version ??
          (desktopManaged ? info?.version : undefined))
        : undefined;
      const bundledBroken =
        desktopCliCopies.some((copy) => !copy.runnable) ||
        (desktopManaged && broken);
      const bundledError =
        desktopCliCopies.find((copy) => !copy.runnable && copy.error)?.error ??
        (bundledBroken ? info?.error : null);
      const desktopFooter =
        bundledError || (standaloneRows.length === 0 && desktopLine) ? (
          <div className="space-y-1.5">
            {bundledError && <ToolErrorMessage message={bundledError} />}
            {standaloneRows.length === 0 && desktopLine}
          </div>
        ) : undefined;
      branches.push({
        key: `desktop:${appId}`,
        desktopSubrow: appId,
        content: (
          <div className={cn(APP_ROW_GRID, "py-1.5")}>
            <div className="flex min-w-0 items-start gap-2 ps-[38px]">
              <Monitor
                className="mt-0.5 h-3.5 w-3.5 shrink-0 text-fg-3"
                aria-hidden="true"
              />
              <div className="min-w-0 flex-1">
                <div className="flex min-w-0 flex-wrap items-center gap-1.5 text-caption font-medium text-fg-1">
                  <span className="truncate">Desktop</span>
                  <HelpTip title={title} align="start">
                    {t(helpKey)}
                  </HelpTip>
                  {desktopCliCopies.length > 0 && (
                    <>
                      <SubRowBadge>
                        {bundledVersion
                          ? t("appsPage.bundledCliVersion", {
                              version: bundledVersion,
                            })
                          : "CLI"}
                      </SubRowBadge>
                      <span
                        aria-hidden="true"
                        className="text-[11px] font-normal text-fg-3"
                      >
                        ·
                      </span>
                      <span
                        className="truncate text-[11px] font-normal text-fg-3"
                        title={t("appsPage.desktopSelfUpdates")}
                      >
                        {t("appsPage.desktopSelfUpdates")}
                      </span>
                    </>
                  )}
                </div>
                {status?.installPath && (
                  <div className="mt-0.5 flex min-w-0 items-center gap-1.5 text-[11px] leading-4 text-fg-3">
                    <span
                      className="min-w-0 truncate font-mono"
                      title={status.installPath}
                    >
                      {status.installPath}
                    </span>
                  </div>
                )}
                {desktopCliCopies.map((copy) => (
                  <div
                    key={copy.path}
                    data-install-row={copy.path}
                    className="mt-0.5 flex min-w-0 items-center gap-1 text-[11px] leading-4 text-fg-3"
                  >
                    <Terminal
                      className="h-3 w-3 shrink-0 text-fg-3/80"
                      aria-hidden="true"
                    />
                    <span
                      className="min-w-0 truncate font-mono"
                      title={copy.path}
                    >
                      {copy.path}
                    </span>
                  </div>
                ))}
              </div>
            </div>
            <div className="text-end">
              {isPending ? (
                <span className="inline-flex justify-end">
                  <Loader2 className="h-3.5 w-3.5 animate-spin text-fg-3" />
                </span>
              ) : bundledBroken && !status?.installed ? (
                <div>
                  {bundledVersion && (
                    <div className="font-mono text-caption font-medium tabular-nums text-fg-1">
                      {bundledVersion}
                    </div>
                  )}
                  <span className="inline-flex items-center gap-1 text-[11px] font-medium text-warning-text">
                    <AlertTriangle className="h-3 w-3" />
                    {t("appsPage.notRunnable")}
                  </span>
                </div>
              ) : status?.supported === false ? (
                <span className="text-caption text-fg-2">
                  {t("appsPage.desktopUnsupported")}
                </span>
              ) : status?.installed ? (
                <div>
                  {status.version ? (
                    <div className="font-mono text-caption font-medium tabular-nums text-fg-1">
                      {status.version}
                    </div>
                  ) : (
                    <span className="text-caption text-fg-2">
                      {t("appsPage.desktopConnected")}
                    </span>
                  )}
                  {bundledBroken && (
                    <span className="inline-flex items-center gap-1 text-[11px] font-medium text-warning-text">
                      <AlertTriangle className="h-3 w-3" />
                      {t("appsPage.notRunnable")}
                    </span>
                  )}
                </div>
              ) : bundledVersion ? (
                <div className="font-mono text-caption font-medium tabular-nums text-fg-1">
                  {bundledVersion}
                </div>
              ) : (
                <span className="text-caption text-fg-2">
                  {t("appsPage.notDetected")}
                </span>
              )}
            </div>
            <div />
            <div />
            <div />
          </div>
        ),
        footer: desktopFooter,
      });
    }

    return (
      <AppRow
        app={appId}
        compactHeader
        name={
          <span className="truncate">
            {companionDesktop ? APP_DISPLAY_NAME[appId] : toolDisplayName(tool)}
          </span>
        }
        visibility={visibility}
        subRow={
          <>
            {subRow}
            {controlsBar && (
              <div className="ms-[38px] mt-1.5">{controlsBar}</div>
            )}
            <div className="relative mt-1">
              <span
                aria-hidden="true"
                className="pointer-events-none absolute bottom-2 start-[10.5px] top-0.5 w-px rounded-full bg-border/80"
              />
              {branches.map((branch, index) => (
                <div
                  key={branch.key}
                  data-cli-subrow={branch.cliSubrow}
                  data-desktop-subrow={branch.desktopSubrow}
                  data-install-row={branch.installPath}
                >
                  {index > 0 && (
                    <div
                      aria-hidden="true"
                      className="ms-[38px] border-t border-border/40"
                    />
                  )}
                  <div className="-mx-2 rounded-control px-2 transition-colors hover:bg-subtle/40">
                    {branch.content}
                    {branch.footer && (
                      <div className="pb-1.5 ps-[60px] pt-0.5">
                        {branch.footer}
                      </div>
                    )}
                  </div>
                </div>
              ))}
            </div>
          </>
        }
      />
    );
  }

  return (
    <AppRow
      app={TOOL_APP_IDS[tool]}
      name={
        <>
          <span className="truncate">
            {companionDesktop
              ? APP_DISPLAY_NAME[TOOL_APP_IDS[tool]]
              : toolDisplayName(tool)}
          </span>
          {companionDesktop && (
            <HelpTip title={companionDesktop.title} align="start">
              {t(companionDesktop.helpKey)}
            </HelpTip>
          )}
          {summaryChannel && <Pill>{summaryChannel}</Pill>}
          {envBadge && <Pill>{envBadge}</Pill>}
        </>
      }
      meta={rowMeta}
      version={version}
      action={cliAction}
      visibility={visibility}
      menu={menu}
      footer={footer}
      subRow={subRow}
    />
  );
}

function formatElapsed(ms: number) {
  const total = Math.max(0, Math.floor(ms / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = String(total % 60).padStart(2, "0");
  return hours > 0
    ? `${hours}:${String(minutes).padStart(2, "0")}:${seconds}`
    : `${minutes}:${seconds}`;
}

function ElapsedTime({ since }: { since: number }) {
  const { t } = useTranslation();
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);
  return (
    <span className="shrink-0 tabular-nums">
      {t("appsPage.toolElapsed", { time: formatElapsed(now - since) })}
    </span>
  );
}

function SortableAppRow({
  id,
  children,
}: {
  id: AppId;
  children: React.ReactNode;
}) {
  const {
    setNodeRef,
    attributes,
    listeners,
    transform,
    transition,
    isDragging,
  } = useSortable({ id });
  const style: CSSProperties = {
    transform: CSS.Translate.toString(transform),
    transition,
    position: "relative",
    zIndex: isDragging ? 10 : undefined,
  };
  return (
    <div
      ref={setNodeRef}
      style={style}
      className={cn(isDragging && "bg-surface shadow-v7-md")}
    >
      <DragHandleContext.Provider value={{ attributes, listeners, isDragging }}>
        {children}
      </DragHandleContext.Provider>
    </div>
  );
}

function SectionTitle({ title }: { title?: string }) {
  return (
    <h2 className="m-0 truncate text-caption font-semibold text-fg-2">
      {title}
    </h2>
  );
}
