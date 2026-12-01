import { useCallback } from "react";
import { useQueries } from "@tanstack/react-query";
import type { ManagedAuthProvider } from "@/lib/api/auth";
import type { AppIdWith } from "@/config/appSpecs";
import { providersQueryOptions } from "@/lib/query/queries";
import {
  findManagedAccountUsers,
  type ManagedAccountUser,
  type ProvidersByApp,
} from "@/lib/managedAccountUsage";

const AUTH_PROVIDER_APPS: Record<
  ManagedAuthProvider,
  readonly AppIdWith<"managedAccount">[]
> = {
  claude_official: ["claude"],
  github_copilot: ["copilot", "claude", "claude-desktop", "codex"],
  codex_oauth: ["codex", "claude", "claude-desktop", "zcode"],
  xai_oauth: ["grokbuild", "claude", "claude-desktop", "codex", "zcode"],
  agy_oauth: ["agy"],
  workbuddy_account: ["workbuddy"],
  codebuddy_oauth: ["codebuddy"],
};

/**
 * 授权中心的账号被哪些供应商在用：按该账号所属的少数应用读取缓存中的供应商列表现算。
 */
export function useManagedAccountUsers(
  authProvider: ManagedAuthProvider,
  defaultAccountId: string | null,
) {
  const relevantApps = AUTH_PROVIDER_APPS[authProvider];
  const results = useQueries({
    queries: relevantApps.map((appId) => providersQueryOptions(appId)),
  });

  const providersByApp: ProvidersByApp = {};
  relevantApps.forEach((appId, index) => {
    providersByApp[appId] = results[index]?.data?.providers;
  });

  const dependencyKey = results
    .map((result) => `${result.dataUpdatedAt}`)
    .join(",");

  return useCallback(
    (accountIds: readonly string[]): ManagedAccountUser[] =>
      findManagedAccountUsers(
        authProvider,
        accountIds,
        defaultAccountId,
        providersByApp,
      ),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [authProvider, defaultAccountId, dependencyKey],
  );
}
