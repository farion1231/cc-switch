import { useCallback, useEffect, useRef } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import type { FetchedModel } from "@/lib/api/model-fetch";
import {
  modelInfoDevQueryOptions,
  type ModelInfoDevCatalog,
} from "@/lib/modelInfoDev";
import { modelsDevQueryOptions, type ModelsDevResponse } from "@/lib/modelsDev";
import {
  MODELS_DEV_SYNC_CONFIG_QUERY_KEY,
  pricingSyncConfigQueryOptions,
} from "@/lib/modelsDevAutoSync";
import {
  endpointsMatch,
  metadataFromGateway,
  resolveModelMetadata,
  type ModelMetadataSource,
  type PresetModelSource,
  type ResolvedModelMetadata,
} from "@/lib/modelMetadata";
import {
  normalizeModelCatalogSource,
  type ModelCatalogSource,
  type ModelsDevSyncState,
} from "@/types/usage";
import { useLatestRef } from "./useLatestRef";

const FILLED_TOAST_ID = "model-metadata-filled";

/**
 * 表单从拉取列表里选中模型后，调 `fill(modelId, apply)` 补这一行空着的参数。
 *
 * `apply(metadata)` 把参数补进当时仍是这个模型的那一行并提交，返回是否真的改动
 * 了字段。它会被调用最多两次：当场一次（同地址预设 + 已缓存的目录数据），
 * 远程目录数据晚到时再一次，所以调用方先提交「改模型 ID」，`apply` 读最新的
 * 行、确认模型没被用户改掉、只补空字段。有改动时由这里提示用户核对；同一轮里
 * 补了几个模型（批量添加、两次先后到达）只合并成一条提示。从选择弹窗加入的模型
 * 传 `silent`：弹窗里已经显示过这些参数，不再提示。
 *
 * `prefetch` 为真（已经拉过模型列表）时只预取当前选定的数据源（models.dev 或
 * modelinfo.dev 二选一），和价格导入共用同一份查询缓存；离线或下载失败时只用
 * 预设里的值，不打扰用户。
 *
 * `fetchedModels` 是这次从供应商拿到的列表；条目里带的 `info.meta` 等参数会作为
 * 最高优先级来源，先于预设和目录数据。`fetchedFrom` 是这份列表请求的地址：
 * 行实际请求的地址与它不一致时（模型级 `baseUrl` 覆盖、换地址后残留的列表），
 * 不使用列表里的参数。
 */
