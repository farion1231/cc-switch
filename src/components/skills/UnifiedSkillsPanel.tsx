import {
  CatalogControls,
  CatalogValue,
} from "@/components/catalog/CatalogControls";
import {
  repositorySorts,
  skillRepository,
  timestamp,
  useCatalog,
} from "@/components/catalog/catalog";
import React, {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  defaultRangeExtractor,
  useVirtualizer,
  type Range,
} from "@tanstack/react-virtual";
import { useDelayedFlag } from "@/hooks/useDelayedFlag";
import { useTranslation } from "react-i18next";
import {
  ArrowUpCircle,
  Check,
  ChevronDown,
  ListFilter,
  Loader2,
  MoreHorizontal,
  Plus,
  RefreshCw,
  X,
} from "lucide-react";
import { toast } from "@/lib/toast";
import { Button } from "@/components/ui/button";
import { HelpTip } from "@/components/ui/help-tip";
import { Notice, NoticeSlot } from "@/components/ui/notice";
import { PageTabs } from "@/components/ui/page-tabs";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { HoverTip } from "@/components/ui/hover-tip";
import { Checkbox } from "@/components/ui/checkbox";
import { AppPageHeader } from "@/components/shell/AppPageHeader";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { SkillsIcon } from "@/components/BrandIcons";
import {
  type ImportSkillSelection,
  type InstalledSkill,
  type SkillBackupEntry,
  type SkillUpdateInfo,
  useBulkToggleSkillApp,
  useCheckSelectedSkillUpdates,
  useCheckSkillUpdates,
  useDeleteSkillBackup,
  useDiscoverableSkills,
  useDiscoverableSkillsFailures,
  useImportSkillsFromApps,
  useInstallSkillsFromZip,
  useInstalledSkills,
  useIsFetchingDiscoverableSkills,
  useRefreshDiscoverableSkills,
  useRefreshLocalSkillMetadata,
  useRefreshSkillRepos,
  useRestoreSkillBackup,
  useScanUnmanagedSkills,
  useSkillBackups,
  useSkillRepoTokenActions,
  useSkillRepoTokens,
  useSkillRepos,
  useToggleSkillApp,
  useUninstallSkill,
  useMissingSkills,
  useRemoveMissingSkills,
  useUpdateSkill,
} from "@/hooks/useSkills";
import type { AppId } from "@/lib/api/types";
import { settingsApi, skillsApi } from "@/lib/api";
import { copyText } from "@/lib/clipboard";
import { extractErrorMessage } from "@/utils/errorUtils";
import { cn } from "@/lib/utils";
import {
  MatrixCell,
  MatrixColumnHeader,
  MatrixColumnHighlight,
  MatrixSearch,
  NeutralBadge,
  ompDiscoveryColumnNote,
  resolveBulkScope,
  showUndoToast,
} from "@/components/mcp/AppMatrix";
import { V7ConfirmDialog } from "@/components/mcp/formBits";
import { useVisibleAppIds } from "@/components/mcp/useVisibleAppIds";
import {
  SkillsPage,
  type SkillsShRefreshHandle,
  useSkillRepoActions,
} from "./SkillsPage";
import { RepoManagerPanel } from "./RepoManagerPanel";
import { SkillImportDialog } from "./SkillImportDialog";
import { SkillRestoreDialog } from "./SkillRestoreDialog";
import { SkillsStorageSheet } from "./SkillsStorageSheet";
import { useSkillsResync } from "./useSkillsResync";
import { useSkillInstallTargets } from "./useSkillInstallTargets";
import { useInstalledSkillSelection } from "./useInstalledSkillSelection";
import { describeRepoFailures } from "./repoFailures";
import { repoWebUrl } from "./repoUrl";
import type { ZipSkippedSkill } from "@/lib/api/skills";
import { APP_IDS_WITH } from "@/config/appSpecs";

const BACKUP_DIR = "~/.cc-switch/skill-backups";

// 表格最小宽度 = 勾选框 + 名称栏保底 + 每个应用一列（MatrixCell 的 w-9）+ 行尾「⋯」（w-10）+ 左右内边距
const NAME_MIN_WIDTH = 240;
const APP_COLUMN_WIDTH = 36;
/** 已安装列表每行固定高度（h-14），虚拟化按此估算 */
const INSTALLED_ROW_HEIGHT = 56;
const INSTALLED_HEADER_HEIGHT = 44;
const SELECTION_CHECKBOX_CLASS =
  "[--action-fg:black] forced-colors:appearance-auto forced-colors:before:hidden";
const matrixMinWidth = (appCount: number) =>
  8 + 24 + 8 + NAME_MIN_WIDTH + appCount * APP_COLUMN_WIDTH + 40 + 8;

type SkillsView = "installed" | "repos" | "skillssh";
type StatusFilter = "all" | "updates" | "none" | `app:${AppId}`;

interface WriteFailure {
  desired: boolean;
  error: string;
}
const failKey = (id: string, app: AppId) => `${id}\u0000${app}`;

type ConfirmState =
  | { kind: "uninstall"; ids: string[] }
  | { kind: "removeMissing"; ids: string[] }
  | { kind: "updateAll" }
  | { kind: "deleteBackup"; backup: SkillBackupEntry };

interface UnifiedSkillsPanelProps {
  /** 从旧的 skillsDiscovery 视图进来时直接打开「仓库」页签 */
  initialView?: SkillsView | "discover";
  onInteractionBlockedChange?: (blocked: boolean) => void;
  onNavigationBlockedChange?: (blocked: boolean) => void;
}

function isEditableTarget(target: EventTarget | null) {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  if (target instanceof HTMLTextAreaElement) return true;
  if (target instanceof HTMLInputElement) {
    return (
      target.type !== "checkbox" &&
      target.type !== "radio" &&
      target.value !== ""
    );
  }
  return false;
}

/**
 * Skills 全局页（v7）：「已安装」矩阵 +「发现」合成一页。
 * Pi 列常驻（应用页里隐藏 Pi 时才不显示）；Pi 的状态来自后端对 ~/.pi/agent/skills 的目录检查，
 * get_installed_skills 返回前会用这个检查结果覆盖 apps.pi，所以这里显示的不是数据库里的开关。
 */
