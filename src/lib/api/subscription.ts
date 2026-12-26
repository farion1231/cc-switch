import type { AppId } from "./types";
import { invoke } from "@tauri-apps/api/core";
import type {
  AgyAccountQuota,
  ClaudeAccountPlan,
  ClaudeAccountQuota,
  SubscriptionQuota,
} from "@/types/subscription";

export const subscriptionApi = {
  getQuota: (
    tool: string,
    options?: { force?: boolean; maxAgeSecs?: number },
  ): Promise<SubscriptionQuota> =>
    invoke("get_subscription_quota", { tool, ...options }),
  getCodexOauthQuota: (accountId: string | null): Promise<SubscriptionQuota> =>
    invoke("get_codex_oauth_quota", { accountId }),
  getXaiOauthQuota: (accountId: string | null): Promise<SubscriptionQuota> =>
    invoke("get_xai_oauth_quota", { accountId }),
  /** 绑了账号的 Claude 官方卡：按那个账号自己的登录查，带上它的套餐 */
  getClaudeAccountQuota: (accountId: string): Promise<ClaudeAccountQuota> =>
    invoke("get_claude_account_quota", { accountId }),
  /** Claude Code 默认登录的套餐（没绑账号的官方卡显示） */
  getClaudeDefaultPlan: (): Promise<ClaudeAccountPlan | null> =>
    invoke("get_claude_default_plan"),
  getAgyAccountQuota: (
    accountId: string,
    force = false,
    maxAgeSecs?: number,
  ): Promise<AgyAccountQuota> =>
    invoke("agy_account_quota", {
      accountId,
      ...(force ? { force } : {}),
      ...(maxAgeSecs !== undefined ? { maxAgeSecs } : {}),
    }),
  /** 只读本地保存的 Antigravity 额度快照，不读钥匙串、不启动 `agy`。 */
  getAgyAccountLastQuota: (
    accountId: string,
  ): Promise<SubscriptionQuota | null> =>
    invoke("agy_account_last_quota", { accountId }),
  qwenPlanLogin: (
    app: AppId,
    providerId: string,
    flowId: string,
  ): Promise<void> => invoke("qwen_plan_login", { app, providerId, flowId }),
  qwenPlanDisconnect: (
    app: AppId,
    providerId: string,
    flowId?: string,
  ): Promise<void> =>
    invoke("qwen_plan_disconnect", { app, providerId, flowId }),
  qwenPlanConnected: (app: AppId, providerId: string): Promise<boolean> =>
    invoke("qwen_plan_connected", { app, providerId }),
  qwenPlanUsage: (
    app: AppId,
    providerId: string,
  ): Promise<import("@/types").UsageResult> =>
    invoke("qwen_plan_usage", { app, providerId }),
  getCodingPlanQuota: (
    baseUrl: string,
    apiKey: string,
    // 火山方舟用账号 AK/SK 签名查询用量；其他供应商不传。
    accessKeyId?: string,
    secretAccessKey?: string,
    // 智谱团队版（zhipu_team）靠显式标识路由（base_url 与个人版相同无法区分）。
    codingPlanProvider?: string,
    teamOrganizationId?: string,
    teamProjectId?: string,
  ): Promise<SubscriptionQuota> =>
    invoke("get_coding_plan_quota", {
      baseUrl,
      apiKey,
      accessKeyId,
      secretAccessKey,
      codingPlanProvider,
      teamOrganizationId,
      teamProjectId,
    }),
  getBalance: (
    baseUrl: string,
    apiKey: string,
  ): Promise<import("@/types").UsageResult> =>
    invoke("get_balance", { baseUrl, apiKey }),
};
