import { queryOptions } from "@tanstack/react-query";
import { usageApi } from "@/lib/api/usage";
import { fetchModelInfoDev } from "@/lib/modelInfoDev";
import { fetchModelsDev } from "@/lib/modelsDev";
import {
  flattenModelInfoModels,
  flattenModels,
  resolveModelsDevSelection,
  toModelPricing,
  type ModelsDevEntry,
} from "@/lib/modelsDevPricing";
import {
  DEFAULT_MODEL_CATALOG_SOURCE,
  normalizeModelCatalogSource,
  type ModelCatalogSource,
  type ModelPricing,
  type ModelsDevSyncState,
} from "@/types/usage";

export interface ModelsDevSyncResult {
  skipped: boolean;
  selected: number;
  imported: number;
  changed: number;
  syncedAt: number | null;
}

export const MODELS_DEV_SYNC_CONFIG_QUERY_KEY = [
  "models-dev-sync-config",
] as const;
export const pricingSyncConfigQueryOptions = queryOptions({
  queryKey: MODELS_DEV_SYNC_CONFIG_QUERY_KEY,
  queryFn: usageApi.getModelsDevSyncConfig,
  staleTime: Number.POSITIVE_INFINITY,
  // 供应商表单只读缓存、不订阅。按默认 5 分钟回收的话，下载目录期间配置可能
  // 正好被清掉，拿到的参数会被当成「已切换数据源」丢弃。
  gcTime: Number.POSITIVE_INFINITY,
});
export const MODELS_DEV_STARTUP_SYNC_INTERVAL_MS = 6 * 60 * 60 * 1000;

let lastStartupSyncSource: ModelCatalogSource = DEFAULT_MODEL_CATALOG_SOURCE;

export function getLastPricingSyncSource(): ModelCatalogSource {
  return lastStartupSyncSource;
}

const errorMessage = (error: unknown) =>
  error instanceof Error ? error.message : String(error);

function skippedSync(syncedAt: number | null): ModelsDevSyncResult {
  return { skipped: true, selected: 0, imported: 0, changed: 0, syncedAt };
}

/** 转成要保存的价格；有没公布的缓存价时，先读现有价格来沿用。 */
export async function resolveEntryPricing(
  entries: ModelsDevEntry[],
): Promise<ModelPricing[]> {
  const hasUnpublishedPrice = entries.some(
    (entry) => entry.cacheRead === null || entry.cacheWrite === null,
  );
  return toModelPricing(
    entries,
    hasUnpublishedPrice ? await usageApi.getModelPricing() : [],
  );
}

export async function syncModelsDevPricing(
  state?: ModelsDevSyncState,
  force = false,
  options?: { onSourceResolved?: (source: ModelCatalogSource) => void },
): Promise<ModelsDevSyncResult> {
  const initialState = state ?? (await usageApi.getModelsDevSyncConfig());
  const requestedSource = normalizeModelCatalogSource(
    initialState.config.source,
  );
  options?.onSourceResolved?.(requestedSource);

  const recentlySynced =
    initialState.config.lastSyncAt !== null &&
    Date.now() - initialState.config.lastSyncAt <
      MODELS_DEV_STARTUP_SYNC_INTERVAL_MS;
  if (!force && (!initialState.config.autoSyncEnabled || recentlySynced)) {
    return skippedSync(initialState.config.lastSyncAt);
  }

  try {
    const entries =
      requestedSource === "modelinfo.dev"
        ? flattenModelInfoModels(await fetchModelInfoDev())
        : flattenModels(await fetchModelsDev());
    const latestState = await usageApi.getModelsDevSyncConfig();
    const latestSource = normalizeModelCatalogSource(latestState.config.source);
    if (
      latestSource !== requestedSource ||
      (!force && !latestState.config.autoSyncEnabled)
    ) {
      return skippedSync(latestState.config.lastSyncAt);
    }
    const selectedEntries = resolveModelsDevSelection(
      entries,
      latestState.config,
      requestedSource,
    );
    const pricing = await resolveEntryPricing(selectedEntries);
    const syncedAt = Date.now();
    const changed = await usageApi.recordModelsDevSyncResult(
      requestedSource,
      force,
      {
        status: "success",
        syncedAt,
        entries: pricing,
      },
    );
    if (changed === null) return skippedSync(null);
    return {
      skipped: false,
      selected: selectedEntries.length,
      imported: pricing.length,
      changed,
      syncedAt,
    };
  } catch (error) {
    const latestState = await usageApi
      .getModelsDevSyncConfig()
      .catch(() => null);
    if (
      latestState &&
      normalizeModelCatalogSource(latestState.config.source) !== requestedSource
    ) {
      return skippedSync(latestState.config.lastSyncAt);
    }
    try {
      const recorded = await usageApi.recordModelsDevSyncResult(
        requestedSource,
        force,
        {
          status: "failure",
          error: errorMessage(error),
        },
      );
      if (recorded === null) return skippedSync(null);
    } catch (saveError) {
      console.warn(
        `[${requestedSource}] Failed to persist automatic sync error`,
        saveError,
      );
    }
    throw error;
  }
}

let startupSync: Promise<ModelsDevSyncResult> | null = null;

/** Run once per renderer and at most once per interval across WebView rebuilds. */
export function syncModelsDevPricingOnStartup(): Promise<ModelsDevSyncResult> {
  if (!startupSync) {
    lastStartupSyncSource = DEFAULT_MODEL_CATALOG_SOURCE;
    startupSync = syncModelsDevPricing(undefined, false, {
      onSourceResolved: (source) => {
        lastStartupSyncSource = source;
      },
    });
  }
  return startupSync;
}
