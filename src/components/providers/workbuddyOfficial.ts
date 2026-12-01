import { resolveManagedAccountId } from "@/lib/authBinding";
import { WORKBUDDY_ACCOUNT_AUTH_PROVIDER } from "@/config/workbuddyOfficialMeta";
import type { WorkBuddyEdition, WorkBuddyLiveState } from "@/lib/api/auth";
import type { Provider } from "@/types";

/** 和授权中心的 WorkBuddy 分组共用缓存 */
export const WORKBUDDY_STATUS_KEY = [
  "managed-auth-status",
  WORKBUDDY_ACCOUNT_AUTH_PROVIDER,
];
export const WORKBUDDY_LIVE_KEY = ["workbuddy-account-live"];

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
  return account.github_domain === "workbuddy-ai" ? "ai" : "cn";
}

export function workbuddyAppName(edition: WorkBuddyEdition): string {
  return edition === "ai" ? "WorkBuddy AI" : "WorkBuddy";
}

export function isWorkBuddyEditionRunning(
  live: WorkBuddyLiveState | null | undefined,
  edition: WorkBuddyEdition,
): boolean {
  const entry = live?.editions?.find((item) => item.edition === edition);
  if (entry) return entry.running;
  return live?.running ?? false;
}

export function workbuddyInstalledEditions(
  live: WorkBuddyLiveState | null | undefined,
): WorkBuddyEdition[] {
  return (live?.editions ?? [])
    .filter((item) => item.installed)
    .map((item) => item.edition);
}

/** 未收录登录按版本列出，让「收录」操作始终对应提示中的客户端。 */
export function workbuddyUncollectedLogins(
  live: WorkBuddyLiveState | null | undefined,
): { edition: WorkBuddyEdition; login: string }[] {
  if (live?.editions) {
    return live.editions
      .filter((item) => item.signedIn && item.recognized && !item.imported)
      .map((item) => ({
        edition: item.edition,
        login: item.uncollectedLogin ?? workbuddyAppName(item.edition),
      }));
  }
  if (!live?.signedIn || !live.recognized || live.imported) return [];
  const edition = live.primaryEdition ?? "cn";
  return [
    { edition, login: live.uncollectedLogin ?? workbuddyAppName(edition) },
  ];
}

export function workbuddyRunningAppNames(
  live: WorkBuddyLiveState | null | undefined,
): string {
  const names = (live?.editions ?? [])
    .filter((item) => item.running)
    .map((item) => workbuddyAppName(item.edition));
  return names.length > 0 ? names.join(" / ") : "WorkBuddy";
}

/** 供应商列表上官方卡要的状态：已收录的账号、各版本当前登录、是否在运行。 */
export interface WorkBuddyOfficialState {
  /** 已收录账号的 id；还没读到时为 null */
  accountIds: ReadonlySet<string> | null;
  /** 各版本当前正在登录的账号 id（国内版、国际版可同时各登一个） */
  currentAccountIds: ReadonlySet<string>;
  running: boolean;
  /** 按账号判断其所属版本是否正在运行（国内版与国际版并存时互不阻塞） */
  isAccountRunning?: (accountId: string) => boolean;
  switching: boolean;
}