const UnifiedSkillsPanel: React.FC<UnifiedSkillsPanelProps> = ({
  initialView = "installed",
  onInteractionBlockedChange,
  onNavigationBlockedChange,
}) => {
  const { t, i18n } = useTranslation();
  const appIds = useVisibleAppIds(APP_IDS_WITH.skills);
  const { targets, setTargets, installTo } = useSkillInstallTargets(appIds);

  const resolvedInitialView: SkillsView =
    initialView === "discover" ? "repos" : initialView;
  const [view, setView] = useState<SkillsView>(resolvedInitialView);
  // 「仓库 / skills.sh」第一次打开后就一直挂着（隐藏而不卸载），来回切不再重新加载
  const [reposMounted, setReposMounted] = useState(
    resolvedInitialView === "repos",
  );
  const [skillsShMounted, setSkillsShMounted] = useState(
    resolvedInitialView === "skillssh",
  );
  useEffect(() => {
    if (view === "repos") setReposMounted(true);
    if (view === "skillssh") setSkillsShMounted(true);
  }, [view]);
  const [discoverQuery, setDiscoverQuery] = useState("");
  const [skillsShRefresh, setSkillsShRefresh] = useState<SkillsShRefreshHandle>(
    {
      canRefresh: false,
      refreshing: false,
      refresh: () => undefined,
    },
  );
  const handleSkillsShRefreshChange = useCallback(
    (handle: SkillsShRefreshHandle) => {
      setSkillsShRefresh(handle);
    },
    [],
  );
  const fetchingDiscoverable = useIsFetchingDiscoverableSkills();
  const refreshDiscoverable = useRefreshDiscoverableSkills();
  const refreshSkillRepos = useRefreshSkillRepos();
  const [searchQuery, setSearchQuery] = useState("");
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("all");
  const [sourceFilter, setSourceFilter] = useState("all");
  const searchId = useId();
  const selectionHelpId = useId();
  const isMac = /Mac/i.test(navigator.platform);
  const [fails, setFails] = useState<Record<string, WriteFailure>>({});
  const [confirm, setConfirm] = useState<ConfirmState | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [restoreOpen, setRestoreOpen] = useState(false);
  const [storageOpen, setStorageOpen] = useState(false);
  const [repoManagerOpen, setRepoManagerOpen] = useState(false);
  const [dismissedUnmanaged, setDismissedUnmanaged] = useState<number | null>(
    null,
  );
  /** 关掉「文件已不在」提示时的数量，数量变了再提示 */
  const [dismissedMissing, setDismissedMissing] = useState<number | null>(null);
  /** 关掉的是哪一次检查的「仓库没读到」横幅（按检查时间记） */
  const [dismissedRepoFailAt, setDismissedRepoFailAt] = useState<number | null>(
    null,
  );
  const [highlightId, setHighlightId] = useState<string | null>(null);
  const [writePending, setWritePending] = useState(false);
  const [isUpdatingMany, setIsUpdatingMany] = useState(false);
  // 更新进度：确认框点完就关，进度显示在搜索框旁的按钮上
  const [updateProgress, setUpdateProgress] = useState<{
    done: number;
    total: number;
  } | null>(null);
  const writeLockRef = useRef(false);
  const checkUpdatesLockRef = useRef(false);

  const {
    data: skills,
    isLoading,
    isError,
    error: loadError,
    refetch,
  } = useInstalledSkills();
  // 列表先用数据库快照渲染；本地元数据在后台线程刷新，有新结果时才刷新列表。
  // 独立 query 让开关/安装引起的列表失效不再重复扫描 SSOT 目录（issue #7848）。
  useRefreshLocalSkillMetadata();
  const {
    data: skillBackups = [],
    refetch: refetchSkillBackups,
    isFetching: isFetchingSkillBackups,
  } = useSkillBackups();
  const deleteBackupMutation = useDeleteSkillBackup();
  const toggleAppMutation = useToggleSkillApp();
  const bulkToggleAppMutation = useBulkToggleSkillApp();
  const uninstallMutation = useUninstallSkill();
  const { data: missingIds } = useMissingSkills();
  const removeMissingMutation = useRemoveMissingSkills();
  const restoreBackupMutation = useRestoreSkillBackup();
  // 进入页面时静默扫描一次「本机已有但未管理」的 Skill
  const { data: unmanagedSkills, refetch: scanUnmanaged } =
    useScanUnmanagedSkills({ enabled: true });
  const importMutation = useImportSkillsFromApps();
  const installFromZipMutation = useInstallSkillsFromZip();
  const {
    data: updateCheck,
    refetch: checkUpdates,
    isFetching: isCheckingAllUpdates,
    dataUpdatedAt: updatesCheckedAt,
  } = useCheckSkillUpdates();
  const {
    mutateAsync: checkSelectedUpdates,
    isPending: isCheckingSelectedUpdates,
  } = useCheckSelectedSkillUpdates();
  const isCheckingUpdates = isCheckingAllUpdates || isCheckingSelectedUpdates;
  const skillUpdates = updateCheck?.updates;
  const updateRepoFailures = updateCheck?.failures ?? [];
  const updateSkillMutation = useUpdateSkill();
  const { resync: resyncToApps, isPending: resyncPending } = useSkillsResync();

  const mutationPending =
    deleteBackupMutation.isPending ||
    toggleAppMutation.isPending ||
    bulkToggleAppMutation.isPending ||
    uninstallMutation.isPending ||
    removeMissingMutation.isPending ||
    restoreBackupMutation.isPending ||
    importMutation.isPending ||
    installFromZipMutation.isPending ||
    updateSkillMutation.isPending ||
    isUpdatingMany;
  const dialogOpen =
    importOpen || restoreOpen || confirm !== null || repoManagerOpen;
  const navigationBlocked = writePending || mutationPending || dialogOpen;
  const interactionBlocked = navigationBlocked || isCheckingUpdates;
  // 外观上的禁用晚 300ms 才出现：点一个格子写得很快时不让整页按钮闪一下变灰。
  // 写入本身仍由写锁（writeLockRef / interactionBlocked）拦着。
  const controlsDisabled = useDelayedFlag(interactionBlocked);

  useEffect(() => {
    onInteractionBlockedChange?.(interactionBlocked);
  }, [interactionBlocked, onInteractionBlockedChange]);

  useEffect(() => {
    onNavigationBlockedChange?.(navigationBlocked);
  }, [navigationBlocked, onNavigationBlockedChange]);

  useEffect(
    () => () => {
      onInteractionBlockedChange?.(false);
      onNavigationBlockedChange?.(false);
    },
    [onInteractionBlockedChange, onNavigationBlockedChange],
  );

  const beginWrite = (allowOpenDialog = false) => {
    if (
      checkUpdatesLockRef.current ||
      isCheckingUpdates ||
      writeLockRef.current ||
      mutationPending ||
      (!allowOpenDialog && dialogOpen)
    ) {
      return false;
    }
    writeLockRef.current = true;
    setWritePending(true);
    return true;
  };

  const endWrite = () => {
    writeLockRef.current = false;
    setWritePending(false);
  };

  const listSeparator = t("mcpPage.listSeparator");
  const names = (apps: AppId[]) =>
    apps.map((app) => APP_DISPLAY_NAME[app]).join(listSeparator);
  const noun = t("skillsPage.noun");
  const installedSkills = useMemo(() => skills ?? [], [skills]);

  const installedById = useMemo(() => {
    const map = new Map<string, InstalledSkill>();
    for (const skill of installedSkills) map.set(skill.id, skill);
    return map;
  }, [installedSkills]);

  // ─── 文件已不在的 Skill ─────────────────────────────────────────────
  const missingIdSet = useMemo(() => new Set(missingIds), [missingIds]);
  const missingSkills = installedSkills.filter((skill) =>
    missingIdSet.has(skill.id),
  );
  const nMissing = missingSkills.length;

  // ─── 更新 ───────────────────────────────────────────────────────────
  const applicableSkillUpdates = useMemo(() => {
    if (!skillUpdates?.length) return [];
    return skillUpdates.filter((update) => installedById.has(update.id));
  }, [skillUpdates, installedById]);

  const updatesMap = useMemo(() => {
    const map: Record<string, SkillUpdateInfo> = {};
    for (const update of applicableSkillUpdates) map[update.id] = update;
    return map;
  }, [applicableSkillUpdates]);

  const lastCheckedText = useMemo(() => {
    if (!updatesCheckedAt) return "";
    const minutes = Math.floor((Date.now() - updatesCheckedAt) / 60_000);
    if (minutes < 1) return t("skillsPage.justNow");
    try {
      const rtf = new Intl.RelativeTimeFormat(i18n.language, {
        numeric: "auto",
      });
      return minutes < 60
        ? rtf.format(-minutes, "minute")
        : rtf.format(-Math.floor(minutes / 60), "hour");
    } catch {
      return "";
    }
  }, [updatesCheckedAt, i18n.language, t]);

  // ─── 来源 / 筛选 ────────────────────────────────────────────────────
  const sourceKey = (skill: InstalledSkill) =>
    skill.repoOwner && skill.repoName
      ? `repo:${skill.repoOwner}/${skill.repoName}`
      : "local";

  const sourceLabel = (key: string) =>
    key === "local" ? t("skillsPage.source.local") : key.slice(5);

  const sourceOptions = useMemo(() => {
    const counts = new Map<string, number>();
    for (const skill of installedSkills) {
      const key = sourceKey(skill);
      counts.set(key, (counts.get(key) ?? 0) + 1);
    }
    return [...counts.entries()].sort(([a], [b]) => {
      if (a === "local") return 1;
      if (b === "local") return -1;
      return a.localeCompare(b);
    });
  }, [installedSkills]);

  const searchHaystackById = useMemo(() => {
    const map = new Map<string, string>();
    for (const skill of installedSkills) {
      const repo =
        skill.repoOwner && skill.repoName
          ? `${skill.repoOwner}/${skill.repoName}`
          : "";
      map.set(
        skill.id,
        [
          skill.name,
          skill.id,
          skill.description ?? "",
          skill.directory,
          skill.repoOwner ?? "",
          skill.repoName ?? "",
          repo,
        ]
          .join("\u0000")
          .toLocaleLowerCase(),
      );
    }
    return map;
  }, [installedSkills]);

  const hasAnyEnabledApp = (skill: InstalledSkill) =>
    APP_IDS_WITH.skills.some((app) => Boolean(skill.apps[app]));

  const normalizedQuery = searchQuery.trim().toLocaleLowerCase();
  const matchingSkills = useMemo(() => {
    return installedSkills.filter((skill) => {
      if (statusFilter === "updates" && !updatesMap[skill.id]) return false;
      if (statusFilter === "none" && hasAnyEnabledApp(skill)) return false;
      if (statusFilter.startsWith("app:")) {
        const app = statusFilter.slice(4) as AppId;
        if (!skill.apps[app]) return false;
      }
      if (sourceFilter !== "all" && sourceKey(skill) !== sourceFilter) {
        return false;
      }
      if (!normalizedQuery) return true;
      return (searchHaystackById.get(skill.id) ?? "").includes(normalizedQuery);
    });
  }, [
    installedSkills,
    statusFilter,
    sourceFilter,
    normalizedQuery,
    updatesMap,
    searchHaystackById,
  ]);
  const catalogEntries = useMemo(
    () =>
      matchingSkills.map((skill) => ({
        item: skill,
        name: skill.name,
        repository: skillRepository(skill),
        date: timestamp(skill.updatedAt),
        added: timestamp(skill.installedAt),
        apps: APP_IDS_WITH.skills.filter((app) => skill.apps[app]).length,
      })),
    [matchingSkills],
  );
  const catalog = useCatalog(catalogEntries, {
    scope: "skills-installed",
    sortFields: [
      "default",
      "name",
      "repository",
      "date",
      "added",
      "apps",
      ...repositorySorts,
    ],
    dateFields: ["date", "added", "activity"],
    enabled: view === "installed",
  });
  const filteredSkills = useMemo(
    () => catalog.rows.map(({ item }) => item),
    [catalog.rows],
  );
  const {
    selected,
    setSelected,
    indexById: filteredIndexById,
    pick: handleRowPick,
    setVisibleSelection,
    clear: clearSelection,
    resetRange,
  } = useInstalledSkillSelection(
    filteredSkills,
    normalizedQuery,
    statusFilter,
    sourceFilter,
  );

  // 按 skill.id 分组失败记录，未出错的行拿到稳定 undefined，不会因其他行出错而重渲染
  const failsBySkillId = useMemo(() => {
    const map = new Map<string, Partial<Record<AppId, WriteFailure>>>();
    for (const [key, failure] of Object.entries(fails)) {
      const sep = key.indexOf("\u0000");
      if (sep < 0) continue;
      const skillId = key.slice(0, sep);
      const app = key.slice(sep + 1) as AppId;
      let rowMap = map.get(skillId);
      if (!rowMap) {
        rowMap = {};
        map.set(skillId, rowMap);
      }
      rowMap[app] = failure;
    }
    return map;
  }, [fails]);

  // 「可更新」筛选下把最后一个也更新完：回到全部，免得停在空表上
  const nApplicableUpdates = applicableSkillUpdates.length;
  const prevUpdatesRef = useRef(nApplicableUpdates);
  useEffect(() => {
    if (
      prevUpdatesRef.current > 0 &&
      nApplicableUpdates === 0 &&
      statusFilter === "updates"
    ) {
      setStatusFilter("all");
    }
    prevUpdatesRef.current = nApplicableUpdates;
  }, [nApplicableUpdates, statusFilter]);

  const filtersActive =
    statusFilter !== "all" || sourceFilter !== "all" || catalog.filtersActive;
  const scope = useMemo(
    () =>
      resolveBulkScope(
        installedSkills,
        filteredSkills,
        normalizedQuery ? "search" : filtersActive ? "filter" : null,
      ),
    [installedSkills, filteredSkills, normalizedQuery, filtersActive],
  );

  // 单遍统计每个应用列在全集与当前作用域下的启用数与失败数，避免每列各扫一遍全表
  const installedCountByApp = useMemo(() => {
    const counts: Partial<Record<AppId, number>> = {};
    for (const skill of installedSkills) {
      for (const app of appIds) {
        if (skill.apps[app]) counts[app] = (counts[app] ?? 0) + 1;
      }
    }
    return counts;
  }, [installedSkills, appIds]);

  const scopeStatsByApp = useMemo(() => {
    const enabled: Partial<Record<AppId, number>> = {};
    const failed: Partial<Record<AppId, number>> = {};
    for (const skill of scope.rows) {
      const rowFails = failsBySkillId.get(skill.id);
      for (const app of appIds) {
        if (skill.apps[app]) enabled[app] = (enabled[app] ?? 0) + 1;
        if (rowFails?.[app]) failed[app] = (failed[app] ?? 0) + 1;
      }
    }
    return { enabled, failed };
  }, [scope.rows, appIds, failsBySkillId]);

  const nVisibleSelected = useMemo(() => {
    if (selected.size === 0) return 0;
    let count = 0;
    for (const skill of filteredSkills) {
      if (selected.has(skill.id)) count += 1;
    }
    return count;
  }, [filteredSkills, selected]);

  // 列表虚拟化：千级 Skill 同页滚动，只挂载可视区域和前后各 8 行（每行固定 56px）
  const listScrollRef = useRef<HTMLDivElement>(null);
  const [focusedRowId, setFocusedRowId] = useState<string | null>(null);
  const pendingCheckboxFocus = useRef<string | null>(null);
  const focusedIndex =
    focusedRowId === null ? undefined : filteredIndexById.get(focusedRowId);
  const rangeExtractor = useCallback(
    (range: Range) => {
      const indexes = defaultRangeExtractor(range);
      // Keep the focused control mounted when scrolling with a mouse or trackpad.
      if (focusedIndex === undefined || indexes.includes(focusedIndex)) {
        return indexes;
      }
      return [...indexes, focusedIndex].sort((a, b) => a - b);
    },
    [focusedIndex],
  );
  const getRowKey = useCallback(
    (index: number) => filteredSkills[index]?.id ?? index,
    [filteredSkills],
  );
  const rowVirtualizer = useVirtualizer({
    count: filteredSkills.length,
    getScrollElement: () => listScrollRef.current,
    estimateSize: () => INSTALLED_ROW_HEIGHT,
    getItemKey: getRowKey,
    overscan: 8,
    paddingStart: INSTALLED_HEADER_HEIGHT,
    scrollPaddingStart: INSTALLED_HEADER_HEIGHT,
    rangeExtractor,
    initialRect: { width: 1000, height: 600 },
  });

  useLayoutEffect(() => {
    if (listScrollRef.current) listScrollRef.current.scrollTop = 0;
  }, [
    normalizedQuery,
    statusFilter,
    sourceFilter,
    catalog.stateKey,
    catalog.metrics,
  ]);

  const handleRowFocus = useCallback((id: string, focused: boolean) => {
    setFocusedRowId((current) =>
      focused ? id : current === id ? null : current,
    );
  }, []);

  useLayoutEffect(() => {
    const id = pendingCheckboxFocus.current;
    if (id === null || focusedIndex === undefined) return;
    pendingCheckboxFocus.current = null;
    rowVirtualizer.scrollToIndex?.(focusedIndex);
    document.getElementById(`sk-pick-${id}`)?.focus({ preventScroll: true });
  }, [focusedIndex, rowVirtualizer]);

  useLayoutEffect(() => {
    if (focusedRowId === null || focusedIndex !== undefined) return;
    pendingCheckboxFocus.current = null;
    setFocusedRowId(null);
    if (view === "installed" && document.activeElement === document.body) {
      document.getElementById(searchId)?.focus();
    }
  }, [focusedIndex, focusedRowId, searchId, view]);

  const handleCheckboxKey = (
    event: React.KeyboardEvent<HTMLInputElement>,
    skillId: string,
    checked: boolean,
  ) => {
    if (event.altKey || event.defaultPrevented) return;
    const index = filteredIndexById.get(skillId);
    if (index === undefined) return;

    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "a") {
      event.preventDefault();
      setVisibleSelection(true);
      return;
    }
    if (event.key === "Escape" && selected.size > 0) {
      event.preventDefault();
      clearSelection();
      return;
    }
    if (event.shiftKey && event.key === " ") {
      event.preventDefault();
      handleRowPick(skillId, !checked, "range");
      return;
    }

    const destinations: Record<string, number> = {
      ArrowUp: Math.max(0, index - 1),
      ArrowDown: Math.min(filteredSkills.length - 1, index + 1),
      Home: 0,
      End: filteredSkills.length - 1,
    };
    if (!Object.prototype.hasOwnProperty.call(destinations, event.key)) return;
    event.preventDefault();
    const nextId = filteredSkills[destinations[event.key]].id;
    if (event.shiftKey) handleRowPick(nextId, true, "range", skillId);
    else resetRange();

    if (nextId === focusedRowId) {
      rowVirtualizer.scrollToIndex?.(index);
      return;
    }
    pendingCheckboxFocus.current = nextId;
    setFocusedRowId(nextId);
  };
  const checkboxKeyRef = useRef(handleCheckboxKey);
  checkboxKeyRef.current = handleCheckboxKey;
  const onCheckboxKey = useCallback(
    (...args: Parameters<typeof handleCheckboxKey>) =>
      checkboxKeyRef.current(...args),
    [],
  );

  // 已经不在列表里的勾选自动丢掉（只在已安装集合变化时清理，避免每次勾选都重扫全表）
  useEffect(() => {
    setSelected((prev) => {
      if (prev.size === 0) return prev;
      let changed = false;
      const next = new Set<string>();
      for (const id of prev) {
        if (installedById.has(id)) next.add(id);
        else changed = true;
      }
      return changed ? next : prev;
    });
  }, [installedById]);

  // 从「发现」跳回来时定位到那一行（虚拟列表需先滚动到位再聚焦）
  useEffect(() => {
    if (!highlightId || view !== "installed") return;
    const idx = filteredSkills.findIndex((skill) => skill.id === highlightId);
    if (idx >= 0) {
      rowVirtualizer.scrollToIndex?.(idx, { align: "center" });
    }
    const focusRow = () => {
      const row = document.getElementById(`sk-row-${highlightId}`);
      row?.scrollIntoView?.({ block: "center" });
      row?.focus?.({ preventScroll: true });
      return Boolean(row);
    };
    if (!focusRow()) {
      const raf = requestAnimationFrame(() => {
        focusRow();
      });
      return () => cancelAnimationFrame(raf);
    }
  }, [highlightId, view, filteredSkills, rowVirtualizer]);

  // 在「仓库 / skills.sh」段按 Escape 回到「已安装」
  useEffect(() => {
    if (view === "installed") return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      if (document.body.style.overflow === "hidden") return;
      if (isEditableTarget(event.target)) return;
      event.preventDefault();
      setView("installed");
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [view]);

  // ─── 写入与失败记录 ────────────────────────────────────────────────
  const recordResult = (
    id: string,
    app: AppId,
    desired: boolean,
    error?: unknown,
  ) =>
    setFails((prev) => {
      const next = { ...prev };
      const key = failKey(id, app);
      if (error === undefined) delete next[key];
      else next[key] = { desired, error: extractErrorMessage(error) };
      return next;
    });

  const recordEnableFailures = (
    failures: Array<{ id: string; app: AppId; error: unknown }>,
  ) => {
    for (const failure of failures) {
      recordResult(failure.id, failure.app, true, failure.error);
    }
  };

  const writeOne = async (id: string, app: AppId, enabled: boolean) => {
    if (!beginWrite()) return;
    try {
      await toggleAppMutation.mutateAsync({ id, app, enabled });
      recordResult(id, app, enabled);
    } catch (error) {
      recordResult(id, app, enabled, error);
    } finally {
      endWrite();
    }
  };

  const writeMany = async (ids: string[], app: AppId, enabled: boolean) => {
    if (ids.length === 0) return { succeeded: [] as string[], failed: 0 };
    try {
      const result = await bulkToggleAppMutation.mutateAsync({
        ids,
        app,
        enabled,
      });
      for (const id of result.succeeded) recordResult(id, app, enabled);
      for (const failure of result.failed) {
        recordResult(failure.item, app, enabled, failure.error);
      }
      return { succeeded: result.succeeded, failed: result.failed.length };
    } catch (error) {
      for (const id of ids) recordResult(id, app, enabled, error);
      return { succeeded: [] as string[], failed: ids.length };
    }
  };

  const bulkToggle = async (
    ids: string[],
    app: AppId,
    enabled: boolean,
    toastKey: { on: string; off: string },
  ) => {
    if (!beginWrite()) return;
    try {
      const { succeeded, failed } = await writeMany(ids, app, enabled);
      let text = t(enabled ? toastKey.on : toastKey.off, {
        app: APP_DISPLAY_NAME[app],
        count: succeeded.length,
        noun,
      });
      if (failed) text += t("appMatrix.toast.partialFail", { count: failed });
      showUndoToast(
        text,
        t("appMatrix.undo"),
        succeeded.length
          ? () => {
              void (async () => {
                if (!beginWrite()) return;
                try {
                  const result = await writeMany(succeeded, app, !enabled);
                  if (result.failed) {
                    toast[result.succeeded.length ? "warning" : "error"](
                      t("common.bulkToggleFailed", { count: result.failed }),
                      { closeButton: true },
                    );
                  } else {
                    toast.success(t("appMatrix.toast.undone"), {
                      closeButton: true,
                    });
                  }
                } finally {
                  endWrite();
                }
              })();
            }
          : undefined,
        failed ? (succeeded.length ? "warning" : "error") : "success",
      );
    } finally {
      endWrite();
    }
  };

  const handleColumnBulk = (app: AppId, enabled: boolean) => {
    const ids = scope.rows
      .filter((skill) => Boolean(skill.apps[app]) !== enabled)
      .map((skill) => skill.id);
    if (ids.length === 0) return;
    void bulkToggle(ids, app, enabled, {
      on: "appMatrix.toast.enabled",
      off: "appMatrix.toast.disabled",
    });
  };

  const handleSelectionToggle = (app: AppId, enabled: boolean) => {
    const chosen = installedSkills.filter((skill) => selected.has(skill.id));
    const ids = chosen
      .filter((skill) => Boolean(skill.apps[app]) !== enabled)
      .map((skill) => skill.id);
    if (ids.length === 0) {
      toast.info(
        enabled
          ? t("skillsPage.toast.selectionAlreadyOn", {
              count: chosen.length,
              app: APP_DISPLAY_NAME[app],
            })
          : t("skillsPage.toast.selectionAlreadyOff", {
              count: chosen.length,
              app: APP_DISPLAY_NAME[app],
            }),
        { closeButton: true },
      );
      return;
    }
    void bulkToggle(ids, app, enabled, {
      on: "appMatrix.toast.enabled",
      off: "skillsPage.toast.disabledSelection",
    });
  };

  // ─── 卸载 / 更新 ────────────────────────────────────────────────────
  /** 没有主副本可比对的，普通卸载可能删掉用户自己的同名目录：这些只移除记录 */
  const askUninstall = (ids: string[]) =>
    setConfirm({
      kind: ids.every((id) => missingIdSet.has(id))
        ? "removeMissing"
        : "uninstall",
      ids,
    });

  const uninstallIds = async (allIds: string[]) => {
    const recordOnly = allIds.filter((id) => missingIdSet.has(id));
    if (recordOnly.length > 0 && !(await removeMissing(recordOnly))) return;
    const ids = allIds.filter((id) => !missingIdSet.has(id));
    if (!beginWrite(true)) return;
    const done: InstalledSkill[] = [];
    let piWarning: string | undefined;
    let backupPath: string | undefined;
    try {
      for (const id of ids) {
        const skill = installedById.get(id);
        try {
          const result = await uninstallMutation.mutateAsync(id);
          if (skill) done.push(skill);
          if (result.preservedPiPath) {
            piWarning = t("skills.uninstallPiPreserved", {
              path: result.preservedPiPath,
            });
          } else if (result.piCleanupIncomplete) {
            piWarning = t("skills.uninstallPiCleanupIncomplete");
          }
          if (result.backupPath) backupPath = result.backupPath;
        } catch (error) {
          toast.error(t("common.error"), {
            description: `${skill?.name ?? id}: ${String(error)}`,
          });
        }
      }
      setConfirm(null);
      setSelected((prev) => {
        const next = new Set(prev);
        for (const id of ids) next.delete(id);
        return next;
      });
    } finally {
      endWrite();
    }
    if (done.length === 0) return;
    const text =
      done.length === 1
        ? t("skills.uninstallSuccess", { name: done[0].name })
        : t("skillsPage.toast.uninstalledMany", { count: done.length });
    const options = {
      description:
        piWarning ??
        (done.length === 1 && backupPath
          ? t("skills.backup.location", { path: backupPath })
          : t("skillsPage.toast.backupAt", { path: BACKUP_DIR })),
      closeButton: true,
    };
    if (piWarning) toast.warning(text, options);
    else toast.success(text, options);
  };

  const removeMissing = async (ids: string[]) => {
    if (!beginWrite(true)) return false;
    try {
      const removed = await removeMissingMutation.mutateAsync(ids);
      if (removed.length > 0) {
        toast.success(
          t("skillsPage.toast.missingRemoved", { count: removed.length }),
          { closeButton: true },
        );
      }
      return true;
    } catch (error) {
      toast.error(t("common.error"), { description: String(error) });
      return false;
    } finally {
      setConfirm(null);
      endWrite();
    }
  };

  const updateIds = async (ids: string[], allowOpenDialog = false) => {
    if (ids.length === 0 || !beginWrite(allowOpenDialog)) return;
    // 不让确认框等着整批更新跑完：点了确认就关，每行的 ⋯ 和页头按钮显示进度
    setConfirm(null);
    setIsUpdatingMany(ids.length > 1);
    setUpdateProgress({ done: 0, total: ids.length });
    const updated: string[] = [];
    try {
      for (const [index, id] of ids.entries()) {
        try {
          const result = await updateSkillMutation.mutateAsync(id);
          updated.push(result.name);
        } catch (error) {
          const name = installedById.get(id)?.name;
          toast.error(t("skills.updateFailed"), {
            description: `${name ?? id}: ${String(error)}`,
          });
        }
        setUpdateProgress({ done: index + 1, total: ids.length });
      }
    } finally {
      setIsUpdatingMany(false);
      setUpdateProgress(null);
      endWrite();
    }
    if (updated.length === 1) {
      toast.success(t("skills.updateSuccess", { name: updated[0] }), {
        closeButton: true,
      });
    } else if (updated.length > 1) {
      toast.success(t("skills.updateAllSuccess", { count: updated.length }), {
        closeButton: true,
      });
    }
  };

  const handleCheckUpdates = async () => {
    if (
      checkUpdatesLockRef.current ||
      writeLockRef.current ||
      interactionBlocked
    ) {
      return;
    }
    checkUpdatesLockRef.current = true;
    try {
      const result = await checkUpdates();
      const installedIds = new Set(installedSkills.map((skill) => skill.id));
      const updates = (result.data?.updates ?? []).filter((update) =>
        installedIds.has(update.id),
      );
      const failures = result.data?.failures ?? [];
      setDismissedRepoFailAt(null);
      if (updates.length === 0 && failures.length > 0) {
        // 有仓库没读到时不能说「全部最新」；哪些仓库、为什么写在横幅里
        toast.warning(
          t("skills.updatesIncomplete", { count: failures.length }),
          { closeButton: true },
        );
      } else if (updates.length === 0) {
        toast.success(t("skills.noUpdates"), { closeButton: true });
      } else {
        // 查到就直接问要不要全部更新，不用再去筛选里找「全部更新」
        setConfirm({ kind: "updateAll" });
      }
    } catch (error) {
      toast.error(t("common.error"), { description: String(error) });
    } finally {
      checkUpdatesLockRef.current = false;
    }
  };

  const handleUpdateSelected = async () => {
    const knownIds = [...selected].filter((id) => updatesMap[id]);
    const uncheckedIds = [...selected].filter((id) => !updatesMap[id]);
    if (uncheckedIds.length === 0) {
      await updateIds(knownIds);
      return;
    }
    if (
      checkUpdatesLockRef.current ||
      writeLockRef.current ||
      interactionBlocked
    ) {
      return;
    }
    checkUpdatesLockRef.current = true;
    try {
      const { updates, failures } = await checkSelectedUpdates(uncheckedIds);
      checkUpdatesLockRef.current = false;
      const outdatedIds = [...knownIds, ...updates.map(({ id }) => id)];
      if (outdatedIds.length > 0) {
        await updateIds(outdatedIds);
      } else if (failures.length > 0) {
        toast.warning(
          t("skills.updatesIncomplete", { count: failures.length }),
          { closeButton: true },
        );
      } else {
        toast.info(t("skillsPage.toast.noUpdatesInSelection"), {
          closeButton: true,
        });
      }
    } catch (error) {
      toast.error(t("common.error"), { description: String(error) });
    } finally {
      checkUpdatesLockRef.current = false;
    }
  };

  // 「立即重新同步」也放在 ⋯ 菜单（#9417）：不用每次打开「存储与同步」对话框
  const handleResyncToApps = async () => {
    if (resyncPending || !beginWrite()) return;
    try {
      await resyncToApps();
    } finally {
      endWrite();
    }
  };

  // ─── 导入 / ZIP / 备份 ───────────────────────────────────────────────
  const handleOpenImport = async () => {
    if (!beginWrite()) return;
    try {
      const result = await scanUnmanaged();
      if (!result.data || result.data.length === 0) {
        toast.success(t("skills.noUnmanagedFound"), { closeButton: true });
        return;
      }
      setImportOpen(true);
    } catch (error) {
      toast.error(t("common.error"), { description: String(error) });
    } finally {
      endWrite();
    }
  };

  const handleImport = async (imports: ImportSkillSelection[]) => {
    if (!beginWrite(true)) return;
    try {
      const imported = await importMutation.mutateAsync(imports);
      setImportOpen(false);
      toast.success(t("skills.importSuccess", { count: imported.length }), {
        closeButton: true,
      });
    } catch (error) {
      toast.error(t("common.error"), { description: String(error) });
    } finally {
      endWrite();
    }
  };

  const reportEnableFailures = (
    failures: Array<{ id: string; app: AppId; error: unknown }>,
  ) => {
    if (failures.length === 0) return;
    recordEnableFailures(failures);
    toast.warning(
      t("skillsPage.toast.enableFailed", {
        apps: names([...new Set(failures.map((failure) => failure.app))]),
      }),
      { closeButton: true },
    );
  };

  const handleInstallFromZip = async () => {
    if (!beginWrite()) return;
    try {
      const filePath = await skillsApi.openZipFileDialog();
      if (!filePath) return;
      let skipped: ZipSkippedSkill[] = [];
      const { installed, failures } = await installTo(async (firstApp) => {
        const result = await installFromZipMutation.mutateAsync({
          filePath,
          currentApp: firstApp,
        });
        skipped = result.skipped;
        return result.installed;
      });
      if (skipped.length > 0) {
        // #3749：同名被跳过要说清楚跳过了哪些、被谁占用，不能说成「ZIP 里没有技能」
        const list = skipped
          .map((item) =>
            t("skills.installFromZip.skippedItem", {
              directory: item.directory,
              name: item.existingName,
            }),
          )
          .join(listSeparator);
        toast.warning(
          installed.length === 0
            ? t("skills.installFromZip.allSkipped", { count: skipped.length })
            : t("skills.installFromZip.skippedTitle", {
                count: skipped.length,
              }),
          {
            description: t("skills.installFromZip.skippedBody", { list }),
            closeButton: true,
          },
        );
      }
      if (installed.length === 0) {
        if (skipped.length === 0) {
          toast.info(t("skills.installFromZip.noSkillsFound"), {
            closeButton: true,
          });
        }
      } else if (installed.length === 1) {
        toast.success(
          t("skillsPage.toast.installed", {
            name: installed[0].name,
            apps: names(targets),
          }),
          { closeButton: true },
        );
      } else {
        toast.success(
          t("skillsPage.toast.installedMany", {
            count: installed.length,
            apps: names(targets),
          }),
          { closeButton: true },
        );
      }
      reportEnableFailures(failures);
    } catch (error) {
      toast.error(t("skills.installFailed"), { description: String(error) });
    } finally {
      endWrite();
    }
  };

  const handleOpenRestoreFromBackup = async () => {
    if (!beginWrite()) return;
    setRestoreOpen(true);
    try {
      await refetchSkillBackups({ throwOnError: true });
    } catch (error) {
      setRestoreOpen(false);
      toast.error(t("common.error"), { description: String(error) });
    } finally {
      endWrite();
    }
  };

  const handleRestoreFromBackup = async (backupId: string) => {
    if (!beginWrite(true)) return;
    try {
      const { installed, failures } = await installTo(async (firstApp) => [
        await restoreBackupMutation.mutateAsync({
          backupId,
          currentApp: firstApp,
        }),
      ]);
      setRestoreOpen(false);
      toast.success(
        t("skills.restoreFromBackup.success", { name: installed[0]?.name }),
        { closeButton: true },
      );
      reportEnableFailures(failures);
    } catch (error) {
      toast.error(t("skills.restoreFromBackup.failed"), {
        description: String(error),
      });
    } finally {
      endWrite();
    }
  };

  const confirmDeleteBackup = async (backup: SkillBackupEntry) => {
    if (!beginWrite(true)) return;
    try {
      let deleteSucceeded = false;
      let deleteError: unknown;
      try {
        await deleteBackupMutation.mutateAsync(backup.backupId);
        deleteSucceeded = true;
      } catch (error) {
        deleteError = error;
      }

      // The backups query is disabled by default, so invalidation alone
      // does not fetch authoritative data. Explicitly refresh after both
      // success and failure (remove_dir_all may have made partial progress).
      let refreshedBackups: SkillBackupEntry[] | undefined;
      try {
        const result = await refetchSkillBackups({ throwOnError: true });
        refreshedBackups = result.data;
      } catch (error) {
        // A refresh failure must not turn a completed deletion into a false
        // "delete failed" report, or replace the original deletion error.
        console.error("Failed to refresh Skill backups after deletion:", error);
      }

      if (!deleteSucceeded) {
        if (
          refreshedBackups &&
          !refreshedBackups.some((entry) => entry.backupId === backup.backupId)
        ) {
          setConfirm(null);
        }
        toast.error(t("skills.restoreFromBackup.deleteFailed"), {
          description: String(deleteError),
        });
      } else {
        setConfirm(null);
        toast.success(
          t("skills.restoreFromBackup.deleteSuccess", {
            name: backup.skill.name,
          }),
          { closeButton: true },
        );
      }
    } finally {
      endWrite();
    }
  };

  const openDocs = async (skill: InstalledSkill) => {
    const url =
      skill.readmeUrl ||
      (skill.repoOwner && skill.repoName
        ? repoWebUrl({
            host: skill.repoHost,
            owner: skill.repoOwner,
            name: skill.repoName,
          })
        : undefined);
    if (!url) return;
    try {
      await settingsApi.openExternal(url);
    } catch {
      // ignore
    }
  };

  const copyName = async (skill: InstalledSkill) => {
    try {
      await copyText(skill.name);
      toast.success(t("skillsPage.toast.copiedName", { name: skill.name }), {
        closeButton: true,
      });
    } catch (error) {
      toast.error(t("common.error"), { description: String(error) });
    }
  };

  const openDirectory = async (skill: InstalledSkill) => {
    try {
      await skillsApi.openSkillDir(skill.directory);
    } catch (error) {
      toast.error(t("skillsPage.toast.openDirFailed"), {
        description: extractErrorMessage(error),
      });
    }
  };

  const showInstalled = (skillId: string) => {
    setSearchQuery("");
    setStatusFilter("all");
    setSourceFilter("all");
    setView("installed");
    setHighlightId(skillId);
  };

  // 稳定的行回调：通过 ref 访问可变闭包，确保 React.memo(InstalledRow) 在勾选或切换单格时不重渲染其余行
  const rowActionsRef = useRef({
    fails,
    interactionBlocked,
    askUninstall,
    writeOne,
    updateIds,
    openDocs,
    copyName,
    openDirectory,
  });
  rowActionsRef.current = {
    fails,
    interactionBlocked,
    askUninstall,
    writeOne,
    updateIds,
    openDocs,
    copyName,
    openDirectory,
  };

  const handleRowCell = useCallback((skill: InstalledSkill, app: AppId) => {
    const { fails: currentFails, writeOne: write } = rowActionsRef.current;
    const failure = currentFails[failKey(skill.id, app)];
    void write(skill.id, app, failure ? failure.desired : !skill.apps[app]);
  }, []);

  const handleRowHighlightDone = useCallback(() => setHighlightId(null), []);
  const handleRowFixSync = useCallback(() => setStorageOpen(true), []);
  const handleRowOpenDocs = useCallback((skill: InstalledSkill) => {
    void rowActionsRef.current.openDocs(skill);
  }, []);
  const handleRowUpdate = useCallback((id: string) => {
    void rowActionsRef.current.updateIds([id]);
  }, []);
  const handleRowCopyName = useCallback((skill: InstalledSkill) => {
    void rowActionsRef.current.copyName(skill);
  }, []);
  const handleRowOpenDir = useCallback((skill: InstalledSkill) => {
    void rowActionsRef.current.openDirectory(skill);
  }, []);
  const handleRowUninstall = useCallback((id: string) => {
    if (writeLockRef.current || rowActionsRef.current.interactionBlocked) {
      return;
    }
    rowActionsRef.current.askUninstall([id]);
  }, []);

  // ─── 渲染：页头 ─────────────────────────────────────────────────────
  const nInstalled = installedSkills.length;
  const nUpdates = applicableSkillUpdates.length;
  const nUnmanaged = unmanagedSkills?.length ?? 0;
  const loadOk = !isLoading && !isError;
  const selectionActive = selected.size > 0;

  // 统一页头刷新 / 检查更新按钮（对齐 PluginsPage）
  const headerRefresh =
    view === "installed" ? (
      <HoverTip
        content={
          lastCheckedText
            ? t("skillsPage.lastChecked", { when: lastCheckedText })
            : undefined
        }
      >
        <Button
          type="button"
          variant="quiet"
          size="regular"
          className="shrink-0"
          disabled={controlsDisabled || nInstalled === 0}
          onClick={() => void handleCheckUpdates()}
        >
          {isCheckingUpdates ? (
            <Loader2 className="h-4 w-4 animate-spin" />
          ) : (
            <RefreshCw className="h-4 w-4" strokeWidth={2} />
          )}
          {isCheckingUpdates
            ? t("skills.checkingUpdates")
            : t("skills.checkUpdates")}
        </Button>
      </HoverTip>
    ) : view === "repos" ? (
      <Button
        type="button"
        variant="quiet"
        size="regular"
        className="shrink-0"
        disabled={fetchingDiscoverable}
        onClick={() => {
          void refreshDiscoverable();
          void refreshSkillRepos();
        }}
      >
        <RefreshCw
          className={cn("h-4 w-4", fetchingDiscoverable && "animate-spin")}
          strokeWidth={2}
        />
        {t("skillsPage.discover.reload")}
      </Button>
    ) : (
      <Button
        type="button"
        variant="quiet"
        size="regular"
        className="shrink-0"
        disabled={!skillsShRefresh.canRefresh || skillsShRefresh.refreshing}
        onClick={skillsShRefresh.refresh}
      >
        <RefreshCw
          className={cn(
            "h-4 w-4",
            skillsShRefresh.refreshing && "animate-spin",
          )}
          strokeWidth={2}
        />
        {t("common.refresh")}
      </Button>
    );

  // 可更新的数量只在工具栏的「全部更新（N 个）」上说一次；要只看可更新的，用筛选菜单
  const header = (
    <AppPageHeader
      icon={<SkillsIcon size={20} />}
      title={t("nav.skills")}
      titleExtra={
        <HelpTip title={t("skillsPage.helpTitle")}>
          {t("skillsPage.help")}
        </HelpTip>
      }
      actions={
        <>
          {headerRefresh}
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button
                type="button"
                variant="solid"
                size="regular"
                className="pe-2.5 text-black"
                disabled={controlsDisabled}
              >
                <Plus className="h-4 w-4" strokeWidth={2} />
                {t("skillsPage.add")}
                <ChevronDown className="h-3.5 w-3.5" strokeWidth={2} />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="min-w-[220px]">
              <DropdownMenuItem onSelect={() => setView("repos")}>
                {t("skillsPage.addMenu.discover")}
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => void handleInstallFromZip()}>
                {t("skillsPage.addMenu.zip")}
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => void handleOpenImport()}>
                <span className="flex-1">{t("skillsPage.addMenu.import")}</span>
                {nUnmanaged > 0 && <NeutralBadge>{nUnmanaged}</NeutralBadge>}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
          <DropdownMenu>
            <HoverTip content={t("common.more")}>
              <DropdownMenuTrigger asChild>
                <Button
                  type="button"
                  variant="quiet"
                  size="icon-compact"
                  className="h-8 w-8"
                  aria-label={t("skills.moreActions")}
                >
                  <MoreHorizontal className="h-4 w-4" strokeWidth={1.5} />
                </Button>
              </DropdownMenuTrigger>
            </HoverTip>
            <DropdownMenuContent align="end" className="min-w-[200px]">
              <DropdownMenuItem
                disabled={controlsDisabled}
                onSelect={() => void handleOpenRestoreFromBackup()}
              >
                {t("skillsPage.moreMenu.restore")}
              </DropdownMenuItem>
              <DropdownMenuItem
                disabled={controlsDisabled}
                onSelect={() => setRepoManagerOpen(true)}
              >
                {t("skillsPage.moreMenu.repos")}
              </DropdownMenuItem>
              <DropdownMenuItem
                disabled={controlsDisabled || resyncPending || nInstalled === 0}
                onSelect={() => void handleResyncToApps()}
              >
                {t("skills.storageSheet.resync")}
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => setStorageOpen(true)}>
                {t("skills.storageSheet.open")}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </>
      }
    />
  );

  // 平铺 3 个一级页签（已安装 / 仓库 / skills.sh），与 Plugins 页一致，页签行不再塞搜索框
  const viewTabs = (
    <PageTabs<SkillsView>
      aria-label={t("skillsPage.viewAria")}
      idPrefix="skills-view"
      className="h-11"
      value={view}
      onValueChange={(next) => {
        if (next !== "installed" && navigationBlocked) return;
        setView(next);
      }}
      items={[
        {
          value: "installed",
          label: loadOk
            ? t("skillsPage.viewInstalledCount", { count: nInstalled })
            : t("skillsPage.viewInstalled"),
        },
        {
          value: "repos",
          label: t("skillsPage.viewRepos"),
        },
        {
          value: "skillssh",
          label: "skills.sh",
        },
      ]}
    />
  );

  // ─── 渲染：已安装段 ─────────────────────────────────────────────────
  const statusLabel = (value: StatusFilter) => {
    if (value === "updates") return t("skillsPage.filter.updates");
    if (value === "none") return t("skillsPage.filter.none");
    if (value.startsWith("app:"))
      return t("skillsPage.filter.inApp", {
        app: APP_DISPLAY_NAME[value.slice(4) as AppId],
      });
    return t("skillsPage.filter.all");
  };

  const renderInstalledBody = () => {
    if (isLoading) {
      return (
        <div className="py-12 text-center text-body text-fg-2">
          {t("skills.loading")}
        </div>
      );
    }
    if (isError) {
      return (
        <div className="flex flex-1 flex-col items-center justify-center gap-2.5 px-10 pb-12 text-center">
          <h2 className="m-0 text-section">{t("skillsPage.loadFailed")}</h2>
          <code className="max-w-[520px] rounded-[8px] bg-subtle px-3 py-2 text-left font-mono text-caption text-fg-2 [overflow-wrap:anywhere]">
            {extractErrorMessage(loadError) || String(loadError)}
          </code>
          <p className="m-0 text-body text-fg-2">
            {t("mcpPage.noFilesChanged")}
          </p>
          <Button
            type="button"
            variant="neutral"
            size="regular"
            className="mt-1"
            onClick={() => void refetch()}
          >
            {t("common.retry")}
          </Button>
        </div>
      );
    }
    if (nInstalled === 0) {
      return (
        <div className="flex flex-1 flex-col items-center justify-center gap-2 px-10 pb-12 text-center">
          <h2 className="m-0 text-section">{t("skillsPage.emptyTitle")}</h2>
          <p className="m-0 text-body text-fg-2">{t("skillsPage.emptyBody")}</p>
          <div className="mt-2 flex gap-2">
            <Button
              type="button"
              variant="neutral"
              size="regular"
              onClick={() => setView("repos")}
            >
              {t("skillsPage.goDiscover")}
            </Button>
            <Button
              type="button"
              variant="neutral"
              size="regular"
              disabled={controlsDisabled}
              onClick={() => void handleOpenImport()}
            >
              {nUnmanaged
                ? t("skillsPage.importCount", { count: nUnmanaged })
                : t("skillsPage.addMenu.import")}
            </Button>
          </div>
        </div>
      );
    }

    const allVisibleSelected =
      filteredSkills.length > 0 && nVisibleSelected === filteredSkills.length;
    const virtualItems = rowVirtualizer.getVirtualItems();
    const paddingTop =
      (virtualItems[0]?.start ?? INSTALLED_HEADER_HEIGHT) -
      INSTALLED_HEADER_HEIGHT;
    const paddingBottom =
      rowVirtualizer.getTotalSize() -
      (virtualItems[virtualItems.length - 1]?.end ?? INSTALLED_HEADER_HEIGHT);
    const localSourceLabel = t("skillsPage.source.local");
    const selectionHelp = t("skillsPage.selection.help", {
      modifier: t(
        isMac ? "skillsPage.selection.command" : "skillsPage.selection.control",
      ),
    });
    return (
      <div
        ref={listScrollRef}
        data-testid="skills-matrix"
        className="min-h-0 overflow-auto scroll-stable rounded-panel border border-border bg-surface [overflow-anchor:none]"
      >
        <MatrixColumnHighlight>
          {/* 应用列多、窗口窄时整张表横向滚动；名称一栏钉在左边，不跟着被挤掉 */}
          <div style={{ minWidth: matrixMinWidth(appIds.length) }}>
            <div
              className="sticky top-0 z-20 flex items-center border-b border-border bg-subtle pe-2"
              style={{ height: INSTALLED_HEADER_HEIGHT }}
            >
              <div className="sticky left-0 z-10 flex min-w-0 flex-1 items-center self-stretch bg-subtle ps-2">
                <span className="flex w-6 shrink-0 justify-center">
                  <Checkbox
                    className={SELECTION_CHECKBOX_CLASS}
                    aria-label={t("skillsPage.selectAllAria")}
                    disabled={filteredSkills.length === 0}
                    checked={
                      allVisibleSelected
                        ? true
                        : nVisibleSelected > 0
                          ? "indeterminate"
                          : false
                    }
                    onCheckedChange={setVisibleSelection}
                  />
                </span>
                <span className="ms-2 min-w-0 truncate text-caption font-semibold text-fg-2">
                  {t("mcpPage.columnName")}
                </span>
                <HelpTip
                  className="ms-1"
                  title={t("skillsPage.selection.title")}
                >
                  {selectionHelp}
                </HelpTip>
                <span id={selectionHelpId} hidden>
                  {selectionHelp}
                </span>
              </div>
              <div className="flex shrink-0">
                {appIds.map((app) => {
                  const isPi = app === "pi";
                  const appFilter: StatusFilter = `app:${app}`;
                  return (
                    <MatrixColumnHeader
                      key={app}
                      app={app}
                      enabledCount={installedCountByApp[app] ?? 0}
                      totalCount={nInstalled}
                      scopeTotal={scope.rows.length}
                      scopeEnabled={scopeStatsByApp.enabled[app] ?? 0}
                      scopeFailed={scopeStatsByApp.failed[app] ?? 0}
                      scopeKind={scope.kind}
                      noun={noun}
                      disabled={controlsDisabled}
                      title={isPi ? t("skillsPage.piColumnTitle") : undefined}
                      help={
                        isPi
                          ? {
                              title: t("skillsPage.piHelpTitle"),
                              body: t("skillsPage.piHelp"),
                            }
                          : app === "stepcode"
                            ? {
                                title: t("skillsPage.stepcodeHelpTitle"),
                                body: t("skillsPage.stepcodeHelp"),
                              }
                            : undefined
                      }
                      {...ompDiscoveryColumnNote(app, t)}
                      extraAction={{
                        label:
                          statusFilter === appFilter
                            ? t("skillsPage.pop.showAll")
                            : t("skillsPage.pop.onlyApp", {
                                app: APP_DISPLAY_NAME[app],
                              }),
                        onClick: () =>
                          setStatusFilter(
                            statusFilter === appFilter ? "all" : appFilter,
                          ),
                      }}
                      onEnableRest={() => handleColumnBulk(app, true)}
                      onDisableAll={() => handleColumnBulk(app, false)}
                    />
                  );
                })}
              </div>
              <span aria-hidden="true" className="w-10 shrink-0" />
            </div>

            {filteredSkills.length === 0 ? (
              <div className="flex flex-col items-center gap-2 px-6 py-10 text-center">
                <h2 className="m-0 text-section">
                  {normalizedQuery
                    ? t("skillsPage.noMatch", { query: searchQuery.trim() })
                    : t("skillsPage.noFilterMatch")}
                </h2>
                <div className="flex flex-wrap justify-center gap-2 pt-1">
                  {normalizedQuery ? (
                    <>
                      <Button
                        type="button"
                        variant="neutral"
                        size="regular"
                        onClick={() => setSearchQuery("")}
                      >
                        {t("mcpPage.clearSearch")}
                      </Button>
                      <Button
                        type="button"
                        variant="neutral"
                        size="regular"
                        onClick={() => {
                          setDiscoverQuery(searchQuery.trim());
                          setSearchQuery("");
                          setView("repos");
                        }}
                      >
                        {t("skillsPage.searchInDiscover", {
                          query: searchQuery.trim(),
                        })}
                      </Button>
                    </>
                  ) : (
                    <Button
                      type="button"
                      variant="neutral"
                      size="regular"
                      onClick={() => {
                        setStatusFilter("all");
                        setSourceFilter("all");
                        catalog.clear();
                      }}
                    >
                      {t("skillsPage.clearFilters")}
                    </Button>
                  )}
                </div>
              </div>
            ) : (
              <ul
                aria-label={t("skillsPage.listLabel")}
                aria-describedby={selectionHelpId}
                className="m-0 list-none p-0"
                style={{ paddingTop, paddingBottom }}
              >
                {virtualItems.map((item, virtualIndex) => {
                  const index = item.index;
                  const skill = filteredSkills[index];
                  if (!skill) return null;
                  // The focused row can be pinned outside the viewport. Keep
                  // that gap in flow so the sticky name column still works.
                  const previous = virtualItems[virtualIndex - 1];
                  return (
                    <InstalledRow
                      key={skill.id}
                      skill={skill}
                      metric={
                        catalog.preferences.sort !== "default" ||
                        catalog.filtersActive ? (
                          <CatalogValue
                            catalog={catalog}
                            entry={catalog.rows[index]}
                          />
                        ) : undefined
                      }
                      first={index === 0}
                      gap={previous ? item.start - previous.end : 0}
                      posInSet={index + 1}
                      setSize={filteredSkills.length}
                      appIds={appIds}
                      checked={selected.has(skill.id)}
                      missing={missingIdSet.has(skill.id)}
                      hasUpdate={Boolean(updatesMap[skill.id])}
                      isUpdating={
                        updateSkillMutation.isPending &&
                        updateSkillMutation.variables === skill.id
                      }
                      highlighted={highlightId === skill.id}
                      onHighlightDone={handleRowHighlightDone}
                      rowFails={failsBySkillId.get(skill.id)}
                      disabled={controlsDisabled}
                      sourceText={
                        skill.repoOwner && skill.repoName
                          ? `${skill.repoOwner}/${skill.repoName}`
                          : localSourceLabel
                      }
                      onPick={handleRowPick}
                      onRowFocus={handleRowFocus}
                      onCheckboxKey={onCheckboxKey}
                      onCell={handleRowCell}
                      onOpenSource={handleRowOpenDocs}
                      onFixSync={handleRowFixSync}
                      onUpdate={handleRowUpdate}
                      onOpenDocs={handleRowOpenDocs}
                      onCopyName={handleRowCopyName}
                      onOpenDir={handleRowOpenDir}
                      onUninstall={handleRowUninstall}
                    />
                  );
                })}
              </ul>
            )}
          </div>
        </MatrixColumnHighlight>
      </div>
    );
  };

  const showUnmanagedBanner =
    nUnmanaged > 0 && dismissedUnmanaged !== nUnmanaged && nInstalled > 0;
  const showUpdateRepoFailBanner =
    updateRepoFailures.length > 0 && dismissedRepoFailAt !== updatesCheckedAt;
  const showMissingBanner = nMissing > 0 && dismissedMissing !== nMissing;
  const showNotices =
    showUnmanagedBanner || showUpdateRepoFailBanner || showMissingBanner;
  const showInstalledToolbar = loadOk && nInstalled > 0;

  const removeMissingTargets =
    confirm?.kind === "removeMissing"
      ? installedSkills.filter((skill) => confirm.ids.includes(skill.id))
      : [];
  const uninstallTargets =
    confirm?.kind === "uninstall"
      ? installedSkills.filter((skill) => confirm.ids.includes(skill.id))
      : [];
  const nUninstallMissing = uninstallTargets.filter((skill) =>
    missingIdSet.has(skill.id),
  ).length;

  return (
    <>
      {header}
      <div id="main-content" className="flex min-h-0 flex-1 flex-col">
        <div className="shrink-0 px-6 pt-1">{viewTabs}</div>
        {/* 仓库与 skills.sh 打开过就一直挂着，切回来不重新加载；不在看的那段只是隐藏 */}
        {reposMounted && (
          <div
            className={cn(
              "min-h-0 flex-1 flex-col",
              view === "repos" ? "flex" : "hidden",
            )}
          >
            <SkillsPage
              key={`repos:${discoverQuery}`}
              source="repos"
              initialQuery={discoverQuery}
              visibleAppIds={appIds}
              installTargets={targets}
              onInstallTargetsChange={setTargets}
              installTo={installTo}
              onShowInstalled={showInstalled}
              onOpenRepoManager={() => setRepoManagerOpen(true)}
              onOpenSkillsSh={() => setView("skillssh")}
              onEnableFailures={recordEnableFailures}
            />
          </div>
        )}
        {skillsShMounted && (
          <div
            className={cn(
              "min-h-0 flex-1 flex-col",
              view === "skillssh" ? "flex" : "hidden",
            )}
          >
            <SkillsPage
              source="skillssh"
              visibleAppIds={appIds}
              installTargets={targets}
              onInstallTargetsChange={setTargets}
              installTo={installTo}
              onShowInstalled={showInstalled}
              onOpenRepoManager={() => setRepoManagerOpen(true)}
              onEnableFailures={recordEnableFailures}
              onSkillsShRefreshChange={handleSkillsShRefreshChange}
            />
          </div>
        )}
        <div
          className={cn(
            "min-h-0 flex-1 flex-col",
            view === "installed" ? "flex" : "hidden",
          )}
        >
          {/* 统一单行平铺工具栏（min-h-14 可换行，对齐 MCP / Plugins / 仓库）：
              左边搜索、筛选、激活标签和计数常驻（多选时也保留，支持连续搜索勾选）；
              右边优先显示更新进度，其次批量操作，否则有更新时显示「全部更新」 */}
          {showInstalledToolbar && (
            <div className="flex min-h-14 shrink-0 flex-wrap items-center gap-x-3 gap-y-2 px-6 py-2">
              <MatrixSearch
                inputId={searchId}
                className="w-[320px] min-w-[180px] shrink"
                value={searchQuery}
                onValueChange={setSearchQuery}
                placeholder={t("skillsPage.searchPlaceholder")}
                ariaLabel={t("skills.installedSearchAriaLabel")}
                status={
                  normalizedQuery
                    ? t("appMatrix.found", {
                        count: filteredSkills.length,
                      })
                    : ""
                }
              />
              <CatalogControls catalog={catalog} />
              <InstalledFilterMenu
                active={filtersActive}
                statusItems={(["all", "updates", "none"] as StatusFilter[]).map(
                  (value) => ({
                    key: value,
                    label: statusLabel(value),
                    checked: statusFilter === value,
                    onSelect: () => setStatusFilter(value),
                  }),
                )}
                sourceItems={[
                  {
                    key: "all",
                    label: t("skillsPage.filter.all"),
                    checked: sourceFilter === "all",
                    onSelect: () => setSourceFilter("all"),
                  },
                  ...sourceOptions.map(([key, count]) => ({
                    key,
                    label: sourceLabel(key),
                    mono: key !== "local",
                    count,
                    checked: sourceFilter === key,
                    onSelect: () => setSourceFilter(key),
                  })),
                ]}
              />
              {statusFilter !== "all" && (
                <span className="inline-flex h-6 shrink-0 items-center gap-1 rounded-control bg-subtle px-2 text-caption text-fg-1">
                  <span>{statusLabel(statusFilter)}</span>
                  <button
                    type="button"
                    aria-label={t("skillsPage.clearFilters")}
                    onClick={() => setStatusFilter("all")}
                    className="rounded-sm text-fg-3 transition-colors hover:text-fg-1"
                  >
                    <X className="h-3 w-3" strokeWidth={2} />
                  </button>
                </span>
              )}
              {sourceFilter !== "all" && (
                <span className="inline-flex h-6 shrink-0 items-center gap-1 rounded-control bg-subtle px-2 text-caption text-fg-1">
                  <span
                    className={cn(
                      "max-w-[140px] truncate",
                      sourceFilter !== "local" && "font-mono",
                    )}
                  >
                    {sourceLabel(sourceFilter)}
                  </span>
                  <button
                    type="button"
                    aria-label={t("skillsPage.clearFilters")}
                    onClick={() => setSourceFilter("all")}
                    className="rounded-sm text-fg-3 transition-colors hover:text-fg-1"
                  >
                    <X className="h-3 w-3" strokeWidth={2} />
                  </button>
                </span>
              )}
              <span className="shrink-0 whitespace-nowrap text-caption tabular-nums text-fg-2">
                {filteredSkills.length === nInstalled
                  ? nInstalled === 1
                    ? t("skillsPage.countOne", { count: nInstalled })
                    : t("skillsPage.count", { count: nInstalled })
                  : t("skillsPage.countFiltered", {
                      shown: filteredSkills.length,
                      count: nInstalled,
                    })}
              </span>
              <div className="flex-1" />
              <span
                role="status"
                className={cn(
                  "shrink-0 whitespace-nowrap text-body font-medium tabular-nums",
                  (!selectionActive || updateProgress) && "sr-only",
                )}
              >
                {selected.size > nVisibleSelected
                  ? t("skillsPage.selection.selectedWithHidden", {
                      count: selected.size,
                      hidden: selected.size - nVisibleSelected,
                    })
                  : t("skillsPage.bulk.selected", { count: selected.size })}
              </span>
              {updateProgress ? (
                <Button
                  type="button"
                  variant="neutral"
                  size="regular"
                  className="shrink-0"
                  disabled
                >
                  <Loader2 className="h-4 w-4 animate-spin" />
                  {t("skillsPage.updatingProgress", {
                    done: Math.min(
                      updateProgress.done + 1,
                      updateProgress.total,
                    ),
                    total: updateProgress.total,
                  })}
                </Button>
              ) : selectionActive ? (
                <div className="flex shrink-0 flex-wrap items-center gap-0.5">
                  <AppMenuButton
                    label={t("skillsPage.bulk.enableTo")}
                    ariaLabel={t("skillsPage.bulk.enableToAria", {
                      count: selected.size,
                    })}
                    apps={appIds}
                    disabled={controlsDisabled}
                    onPick={(app) => handleSelectionToggle(app, true)}
                  />
                  <AppMenuButton
                    label={t("skillsPage.bulk.disable")}
                    ariaLabel={t("skillsPage.bulk.disableAria", {
                      count: selected.size,
                    })}
                    apps={appIds}
                    disabled={controlsDisabled}
                    onPick={(app) => handleSelectionToggle(app, false)}
                  />
                  <Button
                    type="button"
                    variant="quiet"
                    size="compact"
                    className="px-2"
                    disabled={controlsDisabled}
                    onClick={() => void handleUpdateSelected()}
                  >
                    {t("skills.update")}
                  </Button>
                  <Button
                    type="button"
                    variant="quiet"
                    size="compact"
                    className="px-2 text-danger-text hover:text-danger-text"
                    disabled={controlsDisabled}
                    onClick={() => askUninstall([...selected])}
                  >
                    {t("skillsPage.bulk.uninstall")}
                  </Button>
                  <Button
                    type="button"
                    variant="quiet"
                    size="compact"
                    className="shrink-0 px-2 text-fg-2"
                    onClick={() => {
                      clearSelection();
                      document.getElementById(searchId)?.focus();
                    }}
                  >
                    {t("skillsPage.selection.clear")}
                  </Button>
                </div>
              ) : nUpdates > 0 && !isCheckingUpdates ? (
                <Button
                  type="button"
                  variant="neutral"
                  size="regular"
                  className="shrink-0"
                  disabled={controlsDisabled}
                  onClick={() => setConfirm({ kind: "updateAll" })}
                >
                  <ArrowUpCircle className="h-4 w-4" strokeWidth={2} />
                  {t("skillsPage.updateAllCount", { count: nUpdates })}
                </Button>
              ) : null}
            </div>
          )}

          <NoticeSlot
            className={cn(
              showNotices && "px-6 pb-3",
              showNotices && !showInstalledToolbar && "pt-3",
            )}
          >
            {showUpdateRepoFailBanner && (
              <Notice
                tone="warning"
                title={t("skillsPage.repoFail.title", {
                  count: updateRepoFailures.length,
                  repos: describeRepoFailures(updateRepoFailures, t),
                })}
                actions={
                  <Button
                    type="button"
                    variant="neutral"
                    size="compact"
                    disabled={controlsDisabled}
                    onClick={() => void handleCheckUpdates()}
                  >
                    {t("common.retry")}
                  </Button>
                }
                onDismiss={() => setDismissedRepoFailAt(updatesCheckedAt)}
                dismissLabel={t("skillsPage.banner.close")}
              >
                {t("skillsPage.repoFail.updatesBody")}
              </Notice>
            )}
            {showMissingBanner && (
              <Notice
                tone="warning"
                title={t("skillsPage.missing.title", { count: nMissing })}
                actions={
                  <Button
                    type="button"
                    variant="neutral"
                    size="compact"
                    disabled={controlsDisabled}
                    onClick={() => {
                      if (writeLockRef.current || interactionBlocked) return;
                      setConfirm({
                        kind: "removeMissing",
                        ids: missingSkills.map((skill) => skill.id),
                      });
                    }}
                  >
                    {t("skillsPage.missing.review")}
                  </Button>
                }
                onDismiss={() => setDismissedMissing(nMissing)}
                dismissLabel={t("skillsPage.banner.close")}
              >
                {t("skillsPage.missing.body")}
              </Notice>
            )}
            {showUnmanagedBanner && (
              <Notice
                title={t("skillsPage.banner.unmanaged", {
                  count: nUnmanaged,
                })}
                actions={
                  <>
                    <Button
                      type="button"
                      variant="quiet"
                      size="compact"
                      disabled={controlsDisabled}
                      onClick={() => void handleOpenImport()}
                    >
                      {t("skillsPage.banner.reviewImport")}
                    </Button>
                    <Button
                      type="button"
                      variant="quiet"
                      size="compact"
                      className="text-fg-2"
                      onClick={() => setDismissedUnmanaged(nUnmanaged)}
                    >
                      {t("skillsPage.banner.ignore")}
                    </Button>
                  </>
                }
              />
            )}
          </NoticeSlot>

          <div
            className={cn(
              "flex min-h-0 flex-1 flex-col px-6 pb-5",
              !showInstalledToolbar && !showNotices && "pt-3",
            )}
          >
            {renderInstalledBody()}
          </div>
        </div>
      </div>

      <V7ConfirmDialog
        open={confirm?.kind === "uninstall"}
        // 卸载前会备份、能从备份恢复：可恢复操作，不用红色确认键
        danger={false}
        title={
          uninstallTargets.length === 1
            ? t("skillsPage.confirm.uninstallOne", {
                name: uninstallTargets[0].name,
              })
            : t("skillsPage.confirm.uninstallMany", {
                count: uninstallTargets.length,
              })
        }
        body={
          <>
            {t("skillsPage.confirm.uninstallBody", { path: BACKUP_DIR })}
            {nUninstallMissing > 0 && (
              <>
                {" "}
                {t("skillsPage.missing.uninstallNote", {
                  count: nUninstallMissing,
                })}
              </>
            )}
          </>
        }
        confirmLabel={
          uninstallTargets.length === 1
            ? t("skills.uninstall")
            : t("skillsPage.confirm.uninstallManyButton", {
                count: uninstallTargets.length,
              })
        }
        pending={writePending}
        onConfirm={() =>
          confirm?.kind === "uninstall" && void uninstallIds(confirm.ids)
        }
        onCancel={() => setConfirm(null)}
      />

      <V7ConfirmDialog
        open={confirm?.kind === "removeMissing"}
        title={
          removeMissingTargets.length === 1
            ? t("skillsPage.missing.confirmTitleOne", {
                name: removeMissingTargets[0].name,
              })
            : t("skillsPage.missing.confirmTitle", {
                count: removeMissingTargets.length,
              })
        }
        body={t("skillsPage.missing.confirmBody")}
        details={
          <ul
            aria-label={t("skillsPage.missing.listAria")}
            className="max-h-60 divide-y divide-border overflow-y-auto rounded-control border border-border"
          >
            {removeMissingTargets.map((skill) => (
              <li
                key={skill.id}
                className="truncate px-3 py-2 text-body font-medium text-fg-1"
              >
                {skill.name}
              </li>
            ))}
          </ul>
        }
        confirmLabel={t("skillsPage.missing.confirmButton")}
        pending={writePending}
        onConfirm={() =>
          confirm?.kind === "removeMissing" && void removeMissing(confirm.ids)
        }
        onCancel={() => setConfirm(null)}
      />

      <V7ConfirmDialog
        open={confirm?.kind === "updateAll"}
        danger={false}
        title={t("skillsPage.confirm.updateAll", { count: nUpdates })}
        body={t("skillsPage.confirm.updateBody", { path: BACKUP_DIR })}
        details={
          <ul
            aria-label={t("skillsPage.confirm.updateListAria")}
            className="max-h-60 divide-y divide-border overflow-y-auto rounded-control border border-border"
          >
            {applicableSkillUpdates.map((update) => {
              const skill = installedById.get(update.id);
              const repo =
                skill?.repoOwner && skill.repoName
                  ? `${skill.repoOwner}/${skill.repoName}`
                  : null;
              return (
                <li
                  key={update.id}
                  className="flex items-baseline gap-2 px-3 py-2 text-body"
                >
                  <span className="min-w-0 truncate font-medium text-fg-1">
                    {skill?.name ?? update.name}
                  </span>
                  {repo && skill && (
                    // 和列表行的来源链接一样：有 README 地址开 README，否则开仓库首页
                    <button
                      type="button"
                      onClick={() => void openDocs(skill)}
                      className="ms-auto shrink-0 rounded-sm font-mono text-caption text-fg-3 underline decoration-border-strong underline-offset-[3px] hover:text-fg-1 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      {repo}
                    </button>
                  )}
                </li>
              );
            })}
          </ul>
        }
        confirmLabel={t("skillsPage.confirm.updateAllButton", {
          count: nUpdates,
        })}
        pending={writePending || isUpdatingMany}
        onConfirm={() =>
          void updateIds(
            applicableSkillUpdates.map((update) => update.id),
            true,
          )
        }
        onCancel={() => setConfirm(null)}
      />

      {importOpen && unmanagedSkills && (
        <SkillImportDialog
          skills={unmanagedSkills}
          visibleAppIds={appIds}
          isImporting={importMutation.isPending}
          onImport={(imports) => void handleImport(imports)}
          onClose={() => setImportOpen(false)}
        />
      )}

      <SkillRestoreDialog
        open={restoreOpen}
        backups={skillBackups}
        isLoading={isFetchingSkillBackups}
        isRestoring={restoreBackupMutation.isPending}
        isDeleting={deleteBackupMutation.isPending}
        targetsLabel={names(targets)}
        onRestore={(backupId) => void handleRestoreFromBackup(backupId)}
        onDelete={(backup) => {
          if (checkUpdatesLockRef.current || writeLockRef.current) return;
          setConfirm({ kind: "deleteBackup", backup });
        }}
        onClose={() => setRestoreOpen(false)}
      />

      <V7ConfirmDialog
        open={confirm?.kind === "deleteBackup"}
        title={t("skills.restoreFromBackup.deleteConfirmTitle")}
        body={
          confirm?.kind === "deleteBackup"
            ? t("skills.restoreFromBackup.deleteConfirmMessage", {
                name: confirm.backup.skill.name,
              })
            : ""
        }
        confirmLabel={t("skills.restoreFromBackup.delete")}
        pending={writePending}
        onConfirm={() =>
          confirm?.kind === "deleteBackup" &&
          void confirmDeleteBackup(confirm.backup)
        }
        onCancel={() => setConfirm(null)}
      />

      <SkillsStorageSheet open={storageOpen} onOpenChange={setStorageOpen} />

      {repoManagerOpen && (
        <RepoManagerContainer onClose={() => setRepoManagerOpen(false)} />
      )}
    </>
  );
};