export function useModelMetadataFill({
  baseUrl,
  presets,
  prefetch,
  fetchedModels,
  fetchedFrom,
}: {
  baseUrl: string;
  presets: () => readonly PresetModelSource[];
  prefetch: boolean;
  fetchedModels?: readonly FetchedModel[];
  /** 拉取 `fetchedModels` 时使用的地址。 */
  fetchedFrom?: string;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();

  const cachedCatalogSource = useCallback(() => {
    const state = queryClient.getQueryData<ModelsDevSyncState>(
      MODELS_DEV_SYNC_CONFIG_QUERY_KEY,
    );
    return state ? normalizeModelCatalogSource(state.config.source) : undefined;
  }, [queryClient]);

  const resolveActiveSource = useCallback(async (): Promise<
    ModelCatalogSource | undefined
  > => {
    const cached = cachedCatalogSource();
    if (cached) return cached;
    try {
      await queryClient.fetchQuery(pricingSyncConfigQueryOptions);
      return cachedCatalogSource();
    } catch {
      // 读取配置失败时只使用预设，不能假定用户选了默认目录。
      return undefined;
    }
  }, [cachedCatalogSource, queryClient]);

  // 只下载当前数据源不订阅：表单不读这份数据，数据到了也不必重渲染。
  useEffect(() => {
    if (!prefetch) return;
    let active = true;
    void resolveActiveSource().then((source) => {
      if (!active || !source || source !== cachedCatalogSource()) return;
      if (source === "modelinfo.dev") {
        void queryClient.prefetchQuery(modelInfoDevQueryOptions);
      } else {
        void queryClient.prefetchQuery(modelsDevQueryOptions);
      }
    });
    return () => {
      active = false;
    };
  }, [cachedCatalogSource, prefetch, queryClient, resolveActiveSource]);

  const baseUrlRef = useLatestRef(baseUrl);
  const presetsRef = useLatestRef(presets);
  const fetchedModelsRef = useLatestRef(fetchedModels ?? []);
  const fetchedFromRef = useLatestRef(fetchedFrom ?? "");

  const pending = useRef<{
    models: Set<string>;
    sources: Set<ModelMetadataSource>;
    timer?: ReturnType<typeof setTimeout>;
  }>({ models: new Set(), sources: new Set() });
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      clearTimeout(pending.current.timer);
    };
  }, []);

  const notify = useCallback(
    (modelId: string, sources: readonly ModelMetadataSource[]) => {
      const batch = pending.current;
      batch.models.add(modelId);
      for (const source of sources) batch.sources.add(source);
      clearTimeout(batch.timer);
      batch.timer = setTimeout(() => {
        const models = [...batch.models];
        const fromGateway = batch.sources.has("gateway");
        const fromPreset = batch.sources.has("preset");
        const remoteSource = batch.sources.has("modelinfo-dev")
          ? "modelinfo.dev"
          : batch.sources.has("models-dev")
            ? t("providerForm.modelMetadataSourceModelsDev", {
                defaultValue: "models.dev",
              })
            : null;
        batch.models.clear();
        batch.sources.clear();
        const catalogSource =
          fromPreset && remoteSource
            ? t("providerForm.modelMetadataSourceBoth", {
                source: remoteSource,
                defaultValue: `预设和 ${remoteSource}`,
              })
            : fromPreset
              ? t("providerForm.modelMetadataSourcePreset", {
                  defaultValue: "预设",
                })
              : remoteSource;
        const source = [
          fromGateway
            ? t("providerForm.modelMetadataSourceGateway", {
                defaultValue: "网关",
              })
            : undefined,
          catalogSource,
        ]
          .filter(Boolean)
          .join(" + ");
        toast.info(
          models.length === 1
            ? t("providerForm.modelMetadataFilled", {
                model: models[0],
                source,
                defaultValue:
                  "已补全 {{model}} 的上下文等参数（来源：{{source}}），请核对",
              })
            : t("providerForm.modelMetadataFilledMany", {
                count: models.length,
                source,
                defaultValue:
                  "已补全 {{count}} 个模型的上下文等参数（来源：{{source}}），请核对",
              }),
          { id: FILLED_TOAST_ID },
        );
      }, 50);
    },
    [t],
  );

  return useCallback(
    (
      modelId: string,
      apply: (metadata: ResolvedModelMetadata) => boolean,
      options?: {
        /** 这一行实际请求的地址（模型级覆盖时传入），默认用表单的地址。 */
        baseUrl?: string;
        silent?: boolean;
      },
    ): void => {
      const requestBaseUrl = options?.baseUrl || baseUrlRef.current;
      const listBaseUrl = fetchedFromRef.current;
      const gatewayMetadata =
        listBaseUrl &&
        endpointsMatch(requestBaseUrl, listBaseUrl, { includePort: true })
          ? metadataFromGateway(
              fetchedModelsRef.current.find((model) => model.id === modelId)
                ?.metadata,
            )
          : undefined;
      const resolve = (catalog?: {
        modelsDev?: ModelsDevResponse;
        modelInfoDev?: ModelInfoDevCatalog;
      }) =>
        resolveModelMetadata(modelId, {
          baseUrl: requestBaseUrl,
          presets: presetsRef.current(),
          modelsDev: catalog?.modelsDev,
          modelInfoDev: catalog?.modelInfoDev,
          gatewayMetadata,
        });
      const run = (metadata: ResolvedModelMetadata | null) => {
        if (!mountedRef.current) return;
        if (metadata && apply(metadata) && !options?.silent) {
          notify(modelId, metadata.sources);
        }
      };

      const cachedSource = cachedCatalogSource();
      const cachedModelsDev =
        cachedSource === "models.dev"
          ? queryClient.getQueryData(modelsDevQueryOptions.queryKey)
          : undefined;
      const cachedModelInfoDev =
        cachedSource === "modelinfo.dev"
          ? queryClient.getQueryData(modelInfoDevQueryOptions.queryKey)
          : undefined;

      run(
        resolve({
          modelsDev: cachedModelsDev,
          modelInfoDev: cachedModelInfoDev,
        }),
      );
      if (cachedModelsDev || cachedModelInfoDev) return;

      void resolveActiveSource()
        .then(async (source) => {
          if (!source || source !== cachedCatalogSource()) return;
          const catalog =
            source === "modelinfo.dev"
              ? {
                  modelInfoDev: await queryClient.fetchQuery(
                    modelInfoDevQueryOptions,
                  ),
                }
              : {
                  modelsDev: await queryClient.fetchQuery(
                    modelsDevQueryOptions,
                  ),
                };
          // 下载期间用户可能已切到另一家目录。旧数据可以缓存，不能填入表单。
          if (source === cachedCatalogSource()) run(resolve(catalog));
        })
        .catch(() => {
          // 离线或数据源不可用：保持预设值补过的样子。
        });
    },
    [
      baseUrlRef,
      cachedCatalogSource,
      fetchedFromRef,
      fetchedModelsRef,
      notify,
      presetsRef,
      queryClient,
      resolveActiveSource,
    ],
  );
}
