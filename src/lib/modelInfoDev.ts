// modelinfo.dev 公共数据（https://modelinfo.dev/v1/models 与 /v1/vendors）的拉取与原始结构。
// 用量统计的价格导入和供应商表单的模型参数补全在选用 modelinfo.dev 时共用这一份数据和查询缓存。

import { invoke } from "@tauri-apps/api/core";
import { queryOptions } from "@tanstack/react-query";

const MODELINFO_DEV_STALE_TIME_MS = 60 * 60 * 1000;

export const MODELINFO_KEY_PREFIX = "modelinfo:";

export function isModelInfoKey(key: string): boolean {
  return key.startsWith(MODELINFO_KEY_PREFIX);
}

export interface ModelInfoDevPrice {
  currency?: string;
  unit?: string;
  input?: number | null;
  output?: number | null;
  cache_read?: number | null;
  cache_write?: number | null;
}

export interface ModelInfoDevLimits {
  context?: number | null;
  input?: number | null;
  output?: number | null;
}

export interface ModelInfoDevModalities {
  input?: string[];
  output?: string[];
}

export interface ModelInfoDevReasoning {
  supported?: boolean | null;
  efforts?: string[];
}

export interface ModelInfoDevApi {
  types?: string[];
  sdk?: string[];
}

export interface ModelInfoDevInfo {
  status?: string | null;
  release_date?: string | null;
  knowledge_cutoff?: string | null;
  description?: string | null;
  docs?: string | null;
  verified_at?: string | null;
}

export interface ModelInfoDevModel {
  id: string;
  object?: string;
  created?: number | null;
  owned_by?: string;
  name?: string;
  api?: ModelInfoDevApi;
  limits?: ModelInfoDevLimits;
  modalities?: ModelInfoDevModalities;
  reasoning?: ModelInfoDevReasoning;
  prices?: ModelInfoDevPrice[];
  features?: string[];
  info?: ModelInfoDevInfo;
}

export interface ModelInfoDevVendor {
  id: string;
  name?: string;
  url?: string;
  icon?: string;
}

export interface ModelInfoDevPayload {
  models: string;
  vendors?: string | null;
}

export interface ModelInfoDevCatalog {
  models: ModelInfoDevModel[];
  vendors: Record<string, ModelInfoDevVendor>;
}

export function parseModelInfoDevPayload(
  payload: ModelInfoDevPayload,
): ModelInfoDevCatalog {
  const modelsJson = JSON.parse(payload.models) as {
    data?: unknown;
  };
  if (!modelsJson || !Array.isArray(modelsJson.data)) {
    throw new Error(
      "Invalid modelinfo.dev models response: missing data array",
    );
  }
  const models = modelsJson.data as ModelInfoDevModel[];

  const vendors: Record<string, ModelInfoDevVendor> = {};
  if (payload.vendors) {
    try {
      const vendorsJson = JSON.parse(payload.vendors) as {
        data?: unknown;
      };
      if (Array.isArray(vendorsJson?.data)) {
        for (const vendor of vendorsJson.data as ModelInfoDevVendor[]) {
          if (vendor && typeof vendor.id === "string" && vendor.id) {
            vendors[vendor.id] = vendor;
          }
        }
      }
    } catch {
      // vendors 映射仅用于厂商展示名，解析失败时回退 owned_by
    }
  }

  return { models, vendors };
}

export async function fetchModelInfoDev(): Promise<ModelInfoDevCatalog> {
  const payload = await invoke<ModelInfoDevPayload>("fetch_modelinfo_dev");
  return parseModelInfoDevPayload(payload);
}

/**
 * modelinfo.dev 的查询参数，与 models.dev 一致保持 1 小时缓存。
 */
export const modelInfoDevQueryOptions = queryOptions({
  queryKey: ["modelinfo-dev"],
  queryFn: fetchModelInfoDev,
  staleTime: MODELINFO_DEV_STALE_TIME_MS,
  gcTime: MODELINFO_DEV_STALE_TIME_MS,
});
