import React from "react";
import { useTranslation } from "react-i18next";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ExternalLink } from "lucide-react";
import { toast } from "@/lib/toast";
import { authApi, settingsApi } from "@/lib/api";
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
import { useManagedAccountUsers } from "@/components/providers/forms/hooks/useManagedAccountUsers";
import { extractErrorMessage } from "@/utils/errorUtils";

const PROVIDER = "grokbuild_desktop_account";
export const GROKBUILD_DESKTOP_LIVE_KEY = [
  "grokbuild-desktop-account",
  "live",
] as const;

type AddHint = "already" | "signedOut" | null;

interface GrokBuildDesktopAccountSectionProps {
  helpSide?: "top" | "bottom";
}

function formatPlanLabel(plan?: string | null): string | null {
  if (!plan) return null;
  const trimmed = plan.trim();
  if (!trimmed) return null;
  return trimmed.charAt(0).toUpperCase() + trimmed.slice(1);
}

/**
 * 授权中心的 Grok Build Desktop 账号组：
 * 收录并切换 `%APPDATA%\Cursor\User\globalStorage\state.vscdb` 中的桌面端登录快照。
 * 切换/登录新账号前若桌面端正在运行，仅提示用户手动关闭桌面端后重试，绝不主动杀进程。
 */
export function GrokBuildDesktopAccountSection({
  helpSide,
}: GrokBuildDesktopAccountSectionProps) {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const {
    accounts,
    defaultAccountId,
    isStatusSuccess,
    isStatusError,
    isRemovingAccount,
    isSettingDefaultAccount,
    setDefaultAccount,
    removeAccount,
    refetchStatus,
  } = useManagedAuth(PROVIDER);
  const accountUsers = useManagedAccountUsers(PROVIDER, defaultAccountId);
  const { data: live } = useQuery({
    queryKey: GROKBUILD_DESKTOP_LIVE_KEY,
    queryFn: authApi.grokbuildDesktopAccountLiveState,
    refetchInterval: 5_000,
  });

  const { data: desktopStatus } = useQuery({
    queryKey: ["grokbuild-desktop-status"],
    queryFn: () => settingsApi.getGrokBuildDesktopStatus(),
    staleTime: 30_000,
  });
  const notInstalled =
    desktopStatus?.installed === false &&
    live?.signedIn === false &&
    accounts.length === 0;

  const [addHint, setAddHint] = React.useState<AddHint>(null);
  const [removeTarget, setRemoveTarget] =
    React.useState<ManagedAccountRemoveTarget | null>(null);

  const refresh = async () => {
    await refetchStatus();
    await queryClient.invalidateQueries({
      queryKey: GROKBUILD_DESKTOP_LIVE_KEY,
    });
  };

  const openApp = () =>
    authApi.grokbuildDesktopAccountOpenApp().catch((error) => {
      toast.error(extractErrorMessage(error) || String(error));
    });

  const importMutation = useMutation({
    mutationFn: authApi.grokbuildDesktopAccountImportCurrent,
    onSuccess: async (result) => {
      if (result.created) {
        setAddHint(null);
        toast.success(
          t("authCenter.toast.added", {
            defaultValue: "已添加 {{service}} 账号。",
            service: "Grok Build Desktop",
          }),
        );
      } else {
        setAddHint("already");
      }
      await refresh();
    },
    onError: async (error) => {
      const state = await authApi
        .grokbuildDesktopAccountLiveState()
        .catch(() => null);
      if (state && !state.signedIn) {
        setAddHint("signedOut");
      } else {
        toast.error(extractErrorMessage(error) || String(error));
      }
      await refresh();
    },
  });

  const prepareMutation = useMutation({
    mutationFn: () => authApi.grokbuildDesktopAccountPrepareNewLogin(),
    onSuccess: async () => {
      setAddHint(null);
      toast.success(
        t("authCenter.grokbuildDesktop.preparedNewLogin", {
          defaultValue:
            "已收录当前账号，并清除了桌面端在这台电脑上的登录。请在 Grok Build Desktop 里登录另一个账号，再回到这里点「添加账号」。",
        }),
      );
      await refresh();
      await openApp();
    },
    onError: (error) => {
      toast.error(extractErrorMessage(error) || String(error));
    },
  });

  const handleSwitch = async (accountId: string) => {
    const state = await authApi
      .grokbuildDesktopAccountLiveState()
      .catch(() => null);
    if (state?.running) {
      toast.error(
        t("authCenter.grokbuildDesktop.runningTitle", {
          defaultValue: "Grok Build Desktop 正在运行",
        }),
        {
          description: t("authCenter.grokbuildDesktop.runningBody", {
            defaultValue:
              "切换账号或登录另一个账号前，请先手动关闭 Grok Build Desktop 后再重试，否则桌面端退出时会写回旧登录。",
          }),
          closeButton: true,
        },
      );
      await refresh();
      return;
    }
    setDefaultAccount(accountId);
  };

  const confirmRemove = () => {
    const target = removeTarget;
    setRemoveTarget(null);
    if (target?.kind === "one") removeAccount(target.accountId);
  };

  const rows: GroupAccountRow[] = accounts.map((account) => {
    const plan = formatPlanLabel(account.plan);
    const date = signedInDate(account.authenticated_at, i18n.language);
    const details: React.ReactNode[] = [
      ...(plan ? [plan] : []),
      ...(date
        ? [
            t("authCenter.grokbuildDesktop.addedOn", {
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
      isDefault: defaultAccountId === account.id,
      needsReauth: false,
      users: accountUsers([account.id]),
    };
  });

  const liveNotice = live?.running ? (
    <Notice
      tone="neutral"
      title={t("authCenter.grokbuildDesktop.runningTitle", {
        defaultValue: "Grok Build Desktop 正在运行",
      })}
    >
      {t("authCenter.grokbuildDesktop.runningBody", {
        defaultValue:
          "切换账号或登录另一个账号前，请先手动关闭 Grok Build Desktop 后再重试，否则桌面端退出时会写回旧登录。",
      })}
    </Notice>
  ) : live?.signedIn && !live.recognized ? (
    <Notice
      tone="warning"
      title={t("authCenter.grokbuildDesktop.unrecognizedTitle", {
        defaultValue: "认不出 Grok Build Desktop 当前登录的账号",
      })}
    >
      {t("authCenter.grokbuildDesktop.unrecognizedBody", {
        defaultValue:
          "当前会话暂无法识别身份，切换账号前会自动将它原样暂存以免丢失。",
      })}
    </Notice>
  ) : live?.signedIn && live.recognized && !live.imported ? (
    <Notice
      tone="neutral"
      title={t("authCenter.grokbuildDesktop.notImportedTitle", {
        defaultValue: "桌面端当前登着 {{login}}，还没收录到这里。",
        login: live.uncollectedLogin ?? "Grok Build Desktop",
      })}
      actions={
        <Button
          type="button"
          variant="neutral"
          size="compact"
          disabled={importMutation.isPending}
          onClick={() => importMutation.mutate()}
        >
          {t("authCenter.grokbuildDesktop.importNow", {
            defaultValue: "收录",
          })}
        </Button>
      }
    />
  ) : notInstalled ? (
    <Notice
      tone="warning"
      title={t("authCenter.grokbuildDesktop.notInstalledTitle", {
        defaultValue: "未检测到 Grok Build Desktop",
      })}
    >
      {t("authCenter.grokbuildDesktop.notInstalledBody", {
        defaultValue:
          "没有在这台电脑上找到它的安装或登录记录。安装并登录后，回到这里点「添加账号」。",
      })}
    </Notice>
  ) : null;

  const addHintPanel = addHint && (
    <div className="mx-3 mb-3">
      <Notice
        tone="neutral"
        title={
          addHint === "already"
            ? t("authCenter.grokbuildDesktop.alreadyTitle", {
                defaultValue: "当前登录的账号已在列表里（副本已更新）",
              })
            : t("authCenter.grokbuildDesktop.signedOutTitle", {
                defaultValue: "Grok Build Desktop 当前没有登录",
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
                disabled={prepareMutation.isPending || Boolean(live?.running)}
                onClick={() => prepareMutation.mutate()}
              >
                {t("authCenter.grokbuildDesktop.prepareNewLogin", {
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
              {t("authCenter.grokbuildDesktop.openApp", {
                defaultValue: "打开 Grok Build Desktop",
              })}
            </Button>
          </>
        }
      >
        {addHint === "already"
          ? t("authCenter.grokbuildDesktop.alreadyBody", {
              defaultValue:
                "要添加另一个账号：先关闭 Grok Build Desktop，再点「登录另一个账号」（只清除这台电脑上的登录，不会在服务器端登出），在重新打开的桌面端里登录，然后回到这里点「添加账号」。",
            })
          : t("authCenter.grokbuildDesktop.signedOutBody", {
              defaultValue:
                "在 Grok Build Desktop 里登录后，回到这里点「添加账号」收录。",
            })}
      </Notice>
    </div>
  );

  return (
    <ManagedAccountsGroup
      slug="grokbuild-desktop"
      name="Grok Build Desktop"
      iconName="grok"
      help={t("authCenter.group.grokbuildDesktopHelp", {
        defaultValue:
          "Grok Build Desktop 的官方登录，和 Grok Build CLI 的 xAI 账号各自独立。CC Switch 不能替它登录，只能收录它当前登着的账号。要切换账号，先关闭桌面端，再在账号的「…」里选「切换 Grok Build Desktop 到这个账号」，或在 Grok Build 官方卡上联动它。快照只在这台电脑上有效，不会随云同步。",
      })}
      helpSide={helpSide}
      accounts={rows}
      status={isStatusError ? "error" : isStatusSuccess ? "ready" : "loading"}
      statusErrorText={t("authCenter.grokbuildDesktop.statusLoadFailed", {
        defaultValue: "无法读取 Grok Build Desktop 账号，请重试。",
      })}
      onRetryStatus={() => void refresh()}
      notice={liveNotice}
      emptyText={t("authCenter.grokbuildDesktop.empty", {
        defaultValue:
          "还没有 Grok Build Desktop 账号。先在桌面端登录，再点「添加账号」收录当前登录。",
      })}
      onAdd={() => importMutation.mutate()}
      chooser={addHintPanel || undefined}
      defaultLabel={t("authCenter.inUseBy", {
        defaultValue: "{{app}} 在用",
        app: "Grok Build Desktop",
      })}
      setDefaultLabel={t("authCenter.switchAppTo", {
        defaultValue: "切换 {{app}} 到这个账号",
        app: "Grok Build Desktop",
      })}
      onSetDefault={(accountId) => {
        void handleSwitch(accountId);
      }}
      canReauth={false}
      onReauth={() => {}}
      settingDefault={isSettingDefaultAccount}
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
        {t("authCenter.grokbuildDesktop.localOnly", {
          defaultValue:
            "快照只在这台电脑上有效（令牌受本机系统密钥保护），不会随云同步。",
        })}
      </p>
      <ManagedAccountRemoveDialog
        target={removeTarget}
        serviceName="Grok Build Desktop"
        users={
          removeTarget?.kind === "one"
            ? accountUsers([removeTarget.accountId])
            : []
        }
        othersRemain={accounts.length > 1}
        note={t("authCenter.grokbuildDesktop.removeNote", {
          defaultValue:
            "只删除 CC Switch 里的快照，不会让 Grok Build Desktop 退出登录。",
        })}
        pending={isRemovingAccount}
        onConfirm={confirmRemove}
        onCancel={() => setRemoveTarget(null)}
      />
    </ManagedAccountsGroup>
  );
}
