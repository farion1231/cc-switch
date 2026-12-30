import { invoke } from "@tauri-apps/api/core";
import type { SubscriptionQuota } from "@/types/subscription";

export interface OpencodeOAuthAccount {
  id: string;
  email: string | null;
  orgId: string | null;
  orgName: string | null;
  label: string;
  server: string;
  authenticated: boolean;
  expiresAt: number | null;
  authenticatedAt: number | null;
  error: string | null;
}

export interface OpencodeOAuthStatus {
  accounts: OpencodeOAuthAccount[];
  currentAccountId: string | null;
  activeIsApiKey: boolean;
  v2Required?: boolean;
}

export interface OpencodeLoginStart {
  flowId: string;
  userCode: string;
  verificationUri: string;
  expiresIn: number;
  interval: number;
}

export interface OpencodeLoginPoll {
  authenticated: boolean;
  interval: number;
  ended: "missing" | "expired" | "denied" | "cancelled" | null;
  accountId: string | null;
}

export const opencodeOAuthApi = {
  status: () => invoke<OpencodeOAuthStatus>("opencode_oauth_status"),
  start: (accountId?: string) =>
    invoke<OpencodeLoginStart>("opencode_oauth_start", {
      accountId: accountId ?? null,
    }),
  poll: (flowId: string) =>
    invoke<OpencodeLoginPoll>("opencode_oauth_poll", { flowId }),
  cancel: (flowId: string) =>
    invoke<boolean>("opencode_oauth_cancel", { flowId }),
  useAccount: (accountId: string) =>
    invoke<OpencodeOAuthStatus>("opencode_oauth_use_account", { accountId }),
  remove: (accountId: string) =>
    invoke<OpencodeOAuthStatus>("opencode_oauth_remove", { accountId }),
  quota: (accountId: string) =>
    invoke<SubscriptionQuota>("opencode_oauth_quota", { accountId }),
};
