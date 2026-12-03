import { resolveManagedAccountId } from "@/lib/authBinding";
import { WORKBUDDY_ACCOUNT_AUTH_PROVIDER } from "@/config/workbuddyOfficialMeta";
import {
  workbuddyAppName,
  workbuddyDataDirDisplay,
  type WorkBuddyEdition,
} from "@/config/workbuddy";
import type { Provider } from "@/types";

export { workbuddyAppName, workbuddyDataDirDisplay };

/** 和授权中心的 WorkBuddy 分组共用缓存（带版本后缀时按设置里选的版本隔离） */
export const WORKBUDDY_STATUS_KEY = [
  "managed-auth-status",
  WORKBUDDY_ACCOUNT_AUTH_PROVIDER,
] as const;
export const WORKBUDDY_LIVE_KEY = ["workbuddy-account-live"] as const;

export const workbuddyStatusKey = (edition?: WorkBuddyEdition) =>
  edition
    ? ([...WORKBUDDY_STATUS_KEY, edition] as const)
    : WORKBUDDY_STATUS_KEY;

export const workbuddyLiveKey = (edition?: WorkBuddyEdition) =>
  edition ? ([...WORKBUDDY_LIVE_KEY, edition] as const) : WORKBUDDY_LIVE_KEY;

/** WorkBuddy 官方登录卡：只绑定授权中心的一个账号，不写进 models.json。 */
export function isWorkBuddyOfficial(provider: Provider): boolean {
  return provider.category === "official";
}

/** 官方卡绑定的 WorkBuddy 账号 id；没绑时为 null。 */
export function boundWorkBuddyAccountId(provider: Provider): string | null {
  return (
    resolveManagedAccountId(
      provider.meta,
      WORKBUDDY_ACCOUNT_AUTH_PROVIDER,
    )?.trim() || null
  );
}

/** 从授权中心账号的 `github_domain` 解析版本（`workbuddy-ai` 为国际版，其余国内版）。 */
export function workbuddyAccountEdition(account: {
  github_domain?: string | null;
}): WorkBuddyEdition {
  return account.github_domain === "workbuddy-ai" ? "global" : "cn";
}

/** 从 WorkBuddy 账号 ID 解析所属版本（`ai:` 前缀为国际版，其余国内版）。 */
export function workbuddyAccountIdEdition(accountId: string): WorkBuddyEdition {
  return accountId.startsWith("ai:") ? "global" : "cn";
}

/** 供应商列表上官方卡要的状态：当前选中版本的已收录账号、当前登录、是否在运行。 */
export interface WorkBuddyOfficialState {
  edition?: WorkBuddyEdition;
  /** 已收录账号的 id；还没读到时为 null */
  accountIds: ReadonlySet<string> | null;
  /** 当前选中版本正在登录的账号 id */
  currentAccountId: string | null;
  running: boolean;
  switching: boolean;
}
