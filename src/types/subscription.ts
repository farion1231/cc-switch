export type CredentialStatus =
  | "valid"
  | "expired"
  // 访问令牌过期、刷新令牌还在：客户端下次运行时自己会换新的
  | "refresh_pending"
  | "not_found"
  | "parse_error";

export type PaceWindow = "byTier" | "unknown" | { seconds: number };

export interface QuotaTier {
  name: string;
  utilization: number; // 0-100
  resetsAt: string | null;
  paceWindow?: PaceWindow;
  usedValueUsd?: number | null;
  maxValueUsd?: number | null;
  planLabel?: string | null;
}

export interface ExtraUsage {
  isEnabled: boolean;
  monthlyLimit: number | null;
  usedCredits: number | null;
  utilization: number | null;
  currency: string | null;
}

/** ChatGPT 订阅存下的限额重置：每一次的到期时间，先到期的在前，null 表示不过期 */
export interface ResetCredits {
  expiresAt: (string | null)[];
}

/**
 * Google 已停止为个人账号提供 Gemini CLI 服务：后端把这个标记写进 `credentialMessage`
 * （凭据本身没坏，重新登录也没用），界面按它显示本地化说明
 */
export const GEMINI_CLI_DISCONTINUED = "gemini_cli_discontinued";

/** 本机没有 `agy`，查不了 Antigravity 额度：后端把它写进 `not_found` 的 `credentialMessage` */
export const AGY_CLI_MISSING = "agy_cli_missing";

export interface SubscriptionQuota {
  tool: string;
  credentialStatus: CredentialStatus;
  credentialMessage: string | null;
  success: boolean;
  tiers: QuotaTier[];
  extraUsage: ExtraUsage | null;
  /** 只有 ChatGPT 订阅有；没查到时缺省 */
  resetCredits?: ResetCredits | null;
  /** ChatGPT 订阅买的 Codex Credits 余额（额度用完后才扣）；没有时缺省 */
  creditsBalance?: number | null;
  /** 套餐名（「Pro 200」「AI Pro」「SuperGrok」…），授权中心的账号额度会带；没有时缺省 */
  planName?: string | null;
  error: string | null;
  queriedAt: number | null;
}

/** Claude 账号的套餐：Claude Code 记在凭据里（`subscriptionType` / `rateLimitTier`） */
export interface ClaudeAccountPlan {
  subscriptionType: string | null;
  rateLimitTier: string | null;
  /** Claude Code 缓存的服务器套餐显示名（`.claude.json` 的 `oauthAccount.planDisplayName`，如 "Ultra"）；目前只有默认登录的套餐带它 */
  displayName?: string | null;
}

/** 绑号卡的额度，带上这个号的套餐（读不到时缺省） */
export interface ClaudeAccountQuota extends SubscriptionQuota {
  plan?: ClaudeAccountPlan | null;
}

/** Antigravity 账号额度（Enterprise Gateway 在用时附带 `gatewayInUse: true`） */
export interface AgyAccountQuota extends SubscriptionQuota {
  gatewayInUse?: boolean;
}

export type CodexWarmupStatus = "warmed" | "already_warm" | "failed";

export interface CodexWarmupAccountResult {
  accountId: string;
  email: string;
  status: CodexWarmupStatus;
  model?: string | null;
  error?: string | null;
  quota?: SubscriptionQuota | null;
}

export interface CodexWarmupBatchResult {
  total: number;
  warmed: number;
  skipped: number;
  failed: number;
  results: CodexWarmupAccountResult[];
}
