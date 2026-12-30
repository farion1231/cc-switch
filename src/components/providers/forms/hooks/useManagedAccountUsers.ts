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
  codex_oauth: ["codex", "claude", "claude-desktop"],
  xai_oauth: ["grokbuild", "claude", "claude-desktop", "codex"],
  agy_oauth: ["agy"],
  grokbuild_desktop_account: ["grokbuild"],
  workbuddy_account: ["workbuddy"],
  codebuddy_oauth: ["codebuddy"],
  stepcode_oauth: ["stepcode"],
};

/**
 * 授权中心的账号被哪些供应商在用：按该账号所属的少数应用读取缓存中的供应商列表现算。
 */
export function useManagedAccountUsers(
  authProvider: ManagedAuthProvider,
  defaultAccountId: string | null,
) {
  const relevantApps = AUTH_PROVIDER_APPS[authProvider];
  // 30 秒只加在这里的订阅上：进出授权中心复用供应商页刚拉的列表。供应商页自己的订阅
  // 仍是默认 0，切回窗口照常重读（staleTime 按订阅分别判断）。
  const results = useQueries({
    queries: relevantApps.map((appId) => ({
      ...providersQueryOptions(appId),
      staleTime: 30_000,
    })),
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
