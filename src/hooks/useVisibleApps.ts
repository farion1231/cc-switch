import { useMemo } from "react";
import { DEFAULT_VISIBLE_APPS } from "@/config/appConfig";
import { APP_IDS } from "@/config/appSpecs";
import type { AppId } from "@/lib/api/types";
import type { Settings, VisibleApps } from "@/types";
import {
  useAppDisplayOrder,
  type AppDisplayOrderResult,
} from "@/hooks/useAppDisplayOrder";

const KNOWN_APP_ID_SET = new Set<string>(APP_IDS);

function ensureAtLeastOneVisible(
  visibleApps: VisibleApps,
  orderedApps: readonly AppId[],
): VisibleApps {
  if (APP_IDS.some((app) => visibleApps[app])) {
    return visibleApps;
  }
  const fallbackApp = orderedApps[0] ?? APP_IDS[0];
  return {
    ...visibleApps,
    [fallbackApp]: true,
  };
}

interface ResolveVisibleAppsOptions {
  visibleApps?: Partial<Record<AppId, boolean>>;
  manualVisibleApps?: readonly string[];
  orderedApps: readonly AppId[];
  installedApps: readonly AppId[];
  hasInstalledGrouping: boolean;
}

/**
 * 计算全应用生效的显示状态：
 * - 尚未拿到安装状态分组前，沿用已保存的 visibleApps（缺省全开）；
 * - 拿到安装状态分组后：已安装应用遵循已保存的 visibleApps（缺省为开），
 *   未安装应用默认关闭，仅当出现在 manualVisibleApps 中时才保持开启；
 * - 若所有应用均为关闭（例如本机 0 个已安装应用），兜底保留排序首项至少 1 个应用可见。
 */
export function resolveVisibleApps({
  visibleApps,
  manualVisibleApps,
  orderedApps,
  installedApps,
  hasInstalledGrouping,
}: ResolveVisibleAppsOptions): VisibleApps {
  const saved: VisibleApps = {
    ...DEFAULT_VISIBLE_APPS,
    ...visibleApps,
  };

  if (!hasInstalledGrouping) {
    return saved;
  }

  const installedSet = new Set<AppId>(installedApps);
  const manualSet = new Set<string>(
    (manualVisibleApps ?? []).filter((id) => KNOWN_APP_ID_SET.has(id)),
  );

  const resolved = Object.fromEntries(
    APP_IDS.map((app) => [
      app,
      installedSet.has(app) ? saved[app] : manualSet.has(app),
    ]),
  ) as VisibleApps;

  return ensureAtLeastOneVisible(resolved, orderedApps);
}

/**
 * 归一化未安装状态下保持显示的应用 ID 列表：
 * - 安装分组已解析时，仅保留当前仍处于未安装且显示为开的应用（包含 0 安装兜底项），
 *   已安装的应用自动移出，避免后续卸载时误保留为手动开启；
 * - 为空时返回 undefined，保持 settings.json 简洁。
 */
export function normalizeManualVisibleApps(
  visibleApps: VisibleApps,
  installedApps: readonly AppId[],
  hasInstalledGrouping: boolean,
  existingManualVisibleApps?: readonly string[],
): AppId[] | undefined {
  if (!hasInstalledGrouping) {
    const cleaned = APP_IDS.filter((app) =>
      existingManualVisibleApps?.includes(app),
    );
    return cleaned.length > 0 ? cleaned : undefined;
  }

  const installedSet = new Set<AppId>(installedApps);
  const next = APP_IDS.filter(
    (app) => !installedSet.has(app) && visibleApps[app],
  );
  return next.length > 0 ? next : undefined;
}

export function buildVisibilitySettingsUpdate(params: {
  app: AppId;
  visible: boolean;
  visibleApps: VisibleApps;
  manualVisibleApps?: readonly string[];
  installedApps: readonly AppId[];
  hasInstalledGrouping: boolean;
}): {
  visibleApps: VisibleApps;
  manualVisibleApps: AppId[] | undefined;
} {
  const {
    app,
    visible,
    visibleApps,
    manualVisibleApps,
    installedApps,
    hasInstalledGrouping,
  } = params;
  const nextVisibleApps: VisibleApps = {
    ...visibleApps,
    [app]: visible,
  };

  if (hasInstalledGrouping) {
    return {
      visibleApps: nextVisibleApps,
      manualVisibleApps: normalizeManualVisibleApps(
        nextVisibleApps,
        installedApps,
        true,
      ),
    };
  }

  const existing = new Set<string>(
    (manualVisibleApps ?? []).filter((id) => KNOWN_APP_ID_SET.has(id)),
  );
  if (visible) {
    existing.add(app);
  } else {
    existing.delete(app);
  }
  const nextManual = APP_IDS.filter((id) => existing.has(id));
  return {
    visibleApps: nextVisibleApps,
    manualVisibleApps: nextManual.length > 0 ? nextManual : undefined,
  };
}

export function areVisibleAppsEqual(
  a: Partial<Record<AppId, boolean>> | undefined,
  b: VisibleApps,
): boolean {
  const resolvedA: VisibleApps = {
    ...DEFAULT_VISIBLE_APPS,
    ...a,
  };
  return APP_IDS.every((app) => resolvedA[app] === b[app]);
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

export function needsVisibleAppsSync(
  settings:
    | Pick<Settings, "visibleApps" | "manualVisibleApps">
    | null
    | undefined,
  effectiveVisibleApps: VisibleApps,
  normalizedManualVisibleApps: readonly AppId[] | undefined,
): boolean {
  if (!settings) return false;
  return (
    !areVisibleAppsEqual(settings.visibleApps, effectiveVisibleApps) ||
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
  | "manualVisibleApps"
>;

interface UseVisibleAppsResult extends AppDisplayOrderResult {
  visibleApps: VisibleApps;
  visibleCount: number;
  visibleOrderedApps: AppId[];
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
  const savedVisibleApps = settings?.visibleApps;
  const savedManualVisibleApps = settings?.manualVisibleApps;

  const visibleApps = useMemo(
    () =>
      resolveVisibleApps({
        visibleApps: savedVisibleApps,
        manualVisibleApps: savedManualVisibleApps,
        orderedApps: order.orderedApps,
        installedApps: order.installedApps,
        hasInstalledGrouping: order.hasInstalledGrouping,
      }),
    [
      savedVisibleApps,
      savedManualVisibleApps,
      order.orderedApps,
      order.installedApps,
      order.hasInstalledGrouping,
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

  const normalizedManualVisibleApps = useMemo(
    () =>
      normalizeManualVisibleApps(
        visibleApps,
        order.installedApps,
        order.hasInstalledGrouping,
        savedManualVisibleApps,
      ),
    [
      visibleApps,
      order.installedApps,
      order.hasInstalledGrouping,
      savedManualVisibleApps,
    ],
  );

  return {
    ...order,
    visibleApps,
    visibleCount,
    visibleOrderedApps,
    normalizedManualVisibleApps,
  };
}
