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

export interface ModelStats {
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
  providerName?: string;
  model?: string;
  statusCode?: number;
  startDate?: number;
  endDate?: number;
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

// Sessions for `pi`, `omp`, `mcode`, `kimi`, `workbuddy` and `codebuddy` can
// mix providers/APIs with inconsistent cache-write reporting, while the
// dashboard aggregates only by app type. Treat cache-write coverage as partial.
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

/** 年度报告：一年里四类 token 的合计。输入已按缓存语义归一（不含缓存读 / 写）。 */
export interface YearTotals {
  requests: number;
  success: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheCreationTokens: number;
  /** input + output + cacheRead + cacheCreation */
  totalTokens: number;
  costUsd: number;
}

export interface YearDay {
  /** YYYY-MM-DD */
  date: string;
  requests: number;
  totalTokens: number;
  costUsd: number;
}

export interface YearMonth {
  /** 1–12 */
  month: number;
  requests: number;
  totalTokens: number;
  costUsd: number;
}

export interface YearModel {
  model: string;
  requests: number;
  totalTokens: number;
  costUsd: number;
  /** 占全年 token 的比例，0–1 */
  share: number;
}

export interface YearHarness {
  appType: string;
  requests: number;
  totalTokens: number;
  costUsd: number;
  share: number;
}

/** 一周里最忙的一天，weekday 1=周一 … 7=周日 */
export interface YearWeekday {
  weekday: number;
  totalTokens: number;
}

/** 一天里最忙的小时，hour 0–23 */
export interface YearHour {
  hour: number;
  totalTokens: number;
}

/** 年度报告的全部内容 */
export interface YearInReview {
  year: number;
  totals: YearTotals;
  daily: YearDay[];
  monthly: YearMonth[];
  peakDay: YearDay | null;
  peakMonth: YearMonth | null;
  activeDays: number;
  longestStreak: number;
  longestStreakStart: string | null;
  longestStreakEnd: string | null;
  /** 最近一次连续使用的天数（以最后一个活跃日为终点） */
  currentStreak: number;
  /** 可识别的模型 Top 5（不含 unknown） */
  topModels: YearModel[];
  /** 模型名为 unknown 的用量，单独列 */
  unknownModel: YearModel;
  /** 可识别的模型数量（不含 unknown） */
  modelCount: number;
  harnesses: YearHarness[];
  harnessCount: number;
  busiestWeekday: YearWeekday | null;
  busiestHour: YearHour | null;
  /** 一周七天各自的用量（weekday 1=周一 … 7=周日），给面板画小柱状图 */
  weekdays: YearWeekday[];
  /** 一天 24 个小时各自的用量，同上 */
  hours: YearHour[];
  /** 24 个小时都有 token 消耗的天数 */
  fullDayCount: number;
  fullDays: string[];
  /** 覆盖小时最多的一天 */
  maxHoursInDay: number;
  maxHoursDay: string | null;
  /** 同一天内最长的一段连续在线小时数 */
  longestHourRun: number;
  longestHourRunDay: string | null;
  /** 覆盖 ≥ 20 个小时的天数 */
  wideDayCount: number;
  /** 小时数据覆盖的起止（YYYY-MM-DDTHH） */
  hourlyFrom: string | null;
  hourlyTo: string | null;
  firstDay: string | null;
  lastDay: string | null;
  previousYear: YearTotals | null;
}
