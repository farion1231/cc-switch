import {
  createContext,
  useContext,
  useId,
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
  ChevronDown,
  Download,
  ExternalLink,
  GripVertical,
  Info,
  LayoutGrid,
  Loader2,
  MoreHorizontal,
  RefreshCw,
} from "lucide-react";
import { settingsApi, type AppId } from "@/lib/api";
import { providersApi } from "@/lib/api/providers";
import { CLAUDE_DESKTOP_STATUS_QUERY_KEY } from "@/lib/query/queries";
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
import {
  appListName,
  APP_DISPLAY_NAME,
  AppGlyph,
} from "@/components/shell/AppGlyph";
import { ToolUpgradeConfirmDialog } from "@/components/settings/ToolUpgradeConfirmDialog";
import {
  getToolInstallSourceLabel,
  ToolInstallRow,
} from "@/components/settings/ToolInstallRow";
import { ToolErrorMessage } from "@/components/settings/ToolErrorMessage";
import { ToolUninstallConfirmDialog } from "./ToolUninstallConfirmDialog";
import {
  DESKTOP_DOWNLOADS,
  isDesktopInstallApp,
  type DesktopInstallApp,
  type InstallApp,
} from "./installCommands";
import {
  InstallCommandsDialog,
  type InstallIntent,
} from "./InstallCommandsDialog";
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

// WorkBuddy、ZCode 与 Claude Desktop 一样是桌面应用、自己负责更新，这里只管侧栏显示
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
  (left, right) => appListName(left).localeCompare(appListName(right), "en"),
);