UnifiedSkillsPanel.displayName = "UnifiedSkillsPanel";

// ─── 已安装的一行 ────────────────────────────────────────────────────────
interface InstalledRowProps {
  skill: InstalledSkill;
  first: boolean;
  gap: number;
  posInSet: number;
  setSize: number;
  appIds: AppId[];
  checked: boolean;
  hasUpdate: boolean;
  isUpdating: boolean;
  highlighted: boolean;
  /** 闪烁结束后清掉，下次跳到同一行还能再闪 */
  onHighlightDone: () => void;
  rowFails?: Partial<Record<AppId, WriteFailure>>;
  disabled: boolean;
  sourceText: string;
  missing: boolean;
  metric?: React.ReactNode;
  onPick: ReturnType<typeof useInstalledSkillSelection>["pick"];
  onRowFocus: (id: string, focused: boolean) => void;
  onCheckboxKey: (
    event: React.KeyboardEvent<HTMLInputElement>,
    id: string,
    checked: boolean,
  ) => void;
  onCell: (skill: InstalledSkill, app: AppId) => void;
  onOpenSource: (skill: InstalledSkill) => void;
  onFixSync: () => void;
  onUpdate: (id: string) => void;
  onOpenDocs: (skill: InstalledSkill) => void;
  onCopyName: (skill: InstalledSkill) => void;
  onOpenDir: (skill: InstalledSkill) => void;
  onUninstall: (id: string) => void;
}

