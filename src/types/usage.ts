// 使用统计相关类型定义

export interface RequestLog {
  requestId: string;
  providerId: string;
  providerName?: string;
  appType: string;
  model: string;
  requestModel?: string;
  /** 请求或会话日志记录的思考强度；未提供时不推断默认档位。 */
  reasoningEffort?: string | null;
  /** Codex 加价档位：`fast` / `long_context`，逗号分隔；没有加价时为空 */
  pricingTier?: string | null;
  /** 写入时实际用于计价的模型名；路由接管 + request 计价模式下可能与 model 不同 */
  pricingModel?: string;
  costMultiplier: string;
  inputTokens: number;
  freshInputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheCreationTokens: number;
  inputCostUsd: string;
  outputCostUsd: string;
  cacheReadCostUsd: string;
  cacheCreationCostUsd: string;
  totalCostUsd: string;
  isStreaming: boolean;
  latencyMs: number;
  /** 路由服务记的是精确首字；会话日志导入的是按时间戳推出来的估算值（看 dataSource） */
  firstTokenMs?: number;
  durationMs?: number;
  statusCode: number;
  errorMessage?: string;
  createdAt: number;
  dataSource?: string;
  projectKey?: string;
  projectName?: string;
  projectPath?: string;
  attributionSource?: string;
  attributionConfidence?: string;
  attributionReason?: string;
  providerNameSnapshot?: string;
}

export interface SessionSyncResult {
  imported: number;
  skipped: number;
  filesScanned: number;
  suspectedDuplicates: number;
  deferredFiles: number;
  errors: string[];
}

export interface PaginatedLogs {
  data: RequestLog[];
  total: number;
  page: number;
  pageSize: number;
}

export interface ModelPricing {
  modelId: string;
  displayName: string;
  inputCostPerMillion: string;
  outputCostPerMillion: string;
  cacheReadCostPerMillion: string;
  cacheCreationCostPerMillion: string;
}

export type ModelCatalogSource = "models.dev" | "modelinfo.dev";

export const DEFAULT_MODEL_CATALOG_SOURCE: ModelCatalogSource = "models.dev";

export const MODEL_CATALOG_SOURCES: readonly ModelCatalogSource[] = [
  "models.dev",
  "modelinfo.dev",
];

export function normalizeModelCatalogSource(
  source?: string | null,
): ModelCatalogSource {
  return source === "modelinfo.dev" ? "modelinfo.dev" : "models.dev";
}

export interface ModelsDevSyncConfig {
  source?: ModelCatalogSource;
  autoSyncEnabled: boolean;
  includeCommonModels: boolean;
  selectedModelKeys: string[];
  excludedCommonModelKeys: string[];
  lastSyncAt: number | null;
  lastSyncError: string | null;
}

export interface ModelsDevSyncState {
  config: ModelsDevSyncConfig;
  configPath: string;
}

export interface UsageSummary {
  totalRequests: number;
  totalCost: string;
  totalInputTokens: number;
  totalOutputTokens: number;
  totalCacheCreationTokens: number;
  totalCacheReadTokens: number;
  successRate: number;
  /** input + output + cache_creation + cache_read, all cache-normalized */
  realTotalTokens: number;
  /** cache_read / (input + cache_creation + cache_read), range 0–1 */
  cacheHitRate: number;
}

export interface UsageSummaryByApp {
  appType: string;
  summary: UsageSummary;
}

export interface DailyStats {
  date: string;
  requestCount: number;
  totalCost: string;
  totalTokens: number;
  totalInputTokens: number;
  totalOutputTokens: number;
  totalCacheCreationTokens: number;
  totalCacheReadTokens: number;
}

export interface ProviderStats {
  providerId: string;
  appType: string;
  providerName: string;
  requestCount: number;
  /** 真实消耗 Tokens（新增输入 + 输出 + 缓存写入 + 缓存命中），与指标卡同口径 */
  totalTokens: number;
  /** 新增输入（已按客户端输入语义归一化，不含缓存） */
  freshInputTokens?: number;
  cacheCreationTokens?: number;
  /** 可缓存输入 = 新增输入 + 缓存写入 + 缓存命中 */
  /** cache_read / cacheable_input，0–1；分母为 0 时 UI 显示 — */
  cacheHitRate?: number;
  totalCost: string;
  successRate: number;
  avgLatencyMs: number;
  /** 缓存命中 Tokens：命中率的分子 */
  cacheReadTokens: number;
  /** 可缓存输入（新增输入 + 缓存写入 + 缓存命中）：命中率的分母，与指标卡同口径 */
  cacheableInputTokens: number;
  /** 速度分子：有首字、输出 ≥ 100 token 的明细请求的输出之和（日汇总不计） */
  speedOutputTokens?: number;
  /** 速度分母：同一批请求的（耗时 − 首字）之和，毫秒 */
  speedGenerationMs?: number;
  /** 估算速度分子：会话日志导入、有估算耗时、输出 ≥ 200 token 的请求的输出之和 */
  estSpeedOutputTokens?: number;
  /** 估算速度分母：同一批请求的估算耗时（含首字等待）之和，毫秒 */
  estSpeedDurationMs?: number;
  /** 首字时间中位数（毫秒）：经路由服务、成功的流式明细请求；没有时为 null */
  firstTokenMedianMs?: number | null;
  /** 估算首字中位数（毫秒）：会话日志导入、按时间戳推出了首字的请求；没有精确值时才显示，带 ≈ */
  estFirstTokenMedianMs?: number | null;
}

