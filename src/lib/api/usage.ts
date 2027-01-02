import { invoke } from "@tauri-apps/api/core";
import type {
  AgentActivitySummary,
  UsageSummary,
  UsageHourDistribution,
  UsageSummaryByApp,
  DailyStats,
  GrokDesktopUsageStatus,
  ProviderStats,
  ModelStats,
  RequestLog,
  LogFilters,
  ModelPricing,
  ModelCatalogSource,
  ModelsDevSyncConfig,
  ModelsDevSyncState,
  PaginatedLogs,
  SessionSyncResult,
  UsageExportFormat,
  UsageExportResult,
  UsageExportScope,
} from "@/types/usage";
import type { FetchedExchangeRates, UsageResult } from "@/types";
import type { AppId } from "./types";
import type { TemplateType } from "@/config/constants";

export interface UsageApiInfo {
  baseUrl: string;
  token: string;
  snapshotUrl: string;
  logsUrl: string;
}

export const usageApi = {
  // Provider usage script methods
  query: async (providerId: string, appId: AppId): Promise<UsageResult> => {
    return invoke("queryProviderUsage", { providerId, app: appId });
  },

  /** 本机用量拉取接口的连接信息（给 vibe-usage 等外部工具配置用）。 */
  getUsageApiInfo: async (): Promise<UsageApiInfo> => {
    return invoke("get_usage_api_info");
  },

  testScript: async (
    providerId: string,
    appId: AppId,
    scriptCode: string,
    timeout?: number,
    apiKey?: string,
    baseUrl?: string,
    accessToken?: string,
    userId?: string,
    templateType?: TemplateType,
  ): Promise<UsageResult> => {
    return invoke("testUsageScript", {
      providerId,
      app: appId,
      scriptCode,
      timeout,
      apiKey,
      baseUrl,
      accessToken,
      userId,
      templateType,
    });
  },

  // Proxy usage statistics methods
  getUsageSummary: async (
    startDate?: number,
    endDate?: number,
    appType?: string,
    providerName?: string,
    model?: string,
  ): Promise<UsageSummary> => {
    return invoke("get_usage_summary", {
      startDate,
      endDate,
      appType,
      providerName,
      model,
    });
  },

  getSessionUsageSummary: async (
    appType: string,
    sessionId: string,
  ): Promise<UsageSummary> => {
    return invoke("get_session_usage_summary", { appType, sessionId });
  },

  getUsageSummaryByApp: async (
    startDate?: number,
    endDate?: number,
    providerName?: string,
    model?: string,
  ): Promise<UsageSummaryByApp[]> => {
    return invoke("get_usage_summary_by_app", {
      startDate,
      endDate,
      providerName,
      model,
    });
  },

  getUsageTrends: async (
    startDate?: number,
    endDate?: number,
    appType?: string,
    providerName?: string,
    model?: string,
    includeModels?: boolean,
  ): Promise<DailyStats[]> => {
    return invoke("get_usage_trends", {
      startDate,
      endDate,
      appType,
      providerName,
      model,
      includeModels,
    });
  },

  /** 最早有用量记录的本地日期 `YYYY-MM-DD`，没有记录时为 null */
  getUsageFirstDate: async (
    appType?: string,
    providerName?: string,
    model?: string,
  ): Promise<string | null> => {
    return invoke("get_usage_first_date", {
      appType,
      providerName,
      model,
    });
  },

  /** 用量按小时（本机时区）的分布；没有小时数据时 `from` 为 null，24 项全为 0 */
  getUsageHourDistribution: async (
    startDate?: number,
    endDate?: number,
  ): Promise<UsageHourDistribution> => {
    return invoke("get_usage_hour_distribution", { startDate, endDate });
  },

  /** 会话里的命令、提交、测试、MCP、Skill、子代理汇总；没有记录时 `from` 为 null */
  getAgentActivitySummary: async (
    startDate?: number,
    endDate?: number,
  ): Promise<AgentActivitySummary> => {
    return invoke("get_agent_activity_summary", { startDate, endDate });
  },

  getProviderStats: async (
    startDate?: number,
    endDate?: number,
    appType?: string,
    providerName?: string,
    model?: string,
  ): Promise<ProviderStats[]> => {
    return invoke("get_provider_stats", {
      startDate,
      endDate,
      appType,
      providerName,
      model,
    });
  },

  getModelStats: async (
    startDate?: number,
    endDate?: number,
    appType?: string,
    providerName?: string,
    model?: string,
  ): Promise<ModelStats[]> => {
    return invoke("get_model_stats", {
      startDate,
      endDate,
      appType,
      providerName,
      model,
    });
  },

  getRequestLogs: async (
    filters: LogFilters,
    page: number = 0,
    pageSize: number = 20,
  ): Promise<PaginatedLogs> => {
    return invoke("get_request_logs", {
      filters,
      page,
      pageSize,
    });
  },

  getRequestDetail: async (requestId: string): Promise<RequestLog | null> => {
    return invoke("get_request_detail", { requestId });
  },

  /**
   * 弹出原生保存对话框并导出用量数据；用户取消保存时返回 null。
   * `filters` 仅在 `scope === "filtered"` 时传入，后端按当前筛选条件导出全部匹配记录。
   */
  exportUsageData: async (
    format: UsageExportFormat,
    scope: UsageExportScope,
    filters?: LogFilters,
  ): Promise<UsageExportResult | null> => {
    return invoke("export_usage_data", { format, scope, filters });
  },

  /** 弹出原生保存对话框并保存年度报告 PNG 海报；用户取消保存时返回 null。 */
  saveUsagePoster: async (
    defaultName: string,
    pngBase64: string,
  ): Promise<string | null> => {
    return invoke("save_usage_poster", { defaultName, pngBase64 });
  },

  getModelPricing: async (): Promise<ModelPricing[]> => {
    return invoke("get_model_pricing");
  },

  updateModelPricing: async (
    modelId: string,
    displayName: string,
    inputCost: string,
    outputCost: string,
    cacheReadCost: string,
    cacheCreationCost: string,
  ): Promise<void> => {
    return invoke("update_model_pricing", {
      modelId,
      displayName,
      inputCost,
      outputCost,
      cacheReadCost,
      cacheCreationCost,
    });
  },

  getModelsDevSyncConfig: async (): Promise<ModelsDevSyncState> => {
    return invoke("get_models_dev_sync_config");
  },

  saveModelsDevSyncConfig: async (
    config: ModelsDevSyncConfig,
  ): Promise<void> => {
    return invoke("save_models_dev_sync_config", { config });
  },

  // A null result means the selected catalog changed or automatic sync was disabled.
  recordModelsDevSyncResult: async (
    expectedSource: ModelCatalogSource,
    force: boolean,
    result:
      | { status: "success"; syncedAt: number; entries: ModelPricing[] }
      | { status: "failure"; error: string },
  ): Promise<number | null> => {
    return invoke("record_models_dev_sync_result", {
      expectedSource,
      force,
      result,
    });
  },

  deleteModelPricing: async (modelId: string): Promise<void> => {
    return invoke("delete_model_pricing", { modelId });
  },

  // Session usage sync
  syncSessionUsage: async (): Promise<SessionSyncResult> => {
    return invoke("sync_session_usage");
  },

  /** 会话日志扫描（后台定时或手动同步）最近一次完成的时间（毫秒）；本次启动后还没扫过时为 null */
  getSessionUsageLastSync: async (): Promise<number | null> => {
    return invoke("get_session_usage_last_sync");
  },

  getGrokDesktopUsageStatus: async (): Promise<GrokDesktopUsageStatus> => {
    return invoke("get_grok_desktop_usage_status");
  },

  /** 往 ~/.cursor/hooks.json 加 / 去掉记录 token 的 hook，成功后才记下开关 */
  setGrokDesktopUsageEnabled: async (enabled: boolean): Promise<void> => {
    return invoke("set_grok_desktop_usage_enabled", { enabled });
  },

  rebuildCodexUsage: async (): Promise<SessionSyncResult> => {
    return invoke("rebuild_codex_usage");
  },

  /** 取 USD 对各显示币种的汇率：主源 open.er-api.com，失败退 floatrates.com */
  fetchExchangeRates: async (): Promise<FetchedExchangeRates> => {
    return invoke("fetch_exchange_rates");
  },
};
