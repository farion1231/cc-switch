import { useCallback, useEffect, useMemo, useRef } from "react";
import {
  useMutation,
  useQueries,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import { authApi } from "@/lib/api";
import { extractErrorMessage } from "@/utils/errorUtils";
import { WORKBUDDY_ACCOUNT_AUTH_PROVIDER } from "@/config/workbuddyOfficialMeta";
import {
  workbuddyEditionFromDomain,
  type WorkBuddyEdition,
} from "@/config/workbuddy";
import type { Provider } from "@/types";
import {
  WORKBUDDY_LIVE_KEY,
  WORKBUDDY_STATUS_KEY,
  boundWorkBuddyAccountId,
  type WorkBuddyOfficialState,
} from "./workbuddyOfficial";
import { WORKBUDDY_QUOTA_KEY } from "./workbuddyQuota";

export const openWorkBuddyApp = (edition?: WorkBuddyEdition) =>
  authApi.workbuddyAccountOpenApp(edition).catch((error) => {
    toast.error(extractErrorMessage(error) || String(error));
  });

/**
 * 把 WorkBuddy 的登录切到某个已收录账号：沿用授权中心的通用切号命令（还原该账号的整组登录文件，
 * 要求 WorkBuddy 已退出、凭据锁不新鲜，出错回滚）。WorkBuddy 在运行时先拦下来提示退出。
 * 供应商列表的官方卡「添加」和授权中心账号的「切换 WorkBuddy 到这个账号」共用这一条路径；
 * 官方卡是否「已添加」按当前登录的账号现算，所以从哪边切，两边都会跟着变。
 */
export function useWorkBuddySwitch() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();

  const refresh = useCallback(
    () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: WORKBUDDY_STATUS_KEY }),
        queryClient.invalidateQueries({ queryKey: WORKBUDDY_LIVE_KEY }),
        // 切号后「当前账号」变了：额度要按新的当前账号重新判断
        queryClient.invalidateQueries({ queryKey: WORKBUDDY_QUOTA_KEY }),
      ]),
    [queryClient],
  );

  const { mutateAsync, isPending } = useMutation({
    mutationFn: (accountId: string) =>
      authApi.authSetDefaultAccount(WORKBUDDY_ACCOUNT_AUTH_PROVIDER, accountId),
  });
  // 连点时只切一次
  const busy = useRef(false);

  /** `name` 是成功提示里的名字：官方卡用卡名，授权中心用账号名 */
  const switchToAccount = useCallback(
    async (accountId: string, name: string, edition?: WorkBuddyEdition) => {
      if (busy.current) return;
      busy.current = true;
      const state = await (
        edition
          ? authApi.workbuddyAccountLiveState(edition)
          : authApi.workbuddyAccountLiveState()
      ).catch(() => null);
      if (state?.running) {
        toast.error(t("workbuddy.official.quitFirst"), {
          description: t("workbuddy.official.quitFirstBody"),
          closeButton: true,
        });
        busy.current = false;
        await refresh();
        return;
      }
      try {
        await mutateAsync(accountId);
        toast.success(t("workbuddy.official.switched", { name }), {
          duration: 8000,
          closeButton: true,
          action: {
            label: t("authCenter.workbuddy.openApp"),
            onClick: () => void openWorkBuddyApp(edition),
          },
        });
      } catch (error) {
        toast.error(t("workbuddy.official.switchFailed"), {
          description: extractErrorMessage(error) || String(error),
          closeButton: true,
        });
      } finally {
        busy.current = false;
        await refresh();
      }
    },
    [mutateAsync, refresh, t],
  );

  return { switchToAccount, switching: isPending };
}

/** 供应商列表上的官方卡：读账号与运行状态，「添加」= 切到卡上绑定的账号。 */
export function useWorkBuddyOfficial(enabled: boolean) {
  const queryClient = useQueryClient();
  // 两版的卡共用一个列表；后端为每版各自的当前账号设置 is_default。
  const statusQuery = useQuery({
    queryKey: WORKBUDDY_STATUS_KEY,
    queryFn: () => authApi.authGetStatus(WORKBUDDY_ACCOUNT_AUTH_PROVIDER),
    enabled,
    staleTime: 30_000,
    refetchInterval: enabled ? 5_000 : false,
  });
  const status = enabled ? statusQuery.data : undefined;
  const editions = ["cn", "global"] as const;
  const hasAccounts = editions.map((edition) =>
    Boolean(
      status?.accounts.some(
        (account) =>
          workbuddyEditionFromDomain(account.github_domain) === edition,
      ),
    ),
  );
  const liveQueries = useQueries({
    queries: editions.map((edition, index) => ({
      queryKey: [...WORKBUDDY_LIVE_KEY, edition],
      queryFn: () => authApi.workbuddyAccountLiveState(edition),
      enabled: hasAccounts[index],
      refetchInterval: hasAccounts[index] ? 5_000 : false,
    })),
  });
  const cnRunning = hasAccounts[0] && liveQueries[0].data?.running === true;
  const globalRunning = hasAccounts[1] && liveQueries[1].data?.running === true;
  const { switchToAccount, switching } = useWorkBuddySwitch();

  const switchTo = useCallback(
    async (provider: Provider) => {
      const accountId = boundWorkBuddyAccountId(provider);
      if (!accountId) return;
      const account = status?.accounts.find((item) => item.id === accountId);
      if (!account) return;
      const edition = workbuddyEditionFromDomain(account.github_domain);
      await switchToAccount(accountId, provider.name, edition);
    },
    [status?.accounts, switchToAccount],
  );

  // WorkBuddy 刚打开时当前账号的额度就查得到了：别等 5 分钟的轮询
  const wasRunning = useRef({ cn: cnRunning, global: globalRunning });
  useEffect(() => {
    if (
      (cnRunning && !wasRunning.current.cn) ||
      (globalRunning && !wasRunning.current.global)
    ) {
      void queryClient.invalidateQueries({ queryKey: WORKBUDDY_QUOTA_KEY });
    }
    wasRunning.current = { cn: cnRunning, global: globalRunning };
  }, [cnRunning, globalRunning, queryClient]);
  const state = useMemo<WorkBuddyOfficialState>(
    () => ({
      accountIds: status
        ? new Set(status.accounts.map((account) => account.id))
        : null,
      currentAccountIds: new Set(
        status?.accounts
          .filter((account) => account.is_default)
          .map((account) => account.id),
      ),
      runningAccountIds: new Set(
        status?.accounts
          .filter((account) =>
            workbuddyEditionFromDomain(account.github_domain) === "cn"
              ? cnRunning
              : globalRunning,
          )
          .map((account) => account.id),
      ),
      switching,
    }),
    [status, cnRunning, globalRunning, switching],
  );
  return { state, switchTo };
}
