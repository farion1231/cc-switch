import {
  normalizeModelCatalogSource,
  type ModelCatalogSource,
  type ModelPricing,
  type ModelsDevSyncConfig,
} from "@/types/usage";
import {
  normalizeModelsDevModelId,
  type ModelsDevModel,
  type ModelsDevResponse,
} from "./modelsDev";
import {
  MODELINFO_KEY_PREFIX,
  type ModelInfoDevCatalog,
  type ModelInfoDevModel,
} from "./modelInfoDev";

export interface ModelsDevEntry {
  key: string;
  providerId: string;
  providerName: string;
  modelId: string;
  normalizedId: string;
  modelName: string;
  releaseDate: string;
  input: number;
  output: number;
  /** null：数据源没有公布这项价格（不等于免费）。 */
  cacheRead: number | null;
  cacheWrite: number | null;
}

const NON_TEXT_MODEL_MARKERS = [
  "audio",
  "deprecated",
  "embedding",
  "image",
  "moderation",
  "realtime",
  "transcribe",
  "tts",
  "video",
];
const NON_TEXT_OUTPUT_MODALITIES = new Set([
  "3d",
  "audio",
  "embedding",
  "image",
  "score",
  "video",
]);
const MODELINFO_TEXT_API_TYPES = new Set([
  "chat",
  "responses",
  "messages",
  "completions",
  "generate",
  "interactions",
]);

const hasOnlyTextOutputModalities = (output?: unknown) => {
  if (!Array.isArray(output)) return true;
  const outputModalities = output
    .filter((modality): modality is string => typeof modality === "string")
    .map((modality) => modality.toLowerCase());
  if (!outputModalities.length) return true;
  return (
    outputModalities.includes("text") &&
    !outputModalities.some((modality) =>
      NON_TEXT_OUTPUT_MODALITIES.has(modality),
    )
  );
};

const hasNonTextMarker = (modelId: string, modelName?: string | null) => {
  const searchableName = `${modelId} ${modelName ?? ""}`.toLowerCase();
  return NON_TEXT_MODEL_MARKERS.some((marker) =>
    searchableName.includes(marker),
  );
};

const isTextPricingModel = (modelId: string, model?: ModelsDevModel) => {
  if (model?.status?.toLowerCase() === "deprecated") return false;
  if (!hasOnlyTextOutputModalities(model?.modalities?.output)) return false;
  return !hasNonTextMarker(modelId, model?.name);
};

const isTextModelInfoModel = (model: ModelInfoDevModel) => {
  const status = model.info?.status?.toLowerCase();
  if (status === "deprecated" || status === "retired") return false;
  if (!hasOnlyTextOutputModalities(model.modalities?.output)) return false;

  const apiTypes = (model.api?.types ?? [])
    .filter((type): type is string => typeof type === "string")
    .map((type) => type.toLowerCase());
  if (
    apiTypes.length > 0 &&
    !apiTypes.some((type) => MODELINFO_TEXT_API_TYPES.has(type))
  ) {
    return false;
  }

  return !hasNonTextMarker(model.id, model.name);
};

export function formatPrice(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return "0";
  if (value >= 1e12) return "0";
  const trimmed = value.toFixed(6).replace(/0+$/, "").replace(/\.$/, "");
  return trimmed || "0";
}

/** 列表里显示的价格；没有公布的显示「—」，不能写成 $0。 */
export function formatPriceLabel(value: number | null): string {
  return value === null ? "—" : `$${formatPrice(value)}`;
}

export function flattenModels(data: ModelsDevResponse): ModelsDevEntry[] {
  const entries: ModelsDevEntry[] = [];
  for (const [providerId, provider] of Object.entries(data)) {
    if (!provider || typeof provider !== "object") continue;
    const providerName = provider.name || providerId;
    for (const [modelId, model] of Object.entries(provider.models ?? {})) {
      if (!isTextPricingModel(modelId, model)) continue;
      const cost = model?.cost;
      const input = typeof cost?.input === "number" ? cost.input : null;
      const output = typeof cost?.output === "number" ? cost.output : null;
      if (input === null && output === null) continue;
      const normalizedId = normalizeModelsDevModelId(modelId);
      if (!normalizedId) continue;
      entries.push({
        key: `${providerId}/${modelId}`,
        providerId,
        providerName,
        modelId,
        normalizedId,
        modelName: model?.name || modelId,
        releaseDate:
          typeof model?.release_date === "string" ? model.release_date : "",
        input: input ?? 0,
        output: output ?? 0,
        cacheRead: typeof cost?.cache_read === "number" ? cost.cache_read : 0,
        cacheWrite:
          typeof cost?.cache_write === "number" ? cost.cache_write : 0,
      });
    }
  }
  entries.sort(
    (a, b) =>
      b.releaseDate.localeCompare(a.releaseDate) ||
      a.modelName.localeCompare(b.modelName),
  );
  return entries;
}

