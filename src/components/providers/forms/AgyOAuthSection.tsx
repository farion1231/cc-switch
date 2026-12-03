import React from "react";
import { useTranslation } from "react-i18next";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Loader2 } from "lucide-react";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { authApi } from "@/lib/api";
import { readAuthOpenBrowser } from "@/lib/authLoginLink";
import {
  agyAuthStatusQuery,
  invalidateAgyLoginCaches,
} from "@/lib/query/subscription";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Notice } from "@/components/ui/notice";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { useManagedAuth } from "./hooks/useManagedAuth";
import { useManagedAccountUsers } from "./hooks/useManagedAccountUsers";
import {
  ManagedAccountRemoveDialog,
  type ManagedAccountRemoveTarget,
} from "./ManagedAccountRemoveDialog";
import {
  ManagedAccountsGroup,
  type GroupAccountRow,
} from "@/components/settings/auth/ManagedAccountsGroup";
import { signedInDate } from "@/components/settings/auth/accountDetails";
import { useAccountQuotaPlans } from "@/lib/query/accountPlans";
import { AgyAccountQuota } from "@/components/settings/auth/AccountQuota";
import { useAgyAccountSwitch } from "@/components/providers/useAgyOfficial";

/**
 * ACP 登录（`agy acp --login`）：Google 授权后把页面上的代码或回调地址粘贴进来，
 * 交给正在等待的 `agy acp --login` 进程完成登录。
 */
function AgyPasteBox({ flowId }: { flowId: string }) {
  const { t } = useTranslation();
  const [value, setValue] = React.useState("");
  const [submitting, setSubmitting] = React.useState(false);
  const [submitted, setSubmitted] = React.useState(false);
  const [submitError, setSubmitError] = React.useState<string | null>(null);

  const submit = async () => {
    const pasted = value.trim();
    if (!pasted || submitting) return;
    setSubmitting(true);
    setSubmitError(null);
    try {
      await authApi.agyAccountSubmitPaste(flowId, pasted);
      setSubmitted(true);
      setValue("");
    } catch (e) {
      const message = extractErrorMessage(e) || String(e);
      setSubmitError(message);
      toast.error(message);
    } finally {
      setSubmitting(false);
    }
  };

  if (submitted) {
    return (
      <span className="text-caption text-fg-2">
        {t("authCenter.agy.pasteSubmitted", {
          defaultValue: "已提交，正在完成登录…",
        })}
      </span>
    );
  }

  return (
    <div className="flex flex-col gap-1.5">
      <span className="text-caption text-fg-2">
        {t("authCenter.agy.pasteHint", {
          defaultValue:
            "把 Google 授权后页面上显示的代码，或浏览器地址栏里的完整回调地址粘贴到这里。",
        })}
      </span>
      <div className="flex items-center gap-2">
        <Input
          value={value}
          onChange={(event) => {
            setValue(event.target.value);
            if (submitError) setSubmitError(null);
          }}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              void submit();
            }
          }}
          spellCheck={false}
          autoComplete="off"
          className="h-8 flex-1 font-mono text-caption"
          aria-label={t("authCenter.agy.pasteLabel", {
            defaultValue: "授权代码或回调地址",
          })}
        />
        <Button
          type="button"
          variant="neutral"
          size="compact"
          disabled={!value.trim() || submitting}
          onClick={() => void submit()}
        >
          {submitting && (
            <Loader2 className="h-3.5 w-3.5 motion-safe:animate-spin" />
          )}
          {t("authCenter.agy.pasteSubmit", { defaultValue: "提交" })}
        </Button>
      </div>
      {submitError && (
        <span className="text-caption text-danger-text [overflow-wrap:anywhere]">
          {submitError}
        </span>
      )}
    </div>
  );
}

interface AgyOAuthSectionProps {
  /** 授权中心里最后一组的「?」向上弹 */
  helpSide?: "top" | "bottom";
}

