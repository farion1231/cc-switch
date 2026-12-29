import { useContext, useMemo } from "react";
import {
  QueryClient,
  QueryClientContext,
  useQuery,
} from "@tanstack/react-query";
import { DEFAULT_VISIBLE_APPS, isAppManaged } from "@/config/appConfig";
import { APP_IDS } from "@/config/appSpecs";
import { providersApi } from "@/lib/api/providers";
import type { AppId } from "@/lib/api/types";
import { CONFIGURED_APPS_QUERY_KEY } from "@/lib/query/queries";
import type { Settings, VisibleApps } from "@/types";
import {
  isTauriRuntime,
  useAppDisplayOrder,
  type AppDisplayOrderResult,
} from "@/hooks/useAppDisplayOrder";

const KNOWN_APP_ID_SET = new Set<string>(APP_IDS);
const EMPTY_APPS: readonly AppId[] = [];
const FALLBACK_QUERY_CLIENT = new QueryClient({
  defaultOptions: { queries: { retry: false } },
});

function ensureAtLeastOneVisible(
  visibleApps: VisibleApps,
  orderedApps: readonly AppId[],
  managedApps?: Settings["managedApps"],
): VisibleApps {
  if (APP_IDS.some((app) => visibleApps[app])) {
    return visibleApps;
  }
  const fallbackApp =
    orderedApps.find((app) => isAppManaged({ managedApps }, app)) ??
    orderedApps[0] ??
    APP_IDS[0];
  return {
    ...visibleApps,
    [fallbackApp]: true,
  };
}

interface ResolveVisibleAppsOptions {
  visibleApps?: Partial<Record<AppId, boolean>>;
  managedApps?: Settings["managedApps"];
  manualVisibleApps?: readonly string[];
  orderedApps: readonly AppId[];
  installedApps: readonly AppId[];
  configuredApps?: readonly AppId[];
  hasInstalledGrouping: boolean;
}

/**
 * 计算全应用生效的显示状态：
 * - 停用应用（`!isAppManaged`）始终为 false；
 * - 用户显式关闭（`visibleApps[app] === false`）始终生效；
 * - 尚未拿到安装状态分组（或配置状态查询未完成/出错）前，沿用已保存的 visibleApps；
 * - 拿到安装分组后：已安装、已有供应商/正在使用（configuredApps），或处于 manualVisibleApps
 *   中的应用保持开启；其余未安装且未使用的应用自动关闭（不写回 visibleApps，仅记录在 autoHiddenApps）；
 * - 若所有应用均为关闭（例如本机 0 个已安装且 0 个已配置应用），兜底保留排序中首个启用应用可见。
 */
export function resolveVisibleApps({
  visibleApps,
  managedApps,
  manualVisibleApps,
  orderedApps,
  installedApps,
  configuredApps = EMPTY_APPS,
  hasInstalledGrouping,
}: ResolveVisibleAppsOptions): VisibleApps {
  const saved: VisibleApps = {
    ...DEFAULT_VISIBLE_APPS,
    ...visibleApps,
  };
  for (const app of APP_IDS) {
    if (!isAppManaged({ managedApps }, app)) {
      saved[app] = false;
    }
  }

  if (!hasInstalledGrouping) {
    return saved;
  }

  const protectedSet = new Set<AppId>([...installedApps, ...configuredApps]);
  const manualSet = new Set<string>(
    (manualVisibleApps ?? []).filter((id) => KNOWN_APP_ID_SET.has(id)),
  );

  const resolved = Object.fromEntries(
    APP_IDS.map((app) => [
      app,
      !saved[app] ? false : protectedSet.has(app) || manualSet.has(app),
    ]),
  ) as VisibleApps;

  return ensureAtLeastOneVisible(resolved, orderedApps, managedApps);
}

/**
 * 计算与用户显式 `visibleApps` 独立存放的自动隐藏列表（供托盘等后端消费方对齐，
 * 不污染 `visibleApps`，因此探测偶发漏检恢复后应用会自动回到侧栏和托盘）。
 */
export function computeAutoHiddenApps(
  savedVisibleApps: Partial<Record<AppId, boolean>> | undefined,
  effectiveVisibleApps: VisibleApps,
  hasInstalledGrouping: boolean,
  managedApps?: Settings["managedApps"],
): AppId[] | undefined {
  if (!hasInstalledGrouping) {
    return undefined;
  }
  const saved: VisibleApps = {
    ...DEFAULT_VISIBLE_APPS,
    ...savedVisibleApps,
  };
  const hidden = APP_IDS.filter(
    (app) =>
      isAppManaged({ managedApps }, app) &&
      saved[app] &&
      !effectiveVisibleApps[app],
  );
  return hidden.length > 0 ? hidden : undefined;
}

