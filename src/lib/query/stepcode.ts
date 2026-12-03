import { useCallback, useMemo } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { authApi } from "@/lib/api";
import {
  stepcodeAccountApi,
  type StepcodeRegion,
} from "@/lib/api/stepcodeAccount";
import { managedAuthStatusQueryKey } from "@/lib/query/managedAuth";
import { toast } from "@/lib/toast";
import type { Provider } from "@/types";
import type { StepcodeAccountsState } from "@/components/providers/presentation";
import { extractErrorMessage } from "@/utils/errorUtils";

export const STEPCODE_STATUS_KEY = managedAuthStatusQueryKey("stepcode_oauth");
export const STEPCODE_LIVE_KEY = ["stepcodeAccountLive"] as const;
const STEPCODE_CURRENT_STATE_KEY = ["stepcode", "currentState"] as const;

export function stepcodeRegion(
  value: string | null | undefined,
): StepcodeRegion | null {
  const normalized = (value ?? "").trim().toLowerCase();
  if (!normalized) return null;
  if (
    normalized === "step_plan_oversea" ||
    normalized.includes("stepfun.ai") ||
    normalized.includes("oversea")
  ) {
    return "step_plan_oversea";
  }
  if (normalized === "step_plan" || normalized.includes("stepfun.com")) {
    return "step_plan";
  }
  return null;
}

export function useStepcodeRegionLabel() {
  const { t } = useTranslation();
  return useCallback(
    (value: string | null | undefined) => {
      const region = stepcodeRegion(value);
      if (region === "step_plan") return t("authCenter.stepcode.regionCn");
      if (region === "step_plan_oversea")
        return t("authCenter.stepcode.regionOversea");
      return value || null;
    },
    [t],
  );
}

/**
 * Auth Center action to switch Step Code's active login to a managed account.
 */
export function useStepcodeAccountSwitch() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { mutate, isPending } = useMutation({
    mutationFn: ({ accountId }: { accountId: string; login: string }) =>
      authApi.authSetDefaultAccount("stepcode_oauth", accountId),
    onSuccess: (_result, { login }) => {
      toast.success(
        t("stepcode.official.switched", {
          name: login,
        }),
        { closeButton: true },
      );
    },
    onError: (error) => {
      toast.error(
        t("stepcode.official.switchFailed", {
          error: extractErrorMessage(error) || String(error),
        }),
        { closeButton: true },
      );
    },
    onSettled: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: STEPCODE_STATUS_KEY }),
        queryClient.invalidateQueries({ queryKey: STEPCODE_LIVE_KEY }),
        queryClient.invalidateQueries({ queryKey: STEPCODE_CURRENT_STATE_KEY }),
      ]);
    },
  });
  const switchToAccount = useCallback(
    (accountId: string, login: string) => mutate({ accountId, login }),
    [mutate],
  );
  return { switchToAccount, switching: isPending };
}

/**
 * Provider list hook for Step Code Official Step Plan cards.
 */
export function useStepcodeOfficialCards(enabled: boolean): {
  state: StepcodeAccountsState;
  switchAccount: (provider: Provider) => void;
} {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const status = useQuery({
    queryKey: STEPCODE_STATUS_KEY,
    queryFn: () => authApi.authGetStatus("stepcode_oauth"),
    enabled,
    staleTime: 30_000,
    refetchInterval: enabled ? 15_000 : false,
  });

  const mutation = useMutation({
    mutationFn: (provider: Provider) =>
      stepcodeAccountApi.switchProvider(provider.id),
    onSuccess: (_ok, provider) => {
      toast.success(
        t("stepcode.official.switched", {
          name: provider.name,
        }),
        { closeButton: true },
      );
    },
    onError: (error) => {
      toast.error(
        t("stepcode.official.switchFailed", {
          error: extractErrorMessage(error) || String(error),
        }),
        { closeButton: true },
      );
    },
    onSettled: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: STEPCODE_CURRENT_STATE_KEY }),
        queryClient.invalidateQueries({ queryKey: STEPCODE_STATUS_KEY }),
        queryClient.invalidateQueries({ queryKey: STEPCODE_LIVE_KEY }),
      ]);
    },
  });

  const data = status.data;
  const state = useMemo<StepcodeAccountsState>(
    () => ({
      status: status.isSuccess ? "ready" : status.isError ? "error" : "loading",
      currentAccountId: data?.default_account_id ?? null,
      accounts: (data?.accounts ?? []).map((account) => ({
        id: account.id,
        requiresReauth: account.requires_reauth,
      })),
      switchingId: mutation.isPending ? mutation.variables?.id : null,
    }),
    [
      status.isSuccess,
      status.isError,
      data,
      mutation.isPending,
      mutation.variables,
    ],
  );

  const { mutate } = mutation;
  const switchAccount = useCallback(
    (provider: Provider) => mutate(provider),
    [mutate],
  );
  return { state, switchAccount };
}