/**
 * 授权中心的 Antigravity 账号组。agy 只有一份全局登录（系统钥匙串），「默认」就是 agy 现在
 * 登着的那个号；「切换」把选中的号写进去。在这里删账号只删 CC Switch 的副本，不让 agy 登出。
 * 「添加账号」优先走 `agy acp --login`（打开或复制 Google 授权页，粘贴代码/回调地址完成），
 * 旧版 agy 退回终端登录，未装 agy 但装了桌面端时走桌面端登录。查看状态不自动收录没见过的登录
 * （与其他应用默认不读取一致），钥匙串里登着没收录的号时提示用户点「收录当前账号」。额度只问得到 agy 当前登着的号。
 */
export const AgyOAuthSection: React.FC<AgyOAuthSectionProps> = ({
  helpSide,
}) => {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const {
    accounts,
    defaultAccountId,
    authStatus,
    isStatusSuccess,
    isStatusError,
    pollingState,
    deviceCode,
    error,
    lastCompletedLogin,
    isPolling,
    isAddingAccount,
    isRemovingAccount,
    addAccount,
    reauthAccount,
    retryAuth,
    removeAccount,
    cancelAuth,
    refetchStatus,
  } = useManagedAuth("agy_oauth");
  const { switchToAccount, switching } = useAgyAccountSwitch();
  // 钥匙串里登着还没收录的号：状态读取不自动收录，由用户点「收录」显式收进来
  const uncollectedLogin = authStatus?.uncollected_login ?? null;
  const importCurrent = useMutation({
    mutationFn: authApi.agyAccountImportCurrent,
    onSuccess: async (account) => {
      toast.success(
        t("authCenter.agy.imported", {
          defaultValue: "已收录 {{login}}。",
          login: account.login,
        }),
      );
      await refetchStatus();
      await invalidateAgyLoginCaches(queryClient);
    },
    onError: (e) => {
      toast.error(extractErrorMessage(e) || String(e));
    },
  });
  const notice = uncollectedLogin ? (
    <Notice
      title={t("authCenter.agy.uncollected", {
        defaultValue: "Antigravity 现在登着 {{login}}，还没收录到这里。",
        login: uncollectedLogin,
      })}
      actions={
        <Button
          type="button"
          variant="neutral"
          size="compact"
          disabled={importCurrent.isPending}
          onClick={() => importCurrent.mutate()}
        >
          {t("authCenter.agy.importCurrent", {
            defaultValue: "收录当前账号",
          })}
        </Button>
      }
    />
  ) : null;
  const accountUsers = useManagedAccountUsers("agy_oauth", defaultAccountId);
  const [removeTarget, setRemoveTarget] =
    React.useState<ManagedAccountRemoveTarget | null>(null);

  const accountLogin = (accountId: string) =>
    accounts.find((account) => account.id === accountId)?.login ?? accountId;

  const verificationUri = deviceCode?.verification_uri;
  const isAcpFlow =
    deviceCode?.login_surface === "acp" || Boolean(verificationUri);
  // 未找到 agy 但装了桌面端时走桌面端登录（后端 start_login_desktop：不动钥匙串，等桌面端登录）
  const desktopLogin = !isAcpFlow && deviceCode?.login_surface === "desktop";
  const linkOnly = React.useMemo(
    () => Boolean(verificationUri) && !readAuthOpenBrowser(),
    [verificationUri],
  );

  const confirmRemove = () => {
    const target = removeTarget;
    setRemoveTarget(null);
    // 这组没有「删除全部」，只会是单个账号
    if (target?.kind === "one") removeAccount(target.accountId);
  };

  // 第二行的套餐（额度查到才有）
  const plans = useAccountQuotaPlans(
    "agy_oauth",
    accounts.map((account) => account.id),
  );
  const rows: GroupAccountRow[] = accounts.map((account) => {
    const date = signedInDate(account.authenticated_at, i18n.language);
    return {
      id: account.id,
      login: account.login,
      avatarUrl: account.avatar_url,
      details: account.requires_reauth
        ? [
            t("authCenter.agy.reauthNote", {
              defaultValue: "登录凭据已失效，切不过去",
            }),
          ]
        : [
            plans[account.id],
            date
              ? t("authCenter.agy.addedOn", {
                  defaultValue: "{{date}}添加",
                  date,
                })
              : null,
          ].filter(Boolean),
      isDefault: defaultAccountId === account.id,
      needsReauth: account.requires_reauth,
      users: accountUsers([account.id]),
      quota: account.requires_reauth ? undefined : (
        <AgyAccountQuota
          accountId={account.id}
          login={account.login}
          isCurrent={defaultAccountId === account.id}
        />
      ),
    };
  });

  return (
    <ManagedAccountsGroup
      slug="agy"
      name="Antigravity"
      iconName="antigravity"
      help={t("authCenter.group.agyHelp", {
        defaultValue:
          "Antigravity 桌面端与 CLI（agy）共用的官方登录。同时只能登录一个号，「切换」会把选中的账号写进去并清理桌面端状态，重新打开后即生效。「添加账号」会通过 agy 在应用内获取登录链接并由你在浏览器完成授权（旧版 agy 会打开终端；没装 agy 但装了桌面端时，会打开桌面端让你在里面登录）。额度仅在手动刷新时用 agy 自己的 /usage 查，只查得到当前登着的号，其他号显示切走前最后一次查到的。",
      })}
      helpSide={helpSide}
      accounts={rows}
      status={isStatusError ? "error" : isStatusSuccess ? "ready" : "loading"}
      statusErrorText={t("authCenter.agy.statusLoadFailed", {
        defaultValue: "无法读取 Antigravity 账号，请重试。",
      })}
      onRetryStatus={() => void refetchStatus()}
      notice={notice}
      emptyText={t("authCenter.agy.empty", {
        defaultValue:
          "还没有 Antigravity 账号。点「添加账号」在 agy 里登录，或收录 Antigravity 当前登录的号。",
      })}
      onAdd={addAccount}
      defaultLabel={t("authCenter.inUseBy", {
        defaultValue: "{{app}} 在用",
        app: "Antigravity",
      })}
      setDefaultLabel={t("authCenter.switchAppTo", {
        defaultValue: "切换 {{app}} 到这个账号",
        app: "Antigravity",
      })}
      canReauth
      onReauth={reauthAccount}
      onSetDefault={(accountId) =>
        void switchToAccount(accountId, accountLogin(accountId))
      }
      settingDefault={switching}
      onRemove={(accountId, login) =>
        setRemoveTarget({ kind: "one", accountId, login })
      }
      removing={isRemovingAccount}
      login={{
        starting: isAddingAccount && !isPolling,
        polling: isPolling,
        pollingState,
        deviceCode,
        error,
        completedLogin: lastCompletedLogin,
        onCancel: cancelAuth,
        onRetry: retryAuth,
        pendingNote: isAcpFlow
          ? linkOnly
            ? t("authCenter.agy.acpLinkNote", {
                defaultValue:
                  "登录链接已复制。在你要用的浏览器里打开，完成 Google 授权后把页面上的代码或回调地址粘贴到下方。",
              })
            : t("authCenter.agy.acpBrowserNote", {
                defaultValue:
                  "已在浏览器打开 Google 登录页，完成授权后把页面上的代码或回调地址粘贴到下方。",
              })
          : desktopLogin
            ? t("authCenter.agy.pendingNoteDesktop", {
                defaultValue:
                  "未检测到 agy CLI，已改用桌面端登录：请在 Antigravity 桌面端登录要添加的账号（当前登录不受影响），完成后这里会自动收录。同一个号重登不算新号，先在桌面端退出再登录。",
              })
            : t("authCenter.agy.pendingNote", {
                defaultValue:
                  "已在终端打开 agy（当前登录已暂存），请按提示登录要添加的账号，完成后这里会自动收录。取消将恢复原来的登录。",
              }),
        ...(isAcpFlow
          ? {
              extra: deviceCode ? (
                <AgyPasteBox
                  key={deviceCode.device_code}
                  flowId={deviceCode.device_code}
                />
              ) : undefined,
            }
          : {
              reopenLabel: desktopLogin
                ? t("authCenter.agy.openDesktop", {
                    defaultValue: "打开 Antigravity",
                  })
                : t("authCenter.agy.reopenTerminal", {
                    defaultValue: "重新打开终端",
                  }),
              onReopen: desktopLogin
                ? () => {
                    authApi.agyAccountOpenDesktop().catch((e: unknown) => {
                      toast.error(extractErrorMessage(e) || String(e));
                    });
                  }
                : () => {
                    authApi
                      .agyAccountOpenLoginTerminal()
                      .catch((e: unknown) => {
                        toast.error(extractErrorMessage(e) || String(e));
                      });
                  },
            }),
      }}
    >
      <ManagedAccountRemoveDialog
        target={removeTarget}
        serviceName="Antigravity"
        users={
          removeTarget
            ? accountUsers(
                removeTarget.kind === "one"
                  ? [removeTarget.accountId]
                  : removeTarget.accountIds,
              )
            : []
        }
        othersRemain={accounts.length > 1}
        note={t("authCenter.agy.removeNote", {
          defaultValue: "不会让 agy 退出登录：agy 现在登着的号删掉后仍然可用。",
        })}
        pending={isRemovingAccount}
        onConfirm={confirmRemove}
        onCancel={() => setRemoveTarget(null)}
      />
    </ManagedAccountsGroup>
  );
};

