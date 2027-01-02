import type { ManagedAuthAccount } from "@/lib/api/auth";

/**
 * 账号的显示名。同一邮箱登录了多个 ChatGPT workspace 时后面跟 workspace 名称（要不要跟由后端
 * 判断，邮箱没重复时不给名称）；托盘的同一写法在后端 `codex_oauth_auth::labels_on_disk`。
 */
export function managedAccountName(
  account: Pick<ManagedAuthAccount, "login" | "workspace_name">,
): string {
  return account.workspace_name
    ? `${account.login} · ${account.workspace_name}`
    : account.login;
}
