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
  /** Codex 加价档位：`fast` / `ultrafast_x3` / `ultrafast_x6` / `long_context`，逗号分隔；没有加价时为空 */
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
}

export interface SessionSyncResult {
  imported: number;
  skipped: number;
  filesScanned: number;
  suspectedDuplicates: number;
  deferredFiles: number;
  errors: string[];
}

/** 用量设置里「Grok Build Desktop 用量」一行的状态 */
export interface GrokDesktopUsageStatus {
  /** 本机有桌面端，且 Grok Build 和用量统计都没有停用；为 false 时整行不显示 */
  available: boolean;
  enabled: boolean;
  /** ~/.cursor/hooks.json 读不懂，装不上 */
  blocked: boolean;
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

export interface RuntimeTrendStats {
  appType: string;
  requestCount: number;
  totalCost: string;
  totalInputTokens: number;
  totalOutputTokens: number;
  totalCacheCreationTokens: number;
  totalCacheReadTokens: number;
}

/** 用量按一天中的小时分布（本机时区） */
export interface UsageHourDistribution {
  /** 查询范围内最早有小时数据的日期 `YYYY-MM-DD`；没有时为 null */
  from: string | null;
  /** 固定 24 项，按小时升序；tokens 为四项 Token 之和 */
  hours: { hour: number; tokens: number; requests: number }[];
  /** 每天 0–5 点（不含 5 点）的 Token，只列大于 0 的日子，按日期升序 */
  nights: { date: string; tokens: number }[];
}

export type AgentActivityKind =
  | "command"
  | "git_commit"
  | "build_test"
  | "mcp"
  | "skill"
  | "subagent";

/** Claude Code 与 Codex 会话里的命令、提交、测试、MCP、Skill、子代理次数 */
export interface AgentActivitySummary {
  /** 查询范围内最早有记录的日期 `YYYY-MM-DD`；没有时为 null */
  from: string | null;
  /** 结果未知的只计入 total */
  totals: {
    kind: AgentActivityKind;
    total: number;
    succeeded: number;
    failed: number;
  }[];
  mcpServers: number;
  mcpTotal: number;
  skills: number;
  skillsUsedOnceOrTwice: number;
  /** 扫描还在进行，上面的次数不完整 */
  scanning: boolean;
}

export interface ModelTrendStats {
  model: string;
  requestCount: number;
  totalCost: number;
  totalTokens: number;
}

export interface DailyStats extends Omit<RuntimeTrendStats, "appType"> {
  date: string;
  runtimeStats?: RuntimeTrendStats[];
  modelStats?: ModelTrendStats[];
  totalTokens: number;
}

export interface ProviderStats {
  providerId: string;
  appType: string;
  providerName: string;
  requestCount: number;
  /** 真实消耗 Tokens（新增输入 + 输出 + 缓存写入 + 缓存命中），与指标卡同口径 */
  totalTokens: number;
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
  /** 估算速度分母，毫秒：同一批请求的估算耗时之和；Claude Code / Codex 有推得出首字的请求时，分子分母都只算这些请求、耗时减首字 */
  estSpeedDurationMs?: number;
  /** 首字时间中位数（毫秒）：经路由服务、成功的流式明细请求；没有时为 null */
  firstTokenMedianMs?: number | null;
  /** 估算首字中位数（毫秒）：会话日志导入、按时间戳推出了首字的请求；没有精确值时才显示，带 ≈ */
  estFirstTokenMedianMs?: number | null;
}

export const CODEX_SPEED_TIERS = ["standard", "fast", "ultrafast"] as const;
export type CodexSpeedTier = (typeof CODEX_SPEED_TIERS)[number];

export interface OutputSpeedTotals {
  speedOutputTokens?: number;
  speedGenerationMs?: number;
  estSpeedOutputTokens?: number;
  estSpeedDurationMs?: number;
}

export interface ModelStats extends OutputSpeedTotals {
  model: string;
  requestCount: number;
  /** 真实消耗 Tokens（新增输入 + 输出 + 缓存写入 + 缓存命中），与指标卡同口径 */
  totalTokens: number;
  totalCost: string;
  avgCostPerRequest: string;
  successRate: number;
  /** 缓存命中 Tokens：命中率的分子 */
  cacheReadTokens: number;
  /** 可缓存输入（新增输入 + 缓存写入 + 缓存命中）：命中率的分母，与指标卡同口径 */
  cacheableInputTokens: number;
  /** 同一模型的 Codex 分档速度，只有符合测速条件的档位才有值。 */
  codexSpeeds?: Partial<Record<CodexSpeedTier, OutputSpeedTotals>>;
  /** 首字时间中位数，口径同 ProviderStats 的那两个字段 */
  firstTokenMedianMs?: number | null;
  estFirstTokenMedianMs?: number | null;
}

export interface LogFilters {
  appType?: string;
  providerName?: string;
  model?: string;
  statusCode?: number;
  startDate?: number;
  endDate?: number;
}

export type UsageExportFormat = "xlsx" | "csv";

export type UsageExportScope = "filtered" | "all";

export interface UsageExportResult {
  filePath: string;
  format: UsageExportFormat;
  /** 实际写入文件的请求日志条数（不受页面分页限制） */
  recordCount: number;
}

/**
 * Dashboard 顶栏的全局筛选维度，作用于 Hero / 趋势图 / 三个统计 Tab。
 *
 * - `providerName` 按展示名精确匹配（与 Provider 统计列表同口径，含
 *   "Claude (Session)" 等会话占位名）；
 * - `model` 按「有效计价模型」匹配（pricing_model 优先、回落 model，
 *   与模型统计的分组口径一致）。
 */
export interface UsageScopeFilters {
  appType?: string;
  providerName?: string;
  model?: string;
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
 * `opencode`, `pi`, `mcode`, `kimi`, `dsh`, `omp`, `copilot`, `workbuddy`,
 * `codebuddy`, `zcode` and `qoder` have no proxy handler; their usage reaches
 * this dashboard through session importers. `openclaw` / `hermes` appear only
 * as managed apps elsewhere.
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
  | "qoder"
  | "stepcode";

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
  "stepcode",
];

const NO_CACHE_WRITE_APP_TYPES: ReadonlySet<string> = new Set([
  "gemini",
  "grokbuild",
]);

/** Session import stores 0 cache writes for these apps, so a 0 in the log means "not reported". */
export function omitsCacheWrites(appType: string): boolean {
  return NO_CACHE_WRITE_APP_TYPES.has(appType);
}

// These apps can mix providers that report cache writes inconsistently.
// The dashboard groups sessions by app, so coverage is partial.
const PARTIAL_CACHE_WRITE_APP_TYPES: ReadonlySet<string> = new Set([
  "pi",
  "omp",
  "stepcode",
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

/** agy 的 Gemini 流可能在收到用量前中断。会话补齐计数前不把占位值显示成免费。 */
export function isAgyUsagePending(log: RequestLog): boolean {
  return (
    log.appType === "agy" &&
    log.isStreaming &&
    log.requestId.startsWith("agy:") &&
    !hasUsageTokens(log)
  );
}

/**
 * 请求按哪一档计价。Codex 的两种加价：速度档把整笔费用乘上 `rate`（Fast ×2，
 * Ultrafast ×3 / ×6，看型号和日期；已并进 costMultiplier），长上下文改的是单价（输入、缓存 ×2，输出 ×1.5），不进倍率。DeepSeek 的峰谷改的也是单价，
 * 高峰是空闲的 2 倍；`period` 没有值 = 不分时段。
 */
export function pricingTiers(log: Pick<RequestLog, "pricingTier">) {
  const tiers = (log.pricingTier ?? "").split(",");
  const ultrafast = tiers.find((tier) => tier.startsWith("ultrafast_x"));
  return {
    speed: ultrafast
      ? {
          kind: "ultrafast" as const,
          rate: Number(ultrafast.slice("ultrafast_x".length)),
        }
      : tiers.includes("fast")
        ? { kind: "fast" as const, rate: 2 }
        : undefined,
    longContext: tiers.includes("long_context"),
    period: tiers.includes("peak")
      ? ("peak" as const)
      : tiers.includes("off_peak")
        ? ("offPeak" as const)
        : undefined,
  };
}

/** 去掉速度档加价之后剩下的供应商计费倍率 */
export function providerMultiplier(
  multiplier: number | null,
  speedRate = 1,
): number | null {
  // 2.4 / 3 这类除法有浮点尾差，收掉再显示
  return multiplier != null
    ? Number((multiplier / speedRate).toPrecision(12))
    : multiplier;
}

const PLACEHOLDER_PRICING_MODELS: ReadonlySet<string> = new Set([
  "unknown",
  "null",
  "none",
]);

function isPlaceholderPricingModel(modelId?: string | null): boolean {
  if (!modelId) return true;
  const normalized = modelId.trim().toLowerCase();
  return !normalized || PLACEHOLDER_PRICING_MODELS.has(normalized);
}

/**
 * 解析未定价记录实际用于计价的模型 ID（与后端 `get_log_model_pricing_cached` 保持一致）：
 * 1. 非占位符 `pricingModel` 优先（路由接管 + 按请求计价模式）
 * 2. 否则非占位符 `model`
 * 3. 仅当 `model` 是占位符时才回退到非占位符 `requestModel`
 */
export function resolveUnpricedModelId(
  log: Pick<RequestLog, "model" | "requestModel" | "pricingModel">,
): string | null {
  if (!isPlaceholderPricingModel(log.pricingModel)) {
    return log.pricingModel!.trim();
  }
  if (!isPlaceholderPricingModel(log.model)) {
    return log.model.trim();
  }
  if (!isPlaceholderPricingModel(log.requestModel)) {
    return log.requestModel!.trim();
  }
  return null;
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
