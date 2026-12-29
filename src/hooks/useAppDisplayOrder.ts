import {
  useContext,
  useEffect,
  useMemo,
  useRef,
  useSyncExternalStore,
} from "react";
import * as tauriCore from "@tauri-apps/api/core";
import {
  QueryClient,
  QueryClientContext,
  useQuery,
} from "@tanstack/react-query";
import { settingsApi, type AppId } from "@/lib/api";
import type {
  ToolInstallationOverview,
  ToolInstallationReport,
} from "@/lib/api/settings";
import { providersApi } from "@/lib/api/providers";
import { CLAUDE_DESKTOP_STATUS_QUERY_KEY } from "@/lib/query/queries";
import { orderAppIds } from "@/config/appConfig";
import { APP_IDS } from "@/config/appSpecs";
import { qoderEdition, qoderToolId } from "@/config/qoder";
import { workbuddyEdition, type WorkBuddyEdition } from "@/config/workbuddy";
import { writeLocalCache } from "@/lib/localCache";
import type { Settings } from "@/types";
import {
  ensureInstallReportsLoaded,
  toolDetectionError,
  TOOL_APP_IDS,
  TOOL_NAMES,
  useToolInstallState,
  type ToolName,
  type ToolVersion,
} from "@/components/apps/useToolManagement";

/**
 * WorkBuddy、ZCode 没有命令可探。「接入」看配置文件在不在；「装没装」认应用本体或配置文件：
 * 装了没打开过时还没有配置文件，装在别处（或 Linux 上）时查不到应用本体。
 */
export async function getDesktopAppStatus(
  app: "workbuddy" | "zcode",
  edition?: WorkBuddyEdition,
) {
  const [config, detected, official] = await Promise.all([
    settingsApi.getConfigStatus(app, edition),
    settingsApi.isDesktopAppInstalled(app, edition),
    edition
      ? (settingsApi.getOfficialWorkbuddyInstallation?.(edition) ?? null)
      : null,
  ]);
  const appFound = detected || !!official;
  return {
    connected: config.exists,
    installed: config.exists || appFound,
    appFound,
    official,
  };
}

// 部分单测只对 @tauri-apps/api/core 做了不完整 mock（未导出 isTauri）；
// 直接读取具名导出会抛 Vitest mock 错误，用安全封装避免非 Tauri 单测崩掉。
export function isTauriRuntime(): boolean {
  try {
    return typeof tauriCore.isTauri === "function" && tauriCore.isTauri();
  } catch {
    return false;
  }
}

// 供未包裹 QueryClientProvider 的独立测试组件安全回退，所有查询在无 Provider 时均保持 disabled。
const FALLBACK_QUERY_CLIENT = new QueryClient({
  defaultOptions: { queries: { retry: false } },
});

// 列表分组可以参考配置，下载入口和已安装标记只看当前版本的应用本体。
export function useWorkbuddyStatus(
  edition: WorkBuddyEdition,
  enabled: boolean,
  queryClient?: QueryClient,
) {
  return useQuery(
    {
      queryKey: ["config-status", "workbuddy", edition],
      queryFn: () => getDesktopAppStatus("workbuddy", edition),
      staleTime: 30_000,
      enabled,
    },
    queryClient,
  );
}

const INSTALLED_APPS_CACHE_KEY = "installed-apps";
const INSTALLED_APPS_STORAGE_KEY = `cc-switch-cache:${INSTALLED_APPS_CACHE_KEY}`;
const installedAppsListeners = new Set<() => void>();
let lastRawInstalledCache: string | null = null;
let lastParsedInstalledCache: Partial<Record<AppId, boolean>> | undefined;