/**
 * 归一化未安装状态下由用户手动开启显示的应用 ID 列表：
 * - 仅清理已经安装、已有配置或已关闭的条目，不凭空写入新的条目；
 * - 为空时返回 undefined，保持 settings.json 简洁。
 */
export function normalizeManualVisibleApps(
  visibleApps: VisibleApps,
  installedApps: readonly AppId[],
  configuredApps: readonly AppId[],
  hasInstalledGrouping: boolean,
  existingManualVisibleApps?: readonly string[],
): AppId[] | undefined {
  const existingSet = new Set<string>(
    (existingManualVisibleApps ?? []).filter((id) => KNOWN_APP_ID_SET.has(id)),
  );
  if (!hasInstalledGrouping) {
    const cleaned = APP_IDS.filter((app) => existingSet.has(app));
    return cleaned.length > 0 ? cleaned : undefined;
  }

  const protectedSet = new Set<AppId>([...installedApps, ...configuredApps]);
  const next = APP_IDS.filter(
    (app) => existingSet.has(app) && !protectedSet.has(app) && visibleApps[app],
  );
  return next.length > 0 ? next : undefined;
}

export function buildVisibilitySettingsUpdate(params: {
  app: AppId;
  visible: boolean;
  savedVisibleApps?: Partial<Record<AppId, boolean>>;
  effectiveVisibleApps: VisibleApps;
  managedApps?: Settings["managedApps"];
  manualVisibleApps?: readonly string[];
  orderedApps: readonly AppId[];
  installedApps: readonly AppId[];
  configuredApps?: readonly AppId[];
  hasInstalledGrouping: boolean;
}): {
  visibleApps: VisibleApps;
  manualVisibleApps: AppId[] | undefined;
  autoHiddenApps: AppId[] | undefined;
} {
  const {
    app,
    visible,
    savedVisibleApps,
    effectiveVisibleApps,
    managedApps,
    manualVisibleApps,
    orderedApps,
    installedApps,
    configuredApps = EMPTY_APPS,
    hasInstalledGrouping,
  } = params;

  // 只修改用户点击的那个应用，保留其他未安装应用在 visibleApps 中的原值，
  // 避免切换一个应用时顺带把其他自动隐藏应用写死成 visibleApps[other]=false。
  const nextVisibleApps: VisibleApps = {
    ...DEFAULT_VISIBLE_APPS,
    ...savedVisibleApps,
    [app]: visible,
  };

  const existing = new Set<string>(
    (manualVisibleApps ?? []).filter((id) => KNOWN_APP_ID_SET.has(id)),
  );
  const protectedSet = new Set<AppId>([...installedApps, ...configuredApps]);

  if (hasInstalledGrouping) {
    for (const id of [...existing]) {
      if (protectedSet.has(id as AppId)) {
        existing.delete(id);
      }
    }
    if (visible) {
      if (!protectedSet.has(app)) {
        existing.add(app);
      }
      // 0 安装兜底时当前已有 1 个未安装应用处于可见态；用户开启另一项时保留原兜底项不被暗中关掉。
      for (const id of APP_IDS) {
        if (
          isAppManaged({ managedApps }, id) &&
          !protectedSet.has(id) &&
          effectiveVisibleApps[id]
        ) {
          existing.add(id);
        }
      }
    } else {
      existing.delete(app);
    }
  } else if (visible) {
    existing.add(app);
  } else {
    existing.delete(app);
  }

  const nextManualList = APP_IDS.filter((id) => existing.has(id));
  const nextManualVisibleApps =
    nextManualList.length > 0 ? nextManualList : undefined;

  const nextEffective = resolveVisibleApps({
    visibleApps: nextVisibleApps,
    managedApps,
    manualVisibleApps: nextManualVisibleApps,
    orderedApps,
    installedApps,
    configuredApps,
    hasInstalledGrouping,
  });

  const nextAutoHiddenApps = computeAutoHiddenApps(
    nextVisibleApps,
    nextEffective,
    hasInstalledGrouping,
    managedApps,
  );

  return {
    visibleApps: nextVisibleApps,
    manualVisibleApps: nextManualVisibleApps,
    autoHiddenApps: nextAutoHiddenApps,
  };
}

export function areStringListsEqual(
  a: readonly string[] | undefined,
  b: readonly string[] | undefined,
): boolean {
  const listA = a ?? [];
  const listB = b ?? [];
  return (
    listA.length === listB.length &&
    listA.every((value, index) => value === listB[index])
  );
}

