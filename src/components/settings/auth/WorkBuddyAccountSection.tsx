import React from "react";
import { useTranslation } from "react-i18next";
import {
  useMutation,
  useQuery,
  useQueryClient,
  type QueryKey,
} from "@tanstack/react-query";
import { ExternalLink } from "lucide-react";
import { toast } from "@/lib/toast";
import { authApi } from "@/lib/api";
import { Button } from "@/components/ui/button";
import { Notice } from "@/components/ui/notice";
import { useManagedAuth } from "@/components/providers/forms/hooks/useManagedAuth";
import {
  ManagedAccountRemoveDialog,
  type ManagedAccountRemoveTarget,
} from "@/components/providers/forms/ManagedAccountRemoveDialog";
import {
  ManagedAccountsGroup,
  type GroupAccountRow,
} from "@/components/settings/auth/ManagedAccountsGroup";
import { signedInDate } from "@/components/settings/auth/accountDetails";
import { workbuddyPlanLabel } from "@/components/settings/auth/workbuddyPlan";
import { useManagedAccountUsers } from "@/components/providers/forms/hooks/useManagedAccountUsers";
import {
  WORKBUDDY_LIVE_KEY,
  workbuddyAppName,
  workbuddyDataDirDisplay,
  workbuddyLiveKey,
} from "@/components/providers/workbuddyOfficial";
import { useWorkBuddySwitch } from "@/components/providers/useWorkBuddyOfficial";
import {
  WORKBUDDY_LAST_QUOTA_KEY,
  WORKBUDDY_QUOTA_KEY,
  invalidateWorkBuddyQuotaCaches,
  pickWorkBuddyQuotaPlan,
} from "@/components/providers/workbuddyQuota";
import { WorkBuddyAccountQuota } from "@/components/settings/auth/AccountQuota";
import type { WorkBuddyEdition } from "@/lib/api/auth";
import { useQuotaPlansByKey } from "@/lib/query/accountPlans";
import { useWorkBuddyEdition } from "@/hooks/useWorkBuddyEdition";

const PROVIDER = "workbuddy_account";

/**
 * 已经提示过的「重新登录」结果（按 id）。后端会把结果留一会儿，供应商列表等别处也会读到
 * 同一份状态，这里保证同一次结果只弹一次。
 */
const notifiedReauth = new Set<number>();

/** 添加账号后要给用户看的下一步：当前号已收录（想加另一个）、或客户端没登录。 */
type AddHint = "already" | "signedOut" | null;

interface WorkBuddyAccountSectionProps {
  helpSide?: "top" | "bottom";
}

const message = (error: unknown) =>
  error instanceof Error ? error.message : String(error);

/**
 * 授权中心的 WorkBuddy 账号组：跟着设置里选的版本（国内版 WorkBuddy / 国际版 WorkBuddy AI），
 * 换版本时重新挂载。
 */
export function WorkBuddyAccountSection({
  helpSide,
}: WorkBuddyAccountSectionProps) {
  const edition = useWorkBuddyEdition();
  return edition ? (
    <WorkBuddyEditionAccountSection
      key={edition}
      edition={edition}
      helpSide={helpSide}
    />
  ) : null;
}