function getInstalledAppsCacheSnapshot():
  | Partial<Record<AppId, boolean>>
  | undefined {
  let raw: string | null = null;
  try {
    raw = localStorage.getItem(INSTALLED_APPS_STORAGE_KEY);
  } catch {
    raw = null;
  }
  if (raw === lastRawInstalledCache) {
    return lastParsedInstalledCache;
  }
  lastRawInstalledCache = raw;
  if (!raw) {
    lastParsedInstalledCache = undefined;
    return undefined;
  }
  try {
    const parsed = JSON.parse(raw) as unknown;
    lastParsedInstalledCache =
      parsed && typeof parsed === "object"
        ? (parsed as Partial<Record<AppId, boolean>>)
        : undefined;
  } catch {
    lastParsedInstalledCache = undefined;
  }
  return lastParsedInstalledCache;
}

function subscribeInstalledAppsCache(listener: () => void): () => void {
  installedAppsListeners.add(listener);
  return () => {
    installedAppsListeners.delete(listener);
  };
}

const CLI_TOOL_BY_APP = Object.fromEntries(
  TOOL_NAMES.filter((tool) => tool !== "qoder" && tool !== "qodercn").map(
    (tool) => [TOOL_APP_IDS[tool], tool],
  ),
) as Partial<Record<AppId, ToolName>>;

/** 本机有这个命令行应用：探到了版本、装了但跑不起来，或安装清单里有安装位置（和「卸载」出现的条件一致）。 */
export function isToolPresent(
  info:
    | {
        version?: string | null;
        installed_but_broken?: boolean;
        desktop_installation?: unknown;
      }
    | undefined,
  report:
    | Pick<ToolInstallationOverview, "installs">
    | Pick<ToolInstallationReport, "installs">
    | undefined,
): boolean {
  return Boolean(
    info?.version ||
      info?.installed_but_broken ||
      info?.desktop_installation ||
      (report?.installs?.length ?? 0) > 0,
  );
}

/** 缓存最近一次完整解析到的应用安装状态，供冷启动首屏对齐「应用」页顺序并通知已挂载订阅方。 */
export function writeInstalledAppsCache(
  installedByApp: Partial<Record<AppId, boolean>>,
): void {
  const normalized: Partial<Record<AppId, boolean>> = {};
  for (const app of APP_IDS) {
    const value = installedByApp[app];
    if (typeof value === "boolean") {
      normalized[app] = value;
    }
  }
  const serialized = JSON.stringify(normalized);
  let currentRaw: string | null = null;
  try {
    currentRaw = localStorage.getItem(INSTALLED_APPS_STORAGE_KEY);
  } catch {
    currentRaw = null;
  }
  if (currentRaw === serialized) {
    return;
  }
  writeLocalCache(INSTALLED_APPS_CACHE_KEY, normalized);
  lastRawInstalledCache = serialized;
  lastParsedInstalledCache = normalized;
  installedAppsListeners.forEach((listener) => listener());
}

type CliInstallationContext = {
  toolVersionByName: ReadonlyMap<string, ToolVersion>;
  overviews: Partial<Record<ToolName, ToolInstallationOverview>> | null;
  installReports: Partial<
    Record<ToolName, ToolInstallationReport | ToolInstallationOverview>
  > | null;
  pendingToolVersionRequests: ReadonlyMap<string, number>;
};

export function resolveCliInstalledStatus(
  tool: ToolName,
  ctx: CliInstallationContext,
): boolean | null {
  const info = ctx.toolVersionByName.get(tool);
  const overview = ctx.overviews?.[tool];
  const report = ctx.installReports?.[tool];
  const usesWsl =
    info?.env_type === "wsl" ||
    overview?.is_wsl ||
    (report && "is_wsl" in report && report.is_wsl);
  if (
    isToolPresent(info, usesWsl ? undefined : report) ||
    (!usesWsl && (overview?.desktop_installed || overview?.installs.length))
  ) {
    return true;
  }
  // An empty scan during a probe or an access failure must not overwrite
  // the last known status. Windows paths cannot establish WSL presence.
  if (
    ctx.pendingToolVersionRequests.has(tool) ||
    toolDetectionError(info, overview)
  ) {
    return null;
  }
  return info || (!usesWsl && (overview || report)) ? false : null;
}