export interface ProjectStats {
  projectKey: string;
  projectName: string;
  projectPath: string;
  requestCount: number;
  totalTokens: number;
  totalCost: string;
  freshInputTokens: number;
  cacheCreationTokens: number;
  cacheReadTokens: number;
  cacheableInputTokens: number;
  cacheHitRate: number;
  appCount: number;
  providerCount: number;
  lastActiveAt: number;
}

export interface ProjectOption {
  projectKey: string;
  projectName: string;
  projectPath: string;
  requestCount: number;
}

export interface DataQualityStats {
  totalRequests: number;
  unknownProviderRequests: number;
  unknownProjectRequests: number;
}

export interface ModelStats {
  model: string;
  requestCount: number;
  /** 真实消耗 Tokens（新增输入 + 输出 + 缓存写入 + 缓存命中），与指标卡同口径 */
  totalTokens: number;
  freshInputTokens?: number;
  cacheCreationTokens?: number;
  cacheHitRate?: number;
  totalCost: string;
  avgCostPerRequest: string;
  successRate: number;
  /** 缓存命中 Tokens：命中率的分子 */
  cacheReadTokens: number;
  /** 可缓存输入（新增输入 + 缓存写入 + 缓存命中）：命中率的分母，与指标卡同口径 */
  cacheableInputTokens: number;
  /** 速度分子分母，口径同 ProviderStats 的四个速度字段 */
  speedOutputTokens?: number;
  speedGenerationMs?: number;
  estSpeedOutputTokens?: number;
  estSpeedDurationMs?: number;
  /** 首字时间中位数，口径同 ProviderStats 的那两个字段 */
  firstTokenMedianMs?: number | null;
  estFirstTokenMedianMs?: number | null;
}

export interface LogFilters {
  appType?: string;
  /** 供应商所属客户端；providerId 只有配合 appType 才是唯一键 */
  providerAppType?: string;
  providerId?: string;
  providerName?: string;
  model?: string;
  projectKey?: string;
  projectKeys?: string[];
  statusCode?: number;
  startDate?: number;
  endDate?: number;
}

/**
 * Dashboard 顶栏的全局筛选维度，作用于指标、图表、四类明细和数据质量提示。
 *
 * - `providerName` 按展示名精确匹配（与 Provider 统计列表同口径，含
 *   "Claude (Session)" 等会话占位名）；
 * - `model` 按「有效计价模型」匹配（pricing_model 优先、回落 model，
 *   与模型统计的分组口径一致）。
 */
export interface UsageScopeFilters {
  appType?: string;
  /** 供应商所属客户端；providerId 只有配合 appType 才是唯一键 */
  providerAppType?: string;
  providerId?: string;
  providerName?: string;
  model?: string;
  /** 兼容单项目下钻；全局选择使用 projectKeys。 */
  projectKey?: string;
  /** 项目集合取并集；未传或空数组表示全部，空字符串成员表示未识别项目。 */
  projectKeys?: string[];
}

export type UsageRangePreset =
  | "today"
  | "1d"
  | "7d"
  | "14d"
  | "30d"
  | "all"
  | "custom";

export interface UsageRangeSelection {
  preset: UsageRangePreset;
  customStartDate?: number;
  customEndDate?: number;
  /** When true (custom mode only), endDate resolves to "now" instead of the
   *  fixed customEndDate snapshot, and the end-time field becomes read-only. */
  liveEndTime?: boolean;
}

/**
 * App types surfaced as dashboard filter buttons.
 *
 * `claude-desktop` is intentionally NOT listed: the Desktop gateway's proxy
 * traffic is still recorded under its own `app_type` (preserving route-takeover
 * billing audit — the request detail panel shows the real value), but the
 * dashboard folds it into `claude` for display. It is the embedded Claude Code
 * runtime running inside the Desktop shell, and Desktop *chat* usage never
 * passes through this app at all, so a separate "Claude Desktop" bucket would
 * only ever show a partial number and mislead users into reading it as the
 * Desktop's full usage. The backend collapses `claude-desktop → claude` in
 * every dashboard query (see `folded_app_type_sql`).
 * `opencode`, `pi` and `omp` have no proxy handler; their usage reaches this
 * dashboard through session importers. `openclaw` / `hermes` appear only as
 * managed apps elsewhere.
 */