function WorkBuddyEditionAccountSection({
  edition,
  helpSide,
}: WorkBuddyAccountSectionProps & { edition: WorkBuddyEdition }) {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const appName = workbuddyAppName(edition);
  const dataDir = workbuddyDataDirDisplay(edition);
  const {
    accounts,
    defaultAccountId,
    isStatusSuccess,
    isStatusError,
    isRemovingAccount,
    removeAccount,
    refetchStatus,
  } = useManagedAuth(PROVIDER, undefined, undefined, {
    queryKeyScope: edition,
  });
  const accountUsers = useManagedAccountUsers(PROVIDER, defaultAccountId);
  const { data: live } = useQuery({
    queryKey: workbuddyLiveKey(edition),
    queryFn: authApi.workbuddyAccountLiveState,
    refetchInterval: 5000,
  });
  const { switchToAccount, switching } = useWorkBuddySwitch();
  const [addHint, setAddHint] = React.useState<AddHint>(null);
  const [removeTarget, setRemoveTarget] =
    React.useState<ManagedAccountRemoveTarget | null>(null);

  const refresh = async () => {
    await refetchStatus();
    await queryClient.invalidateQueries({ queryKey: WORKBUDDY_LIVE_KEY });
    await invalidateWorkBuddyQuotaCaches(queryClient);
    await queryClient.invalidateQueries({ queryKey: WORKBUDDY_LAST_QUOTA_KEY });
    await queryClient.invalidateQueries({
      queryKey: ["providers", "workbuddy"],
      refetchType: "all",
    });
  };

  // 客户端从关闭切到运行中时，立即允许当前账号重查，不等 5 分钟缓存过期；
  // 区分「尚未加载（undefined）」与「明确未运行（false）」，避免首次挂载时误触发失效，
  // 并同步清理手动模式下竞态留下的 unavailable 缓存。
  const running = live?.running;
  const prevRunningRef = React.useRef<boolean | undefined>(running);
  React.useEffect(() => {
    const wasRunning = prevRunningRef.current;
    prevRunningRef.current = running;
    if (wasRunning === false && running === true) {
      void invalidateWorkBuddyQuotaCaches(queryClient);
    }
  }, [running, queryClient]);

  const noClientDetected =
    live !== undefined &&
    live.installed === false &&
    accounts.length === 0 &&
    !live.signedIn;

  const importMutation = useMutation({
    mutationFn: () => authApi.workbuddyAccountImportCurrent(edition),
    onSuccess: async (result) => {
      if (result.created) {
        setAddHint(null);
        toast.success(
          t("authCenter.toast.added", {
            defaultValue: "已添加 {{service}} 账号。",
            service: appName,
          }),
        );
      } else {
        setAddHint("already");
      }
      await refresh();
    },
    onError: async (error) => {
      // 没登录时换成带「打开客户端」的提示，其他错误照常弹出
      const state = await authApi.workbuddyAccountLiveState().catch(() => null);
      if (state && !state.signedIn) setAddHint("signedOut");
      else toast.error(message(error));
      await refresh();
    },
  });

  const openApp = () =>
    authApi.workbuddyAccountOpenApp(edition).catch((error) => {
      toast.error(message(error));
    });

  const prepareMutation = useMutation({
    mutationFn: () =>
      authApi.workbuddyAccountPrepareNewLogin(undefined, edition),
    onSuccess: async () => {
      setAddHint(null);
      toast.success(
        t("authCenter.workbuddy.preparedNewLoginEdition", {
          defaultValue:
            "已收录当前账号，{{app}} 打开后会停在登录页。登录另一个账号后，它会自动出现在账号列表里。",
          app: appName,
        }),
      );
      await refresh();
      await openApp();
    },
    onError: (error) => {
      toast.error(message(error));
    },
  });

  const accountById = (accountId: string) =>
    accounts.find((account) => account.id === accountId);

  const accountLogin = (accountId: string) =>
    accountById(accountId)?.login ?? accountId;

  // 重新登录：走「登录另一个账号」的流程，并让后端记住目标账号。之后登回它时替换它的旧快照，
  // 登进了别的号就按普通收录处理；结果经 live 状态的 `reauth` 回来。
  const reauthMutation = useMutation({
    mutationFn: (accountId: string) =>
      authApi.workbuddyAccountPrepareNewLogin(accountId),
    onSuccess: async (_captured, accountId) => {
      setAddHint(null);
      toast.success(
        t("authCenter.workbuddy.reauthPreparedEdition", {
          defaultValue:
            "{{app}} 打开后会停在登录页。请登录 {{login}}，登录后 CC Switch 会用新的登录替换它的快照。",
          app: appName,
          login: accountLogin(accountId),
        }),
      );
      await refresh();
      await openApp();
    },
    onError: async (error, accountId) => {
      // 客户端正在运行时没法让它停在登录页：说明可以在客户端里直接重新登录（目标已记下）
      const state = await authApi.workbuddyAccountLiveState().catch(() => null);
      if (state?.running) {
        toast.error(
          t("authCenter.workbuddy.reauthRunningEditionTitle", {
            defaultValue: "{{app}} 正在运行，没法让它停在登录页",
            app: appName,
          }),
          {
            description: t("authCenter.workbuddy.reauthRunningEditionBody", {
              defaultValue:
                "可以先完全退出 {{app}}（含菜单栏/托盘）再点「重新登录」；也可以直接在 {{app}} 里退出当前账号、重新登录 {{login}}，CC Switch 会自动替换它的快照。",
              app: appName,
              login: accountLogin(accountId),
            }),
            closeButton: true,
          },
        );
      } else {
        toast.error(message(error));
      }
      await refresh();
    },
  });

  const reauthOutcome =
    live?.reauth && (!live.reauth.edition || live.reauth.edition === edition)
      ? live.reauth
      : null;
  React.useEffect(() => {
    if (!reauthOutcome || notifiedReauth.has(reauthOutcome.id)) return;
    notifiedReauth.add(reauthOutcome.id);
    if (reauthOutcome.sameAccount) {
      toast.success(
        t("authCenter.toast.reauthed", {
          defaultValue: "{{login}} 已重新登录。",
          login: reauthOutcome.login,
        }),
      );
    } else {
      const values = {
        target: reauthOutcome.targetLogin,
        login: reauthOutcome.login,
      };
      toast.warning(
        reauthOutcome.created
          ? t("authCenter.workbuddy.reauthOtherAdded", {
              defaultValue:
                "登录的不是 {{target}}，已把 {{login}} 作为新账号收录。",
              ...values,
            })
          : t("authCenter.workbuddy.reauthOtherUpdated", {
              defaultValue:
                "登录的不是 {{target}}，{{login}} 已在列表里，副本已更新。",
              ...values,
            }),
      );
    }
    void refetchStatus();
    void queryClient.invalidateQueries({
      queryKey: ["providers", "workbuddy"],
      refetchType: "all",
    });
  }, [reauthOutcome, refetchStatus, queryClient, t]);

  const confirmRemove = () => {
    const target = removeTarget;
    setRemoveTarget(null);
    if (target?.kind === "one") removeAccount(target.accountId);
  };

  // 第二行开头的套餐：优先用额度查询或本地快照带回的（与其他服务一致），没查到时用登录文件里记的版型
  const quotaPlans = useQuotaPlansByKey(
    accounts.flatMap((account): [string, QueryKey][] => [
      [`live:${account.id}`, [...WORKBUDDY_QUOTA_KEY, account.id]],
      [`last:${account.id}`, [...WORKBUDDY_LAST_QUOTA_KEY, account.id]],
    ]),
    pickWorkBuddyQuotaPlan,
  );

  const rows: GroupAccountRow[] = accounts.map((account) => {
    const isCurrent = account.is_default || defaultAccountId === account.id;
    const plan =
      quotaPlans[`live:${account.id}`] ??
      quotaPlans[`last:${account.id}`] ??
      (account.account_kind
        ? workbuddyPlanLabel(t, account.account_kind)
        : null);
    const date = signedInDate(account.authenticated_at, i18n.language);
    const details: React.ReactNode[] = account.requires_reauth
      ? [
          t("authCenter.workbuddy.expiredNote", {
            defaultValue: "登录已过期，点「重新登录」后在 {{app}} 里登录这个号",
            app: appName,
          }),
        ]
      : [
          ...(plan ? [plan] : []),
          ...(date
            ? [
                t("authCenter.workbuddy.addedOn", {
                  defaultValue: "{{date}}收录",
                  date,
                }),
              ]
            : []),
        ];
    return {
      id: account.id,
      login: account.login,
      details,
      isDefault: isCurrent,
      needsReauth: account.requires_reauth,
      users: accountUsers([account.id]),
      quota: (
        <WorkBuddyAccountQuota
          accountId={account.id}
          login={account.login}
          isCurrent={isCurrent}
          isRunning={live?.running}
          planInLabel={false}
        />
      ),
    };
  });

  const uncollectedLogin =
    live?.signedIn && live.recognized && !live.imported
      ? (live.uncollectedLogin ?? appName)
      : null;

  const liveNotice = live?.running ? (
    <Notice
      tone="neutral"
      title={t("authCenter.workbuddy.runningEditionTitle", {
        defaultValue: "{{app}} 正在运行",
        app: appName,
      })}
    >
      {t("authCenter.workbuddy.runningEditionBody", {
        defaultValue:
          "切换账号或登录另一个账号前，请先完全退出 {{app}}（含菜单栏/托盘），否则它会把当前登录写回去。",
        app: appName,
      })}
    </Notice>
  ) : live?.signedIn && !live.recognized ? (
    <Notice
      tone="warning"
      title={t("authCenter.workbuddy.unrecognizedTitle", {
        defaultValue: "认不出 {{app}} 当前登录的账号",
        app: appName,
      })}
    >
      {t("authCenter.workbuddy.unrecognizedBody", {
        defaultValue:
          "登录文件的格式可能变了，暂时不能收录。在供应商列表切换到别的账号前会把它原样暂存。",
      })}
    </Notice>
  ) : noClientDetected ? (
    <Notice
      tone="warning"
      title={t("authCenter.workbuddy.notInstalledTitle", {
        defaultValue: "未检测到 {{app}} 客户端",
        app: appName,
      })}
    >
      {t("authCenter.workbuddy.notInstalledBody", {
        defaultValue:
          "未在本机找到 {{app}}（{{dir}}）的安装或登录记录。安装并登录后回到这里点「添加账号」，或在「应用」页切换版本。",
        app: appName,
        dir: dataDir,
      })}
    </Notice>
  ) : null;

  const addHintPanel = addHint && (
    <div className="mx-3 mb-3">
      <Notice
        tone="neutral"
        title={
          addHint === "already"
            ? t("authCenter.workbuddy.alreadyTitle", {
                defaultValue: "当前登录的账号已在列表里（副本已更新）",
              })
            : t("authCenter.workbuddy.signedOutTitle", {
                defaultValue: "{{app}} 当前没有登录",
                app: appName,
              })
        }
        onDismiss={() => setAddHint(null)}
        dismissLabel={t("common.close", { defaultValue: "关闭" })}
        actions={
          <>
            {addHint === "already" && (
              <Button
                type="button"
                variant="neutral"
                size="compact"
                disabled={prepareMutation.isPending}
                onClick={() => prepareMutation.mutate()}
              >
                {t("authCenter.workbuddy.prepareNewLogin", {
                  defaultValue: "登录另一个账号",
                })}
              </Button>
            )}
            <Button
              type="button"
              variant="quiet"
              size="compact"
              className="gap-1"
              onClick={() => void openApp()}
            >
              <ExternalLink className="h-3.5 w-3.5" strokeWidth={1.5} />
              {t("authCenter.workbuddy.openEdition", {
                defaultValue: "打开 {{app}}",
                app: appName,
              })}
            </Button>
          </>
        }
      >
        {addHint === "already"
          ? t("authCenter.workbuddy.alreadyBody", {
              defaultValue:
                "要添加另一个账号：先完全退出 {{app}}，点「登录另一个账号」（CC Switch 只在本机让 {{app}} 停在登录页，不会在服务端登出当前账号），在 {{app}} 里登录另一个账号，再回来点「添加账号」。",
              app: appName,
            })
          : t("authCenter.workbuddy.signedOutBody", {
              defaultValue: "在 {{app}} 里登录后，回到这里点「添加账号」收录。",
              app: appName,
            })}
      </Notice>
    </div>
  );

  return (
    <ManagedAccountsGroup
      slug="workbuddy"
      name={appName}
      iconName="workbuddy"
      help={t("authCenter.group.workbuddyHelp", {
        defaultValue:
          "WorkBuddy 桌面端的官方登录。CC Switch 不能替 WorkBuddy 登录，只能收录它当前登着的账号（整组登录文件的快照）。要切换账号，在账号的「…」里选「切换 {{app}} 到这个账号」，或在供应商列表里添加绑定了它的「WorkBuddy 官方登录」卡（同一时间只有一张在「已添加」）。快照只在这台电脑上有效，不会随云同步。",
        app: appName,
      })}
      helpSide={helpSide}
      subtitle={t("authCenter.workbuddy.editionHint", {
        defaultValue: "当前管理{{edition}}账号，可在「应用」页切换版本。",
        edition: t(
          edition === "cn"
            ? "workbuddy.chinaEdition"
            : "workbuddy.globalEdition",
        ),
      })}
      accounts={rows}
      status={isStatusError ? "error" : isStatusSuccess ? "ready" : "loading"}
      statusErrorText={t("authCenter.workbuddy.statusLoadFailed", {
        defaultValue: "无法读取 {{app}} 账号，请重试。",
        app: appName,
      })}
      onRetryStatus={() => void refresh()}
      notice={
        liveNotice || uncollectedLogin ? (
          <div className="space-y-2">
            {liveNotice}
            {uncollectedLogin && (
              <Notice
                tone="neutral"
                title={t("authCenter.workbuddy.notImportedTitle", {
                  defaultValue: "{{app}} 当前登着 {{login}}，还没收录到这里。",
                  app: appName,
                  login: uncollectedLogin,
                })}
                actions={
                  <Button
                    type="button"
                    variant="neutral"
                    size="compact"
                    disabled={importMutation.isPending}
                    onClick={() => importMutation.mutate()}
                  >
                    {t("authCenter.workbuddy.importNow", {
                      defaultValue: "收录",
                    })}
                  </Button>
                }
              />
            )}
          </div>
        ) : null
      }
      emptyText={t("authCenter.workbuddy.empty", {
        defaultValue:
          "还没有 {{app}} 账号。先在 {{app}} 里登录，再收录当前登录的账号。",
        app: appName,
      })}
      onAdd={() => importMutation.mutate()}
      chooser={addHintPanel || undefined}
      defaultLabel={t("authCenter.inUseBy", {
        defaultValue: "{{app}} 在用",
        app: appName,
      })}
      setDefaultLabel={t("authCenter.switchAppTo", {
        defaultValue: "切换 {{app}} 到这个账号",
        app: appName,
      })}
      onSetDefault={(accountId) =>
        void switchToAccount(accountId, accountLogin(accountId), edition)
      }
      canReauth
      onReauth={(accountId) => {
        if (!reauthMutation.isPending) reauthMutation.mutate(accountId);
      }}
      settingDefault={switching}
      onRemove={(accountId, login) =>
        setRemoveTarget({ kind: "one", accountId, login })
      }
      removing={isRemovingAccount}
      login={{
        starting: false,
        polling: false,
        pollingState: "idle",
        deviceCode: null,
        error: null,
        onCancel: () => {},
        onRetry: () => importMutation.mutate(),
      }}
    >
      <p className="m-0 border-t border-border py-2.5 pe-3 ps-4 text-caption text-fg-2">
        {t("authCenter.workbuddy.localOnly", {
          defaultValue:
            "快照只在这台电脑上有效（登录凭据绑定本机），不会随云同步，换电脑后需要重新收录。",
        })}
      </p>
      <ManagedAccountRemoveDialog
        target={removeTarget}
        serviceName={appName}
        users={
          removeTarget?.kind === "one"
            ? accountUsers([removeTarget.accountId])
            : []
        }
        othersRemain={accounts.length > 1}
        note={t("authCenter.workbuddy.removeNote", {
          defaultValue: "只删除 CC Switch 里的快照，不会让 {{app}} 退出登录。",
          app: appName,
        })}
        pending={isRemovingAccount}
        onConfirm={confirmRemove}
        onCancel={() => setRemoveTarget(null)}
      />
    </ManagedAccountsGroup>
  );
}