function resolveAppInstalledStatus(
  app: AppId,
  ctx: CliInstallationContext & {
    qoderTool: ToolName;
    desktopInstalled: boolean | null;
    workbuddyInstalled: boolean | null;
    zcodeInstalled: boolean | null;
    agyDesktopInstalled: boolean | null;
    grokBuildDesktopInstalled: boolean | null;
    dshDesktopInstalled: boolean | null;
    opencodeDesktopInstalled: boolean | null;
  },
): boolean | null {
  if (app === "claude-desktop") return ctx.desktopInstalled;
  if (app === "workbuddy") return ctx.workbuddyInstalled;
  if (app === "zcode") return ctx.zcodeInstalled;

  const tool: ToolName | undefined =
    app === "qoder" ? ctx.qoderTool : CLI_TOOL_BY_APP[app];
  if (!tool) return null;

  if (app === "qoder") {
    const otherQoderTool: ToolName =
      ctx.qoderTool === "qoder" ? "qodercn" : "qoder";
    if (resolveCliInstalledStatus(otherQoderTool, ctx) === true) {
      return true;
    }
  }

  const cliInstalled = resolveCliInstalledStatus(tool, ctx);

  if (tool === "agy") {
    if (cliInstalled === true) return true;
    if (ctx.agyDesktopInstalled === null || cliInstalled === null) return null;
    return ctx.agyDesktopInstalled;
  }
  if (tool === "grok") {
    if (cliInstalled === true) return true;
    if (ctx.grokBuildDesktopInstalled === null || cliInstalled === null)
      return null;
    return ctx.grokBuildDesktopInstalled;
  }
  if (tool === "dsh") {
    if (cliInstalled === true) return true;
    if (ctx.dshDesktopInstalled === null || cliInstalled === null) return null;
    return ctx.dshDesktopInstalled;
  }
  if (tool === "opencode") {
    if (cliInstalled === true) return true;
    if (ctx.opencodeDesktopInstalled === null || cliInstalled === null) {
      return null;
    }
    return ctx.opencodeDesktopInstalled;
  }
  return cliInstalled;
}

export interface AppDisplayOrderResult {
  orderedApps: AppId[];
  installedApps: AppId[];
  notInstalledApps: AppId[];
  hasInstalledGrouping: boolean;
  /** 本次会话的实时安装探测是否已全部完成（不包含仅来自本地冷启动缓存的结果）。 */
  isLiveResolved: boolean;
  /** 已经探测出结果的应用（含冷启动缓存）；还没出结果的不在里面 */
  installedStatus: Partial<Record<AppId, boolean>>;
}

/**
 * 全应用统一排序：与「应用」页保持完全一致。
 * 先按 `settings.appOrder` 排基准顺序；在安装状态已解析（或有本地缓存）时，
 * 已安装应用排在前面、未安装应用排在后面，各自内部保持 `appOrder` 的相对次序。
 */
