export type CredentialStatus =
  | "valid"
  | "expired"
  // 访问令牌过期、刷新令牌还在：客户端下次运行时自己会换新的
  | "refresh_pending"
  | "not_found"
  | "parse_error";

export interface QuotaTier {
  name: string;
  utilization: number; // 0-100
  resetsAt: string | null;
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
  /** 没查到的原因类别，由后端取数处给出；成功时缺省 */
  failureKind?: QuotaFailureKind | null;
}

/**
 * 一次查询为什么没拿到额度（同后端 `QuotaFailureKind`）。只有 `transient`（网络错误、
 * 超时、上游 5xx / 429）才继续展示上一次成功的结果，其余立即透出。
 */
export const QUOTA_FAILURE_KINDS = [
  "loginExpired",
  "tokenRefreshPending",
  "noCredentials",
  "configError",
  "transient",
  "unavailable",
] as const;

export type QuotaFailureKind = (typeof QUOTA_FAILURE_KINDS)[number];

/** Claude 账号的套餐：Claude Code 记在凭据里（`subscriptionType` / `rateLimitTier`） */
export interface ClaudeAccountPlan {
  subscriptionType: string | null;
  rateLimitTier: string | null;
}
