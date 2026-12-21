import { useCallback, useEffect, useMemo, useRef } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import { authApi } from "@/lib/api";
import type { WorkBuddyEdition } from "@/lib/api/auth";
import { extractErrorMessage } from "@/utils/errorUtils";
import { WORKBUDDY_ACCOUNT_AUTH_PROVIDER } from "@/config/workbuddyOfficialMeta";
import type { Provider } from "@/types";
import { useWorkBuddyEdition } from "@/hooks/useWorkBuddyEdition";
import {
  WORKBUDDY_LIVE_KEY,
  WORKBUDDY_STATUS_KEY,
  boundWorkBuddyAccountId,
  workbuddyAppName,
  workbuddyLiveKey,
  workbuddyStatusKey,
  type WorkBuddyOfficialState,
} from "./workbuddyOfficial";
import {
  WORKBUDDY_LAST_QUOTA_KEY,
  invalidateWorkBuddyQuotaCaches,
} from "./workbuddyQuota";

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

  const refresh = useCallback(async () => {
    // 先等状态与运行态刷新落地，再失效额度缓存，避免切号瞬间旧当前号在自动模式下误发一次 WBIPC
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: WORKBUDDY_STATUS_KEY }),
      queryClient.invalidateQueries({ queryKey: WORKBUDDY_LIVE_KEY }),
    ]);
    await Promise.all([
      invalidateWorkBuddyQuotaCaches(queryClient),
      queryClient.invalidateQueries({ queryKey: WORKBUDDY_LAST_QUOTA_KEY }),
    ]);
  }, [queryClient]);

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
      if (state?.running) {
        const title =
          edition === "global"
            ? t("workbuddy.official.quitFirstEdition", {
                defaultValue: "请先退出 {{app}} 再切换账号",
                app: appName,
              })
            : t("workbuddy.official.quitFirst");
        const description =
          edition === "global"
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
          edition === "global"
            ? t("workbuddy.official.switchedEdition", {
                defaultValue:
                  "已切换到「{{name}}」，下次打开 {{app}} 会使用这个账号。",
                name,
                app: appName,
              })
            : t("workbuddy.official.switched", { name });
        const openLabel =
          edition === "global"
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

/** 供应商列表上的官方卡：读当前选中版本的账号与运行状态，「添加」= 切到卡上绑定的账号。 */
export function useWorkBuddyOfficial(enabled: boolean) {
  const queryClient = useQueryClient();
  const edition = useWorkBuddyEdition();
  const ready = enabled && Boolean(edition);
  // 读状态时后端会顺手刷新对应版本当前登录的号，轮询让「当前在用」跟得上
  const { data: status } = useQuery({
    queryKey: workbuddyStatusKey(edition),
    queryFn: () => authApi.authGetStatus(WORKBUDDY_ACCOUNT_AUTH_PROVIDER),
    enabled: ready,
    staleTime: 30_000,
    refetchInterval: ready ? 5_000 : false,
  });
  const { data: live } = useQuery({
    queryKey: workbuddyLiveKey(edition),
    queryFn: authApi.workbuddyAccountLiveState,
    enabled: ready,
    refetchInterval: ready ? 5_000 : false,
  });
  const activeStatus = ready ? status : undefined;
  const activeLive = ready ? live : undefined;
  const { switchToAccount, switching } = useWorkBuddySwitch();

  const switchTo = useCallback(
    async (provider: Provider) => {
      const accountId = boundWorkBuddyAccountId(provider);
      if (!accountId || !edition) return;
      await switchToAccount(accountId, provider.name, edition);
    },
    [edition, switchToAccount],
  );

  const liveRunning = activeLive?.running;
  const running = liveRunning ?? false;
  // 客户端刚打开时当前账号的额度就查得到了：别等 5 分钟的轮询；
  // 区分「尚未加载（undefined）」与「明确未运行（false）」，避免首次挂载或切版本时误触发失效，
  // 并同步清理手动模式下竞态留下的 unavailable 缓存。
  const prevRunning = useRef<{
    edition: WorkBuddyEdition | undefined;
    running: boolean | undefined;
  }>({ edition, running: liveRunning });
  useEffect(() => {
    const prev = prevRunning.current;
    prevRunning.current = { edition, running: liveRunning };
    if (
      prev.edition === edition &&
      prev.running === false &&
      liveRunning === true
    ) {
      void invalidateWorkBuddyQuotaCaches(queryClient);
    }
  }, [edition, liveRunning, queryClient]);

  const state = useMemo<WorkBuddyOfficialState>(
    () => ({
      edition,
      accountIds: activeStatus
        ? new Set(activeStatus.accounts.map((account) => account.id))
        : null,
      currentAccountId: activeStatus?.default_account_id ?? null,
      running,
      switching,
    }),
    [edition, activeStatus, running, switching],
  );
  return { state, switchTo };
}