export function flattenModelInfoModels(
  catalog: ModelInfoDevCatalog,
): ModelsDevEntry[] {
  const entries: ModelsDevEntry[] = [];
  for (const model of catalog.models) {
    if (!model || typeof model.id !== "string" || !model.id.trim()) continue;
    if (!isTextModelInfoModel(model)) continue;

    const usdPrice = (model.prices ?? []).find(
      (price) =>
        price &&
        price.currency?.toUpperCase() === "USD" &&
        price.unit === "1M_tokens" &&
        (Number.isFinite(price.input) || Number.isFinite(price.output)),
    );
    if (!usdPrice) continue;

    const normalizedId = normalizeModelsDevModelId(model.id);
    if (!normalizedId) continue;

    const providerId =
      typeof model.owned_by === "string" && model.owned_by.trim()
        ? model.owned_by.trim()
        : "unknown";
    const vendor = catalog.vendors[providerId];
    const providerName = vendor?.name?.trim() || providerId;

    entries.push({
      key: `${MODELINFO_KEY_PREFIX}${providerId}/${model.id}`,
      providerId,
      providerName,
      modelId: model.id,
      normalizedId,
      modelName: model.name?.trim() || model.id,
      releaseDate:
        typeof model.info?.release_date === "string"
          ? model.info.release_date
          : "",
      input: Number.isFinite(usdPrice.input) ? (usdPrice.input as number) : 0,
      output: Number.isFinite(usdPrice.output)
        ? (usdPrice.output as number)
        : 0,
      // modelinfo.dev 用 null 表示「官方没有公布」，免费才写 0。
      cacheRead: Number.isFinite(usdPrice.cache_read)
        ? (usdPrice.cache_read as number)
        : null,
      cacheWrite: Number.isFinite(usdPrice.cache_write)
        ? (usdPrice.cache_write as number)
        : null,
    });
  }
  entries.sort(
    (a, b) =>
      b.releaseDate.localeCompare(a.releaseDate) ||
      a.modelName.localeCompare(b.modelName),
  );
  return entries;
}

const COMMON_MODEL_LIMIT_PER_FAMILY = 6;

// Industry editions ship in batches next to the general model at the same price
// (`gpt-6.3-astra-healthcare`, `glm-5.3-flashx-legal`). Counting them would push
// the general models out of the per-family limit; users can still pick them.
const INDUSTRY_EDITION_SUFFIXES = ["-healthcare", "-legal"];

const isIndustryEdition = (modelId: string) =>
  INDUSTRY_EDITION_SUFFIXES.some((suffix) => modelId.endsWith(suffix));

interface CommonFamilyRule {
  id: string;
  providers: Record<ModelCatalogSource, ReadonlySet<string>>;
  matches: (modelId: string) => boolean;
}