interface AgyAccountSelectProps {
  value: string | null;
  onChange: (accountId: string | null) => void;
}

/**
 * 绑定变更在保存时生效。没绑定账号的卡跟着 agy 当前登录。
 */
export function AgyAccountSelect({ value, onChange }: AgyAccountSelectProps) {
  const { t } = useTranslation();
  const { data } = useQuery(agyAuthStatusQuery);
  const accounts = data?.accounts ?? [];
  const activeAccount = accounts.find(
    (account) => account.id === data?.default_account_id,
  );
  const inUse = t("authCenter.inUseBy", { app: "Antigravity" });
  // 绑的号在这台电脑上不存在（别的设备同步来的、或已删掉）时也要显示出来，别悄悄改成「跟随」
  const missing = value !== null && !accounts.some((a) => a.id === value);

  return (
    <div className="space-y-2">
      <div className="flex min-w-0 items-center justify-between gap-2">
        <Label htmlFor="agy-account">
          {t("provider.form.agy.account", { defaultValue: "账号" })}
        </Label>
        {activeAccount && (
          <span
            className="truncate text-caption text-fg-2"
            title={activeAccount.login}
          >
            {inUse} · {activeAccount.login}
          </span>
        )}
      </div>
      <Select
        value={value ?? FOLLOW}
        onValueChange={(next) => {
          // Radix Select 在表单里可能回报空串，忽略
          if (!next) return;
          onChange(next === FOLLOW ? null : next);
        }}
      >
        <SelectTrigger id="agy-account">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          <SelectItem value={FOLLOW}>
            {t("provider.form.agy.accountFollow", {
              defaultValue: "跟随 agy 当前登录",
            })}
          </SelectItem>
          {accounts.map((account) => (
            <SelectItem
              key={account.id}
              value={account.id}
              disabled={account.requires_reauth}
            >
              {account.login}
            </SelectItem>
          ))}
          {missing && (
            <SelectItem value={value}>
              {t("provider.form.agy.accountMissing", {
                defaultValue: "不在这台电脑上的账号",
              })}
            </SelectItem>
          )}
        </SelectContent>
      </Select>
      <p className="text-caption text-fg-2">
        {t("provider.form.agy.accountHelp", {
          defaultValue:
            "保存新的绑定账号后，新开的 agy 会使用它。用这张卡打开终端时也会切回绑定账号。账号在授权中心添加。",
        })}
      </p>
    </div>
  );
}

const FOLLOW = "__follow__";
