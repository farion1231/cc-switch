import { useCallback, useEffect, useMemo, useRef } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import { authApi } from "@/lib/api";
import type { WorkBuddyEdition } from "@/lib/api/auth";
import { extractErrorMessage } from "@/utils/errorUtils";
import { WORKBUDDY_ACCOUNT_AUTH_PROVIDER } from "@/config/workbuddyOfficialMeta";
import type { Provider } from "@/types";
import {
  WORKBUDDY_LIVE_KEY,
  WORKBUDDY_STATUS_KEY,
  boundWorkBuddyAccountId,
  isWorkBuddyEditionRunning,
  workbuddyAccountEdition,
  workbuddyAppName,
  type WorkBuddyOfficialState,
} from "./workbuddyOfficial";
import { WORKBUDDY_QUOTA_KEY } from "./workbuddyQuota";

export const openWorkBuddyApp = (edition?: WorkBuddyEdition) =>
  authApi.workbuddyAccountOpenApp(edition).catch((error) => {
    toast.error(extractErrorMessage(error) || String(error));
  });

/**
 * 把 WorkBuddy / WorkBuddy AI 的登录切到某个已收录账号：沿用授权中心的通用切号命令（还原该账号
 * 对应版本的整组登录文件，要求对应版本已退出、凭据锁不新鲜，出错回滚）。对应版本在运行时先拦下来提示退出。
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
    async (
      accountId: string,
      name: string,
      edition: WorkBuddyEdition = "cn",
    ) => {
      if (busy.current) return;
      busy.current = true;
      const appName = workbuddyAppName(edition);
      const state = await authApi.workbuddyAccountLiveState().catch(() => null);
      if (isWorkBuddyEditionRunning(state, edition)) {
        const title =
          edition === "ai"
            ? t("workbuddy.official.quitFirstEdition", {
                defaultValue: "请先退出 {{app}} 再切换账号",
                app: appName,
              })
            : t("workbuddy.official.quitFirst");
        const description =
          edition === "ai"
            ? t("workbuddy.official.quitFirstEditionBody", {
                defaultValue:
                  "完全退出 {{app}}（含菜单栏/托盘）后再切换，否则它会把当前登录写回去。",
                app: appName,
              })
            : t("workbuddy.official.quitFirstBody");
        toast.error(title, {
          description,
          closeButton: true,
        });
        busy.current = false;
        await refresh();
        return;
      }
      try {
        await mutateAsync(accountId);
        const switchedMessage =
          edition === "ai"
            ? t("workbuddy.official.switchedEdition", {
                defaultValue:
                  "已切换到「{{name}}」，下次打开 {{app}} 会使用这个账号。",
                name,
                app: appName,
              })
            : t("workbuddy.official.switched", { name });
        const openLabel =
          edition === "ai"
            ? t("authCenter.workbuddy.openEdition", {
                defaultValue: "打开 {{app}}",
                app: appName,
              })
            : t("authCenter.workbuddy.openApp");
        toast.success(switchedMessage, {
          duration: 8000,
          closeButton: true,
          action: {
            label: openLabel,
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
  // 读状态时后端会顺手收录 WorkBuddy / WorkBuddy AI 当前登录的号，轮询让「当前在用」跟得上
  const { data: status } = useQuery({
    queryKey: WORKBUDDY_STATUS_KEY,
    queryFn: () => authApi.authGetStatus(WORKBUDDY_ACCOUNT_AUTH_PROVIDER),
    enabled,
    staleTime: 30_000,
    refetchInterval: enabled ? 5_000 : false,
  });
  const { data: live } = useQuery({
    queryKey: WORKBUDDY_LIVE_KEY,
    queryFn: authApi.workbuddyAccountLiveState,
    enabled,
    refetchInterval: enabled ? 5_000 : false,
  });
  const { switchToAccount, switching } = useWorkBuddySwitch();

  const switchTo = useCallback(
    async (provider: Provider) => {
      const accountId = boundWorkBuddyAccountId(provider);
      if (!accountId) return;
      const account = status?.accounts.find((item) => item.id === accountId);
      const edition = account ? workbuddyAccountEdition(account) : "cn";
      await switchToAccount(accountId, provider.name, edition);
    },
    [status?.accounts, switchToAccount],
  );

  const running = live?.running ?? false;
  const runningEditionsKey = (live?.editions ?? [])
    .filter((item) => item.running)
    .map((item) => item.edition)
    .join(",");
  // 任一版本刚打开时对应账号的额度就查得到了：别等 5 分钟的轮询
  const prevRunningKey = useRef(runningEditionsKey);
  useEffect(() => {
    const prev = prevRunningKey.current;
    prevRunningKey.current = runningEditionsKey;
    const prevSet = new Set(prev ? prev.split(",") : []);
    const newlyStarted = (
      runningEditionsKey ? runningEditionsKey.split(",") : []
    ).some((ed) => !prevSet.has(ed));
    if (newlyStarted) {
      void queryClient.invalidateQueries({ queryKey: WORKBUDDY_QUOTA_KEY });
    }
  }, [runningEditionsKey, queryClient]);

  const state = useMemo<WorkBuddyOfficialState>(() => {
    const currentIds = new Set<string>();
    if (status) {
      for (const account of status.accounts) {
        if (account.is_default) currentIds.add(account.id);
      }
      if (currentIds.size === 0 && status.default_account_id) {
        currentIds.add(status.default_account_id);
      }
    }
    const editionById = new Map<string, WorkBuddyEdition>();
    if (status) {
      for (const account of status.accounts) {
        editionById.set(account.id, workbuddyAccountEdition(account));
      }
    }
    return {
      accountIds: status
        ? new Set(status.accounts.map((account) => account.id))
        : null,
      currentAccountIds: currentIds,
      running,
      isAccountRunning: (accountId: string) => {
        const edition = editionById.get(accountId);
        return edition ? isWorkBuddyEditionRunning(live, edition) : running;
      },
      switching,
    };
  }, [status, live, running, switching]);
  return { state, switchTo };
}