type RowSection = {
  key: "all" | "unknown" | "installed" | "notInstalled";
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

/** 可拖动的行把拖动把手交给里面的 `AppRow`（ToolRow 自己渲染 AppRow，不必逐层传参）。 */
const DragHandleContext = createContext<DragHandle | null>(null);

// 表头和应用行共用列宽；操作列宽取各行按钮和表头量宽按钮的最大值。
// 版本列按内容取宽、最多 168px：它靠右对齐、右边各列等宽，各行仍然对得齐，省下的宽度留给应用名称。
const APP_ROW_GRID =
  "grid grid-cols-[minmax(0,1fr)_fit-content(168px)_var(--apps-actions-width,0px)_56px] items-center gap-x-4";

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
 * 「应用」页（v7）：每个应用一行 = 安装状态 / 版本 + 安装 / 升级 + 在侧栏显示的开关。
 * 隐藏一个应用只影响界面（侧栏、MCP / Skills 的列、提示词和会话的下拉），配置照常同步。
 */
export function AppsPage() {
  const { t, i18n } = useTranslation();
  const [expanded, setExpanded] = useState<Partial<Record<ToolName, boolean>>>(
    {},
  );
  const [desktopInstalling, setDesktopInstalling] = useState(false);
  const { settings, updateSettings, autoSaveSettings } = useSettings({
    loadDirectories: false,
    loadMetadata: false,
  });
  // Qoder CLI 的国际版 / 国内版是同一个应用，这里只显示设置里选的那个版本
  const edition = qoderEdition(settings, i18n.language);
  const qoderTool = qoderToolId(edition);
  const otherQoderTool = qoderTool === "qoder" ? "qodercn" : "qoder";
  const tools = useToolManagement(expanded, qoderTool);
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
    data: cachedAgyDesktopStatus,
    isError: agyDesktopFailed,
    isPending: isAgyDesktopStatusPending,
    refetch: refetchAgyDesktopStatus,
  } = useQuery({
    queryKey: ["agy-desktop-status"],
    queryFn: () => settingsApi.getAgyDesktopStatus(),
    staleTime: 30_000,
  });
  const {
    data: cachedDshDesktopStatus,
    isError: dshDesktopFailed,
    isPending: isDshDesktopStatusPending,
    refetch: refetchDshDesktopStatus,
  } = useQuery({
    queryKey: ["dsh-desktop-status"],
    queryFn: () => settingsApi.getDshDesktopStatus(),
    staleTime: 30_000,
  });
  const {
    data: cachedOpencodeDesktopStatus,
    isError: opencodeDesktopFailed,
    isPending: isOpencodeDesktopStatusPending,
    refetch: refetchOpencodeDesktopStatus,
  } = useQuery({
    queryKey: ["opencode-desktop-status"],
    queryFn: () => settingsApi.getOpencodeDesktopStatus(),
    staleTime: 30_000,
  });

  const companions = {
    agy: {
      status: agyDesktopFailed ? undefined : cachedAgyDesktopStatus,
      pending: isAgyDesktopStatusPending,
      failed: agyDesktopFailed,
    },
    dsh: {
      status: dshDesktopFailed ? undefined : cachedDshDesktopStatus,
      pending: isDshDesktopStatusPending,
      failed: dshDesktopFailed,
    },
    opencode: {
      status: opencodeDesktopFailed ? undefined : cachedOpencodeDesktopStatus,
      pending: isOpencodeDesktopStatusPending,
      failed: opencodeDesktopFailed,
    },
  };
  const companionFor = (tool: string) =>
    tool === "agy" || tool === "dsh" || tool === "opencode"
      ? companions[tool]
      : undefined;

  // 与侧栏、应用配置共用探测结果及冷启动缓存，避免查询尚未完成时顺序不同。
  const { installedApps, notInstalledApps, hasInstalledGrouping } =
    useAppDisplayOrder(settings, i18n.language, { workbuddyStatusEnabled });
  // 拖动仍更新完整的基准顺序，分组只影响展示。
  const appOrder = settings?.appOrder?.length
    ? orderAppIds(settings.appOrder)
    : alphabeticalAppOrder;
  const toRow = (app: AppId): Row =>
    app === "qoder" ? { kind: "tool", tool: qoderTool } : ROW_BY_APP[app];
  // 冷启动时沿用缓存顺序，只有探测结束后才能把失败与未安装分开。
  const uncertain = appOrder.filter((app) => {
    const row = toRow(app);
    if (
      row.kind === "tool" &&
      tools.installationsByTool[row.tool].detectionUnknown &&
      resolveCliInstalledStatus(row.tool, tools) !== true &&
      !(
        app === "qoder" &&
        resolveCliInstalledStatus(otherQoderTool, tools) === true
      ) &&
      !companionFor(row.tool)?.status?.installed
    )
      return true;
    if (app !== "agy" && app !== "dsh" && app !== "opencode") return false;
    const { status, failed, pending } = companions[app];
    if (installedApps.includes(app)) {
      return failed && !resolveCliInstalledStatus(app, tools);
    }
    if (pending || tools.isLoadingTools || tools.loadingTools[app])
      return false;
    const info = tools.toolVersionByName.get(app);
    return !status || !info || Boolean(info.error);
  });
  const installedOrder = appOrder.filter(
    (app) => installedApps.includes(app) && !uncertain.includes(app),
  );
  const sections: RowSection[] = !hasInstalledGrouping
    ? [
        {
          key: "all",
          title: t("appsPage.columnApp"),
          rows: appOrder.map(toRow),
        },
      ]
    : (
        [
          {
            key: "installed",
            apps: installedOrder,
          },
          { key: "unknown", apps: uncertain },
          {
            key: "notInstalled",
            apps: alphabeticalAppOrder.filter(
              (app) =>
                notInstalledApps.includes(app) && !uncertain.includes(app),
            ),
          },
        ] as const
      )
        .map(({ key, apps }) => ({
          key,
          title: t(
            key === "installed"
              ? "appsPage.sectionInstalled"
              : key === "unknown"
                ? "appsPage.componentUnknown"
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
    const actions = Array.from(
      table.querySelectorAll<HTMLElement>("[data-tool-actions]"),
    );
    const updateActionWidth = () => {
      const width = Math.max(
        0,
        ...actions.map((action) => action.getBoundingClientRect().width),
      );
      table.style.setProperty("--apps-actions-width", `${Math.ceil(width)}px`);
    };
    updateActionWidth();
    // 按钮增减、文案或字体变化时同步整列，避免各行自行收缩后版本列错位。
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(updateActionWidth);
    actions.forEach((action) => observer.observe(action));
    return () => observer.disconnect();
  }, [sectionLayoutKey]);

  const menuTrigger = useRef<HTMLButtonElement>(null);
  const [installCommandsFor, setInstallCommandsFor] = useState<{
    tool: InstallApp;
    trigger?: HTMLButtonElement;
    intent?: InstallIntent;
  } | null>(null);
  const [uninstallCommandsFor, setUninstallCommandsFor] = useState<{
    tool: ToolName;
    qoderTool?: "qoder" | "qodercn";
  } | null>(null);
  const [pendingUninstall, setPendingUninstall] = useState<{
    tool: ToolName;
    path?: string;
  } | null>(null);
  // 「诊断安装冲突」（和升级后的自动补诊）有结果的行自动展开，否则点了诊断看起来没反应
  const diagnosedTools = Object.keys(tools.toolDiagnostics) as ToolName[];
  useEffect(() => {
    if (diagnosedTools.length === 0) return;
    setExpanded((prev) => {
      const next = { ...prev };
      for (const tool of diagnosedTools) next[tool] = true;
      return next;
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tools.toolDiagnostics]);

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
      aria-label={t("appsPage.showInSidebar", { name: appListName(app) })}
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

  // 只重排已安装的槽位，避免首次拖动把侧栏里其他应用也改为字母序。
  const handleDragEnd = ({ active, over }: DragEndEvent) => {
    if (!settings || !over || active.id === over.id) return;
    const oldIndex = installedOrder.indexOf(active.id as AppId);
    const newIndex = installedOrder.indexOf(over.id as AppId);
    if (oldIndex === -1 || newIndex === -1) return;
    const reordered = arrayMove(installedOrder, oldIndex, newIndex);
    let index = 0;
    saveAppOrder(
      orderAppIds(settings.appOrder).map((app) =>
        installedOrder.includes(app) ? reordered[index++] : app,
      ),
    );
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
      onClick={(event) =>
        setInstallCommandsFor({ tool: app, trigger: event.currentTarget })
      }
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
        onInstall={(intent, trigger, tool = row.tool) =>
          setInstallCommandsFor({ tool, intent, trigger })
        }
        onUninstall={(tool, path) => setPendingUninstall({ tool, path })}
        expanded={expanded[row.tool] ?? false}
        onToggleExpanded={() =>
          setExpanded((prev) => ({
            ...prev,
            [row.tool]: !prev[row.tool],
            ...(row.tool === qoderTool && {
              [otherQoderTool]: !prev[row.tool],
            }),
          }))
        }
        visibility={visibilitySwitch(TOOL_APP_IDS[row.tool])}
        subRow={row.tool === qoderTool ? qoderEditionSubRow : undefined}
        companion={companionFor(row.tool)}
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
                    ref={menuTrigger}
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
          onRestoreFocus={() => {
            const trigger = installCommandsFor.trigger;
            (trigger?.isConnected && !trigger.disabled
              ? trigger
              : menuTrigger.current
            )?.focus();
          }}
          qoderTool={qoderTool}
          workbuddyEdition={wbEdition}
          intent={installCommandsFor.intent}
          preferredTerminal={
            settings ? settings.preferredTerminal?.trim() || "cmd" : null
          }
          onClose={() => setInstallCommandsFor(null)}
          toolVersionByName={tools.toolVersionByName}
          installationReports={Object.fromEntries(
            Object.entries(tools.installReports ?? {}).filter(
              ([tool]) =>
                !tools.installationsByTool[tool as ToolName].detectionUnknown,
            ),
          )}
          lastCheckedAt={tools.lastCheckedAt}
          desktopStatuses={{
            dsh: companions.dsh.status,
            agy: companions.agy.status,
            opencode: companions.opencode.status,
          }}
          isDetectionUnknown={(tool) =>
            tools.installationsByTool[tool].detectionUnknown
          }
          isAppInstalled={(app) => {
            if (app === "zcode") return false;
            if (app === "claude-desktop") {
              return Boolean(officialClaude || desktopStatus?.installed);
            }
            if (tools.installationsByTool[app].detectionUnknown) {
              return resolveCliInstalledStatus(app, tools) === true;
            }
            const cliInstalled = resolveCliInstalledStatus(app, {
              toolVersionByName: tools.toolVersionByName,
              overviews: tools.overviews,
              installReports: tools.installReports,
            });
            return cliInstalled === true;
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
  footer,
  subRow,
}: {
  app: AppId;
  name: React.ReactNode;
  meta?: React.ReactNode;
  version?: React.ReactNode;
  action?: React.ReactNode;
  visibility: React.ReactNode;
  footer?: React.ReactNode;
  subRow?: React.ReactNode;
}) {
  const { t } = useTranslation();
  const dragHandle = useContext(DragHandleContext);
  return (
    <div
      data-tool-row={app}
      data-tour="apps-row"
      className="group relative px-4 py-3"
    >
      {dragHandle && (
        // 放在行首的内边距里，不占列宽，表头和各列照旧对齐
        <button
          type="button"
          className={cn(
            "absolute start-0 top-3 flex h-10 w-4 cursor-grab items-center justify-center text-fg-3 opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100 active:cursor-grabbing",
            dragHandle.isDragging && "cursor-grabbing opacity-100",
          )}
          aria-label={t("appsPage.dragHandle", { name: appListName(app) })}
          {...dragHandle.attributes}
          {...dragHandle.listeners}
        >
          <GripVertical className="h-4 w-4" />
        </button>
      )}
      <div className={cn(APP_ROW_GRID, "min-h-10")}>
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

function DesktopSummary({
  version,
  bundled,
  hasBundled,
  children,
}: {
  version: React.ReactNode;
  bundled?: string | null;
  hasBundled?: boolean;
  children?: React.ReactNode;
}) {
  const { t } = useTranslation();
  return (
    <>
      <span className="font-mono text-caption">Desktop</span>
      {children}
      {version && (
        <span className="font-mono text-caption text-fg-1">{version}</span>
      )}
      {(bundled || hasBundled) && (
        <span className="text-caption text-fg-2">
          {bundled
            ? t("appsPage.bundledCliVersion", { version: bundled })
            : t("appsPage.componentBundled")}
        </span>
      )}
      <span className="text-caption text-fg-2">
        {t("appsPage.desktopSelfUpdates")}
      </span>
    </>
  );
}

function ToolRow({
  tool,
  tools,
  onInstall,
  onUninstall,
  expanded,
  onToggleExpanded,
  visibility,
  subRow,
  companion,
}: {
  tool: ToolName;
  tools: ReturnType<typeof useToolManagement>;
  onInstall: (
    intent: InstallIntent,
    trigger: HTMLButtonElement,
    owner?: ToolName,
  ) => void;
  onUninstall: (tool: ToolName, path?: string) => void;
  expanded: boolean;
  onToggleExpanded: () => void;
  visibility: React.ReactNode;
  subRow?: React.ReactNode;
  companion?: { status?: DesktopAppStatus; pending: boolean };
}) {
  const { t } = useTranslation();
  const installationPanelId = useId();
  const componentId = useId();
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
  const preferredEnabled =
    !usesWsl && (expanded || isToolPresent(info, report));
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
    copies: inspected,
    overviewOnly,
    detectedInstalls,
    primaryChanged,
    detectionUnknown,
    checkIndependentUpdates,
    updates: installationUpdates,
  } = tools.installationsByTool[tool];
  const reportedInstalls =
    usesWsl || detectionUnknown
      ? undefined
      : primaryChanged
        ? inspected
        : (detectedInstalls ?? inspected);
  // 更新结果可能只含独立 CLI，不能据此覆盖正常的桌面版默认项。
  const refreshedDsh =
    tool === "dsh" &&
    info?.desktop_managed &&
    info.installed_but_broken &&
    !usesWsl &&
    !detectionUnknown &&
    !installationUpdates.isError
      ? installationUpdates.data
      : undefined;
  const refreshedDshDefault =
    refreshedDsh?.length === 1
      ? refreshedDsh[0].installation
      : refreshedDsh?.find(({ installation }) => installation.is_path_default)
          ?.installation;
  const defaultInstall =
    refreshedDshDefault ??
    reportedInstalls?.find((install) => install.is_path_default) ??
    reportedInstalls?.[0];
  const installs = desktop
    ? inspected.filter((install) => install.source !== "desktop")
    : inspected;
  const otherEdition =
    tool === "qoder" ? "qodercn" : tool === "qodercn" ? "qoder" : undefined;
  const otherGroup = otherEdition && tools.installationsByTool[otherEdition];
  const otherCopies = otherGroup?.copies ?? [];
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
  const cliSourceLabel = (install: ToolInstallation) =>
    getToolInstallSourceLabel(install.source) ??
    t("appsPage.installSourceUnknown");
  const recognizedSourceLabel = (install: ToolInstallation) =>
    install.source === "official" || install.source === "desktop"
      ? "Desktop"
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
    (!refreshedDshDefault &&
      (isDesktopManagedTool(tool, tools.overviews) ||
        Boolean(info?.desktop_managed))) ||
    defaultInstall?.source === "desktop";
  const hasNewVersion =
    !primaryChanged && isUpdateAvailable(info?.version, info?.latest_version);
  const isOutdated =
    !desktopManaged && !nativeReport?.unmanaged && hasNewVersion;
  const copyNodeGap = installationUpdates.data?.find(
    ({ installation }) => installation.is_path_default,
  )?.update_blocked_by_node;
  const nodeGap = isOutdated
    ? (copyNodeGap ?? info?.update_blocked_by_node)
    : null;
  // DeepSeek Harness 桌面版自带的命令行跑不起来也要说出来，只是不在这里修
  const broken = refreshedDshDefault
    ? !refreshedDshDefault.runnable
    : Boolean(info?.installed_but_broken) &&
      (!desktopManaged || tool === "dsh");
  const isBusy = tools.busyTools.has(tool);
  const busyAction = tools.busyTools.get(tool);
  const installed = !detectionUnknown && isToolPresent(info, report);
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
    primaryDetail?.installation.version ??
    primaryInstall?.version ??
    primaryDetail?.package_version ??
    (primaryInstall &&
    !overviewOnly &&
    !primaryChanged &&
    (primaryInstall.is_path_default || rows.length === 1)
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
    !selectedIsNonDefault &&
    Boolean(
      info?.manual_update_only ||
        (overviewOnly && primaryInstall?.is_path_default),
    );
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
    detectionUnknown ||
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
  const sourceLabel =
    desktop || desktopManaged
      ? "Desktop"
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
          ? (event) => onInstall(action, event.currentTarget)
          : action === "update" && primaryUpdatePlan
            ? () =>
                tools.handleSelectInstallUpdate(tool, rows, primaryUpdatePlan)
            : () =>
                void tools.handleRunToolAction(
                  [tool],
                  action,
                  action === "update" && rows.length > 1
                    ? { expectedDefault: primaryInstall }
                    : undefined,
                )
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
    ? "Desktop"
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
    ? "Desktop"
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
          {bundledAvailable && <SelectItem value="bundled">Desktop</SelectItem>}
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
    !isVersionLoading && primaryNodeGap && !(expanded && copyNodeGap) ? (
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
  ) : detectionUnknown ? (
    <span className="text-caption text-fg-2">
      {t("appsPage.componentUnknown")}
    </span>
  ) : primaryBroken ? (
    <div>
      {primaryCopyVersion && (
        <div className="font-mono text-body font-medium tabular-nums text-fg-1">
          {primaryCopyVersion}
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

  const probeError = refreshedDshDefault
    ? refreshedDshDefault.error
    : info?.error;
  const errorLine =
    !isVersionLoading &&
    (!desktopManaged || broken) &&
    !(refreshedDshDefault ?? info)?.version &&
    probeError ? (
      <ToolErrorMessage message={probeError} />
    ) : null;

  const loadingDetails = expanded && installationUpdates.isFetching;
  const shownPath = usesWsl
    ? undefined
    : usingBundled && desktop
      ? desktop.path
      : (primaryInstall?.path ?? desktop?.path);
  const status = companion?.status;
  const desktopInstalled = status?.installed;
  const standalone =
    !detectionUnknown &&
    (cliCopies.length > 0 ||
      (!desktopManaged &&
        Boolean(info?.version || info?.installed_but_broken)));
  const requiresOwner =
    tool === "dsh" ||
    (tool === "opencode" && status?.installPath?.endsWith(".app"));
  const matchesBundle = (copy: ToolInstallation) =>
    copy.source === "desktop" &&
    (!requiresOwner ||
      !desktopInstalled ||
      (copy.real_path || copy.path) === status.bundledCliPath);
  const bundled = companion ? rows.find(matchesBundle) : undefined;
  const bundledVersion =
    status?.bundledCliVersion ??
    bundled?.version ??
    (desktopManaged && !usesWsl && (!requiresOwner || bundled?.is_path_default)
      ? info?.version
      : null);
  const mergeBundled = Boolean(desktopInstalled && (bundled || bundledVersion));
  const visibleCopies = mergeBundled
    ? rows.filter((copy) => !matchesBundle(copy))
    : rows;
  const canInspect = visibleCopies.length > 0 || otherCopies.length > 0;
  const missingCodexDesktop =
    tool === "codex" &&
    info?.env_type === "macos" &&
    !desktop &&
    !desktopManaged;
  const showComponents = Boolean(companion || desktop || missingCodexDesktop);
  // WSL and incomplete reports can identify a CLI without a local executable path.
  const needsCliRow = standalone && cliCopies.length === 0;
  const showCliRow =
    !companion &&
    !cliCopies.length &&
    (needsCliRow || missingCodexDesktop || (desktop && !usesWsl));
  const expandable =
    showComponents || canInspect || showCliRow || detectionUnknown;
  const installCount =
    visibleCopies.length +
    otherCopies.length +
    Number(Boolean(desktopInstalled)) +
    Number(needsCliRow);
  const otherInstalls = installCount - 1;
  // 「全部升级」按副本计数，折叠起来的副本也算；这里写明其中几处可升级，数字才对得上
  const otherUpdatable = checkIndependentUpdates
    ? visibleCopies.filter(
        ({ path }) =>
          path !== shownPath &&
          availableInstallationUpdate(detailsByPath.get(path)),
      ).length
    : 0;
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
      {otherInstalls > 0 && (
        <span className="shrink-0 text-caption text-fg-2">
          {otherUpdatable > 0
            ? t("appsPage.otherInstallsUpdatable", {
                count: otherInstalls,
                updatable: otherUpdatable,
              })
            : t("appsPage.otherInstalls", { count: otherInstalls })}
        </span>
      )}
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

  const splitDesktop = desktop && !companion;
  const installationGroups = [
    {
      owner: tool,
      copies: splitDesktop ? visibleCopies.slice(0, 1) : visibleCopies,
      details: detailsByPath,
      independent: checkIndependentUpdates,
    },
  ];
  if (splitDesktop && cliCopies.length) {
    installationGroups.push({ ...installationGroups[0], copies: cliCopies });
  }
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
  const showCliTerminalNote = Boolean(
    policy?.supported &&
      (versionSelector || selectionMessage || policy.disabled_paths.length > 0),
  );
  const checkingCli = Boolean(desktop && (isVersionLoading || loadingDetails));
  const cliFailed =
    detectionUnknown ||
    (desktop
      ? installationUpdates.isError
      : !installed && !isVersionLoading && (!info || Boolean(info.error)));
  const updateCount = companion ? tools.updateCountFor(tool) : 0;
  const desktopVersion =
    desktopInstalled && (status.version || t("appsPage.versionUnknown"));
  const showStandaloneInstall =
    (desktop || desktopManaged) &&
    !checkingCli &&
    !standalone &&
    !broken &&
    !isVersionLoading &&
    !usesWsl &&
    !cliFailed;
  const hideMainInstall =
    action === "install" &&
    !isBusy &&
    ((companion && (desktopInstalled || cliFailed || !status)) ||
      (expanded && (missingCodexDesktop || !!companion)));
  const downloadUrl =
    missingCodexDesktop && !isVersionLoading && !info.error
      ? DESKTOP_DOWNLOADS.codex
      : tool === "dsh" &&
          (info?.env_type === "macos" || info?.env_type === "windows") &&
          status?.supported &&
          !desktopInstalled &&
          !companion?.pending &&
          !bundled &&
          !desktopManaged
        ? DESKTOP_DOWNLOADS.dsh
        : undefined;
  const desktopDownload = downloadUrl && (
    <Button
      size="compact"
      variant="neutral"
      onClick={() =>
        void settingsApi
          .openExternal(downloadUrl)
          .catch(() => toast.error(t("settings.installDocsOpenFailed")))
      }
    >
      <ExternalLink className="h-3.5 w-3.5" />
      {t("appsPage.installDownloadPage")}
    </Button>
  );
  const cliLabel = <span title={t("appsPage.componentCli")}>CLI</span>;
  const uninstallButton = (owner: ToolName, path?: string) => (
    <Button
      size="compact"
      variant="quiet"
      disabled={isVersionLoading || tools.busyTools.has(owner)}
      aria-busy={tools.busyTools.get(owner) === "uninstall" || undefined}
      className="text-danger-text"
      onClick={() => onUninstall(owner, path)}
    >
      {t("settings.toolUninstall")}
    </Button>
  );
  const standaloneRow = (
    <div className="flex min-h-11 flex-wrap items-center gap-2 rounded-control border border-border px-3 py-2 text-caption">
      {cliLabel}
      {showComponents && envBadge && <Pill>{envBadge}</Pill>}
      <div className="ms-auto text-end text-fg-2">
        {checkingCli
          ? t("common.loading")
          : cliFailed
            ? t("appsPage.componentUnknown")
            : desktop || desktopManaged
              ? !standalone && t("common.notInstalled")
              : (companion || !standalone) && version}
      </div>
      {needsCliRow && uninstallButton(tool)}
      {hideMainInstall &&
        !cliFailed &&
        (missingCodexDesktop || status) &&
        actionButton}
      {showStandaloneInstall && (
        <Button
          size="compact"
          variant="neutral"
          disabled={isBusy}
          onClick={(event) => onInstall("standalone", event.currentTarget)}
        >
          <Download className="h-3.5 w-3.5" />
          {t("settings.toolInstall")}
        </Button>
      )}
    </div>
  );
  const appName =
    appListName(TOOL_APP_IDS[tool]) + (tool === "qodercn" ? " CN" : "");
  const desktopHelp = (companion || tool === "codex") && (
    <HelpTip title={`${appName} Desktop`} align="end">
      {t(
        tool === "codex"
          ? "appsPage.codexDesktopHelp"
          : tool === "agy"
            ? "appsPage.agyDesktopHelp"
            : tool === "opencode"
              ? "appsPage.opencodeDesktopHelp"
              : "appsPage.dshDesktopHelp",
      )}
    </HelpTip>
  );
  const installationList =
    expanded && (canInspect || showCliRow) ? (
      <section
        id={installationPanelId}
        aria-label={t("appsPage.inspectInstallations")}
        className={
          showComponents
            ? "space-y-2"
            : "overflow-hidden rounded-control border border-border"
        }
      >
        {canInspect &&
          (visibleCopies.length > 1 ||
            selectionMessage ||
            versionSelector ||
            showCliTerminalNote ||
            installationUpdates.isError ||
            detectionUnknown) && (
            <div
              className={cn(
                "flex flex-wrap items-center justify-between gap-2 border-border bg-subtle px-3 py-2",
                showComponents ? "rounded-control border" : "border-b",
              )}
            >
              <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-caption">
                {!detectionUnknown && (
                  <span className="font-medium text-fg-1">
                    {t("appsPage.installsFound", {
                      count: installCount,
                    })}
                  </span>
                )}
                {selectionMessage && (
                  <span role="status" className="text-fg-2">
                    {selectionMessage}
                  </span>
                )}
              </div>
              <div className="ms-auto flex items-center gap-2">
                {versionSelector}
                {(installationUpdates.isError || detectionUnknown) && (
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
          )}
        {missingCodexDesktop && (
          <div className="flex min-h-11 flex-wrap items-center gap-2 rounded-control border border-border px-3 py-2 text-caption">
            <span className="font-mono">Desktop</span>
            {desktopHelp}
            <span className="ms-auto text-fg-2">
              {isVersionLoading
                ? t("common.loading")
                : info.error
                  ? t("appsPage.componentUnknown")
                  : t("appsPage.notDetected")}
            </span>
            {desktopDownload}
          </div>
        )}
        {installationGroups
          .filter(({ copies }) => copies.length)
          .map(({ owner, copies, details, independent }) => (
            <div
              key={splitDesktop ? copies[0].path : owner}
              className={
                showComponents
                  ? "overflow-hidden rounded-control border border-border"
                  : undefined
              }
            >
              {otherEdition && (
                <h4 className="px-3 pt-2 text-caption font-medium text-fg-2">
                  {t(
                    owner === "qoder"
                      ? "qoder.globalEdition"
                      : "qoder.chinaEdition",
                  )}
                </h4>
              )}
              <ul className="divide-y divide-border bg-surface">
                {copies.map((install) => {
                  const detail = details.get(install.path);
                  const disabled = owner === tool && isCliDisabled(install);
                  const updatePlan = independent
                    ? availableInstallationUpdate(detail)
                    : undefined;
                  const copyVersion =
                    install.version ?? detail?.package_version;
                  const copyHasUpdate = Boolean(
                    independent &&
                      detail?.latest_version &&
                      isUpdateAvailable(copyVersion, detail.latest_version),
                  );
                  const isPreferred =
                    owner === tool &&
                    explicitSelection &&
                    (usingBundled
                      ? install.source === "official"
                      : selectedCopy?.path === install.path);
                  const managedDesktop =
                    install.source === "official" ||
                    install.source === "desktop";
                  return (
                    <li
                      key={install.path}
                      className="flex flex-wrap items-start gap-x-4 gap-y-1.5 px-3 py-2"
                    >
                      <div className="min-w-0 flex-1 basis-52">
                        <div className="flex min-h-7 min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
                          {showComponents && !managedDesktop && cliLabel}
                          {managedDesktop && install.runnable ? (
                            <DesktopSummary
                              version={
                                install.source === "official"
                                  ? (install.version ??
                                    t("appsPage.versionUnknown"))
                                  : null
                              }
                              bundled={
                                install.source === "official"
                                  ? desktop?.bundled_cli_version
                                  : install.version
                              }
                              hasBundled={install.source === "desktop"}
                            >
                              {desktopHelp}
                            </DesktopSummary>
                          ) : (
                            <ToolInstallRow
                              inst={install}
                              packageVersion={detail?.package_version}
                              hidePath
                            />
                          )}
                          {isPreferred && (
                            <span className="inline-flex h-[18px] shrink-0 items-center rounded-full border border-primary/30 bg-primary/10 px-1.5 text-badge font-medium text-primary">
                              {t("appsPage.cliPreferred")}
                            </span>
                          )}
                          {disabled && <Pill>{t("appsPage.cliDisabled")}</Pill>}
                        </div>
                        <p className="whitespace-normal font-mono text-caption text-fg-2 [overflow-wrap:anywhere]">
                          {install.path}
                        </p>
                        {independent &&
                          detail?.latest_version &&
                          isUpdateAvailable(
                            copyVersion,
                            detail.latest_version,
                          ) && (
                            <p className="text-caption text-fg-2">
                              {t("appsPage.newVersion", {
                                version: detail.latest_version,
                              })}
                            </p>
                          )}
                        {install.error && !install.runnable && (
                          <ToolErrorMessage message={install.error} />
                        )}
                        {detail?.update_blocked_by_node && (
                          <p className="text-caption text-warning-text">
                            {t("appsPage.updateNeedsNode", {
                              version: detail.latest_version,
                              required: detail.update_blocked_by_node.required,
                              current: detail.update_blocked_by_node.current,
                            })}
                          </p>
                        )}
                      </div>
                      {!managedDesktop && (
                        <div className="ms-auto flex min-h-7 shrink-0 items-center gap-1">
                          {updatePlan && (
                            <Button
                              size="compact"
                              variant="quiet"
                              disabled={tools.busyTools.has(owner)}
                              onClick={() =>
                                tools.handleSelectInstallUpdate(
                                  owner,
                                  copies,
                                  updatePlan,
                                )
                              }
                            >
                              {t("settings.toolUpdate")}
                            </Button>
                          )}
                          {!updatePlan &&
                            copyHasUpdate &&
                            !detail?.update_blocked_by_node && (
                              <Button
                                size="compact"
                                variant="quiet"
                                disabled={tools.busyTools.has(owner)}
                                onClick={(event) =>
                                  onInstall(
                                    "manual-update",
                                    event.currentTarget,
                                    owner,
                                  )
                                }
                              >
                                {t("appsPage.manualUpdateGuide")}
                              </Button>
                            )}
                          {policy?.supported && disabled && (
                            <Button
                              size="compact"
                              variant="quiet"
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
                          {uninstallButton(owner, install.path)}
                        </div>
                      )}
                    </li>
                  );
                })}
              </ul>
            </div>
          ))}
        {showCliRow && standaloneRow}
      </section>
    ) : null;

  const desktopLine =
    tool === "opencode" && desktopManaged && hasNewVersion ? (
      <p className="flex items-center gap-1 text-caption text-fg-2">
        <Info className="h-3.5 w-3.5" />
        {t("settings.toolUpgradeDesktopManagedDetail")}
      </p>
    ) : null;
  const footer =
    desktopLine || wslControls || errorLine || nodeLine || installationList ? (
      <div className="space-y-2">
        {errorLine}
        {nodeLine}
        {desktopLine}
        {wslControls}
        {installationList}
      </div>
    ) : undefined;

  const desktopPrimary = desktopInstalled && (!standalone || desktopManaged);
  const details = companion && expanded && (
    <div id={componentId} className="space-y-2">
      <div
        data-desktop-subrow={tool}
        className="rounded-control border border-border px-3 py-2"
      >
        <div className="flex min-h-7 flex-wrap items-center gap-x-2 gap-y-1">
          {desktopInstalled ? (
            <DesktopSummary
              version={desktopVersion}
              bundled={bundledVersion}
              hasBundled={mergeBundled}
            >
              {desktopHelp}
            </DesktopSummary>
          ) : (
            <>
              <span className="font-mono text-caption">Desktop</span>
              {desktopHelp}
              <span className="ms-auto text-caption text-fg-2">
                {companion.pending
                  ? t("common.loading")
                  : !status
                    ? t("appsPage.componentUnknown")
                    : !status.supported
                      ? t("appsPage.desktopUnsupported")
                      : t("appsPage.notDetected")}
              </span>
              {desktopDownload}
            </>
          )}
        </div>
        {desktopInstalled && status.installPath && (
          <div
            className="whitespace-normal font-mono text-caption text-fg-2 [overflow-wrap:anywhere]"
            title={status.installPath}
          >
            {status.installPath}
          </div>
        )}
        {mergeBundled &&
          bundled?.path &&
          bundled.path !== status?.installPath && (
            <div
              className="truncate font-mono text-caption text-fg-2"
              title={bundled.path}
            >
              {bundled.path}
            </div>
          )}
        {desktopInstalled && bundled && !bundled.runnable ? (
          <div className="text-caption text-warning-text">
            {t("appsPage.notRunnable")}
            {bundled.error && <ToolErrorMessage message={bundled.error} />}
          </div>
        ) : (
          desktopInstalled &&
          desktopManaged &&
          primaryBroken &&
          !visibleCopies.some((copy) => copy.source === "desktop") &&
          version
        )}
        {!desktopInstalled && (desktopManaged || bundled) && (
          <div className="flex items-center gap-2 text-caption text-fg-2">
            <span>{t("appsPage.componentBundled")}</span>
            <span>{t("appsPage.desktopSelfUpdates")}</span>
          </div>
        )}
      </div>
      {cliCopies.length === 0 && standaloneRow}
      {footer}
    </div>
  );
  return (
    <AppRow
      app={TOOL_APP_IDS[tool]}
      name={
        <>
          {expandable ? (
            <button
              type="button"
              className="inline-flex min-w-0 items-center gap-1 rounded-sm hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
              onClick={onToggleExpanded}
              aria-expanded={expanded}
              aria-controls={
                expanded
                  ? companion
                    ? componentId
                    : installationPanelId
                  : undefined
              }
              aria-busy={loadingDetails || undefined}
              title={t(
                expanded ? "common.collapse" : "appsPage.manageInstallations",
              )}
            >
              <span className="truncate">{appName}</span>
              <ChevronDown
                aria-hidden="true"
                className={cn(
                  "h-4 w-4 shrink-0 text-fg-2 motion-safe:transition-transform",
                  !expanded && "-rotate-90 rtl:rotate-90",
                )}
              />
            </button>
          ) : (
            <span className="truncate">{appName}</span>
          )}
          {showComponents ? (
            <>
              {(desktopInstalled || desktop || desktopManaged) && (
                <Pill>Desktop</Pill>
              )}
              {standalone && (
                <Pill>
                  {usesWsl
                    ? (envBadge ?? "WSL")
                    : summaryChannel && summaryChannel !== "Desktop"
                      ? summaryChannel
                      : "CLI"}
                </Pill>
              )}
              {updateCount > 0 && (
                <span className="shrink-0 text-caption text-primary">
                  {t("appsPage.componentUpdates", { count: updateCount })}
                </span>
              )}
            </>
          ) : (
            <>
              {summaryChannel && <Pill>{summaryChannel}</Pill>}
              {envBadge && <Pill>{envBadge}</Pill>}
            </>
          )}
        </>
      }
      meta={
        desktopPrimary && !progressMeta
          ? status.installPath && (
              <span className="truncate font-mono" title={status.installPath}>
                {status.installPath}
              </span>
            )
          : rowMeta
      }
      version={
        desktopPrimary ? (
          <span className="font-mono text-body font-medium">
            {desktopVersion}
          </span>
        ) : companion &&
          !installed &&
          (companion.pending || !status || cliFailed) ? (
          <span className="text-caption text-fg-2">
            {companion.pending
              ? t("common.loading")
              : t("appsPage.componentUnknown")}
          </span>
        ) : (
          version
        )
      }
      action={
        repairPlan && !actionButton ? (
          <Button
            size="compact"
            variant="neutral"
            disabled={isBusy}
            onClick={() =>
              tools.handleSelectInstallUpdate(tool, rows, repairPlan)
            }
          >
            {t("appsPage.repairInstallation")}
          </Button>
        ) : hideMainInstall ? null : (
          actionButton
        )
      }
      visibility={visibility}
      footer={companion ? details || desktopLine : footer}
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
