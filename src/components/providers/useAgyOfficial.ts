import { useCallback, useMemo, useRef } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import { authApi } from "@/lib/api";
import {
  canSwitchAgyAccount,
  resolveManagedAccountId,
} from "@/lib/authBinding";
import {
  agyAuthStatusQuery,
  invalidateAgyLoginCaches,
} from "@/lib/query/subscription";
import { extractErrorMessage } from "@/utils/errorUtils";
import { isOfficialAccount } from "@/utils/providerCapabilities";
import type { Provider } from "@/types";
import type { LaunchAccountsInput } from "./presentation";

/**
 * Antigravity 账号切换共享 hook（供应商卡片和授权中心共用）。
 */
export function useAgyAccountSwitch() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const busy = useRef(false);

  const { mutateAsync, isPending } = useMutation({
    mutationFn: (accountId: string) =>
      authApi.authSetDefaultAccount("agy_oauth", accountId),
  });

  const switchToAccount = useCallback(
    async (accountId: string, name: string) => {
      if (busy.current) return;
      busy.current = true;
      let attemptedSwitch = false;
      try {
        attemptedSwitch = true;
        await mutateAsync(accountId);
        toast.success(
          t("agy.official.switched", {
            name,
            defaultValue:
              "已切换到「{{name}}」，若 Antigravity 正在运行，重启后生效。",
          }),
          { closeButton: true },
        );
      } catch (error) {
        toast.error(
          t("agy.official.switchFailed", {
            defaultValue: "切换 Antigravity 账号失败",
          }),
          {
            description: extractErrorMessage(error) || String(error),
            closeButton: true,
          },
        );
      } finally {
        busy.current = false;
        if (attemptedSwitch) {
          await invalidateAgyLoginCaches(queryClient);
        }
      }
    },
    [mutateAsync, queryClient, t],
  );

  return { switchToAccount, switching: isPending };
}

/**
 * 供应商列表上绑定了授权中心账号的 Antigravity 官方卡：
 * 自动同步当前在用账号，支持直接在卡片上切换账号。
 */
export function useAgyOfficial(
  enabled: boolean,
  providers: Record<string, Provider>,
): LaunchAccountsInput | undefined {
  const boundAccounts = useMemo(() => {
    const map = new Map<string, string>();
    if (!enabled || !canSwitchAgyAccount()) return map;
    for (const provider of Object.values(providers)) {
      if (!isOfficialAccount("agy", provider)) continue;
      const accountId = resolveManagedAccountId(
        provider.meta,
        "agy_oauth",
      )?.trim();
      if (accountId) {
        map.set(provider.id, accountId);
      }
    }
    return map;
  }, [enabled, providers]);

  const active = boundAccounts.size > 0;
  const {
    data: rawAuthStatus,
    isSuccess: isAuthStatusSuccess,
    isError: isAuthStatusError,
  } = useQuery({
    ...agyAuthStatusQuery,
    enabled: active,
    refetchInterval: active ? 15_000 : false,
  });
  const authStatus = active ? rawAuthStatus : undefined;
  const authLoadStatus: "loading" | "error" | "ready" = !active
    ? "loading"
    : isAuthStatusError
      ? "error"
      : isAuthStatusSuccess
        ? "ready"
        : "loading";
  const { switchToAccount, switching } = useAgyAccountSwitch();

  return useMemo<LaunchAccountsInput | undefined>(() => {
    if (!active) return undefined;
    const currentProviderIds = new Set<string>();
    const switchableProviderIds = new Set<string>();
    const missingProviderIds = new Set<string>();
    const requiresReauth = new Set<string>();
    const accountsById = new Map(
      (authStatus?.accounts ?? []).map((account) => [account.id, account]),
    );
    const activeAccountId = authStatus?.default_account_id ?? null;

    for (const [providerId, accountId] of boundAccounts) {
      switchableProviderIds.add(providerId);
      const account = accountsById.get(accountId);
      if (authStatus && !account) {
        missingProviderIds.add(providerId);
        continue;
      }
      if (account?.requires_reauth) {
        requiresReauth.add(providerId);
      }
      if (account && account.id === activeAccountId) {
        currentProviderIds.add(providerId);
      }
    }

    return {
      status: authLoadStatus,
      currentProviderIds,
      switchableProviderIds,
      missingProviderIds,
      requiresReauth,
      switching,
      onSwitch: (provider) => {
        const accountId = boundAccounts.get(provider.id);
        if (accountId) {
          void switchToAccount(accountId, provider.name);
        }
      },
    };
  }, [
    active,
    authLoadStatus,
    authStatus,
    boundAccounts,
    switchToAccount,
    switching,
  ]);
}