export type AppType =
  | "claude"
  | "codex"
  | "gemini"
  | "grokbuild"
  | "opencode"
  | "pi"
  | "mcode"
  | "kimi"
  | "dsh"
  | "agy"
  | "omp"
  | "copilot"
  | "workbuddy"
  | "codebuddy"
  | "zcode"
  | "qoder";

export type AppTypeFilter = "all" | AppType;

export const KNOWN_APP_TYPES: ReadonlyArray<AppType> = [
  "claude",
  "codex",
  "gemini",
  "grokbuild",
  "opencode",
  "pi",
  "mcode",
  "kimi",
  "dsh",
  "agy",
  "omp",
  "copilot",
  "workbuddy",
  "codebuddy",
  "zcode",
  "qoder",
];

const NO_CACHE_WRITE_APP_TYPES: ReadonlySet<string> = new Set([
  "gemini",
  "grokbuild",
]);

/** Session import stores 0 cache writes for these apps, so a 0 in the log means "not reported". */
export function omitsCacheWrites(appType: string): boolean {
  return NO_CACHE_WRITE_APP_TYPES.has(appType);
}

// Pi and Oh My Pi sessions can mix Anthropic and OpenAI APIs, but the dashboard
// aggregates only by app type. Treat cache-write coverage as partial.
const PARTIAL_CACHE_WRITE_APP_TYPES: ReadonlySet<string> = new Set([
  "pi",
  "omp",
  "mcode",
  "kimi",
  "workbuddy",
  "codebuddy",
]);

export type CacheWriteAvailability = "ok" | "partial" | "na";

export function getCacheWriteAvailability(
  appTypes: readonly string[],
): CacheWriteAvailability {
  if (appTypes.length === 0) return "ok";
  const unavailable = appTypes.filter((appType) =>
    NO_CACHE_WRITE_APP_TYPES.has(appType),
  ).length;
  if (unavailable === appTypes.length) return "na";
  const partial = appTypes.some((appType) =>
    PARTIAL_CACHE_WRITE_APP_TYPES.has(appType),
  );
  return unavailable === 0 && !partial ? "ok" : "partial";
}

export const NON_NEGATIVE_DECIMAL_REGEX = /^\d+(?:\.\d+)?$/;

export function isNonNegativeDecimalString(value: string): boolean {
  const trimmed = value.trim();
  if (!NON_NEGATIVE_DECIMAL_REGEX.test(trimmed)) return false;
  return Number.isFinite(Number(trimmed));
}

type UsageCostLog = Pick<
  RequestLog,
  | "inputTokens"
  | "outputTokens"
  | "cacheReadTokens"
  | "cacheCreationTokens"
  | "totalCostUsd"
  | "statusCode"
> &
  Partial<Pick<RequestLog, "costMultiplier">>;

export function hasUsageTokens(log: UsageCostLog): boolean {
  return (
    log.inputTokens > 0 ||
    log.outputTokens > 0 ||
    log.cacheReadTokens > 0 ||
    log.cacheCreationTokens > 0
  );
}

/**
 * 请求按哪一档计价。Codex 的两种加价：Fast 把整笔费用 ×2（已并进 costMultiplier），
 * 长上下文改的是单价（输入、缓存 ×2，输出 ×1.5），不进倍率。DeepSeek 的峰谷改的也是单价，
 * 高峰是空闲的 2 倍；`period` 没有值 = 不分时段。
 */
export function pricingTiers(log: Pick<RequestLog, "pricingTier">) {
  const tiers = (log.pricingTier ?? "").split(",");
  return {
    fast: tiers.includes("fast"),
    longContext: tiers.includes("long_context"),
    period: tiers.includes("peak")
      ? ("peak" as const)
      : tiers.includes("off_peak")
        ? ("offPeak" as const)
        : undefined,
  };
}

/** 去掉 Fast 的 ×2 之后剩下的供应商计费倍率 */
export function providerMultiplier(
  multiplier: number | null,
  fast: boolean,
): number | null {
  return multiplier != null && fast ? multiplier / 2 : multiplier;
}

export function isUnpricedUsage(log: UsageCostLog): boolean {
  const totalCost = Number.parseFloat(log.totalCostUsd);
  const multiplier =
    log.costMultiplier == null
      ? undefined
      : Number.parseFloat(log.costMultiplier);
  return (
    log.statusCode >= 200 &&
    log.statusCode < 300 &&
    hasUsageTokens(log) &&
    Number.isFinite(totalCost) &&
    (!Number.isFinite(multiplier) || multiplier !== 0) &&
    totalCost === 0
  );
}