const COMMON_FAMILY_RULES: CommonFamilyRule[] = [
  {
    id: "claude",
    providers: {
      "models.dev": new Set(["anthropic"]),
      "modelinfo.dev": new Set(["anthropic"]),
    },
    matches: (modelId) => modelId.startsWith("claude-"),
  },
  {
    id: "gpt",
    providers: {
      "models.dev": new Set(["openai"]),
      "modelinfo.dev": new Set(["openai"]),
    },
    matches: (modelId) =>
      modelId.startsWith("gpt-") ||
      modelId.startsWith("o1-") ||
      modelId.startsWith("o3-") ||
      modelId.startsWith("o4-"),
  },
  {
    id: "gemini",
    providers: {
      "models.dev": new Set(["google"]),
      "modelinfo.dev": new Set(["google"]),
    },
    matches: (modelId) => modelId.startsWith("gemini-"),
  },
  {
    id: "grok",
    providers: {
      "models.dev": new Set(["xai"]),
      "modelinfo.dev": new Set(["xai"]),
    },
    matches: (modelId) => modelId.startsWith("grok-"),
  },
  {
    id: "deepseek",
    providers: {
      "models.dev": new Set(["deepseek"]),
      "modelinfo.dev": new Set(["deepseek"]),
    },
    matches: (modelId) => modelId.startsWith("deepseek-"),
  },
  {
    id: "qwen",
    providers: {
      "models.dev": new Set(["alibaba"]),
      "modelinfo.dev": new Set(["alibaba"]),
    },
    matches: (modelId) => modelId.startsWith("qwen"),
  },
  {
    id: "mimo",
    providers: {
      "models.dev": new Set(["xiaomi"]),
      "modelinfo.dev": new Set(["xiaomi"]),
    },
    matches: (modelId) => modelId.startsWith("mimo-"),
  },
  {
    id: "longcat",
    providers: {
      "models.dev": new Set(["longcat"]),
      "modelinfo.dev": new Set(["meituan"]),
    },
    matches: (modelId) => modelId.startsWith("longcat-"),
  },
  {
    id: "kimi",
    providers: {
      "models.dev": new Set(["moonshotai"]),
      "modelinfo.dev": new Set(["moonshot"]),
    },
    matches: (modelId) => modelId.startsWith("kimi-"),
  },
  {
    id: "minimax",
    providers: {
      "models.dev": new Set(["minimax-cn"]),
      "modelinfo.dev": new Set(["minimax"]),
    },
    matches: (modelId) => modelId.startsWith("minimax-m"),
  },
  {
    id: "glm",
    providers: {
      "models.dev": new Set(["zai"]),
      "modelinfo.dev": new Set(["zhipu"]),
    },
    matches: (modelId) => modelId.startsWith("glm-"),
  },
];

/** Pick a bounded, canonical set of recent chat/coding models per family. */
export function getCommonModelKeys(
  entries: ModelsDevEntry[],
  source: ModelCatalogSource = "models.dev",
): Set<string> {
  const keys = new Set<string>();
  for (const rule of COMMON_FAMILY_RULES) {
    const allowedProviders = rule.providers[source];
    let count = 0;
    for (const entry of entries) {
      const lowerModelId = entry.modelId.toLowerCase();
      if (
        allowedProviders.has(entry.providerId) &&
        rule.matches(lowerModelId) &&
        !isIndustryEdition(lowerModelId)
      ) {
        keys.add(entry.key);
        count += 1;
        if (count >= COMMON_MODEL_LIMIT_PER_FAMILY) break;
      }
    }
  }
  return keys;
}

/**
 * 取消勾选常用模型是为了保住本地那一行价格。价格表里每个规范化 ID 只有一行，
 * 不分数据源，所以在一家取消勾选的模型，换到另一家也不能自动同步。
 */
export function getExcludedModelIds(excludedKeys: Iterable<string>) {
  return new Set(Array.from(excludedKeys, normalizeModelsDevModelId));
}

export function resolveModelsDevSelection(
  entries: ModelsDevEntry[],
  config: ModelsDevSyncConfig,
  source?: ModelCatalogSource,
): ModelsDevEntry[] {
  const effectiveSource = source ?? normalizeModelCatalogSource(config.source);
  const explicit = new Set(config.selectedModelKeys);
  const excludedIds = getExcludedModelIds(config.excludedCommonModelKeys);
  const common = config.includeCommonModels
    ? getCommonModelKeys(entries, effectiveSource)
    : new Set<string>();
  return entries.filter(
    (entry) =>
      explicit.has(entry.key) ||
      (common.has(entry.key) && !excludedIds.has(entry.normalizedId)),
  );
}

/** 没有公布的缓存价沿用 `current` 里已有的值，没有这一行时才写 0。 */
export function toModelPricing(
  entries: ModelsDevEntry[],
  current: readonly ModelPricing[] = [],
): ModelPricing[] {
  const currentById = new Map(
    current.map((row) => [row.modelId.toLowerCase(), row]),
  );
  const byModelId = new Map<string, ModelPricing>();
  for (const entry of entries) {
    if (byModelId.has(entry.normalizedId)) continue;
    const existing = currentById.get(entry.normalizedId.toLowerCase());
    byModelId.set(entry.normalizedId, {
      modelId: entry.normalizedId,
      displayName: entry.modelName,
      inputCostPerMillion: formatPrice(entry.input),
      outputCostPerMillion: formatPrice(entry.output),
      cacheReadCostPerMillion:
        entry.cacheRead === null
          ? (existing?.cacheReadCostPerMillion ?? "0")
          : formatPrice(entry.cacheRead),
      cacheCreationCostPerMillion:
        entry.cacheWrite === null
          ? (existing?.cacheCreationCostPerMillion ?? "0")
          : formatPrice(entry.cacheWrite),
    });
  }
  return Array.from(byModelId.values());
}
