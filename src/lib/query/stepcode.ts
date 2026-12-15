import { useCallback, useMemo } from "react";
import {
  useMutation,
  useQuery,
  useQueryClient,
  type QueryClient,
} from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { authApi } from "@/lib/api";
import {
  stepcodeAccountApi,
  type StepcodeRegion,
} from "@/lib/api/stepcodeAccount";
import { managedAuthStatusQueryKey } from "@/lib/query/managedAuth";
import { invalidateManagedAuthQuotaCaches } from "@/lib/query/subscription";
import { toast } from "@/lib/toast";
import type { Provider } from "@/types";
import type { StepcodeAccountsState } from "@/components/providers/presentation";
import { extractErrorMessage } from "@/utils/errorUtils";

const STATUS_KEY = managedAuthStatusQueryKey("stepcode_oauth");
const LIVE_KEY = ["stepcodeAccountLive"] as const;
const STATE_KEY = ["stepcode", "currentState"] as const;

const errText = (e: unknown) => extractErrorMessage(e) || String(e);
const invalidateKeys = (
  qc: QueryClient,
  keys: readonly (readonly string[])[],
) => Promise.all(keys.map((queryKey) => qc.invalidateQueries({ queryKey })));

export function stepcodeRegion(v?: string | null): StepcodeRegion | null {
  const s = v?.trim().toLowerCase() ?? "";
  if (s.includes("oversea") || s.includes("stepfun.ai"))
    return "step_plan_oversea";
  return s === "step_plan" || s.includes("stepfun.com") ? "step_plan" : null;
}

export function useStepcodeRegionLabel() {
  const { t } = useTranslation();
  return useCallback(
    (v?: string | null) => {
      const r = stepcodeRegion(v);
      return r === "step_plan"
        ? t("authCenter.stepcode.regionCn")
        : r === "step_plan_oversea"
          ? t("authCenter.stepcode.regionOversea")
          : v || null;
    },
    [t],
  );
}

export function useStepcodeLiveSession(
  isPolling: boolean,
  refetchStatus: () => Promise<unknown>,
) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const regionLabel = useStepcodeRegionLabel();
  const invalidate = useCallback(
    (liveOnly = false) =>
      invalidateKeys(qc, liveOnly ? [LIVE_KEY] : [LIVE_KEY, STATE_KEY]),
    [qc],
  );
  const { data: live } = useQuery({
    queryKey: LIVE_KEY,
    queryFn: stepcodeAccountApi.live,
    refetchInterval: isPolling ? false : 15_000,
  });
  const importCurrent = useMutation({
    mutationFn: stepcodeAccountApi.importCurrent,
    onSuccess: async (account) => {
      toast.success(
        t("authCenter.stepcode.imported", { login: account.login }),
      );
      await refetchStatus();
      await invalidate();
      await invalidateManagedAuthQuotaCaches(qc, "stepcode_oauth", {
        accountId: account.id,
      });
      await qc.invalidateQueries({
        queryKey: ["providers", "stepcode"],
        refetchType: "all",
      });
    },
    onError: (e) => toast.error(errText(e)),
  });
  const liveLogin =
    [live?.login, regionLabel(live?.profile)].filter(Boolean).join(" · ") ||
    t("common.unknown");
  return { live, liveLogin, importCurrent, regionLabel, invalidate };
}

function useStepcodeSwitch<T>(
  mutationFn: (arg: T) => Promise<unknown>,
  getName: (arg: T) => string,
) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  return useMutation({
    mutationFn,
    onSuccess: (_res, arg) =>
      toast.success(t("stepcode.official.switched", { name: getName(arg) }), {
        closeButton: true,
      }),
    onError: (err) =>
      toast.error(
        t("stepcode.official.switchFailed", { error: errText(err) }),
        {
          closeButton: true,
        },
      ),
    onSettled: () => invalidateKeys(qc, [STATUS_KEY, LIVE_KEY, STATE_KEY]),
  });
}

export function useStepcodeAccountSwitch() {
  const { mutate, isPending } = useStepcodeSwitch(
    (v: { accountId: string; login: string }) =>
      authApi.authSetDefaultAccount("stepcode_oauth", v.accountId),
    (v) => v.login,
  );
  return {
    switchToAccount: useCallback(
      (accountId: string, login: string) => mutate({ accountId, login }),
      [mutate],
    ),
    switching: isPending,
  };
}

export function useStepcodeOfficialCards(enabled: boolean) {
  const { data, isSuccess, isError } = useQuery({
    queryKey: STATUS_KEY,
    queryFn: () => authApi.authGetStatus("stepcode_oauth"),
    enabled,
    staleTime: 30_000,
    refetchInterval: enabled ? 15_000 : false,
  });
  const { mutate, isPending, variables } = useStepcodeSwitch(
    (p: Provider) => stepcodeAccountApi.switchProvider(p.id),
    (p) => p.name,
  );
  const state = useMemo<StepcodeAccountsState>(
    () => ({
      status: isSuccess ? "ready" : isError ? "error" : "loading",
      currentAccountId: data?.default_account_id ?? null,
      accounts: (data?.accounts ?? []).map(({ id, requires_reauth }) => ({
        id,
        requiresReauth: requires_reauth,
      })),
      switchingId: isPending ? variables?.id : null,
    }),
    [isSuccess, isError, data, isPending, variables],
  );
  return {
    state,
    switchAccount: useCallback((p: Provider) => mutate(p), [mutate]),
  };
}