export function useAppDisplayOrder(
  settings?: Pick<
    Settings,
    "appOrder" | "qoderEdition" | "workbuddyEdition" | "language"
  > | null,
  language?: string,
  options?: { workbuddyStatusEnabled?: boolean },
): AppDisplayOrderResult {
  const contextQueryClient = useContext(QueryClientContext);
  const queryClient = contextQueryClient ?? FALLBACK_QUERY_CLIENT;
  const inTauri = Boolean(contextQueryClient) && isTauriRuntime();
  const {
    installReports,
    overviews,
    toolVersionsCache,
    pendingToolVersionRequests,
  } = useToolInstallState();

  useEffect(() => {
    if (inTauri) {
      void ensureInstallReportsLoaded();
    }
  }, [inTauri]);

  const { data: desktopStatus } = useQuery(
    {
      queryKey: CLAUDE_DESKTOP_STATUS_QUERY_KEY,
      queryFn: () =>
        typeof providersApi?.getClaudeDesktopStatus === "function"
          ? providersApi.getClaudeDesktopStatus()
          : Promise.resolve({
              supported: false,
              installed: false,
              configured: false,
            }),
      staleTime: 30_000,
      enabled: inTauri,
    },
    queryClient,
  );

  const wbEdition = workbuddyEdition(settings, language);
  const workbuddyAllowed = options?.workbuddyStatusEnabled ?? true;
  const workbuddyStatusEnabled = inTauri && workbuddyAllowed;

  const { data: workbuddyStatus } = useWorkbuddyStatus(
    wbEdition,
    workbuddyStatusEnabled,
    queryClient,
  );

  const { data: zcodeStatus } = useQuery(
    {
      queryKey: ["config-status", "zcode"],
      queryFn: () => getDesktopAppStatus("zcode"),
      staleTime: 30_000,
      enabled: inTauri,
    },
    queryClient,
  );

  const { data: officialClaude } = useQuery(
    {
      queryKey: ["official-claude-desktop-installation"],
      queryFn: () =>
        typeof settingsApi?.getOfficialClaudeDesktopInstallation === "function"
          ? settingsApi.getOfficialClaudeDesktopInstallation()
          : Promise.resolve(null),
      staleTime: 30_000,
      enabled: inTauri,
    },
    queryClient,
  );

  const { data: agyDesktopStatus } = useQuery(
    {
      queryKey: ["agy-desktop-status"],
      queryFn: () =>
        typeof settingsApi?.getAgyDesktopStatus === "function"
          ? settingsApi.getAgyDesktopStatus()
          : Promise.resolve({
              supported: false,
              installed: false,
              version: null,
              installPath: null,
            }),
      staleTime: 30_000,
      enabled: inTauri,
    },
    queryClient,
  );

  const { data: grokBuildDesktopStatus } = useQuery(
    {
      queryKey: ["grokbuild-desktop-status"],
      queryFn: () =>
        typeof settingsApi?.getGrokBuildDesktopStatus === "function"
          ? settingsApi.getGrokBuildDesktopStatus()
          : Promise.resolve({
              supported: false,
              installed: false,
              version: null,
              installPath: null,
              dataDirExists: false,
            }),
      staleTime: 30_000,
      enabled: inTauri,
    },
    queryClient,
  );

  const { data: dshDesktopStatus } = useQuery(
    {
      queryKey: ["dsh-desktop-status"],
      queryFn: () =>
        typeof settingsApi?.getDshDesktopStatus === "function"
          ? settingsApi.getDshDesktopStatus()
          : Promise.resolve({
              supported: false,
              installed: false,
              version: null,
              installPath: null,
            }),
      staleTime: 30_000,
      enabled: inTauri,
    },
    queryClient,
  );

  const { data: opencodeDesktopStatus } = useQuery(
    {
      queryKey: ["opencode-desktop-status"],
      queryFn: () =>
        typeof settingsApi?.getOpencodeDesktopStatus === "function"
          ? settingsApi.getOpencodeDesktopStatus()
          : Promise.resolve({
              supported: false,
              installed: false,
              version: null,
              installPath: null,
            }),
      staleTime: 30_000,
      enabled: inTauri,
    },
    queryClient,
  );

  const edition = qoderEdition(settings, language);
  const qoderTool = qoderToolId(edition);
  const appOrder = settings?.appOrder;

  const baseOrder = useMemo(() => orderAppIds(appOrder), [appOrder]);

  const toolVersionByName = useMemo(
    () =>
      new Map((toolVersionsCache?.data ?? []).map((tool) => [tool.name, tool])),
    [toolVersionsCache],
  );

  // 查询尚未完成或失败时一律按未知（null）处理，不把查询异常误判为未安装。
  const desktopInstalled = officialClaude
    ? true
    : desktopStatus !== undefined && officialClaude !== undefined
      ? Boolean(desktopStatus.installed)
      : null;
  const workbuddyInstalled = !workbuddyAllowed
    ? null
    : workbuddyStatus !== undefined
      ? Boolean(workbuddyStatus.installed)
      : null;
  const zcodeInstalled =
    zcodeStatus !== undefined ? Boolean(zcodeStatus.installed) : null;
  const agyDesktopInstalled =
    agyDesktopStatus !== undefined ? Boolean(agyDesktopStatus.installed) : null;
  const grokBuildDesktopInstalled =
    grokBuildDesktopStatus !== undefined
      ? Boolean(grokBuildDesktopStatus.installed)
      : null;
  const dshDesktopInstalled =
    dshDesktopStatus !== undefined ? Boolean(dshDesktopStatus.installed) : null;
  const opencodeDesktopInstalled =
    opencodeDesktopStatus !== undefined
      ? Boolean(opencodeDesktopStatus.installed)
      : null;

  const liveMap = useMemo(() => {
    const map: Partial<Record<AppId, boolean | null>> = {};
    for (const app of baseOrder) {
      map[app] = resolveAppInstalledStatus(app, {
        toolVersionByName,
        overviews,
        installReports,
        pendingToolVersionRequests,
        qoderTool,
        desktopInstalled,
        workbuddyInstalled,
        zcodeInstalled,
        agyDesktopInstalled,
        grokBuildDesktopInstalled,
        dshDesktopInstalled,
        opencodeDesktopInstalled,
      });
    }
    return map;
  }, [
    agyDesktopInstalled,
    baseOrder,
    desktopInstalled,
    grokBuildDesktopInstalled,
    dshDesktopInstalled,
    installReports,
    opencodeDesktopInstalled,
    overviews,
    pendingToolVersionRequests,
    qoderTool,
    toolVersionByName,
    workbuddyInstalled,
    zcodeInstalled,
  ]);

  const liveResolvedKey = useMemo(() => {
    if (baseOrder.some((app) => liveMap[app] === null)) return null;
    return baseOrder.map((app) => `${app}:${liveMap[app] ? 1 : 0}`).join(",");
  }, [baseOrder, liveMap]);

  const lastWrittenKeyRef = useRef<string | null>(null);
  useEffect(() => {
    if (!liveResolvedKey || lastWrittenKeyRef.current === liveResolvedKey) {
      return;
    }
    lastWrittenKeyRef.current = liveResolvedKey;
    const payload: Partial<Record<AppId, boolean>> = {};
    for (const app of baseOrder) {
      payload[app] = liveMap[app] === true;
    }
    writeInstalledAppsCache(payload);
  }, [baseOrder, liveMap, liveResolvedKey]);

  const cachedInstalled = useSyncExternalStore(
    subscribeInstalledAppsCache,
    getInstalledAppsCacheSnapshot,
  );
  const mergedCacheKey = baseOrder
    .map((app) => {
      const value = liveMap[app] ?? cachedInstalled?.[app] ?? null;
      return `${app}:${value === null ? "?" : value ? 1 : 0}`;
    })
    .join(",");

  const isLiveResolved = liveResolvedKey !== null;

  return useMemo(() => {
    const merged: Partial<Record<AppId, boolean>> = {};
    let allResolved = true;
    for (const part of mergedCacheKey.split(",")) {
      const [app, flag] = part.split(":") as [AppId, string];
      if (flag === "?") {
        allResolved = false;
        continue;
      }
      merged[app] = flag === "1";
    }

    if (!allResolved) {
      return {
        orderedApps: baseOrder,
        installedApps: baseOrder,
        notInstalledApps: [],
        hasInstalledGrouping: false,
        isLiveResolved: false,
        installedStatus: merged,
      };
    }

    const installedApps = baseOrder.filter((app) => merged[app] === true);
    const notInstalledApps = baseOrder.filter((app) => merged[app] === false);
    return {
      orderedApps: [...installedApps, ...notInstalledApps],
      installedApps,
      notInstalledApps,
      hasInstalledGrouping: true,
      isLiveResolved,
      installedStatus: merged,
    };
  }, [baseOrder, isLiveResolved, mergedCacheKey]);
}