const InstalledRow = React.memo(function InstalledRow({
  skill,
  first,
  gap,
  posInSet,
  setSize,
  appIds,
  checked,
  hasUpdate,
  missing,
  isUpdating,
  highlighted,
  onHighlightDone,
  rowFails,
  disabled,
  sourceText,
  metric,
  onPick,
  onRowFocus,
  onCheckboxKey,
  onCell,
  onOpenSource,
  onFixSync,
  onUpdate,
  onOpenDocs,
  onCopyName,
  onOpenDir,
  onUninstall,
}: InstalledRowProps) {
  const { t } = useTranslation();
  const enabled = APP_IDS_WITH.skills.some((app) => skill.apps[app]);
  const failedApp = rowFails ? appIds.find((app) => rowFails[app]) : undefined;
  const failure = failedApp && rowFails ? rowFails[failedApp] : undefined;
  const failId = `sk-fail-${skill.id}`;
  const checkboxId = `sk-pick-${skill.id}`;
  const checkboxRef = useRef<HTMLInputElement>(null);
  const hasRepo = Boolean(skill.repoOwner && skill.repoName);

  return (
    <li
      id={`sk-row-${skill.id}`}
      tabIndex={-1}
      aria-posinset={posInSet}
      aria-setsize={setSize}
      style={gap > 0 ? { marginTop: gap } : undefined}
      className={cn(
        "group relative flex h-14 cursor-pointer items-center pe-2 outline-none transition-colors duration-150 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
        checked ? "bg-selected" : "hover:bg-subtle",
        !first && "border-t border-border",
        // 黄色垫在内容下面的一层，靠它的透明度闪
        highlighted &&
          "isolate before:pointer-events-none before:absolute before:inset-0 before:-z-10 before:bg-warning-soft before:opacity-0 before:content-[''] before:animate-row-flash motion-reduce:before:animate-row-fade",
      )}
      onFocus={(event) => {
        if (event.currentTarget.contains(event.target))
          onRowFocus(skill.id, true);
      }}
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) {
          onRowFocus(skill.id, false);
        }
      }}
      onClick={(event) => {
        const target = event.target;
        if (
          event.defaultPrevented ||
          !(target instanceof Element) ||
          !event.currentTarget.contains(target) ||
          target.closest("button, input, a")
        )
          return;

        checkboxRef.current?.focus({ preventScroll: true });
        if (event.shiftKey) onPick(skill.id, !checked, "range");
        else if (event.ctrlKey || event.metaKey)
          onPick(skill.id, !checked, "toggle");
        else onPick(skill.id, true, "replace");
      }}
      onAnimationEnd={(event) => {
        if (highlighted && event.target === event.currentTarget) {
          onHighlightDone();
        }
      }}
    >
      {/* 横向滚动时这一块钉在左边，自带底色盖住滚过去的应用列；
          底色会挡住行上的闪烁层，所以这里自己再垫一层同步闪 */}
      <div
        className={cn(
          "sticky left-0 z-[1] flex min-w-0 flex-1 items-center self-stretch ps-2 transition-colors duration-150",
          checked ? "bg-selected" : "bg-surface group-hover:bg-subtle",
          highlighted &&
            "isolate before:pointer-events-none before:absolute before:inset-0 before:-z-10 before:bg-warning-soft before:opacity-0 before:content-[''] before:animate-row-flash motion-reduce:before:animate-row-fade",
        )}
      >
        <span className="flex w-6 shrink-0 justify-center">
          <input
            id={checkboxId}
            ref={checkboxRef}
            type="checkbox"
            // 勾选框一直显示，不等悬停（批量操作入口要看得见）
            className={cn("ui-checkbox", SELECTION_CHECKBOX_CLASS)}
            aria-label={t("skillsPage.selectAria", { name: skill.name })}
            aria-keyshortcuts="ArrowUp ArrowDown Home End Shift+ArrowUp Shift+ArrowDown Shift+Home Shift+End Shift+Space Control+A Meta+A Escape"
            checked={checked}
            onChange={(event) => {
              const extend =
                event.nativeEvent instanceof MouseEvent &&
                event.nativeEvent.shiftKey;
              onPick(
                skill.id,
                event.target.checked,
                extend ? "range" : "toggle",
              );
            }}
            onKeyDown={(event) => onCheckboxKey(event, skill.id, checked)}
          />
        </span>
        <div className="ms-2 flex min-w-0 flex-1 flex-col pe-3">
          <div className="flex min-w-0 items-center gap-1.5">
            <span className="min-w-0 select-none truncate text-start text-body font-medium">
              {skill.name}
            </span>
            {hasRepo ? (
              <button
                type="button"
                onClick={() => onOpenSource(skill)}
                title={sourceText}
                className="min-w-0 shrink truncate font-mono text-caption text-fg-3 hover:text-fg-1 hover:underline hover:underline-offset-[3px]"
              >
                {sourceText}
              </button>
            ) : (
              <span className="shrink-0 text-caption text-fg-3">
                {sourceText}
              </span>
            )}
            {metric}
            {/* 「可更新」本身就是更新按钮，不用再去「⋯」里找 */}
            {hasUpdate && (
              <HoverTip content={t("skills.update")}>
                <button
                  type="button"
                  aria-label={t("skillsPage.rowUpdateAria", {
                    name: skill.name,
                  })}
                  disabled={disabled || isUpdating}
                  onClick={() => onUpdate(skill.id)}
                  className="inline-flex h-[18px] shrink-0 items-center gap-0.5 whitespace-nowrap rounded-full border border-transparent bg-warning-soft px-1.5 text-badge font-medium text-warning-text transition-colors duration-150 hover:border-warning focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-60"
                >
                  {isUpdating ? (
                    <Loader2 className="h-3 w-3 animate-spin" />
                  ) : (
                    <ArrowUpCircle className="h-3 w-3" strokeWidth={2} />
                  )}
                  {t("skills.updateAvailable")}
                </button>
              </HoverTip>
            )}
            {missing && (
              <NeutralBadge>{t("skillsPage.missing.badge")}</NeutralBadge>
            )}
            {!enabled && <NeutralBadge>{t("mcpPage.notEnabled")}</NeutralBadge>}
          </div>
          {/* 写入失败时整行第二行换成失败原因：接在描述后面会先被截掉 */}
          {failure && failedApp ? (
            <div className="flex min-w-0 whitespace-nowrap text-caption text-warning-text">
              <span
                id={failId}
                className="min-w-0 truncate"
                title={failure.error}
              >
                {t("skillsPage.rowFail", {
                  app: APP_DISPLAY_NAME[failedApp],
                  error: failure.error,
                })}
              </span>
              <span aria-hidden="true" className="shrink-0">
                &nbsp;·&nbsp;
              </span>
              <button
                type="button"
                aria-describedby={failId}
                onClick={onFixSync}
                className="shrink-0 underline underline-offset-[3px]"
              >
                {t("skillsPage.fixSync")}
              </button>
            </div>
          ) : (
            <div className="flex min-w-0 whitespace-nowrap text-caption text-fg-2">
              {skill.description && (
                <span className="min-w-0 truncate" title={skill.description}>
                  {skill.description}
                </span>
              )}
            </div>
          )}
        </div>
      </div>
      <div className="flex shrink-0">
        {appIds.map((app) => {
          const fail = rowFails?.[app];
          const on = Boolean(skill.apps[app]);
          const state = fail ? "fail" : on ? "on" : "off";
          return (
            <MatrixCell
              key={app}
              app={app}
              state={state}
              disabled={disabled}
              label={t(`appMatrix.cell.${state}`, {
                name: skill.name,
                app: APP_DISPLAY_NAME[app],
              })}
              onClick={() => onCell(skill, app)}
            />
          );
        })}
      </div>
      {/* 行尾「⋯」：更新已经是第一行的「可更新」徽标，这里放打开文档、打开目录和单个卸载 */}
      <div className="flex w-10 shrink-0 justify-end">
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              type="button"
              variant="quiet"
              size="icon-compact"
              title={t("common.more")}
              aria-label={t("skillsPage.rowMoreAria", { name: skill.name })}
              disabled={disabled}
            >
              <MoreHorizontal className="h-[15px] w-[15px]" strokeWidth={1.5} />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="min-w-[180px]">
            <DropdownMenuItem onSelect={() => onCopyName(skill)}>
              {t("skillsPage.selection.copyName")}
            </DropdownMenuItem>
            {(skill.readmeUrl || hasRepo) && (
              <DropdownMenuItem onSelect={() => onOpenDocs(skill)}>
                {t("mcpPage.openDocs")}
              </DropdownMenuItem>
            )}
            <DropdownMenuItem onSelect={() => onOpenDir(skill)}>
              {t("skillsPage.openDir")}
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem
              className="text-danger-text focus:text-danger-text"
              onSelect={() => onUninstall(skill.id)}
            >
              {t("skillsPage.uninstallEllipsis")}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    </li>
  );
});