export function needsAutoVisibilitySync(
  settings:
    | Pick<Settings, "autoHiddenApps" | "manualVisibleApps">
    | null
    | undefined,
  computedAutoHiddenApps: readonly AppId[] | undefined,
  normalizedManualVisibleApps: readonly AppId[] | undefined,
): boolean {
  if (!settings) return false;
  return (
    !areStringListsEqual(settings.autoHiddenApps, computedAutoHiddenApps) ||
    !areStringListsEqual(
      settings.manualVisibleApps,
      normalizedManualVisibleApps,
    )
  );
}

type VisibleAppsSettingsSlice = Pick<
  Settings,
  | "appOrder"
  | "qoderEdition"
  | "workbuddyEdition"
  | "language"
  | "visibleApps"
  | "managedApps"
  | "manualVisibleApps"
  | "autoHiddenApps"
>;

interface UseVisibleAppsResult extends AppDisplayOrderResult {
  visibleApps: VisibleApps;
  visibleCount: number;
  visibleOrderedApps: AppId[];
  configuredApps: readonly AppId[];
  isVisibilityReady: boolean;
  autoHiddenApps: AppId[] | undefined;
  normalizedManualVisibleApps: AppId[] | undefined;
}

/**
 * 全应用统一的生效显示状态与排序：应用页、侧栏、设置页以及其余消费 visibleApps 的页面共用。
 */
export function useVisibleApps(
  settings?: VisibleAppsSettingsSlice | null,
  language?: string,
  options?: { workbuddyStatusEnabled?: boolean },
): UseVisibleAppsResult {
  const order = useAppDisplayOrder(settings, language, options);
  const contextQueryClient = useContext(QueryClientContext);
  const queryClient = contextQueryClient ?? FALLBACK_QUERY_CLIENT;
  const configuredAppsEnabled =
    Boolean(contextQueryClient) &&
    isTauriRuntime() &&
    typeof providersApi?.getConfiguredApps === "function";

  const configuredAppsQuery = useQuery(
    {
      queryKey: CONFIGURED_APPS_QUERY_KEY,
      queryFn: () => providersApi.getConfiguredApps(),
      staleTime: 30_000,
      enabled: configuredAppsEnabled,
    },
    queryClient,
  );

  const isConfiguredAppsReady =
    !configuredAppsEnabled || configuredAppsQuery.data !== undefined;
  const configuredApps = configuredAppsQuery.data ?? EMPTY_APPS;
  const effectiveHasInstalledGrouping =
    order.hasInstalledGrouping && isConfiguredAppsReady;

  const savedVisibleApps = settings?.visibleApps;
  const savedManagedApps = settings?.managedApps;
  const savedManualVisibleApps = settings?.manualVisibleApps;

  const visibleApps = useMemo(
    () =>
      resolveVisibleApps({
        visibleApps: savedVisibleApps,
        managedApps: savedManagedApps,
        manualVisibleApps: savedManualVisibleApps,
        orderedApps: order.orderedApps,
        installedApps: order.installedApps,
        configuredApps,
        hasInstalledGrouping: effectiveHasInstalledGrouping,
      }),
    [
      savedVisibleApps,
      savedManagedApps,
      savedManualVisibleApps,
      order.orderedApps,
      order.installedApps,
      configuredApps,
      effectiveHasInstalledGrouping,
    ],
  );

  const visibleCount = useMemo(
    () => APP_IDS.filter((app) => visibleApps[app]).length,
    [visibleApps],
  );

  const visibleOrderedApps = useMemo(
    () => order.orderedApps.filter((app) => visibleApps[app]),
    [order.orderedApps, visibleApps],
  );

  const autoHiddenApps = useMemo(
    () =>
      computeAutoHiddenApps(
        savedVisibleApps,
        visibleApps,
        effectiveHasInstalledGrouping,
        savedManagedApps,
      ),
    [
      savedVisibleApps,
      visibleApps,
      effectiveHasInstalledGrouping,
      savedManagedApps,
    ],
  );

  const normalizedManualVisibleApps = useMemo(
    () =>
      normalizeManualVisibleApps(
        visibleApps,
        order.installedApps,
        configuredApps,
        effectiveHasInstalledGrouping,
        savedManualVisibleApps,
      ),
    [
      visibleApps,
      order.installedApps,
      configuredApps,
      effectiveHasInstalledGrouping,
      savedManualVisibleApps,
    ],
  );

  return {
    ...order,
    hasInstalledGrouping: effectiveHasInstalledGrouping,
    visibleApps,
    visibleCount,
    visibleOrderedApps,
    configuredApps,
    isVisibilityReady: isConfiguredAppsReady,
    autoHiddenApps,
    normalizedManualVisibleApps,
  };
}