// ─── 统一筛选菜单（合并状态与来源，平时保持工具栏安静） ──────────────────
interface FilterOption {
  key: string;
  label: string;
  checked: boolean;
  onSelect: () => void;
  count?: number;
  mono?: boolean;
}

function InstalledFilterMenu({
  active,
  statusItems,
  sourceItems,
}: {
  active: boolean;
  statusItems: FilterOption[];
  sourceItems: FilterOption[];
}) {
  const { t } = useTranslation();
  const renderItem = (item: FilterOption) => (
    <DropdownMenuItem key={item.key} onSelect={item.onSelect}>
      <span className="flex w-4 shrink-0 justify-center">
        {item.checked && <Check className="h-3.5 w-3.5" strokeWidth={2} />}
      </span>
      <span
        className={cn(
          "min-w-0 flex-1 truncate",
          item.mono && "font-mono text-caption",
        )}
      >
        {item.label}
      </span>
      {item.count !== undefined && (
        <span className="shrink-0 text-caption tabular-nums text-fg-3">
          {item.count}
        </span>
      )}
    </DropdownMenuItem>
  );
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          type="button"
          variant="quiet"
          size="compact"
          className={cn(
            "shrink-0 px-2.5",
            active ? "bg-subtle text-fg-1" : "text-fg-2",
          )}
        >
          <ListFilter className="h-3.5 w-3.5" strokeWidth={2} />
          {t("skillsPage.filter.button")}
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="start"
        className="min-w-[220px] max-w-[280px]"
      >
        <DropdownMenuLabel className="text-caption font-medium text-fg-3">
          {t("skillsPage.filter.statusHeading")}
        </DropdownMenuLabel>
        {statusItems.map(renderItem)}
        <DropdownMenuSeparator />
        <DropdownMenuLabel className="text-caption font-medium text-fg-3">
          {t("skillsPage.filter.sourceHeading")}
        </DropdownMenuLabel>
        {sourceItems.map(renderItem)}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

// ─── 多选条的「启用到 / 停用」应用菜单 ────────────────────────────────────
function AppMenuButton({
  label,
  ariaLabel,
  apps,
  disabled,
  onPick,
}: {
  label: string;
  ariaLabel: string;
  apps: AppId[];
  disabled: boolean;
  onPick: (app: AppId) => void;
}) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          type="button"
          variant="quiet"
          size="compact"
          className="shrink-0 pe-1.5 ps-2"
          disabled={disabled}
        >
          {label}
          <ChevronDown className="h-3.5 w-3.5" strokeWidth={2} />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="start"
        aria-label={ariaLabel}
        className="min-w-[200px]"
      >
        {apps.map((app) => (
          <DropdownMenuItem key={app} onSelect={() => onPick(app)}>
            <AppGlyph app={app} size={16} badgeClassName="bg-surface" />
            {APP_DISPLAY_NAME[app]}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

// ─── 仓库管理抽屉（打开时才挂载，避免进页面就去读仓库） ─────────────────────
function RepoManagerContainer({ onClose }: { onClose: () => void }) {
  const { data: repos = [] } = useSkillRepos();
  const { data: discoverable = [] } = useDiscoverableSkills();
  const { data: failures = [] } = useDiscoverableSkillsFailures();
  const { addRepo, removeRepo, setRepoEnabled } = useSkillRepoActions();
  const { data: repoTokens } = useSkillRepoTokens();
  const { setToken, deleteToken } = useSkillRepoTokenActions();
  return (
    <RepoManagerPanel
      repos={repos}
      skills={discoverable}
      failures={failures}
      onAdd={addRepo}
      onRemove={removeRepo}
      onToggle={setRepoEnabled}
      tokens={{
        hosts: repoTokens?.hosts ?? [],
        secureStorage: repoTokens?.secureStorage ?? true,
        onSave: setToken,
        onRemove: deleteToken,
      }}
      onClose={onClose}
    />
  );
}

export default UnifiedSkillsPanel;
