import { useEffect, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Notice } from "@/components/ui/notice";
import {
  qoderApi,
  qoderKeys,
  type QoderAccount,
  type QoderAuthStatus,
} from "@/lib/api/qoder";
import type { QoderEdition } from "@/config/qoder";
import { extractErrorMessage } from "@/utils/errorUtils";
import { deliverLoginLink } from "@/lib/authLoginLink";
import { toast } from "@/lib/toast";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import {
  ManagedAccountsGroup,
  type GroupAccountRow,
  type GroupLoginFlow,
} from "@/components/settings/auth/ManagedAccountsGroup";

const APP_NAME = APP_DISPLAY_NAME.qoder;

const accountLabel = (account: QoderAccount) =>
  account.username || account.email || "Qoder";

type LoginState =
  | { phase: "idle" | "starting" | "polling" }
  | { phase: "error"; error: string }
  | {
      phase: "success";
      completed: NonNullable<GroupLoginFlow["completedLogin"]>;
    };

interface QoderAccountLoginProps {
  edition: QoderEdition;
  helpSide?: "top" | "bottom";
}

/**
 * 授权中心的 Qoder 账号组（和其他服务同一套画法）：设置里选的那个版本（国际版 / 国内版各一套
 * 账号）。看状态只刷新已收录的号；Qoder 里登录了还没收录的号，用户点「收录」才收录。
 * 删除只从 CC Switch 移除，不替 Qoder 登出。
 */
export function QoderAccountLogin({
  edition,
  helpSide,
}: QoderAccountLoginProps) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const auth = useQuery({
    queryKey: qoderKeys.auth(edition),
    queryFn: () => qoderApi.getAuthStatus(),
    retry: false,
    staleTime: 30_000,
    // 和供应商页的官方卡一样：装好 CLI、Qoder 里 /login 换号后自己跟上
    refetchInterval: 30_000,
  });
  const [flowId, setFlowId] = useState<string | null>(null);
  const [login, setLogin] = useState<LoginState>({ phase: "idle" });
  const [deleting, setDeleting] = useState<QoderAccount | null>(null);
  const generation = useRef(0);
  const activeFlow = useRef<string | null>(null);
  const openedFlow = useRef<string | null>(null);
  const completedFlow = useRef<string | null>(null);
  // 失败后「重试」重新发起的那次登录（重新登录某个号时带着它的 id）
  const lastTarget = useRef<string | undefined>(undefined);
  const progress = useQuery({
    queryKey: qoderKeys.login(edition, flowId),
    queryFn: () => qoderApi.pollLogin(flowId!),
    enabled: Boolean(flowId),
    refetchInterval: 1500,
    retry: false,
    gcTime: 0,
  });

  // 每个收录的账号在供应商页有一张官方卡，登录、切号、删号后卡片跟着变
  const applyStatus = async (status: QoderAuthStatus) => {
    queryClient.setQueryData(qoderKeys.auth(edition), status);
    await queryClient.invalidateQueries({ queryKey: ["providers", "qoder"] });
  };

  useEffect(
    () => () => {
      generation.current += 1;
      const id = activeFlow.current;
      activeFlow.current = null;
      if (id) void qoderApi.cancelLogin(id).catch(() => {});
    },
    [edition],
  );

  useEffect(() => {
    if (!flowId) return;
    const result = progress.data;
    if (
      result?.authUrl &&
      !result.complete &&
      !result.error &&
      !progress.error &&
      openedFlow.current !== flowId
    ) {
      openedFlow.current = flowId;
      // 和其他服务一样按授权中心「登录时自动打开浏览器」：关掉时只复制登录链接
      void deliverLoginLink(result.authUrl, t);
    }
    if (result?.error || progress.error) {
      setLogin({
        phase: "error",
        error: result?.error || extractErrorMessage(progress.error),
      });
      setFlowId(null);
      activeFlow.current = null;
      void qoderApi.cancelLogin(flowId).catch(() => {});
      return;
    }
    if (result?.complete && completedFlow.current !== flowId) {
      completedFlow.current = flowId;
      const current = generation.current;
      setFlowId(null);
      void (async () => {
        try {
          await qoderApi.cancelLogin(flowId);
          if (current !== generation.current) return;
          activeFlow.current = null;
          const status = await qoderApi.getAuthStatus();
          if (current !== generation.current) return;
          await applyStatus(status);
          if (current !== generation.current) return;
          const account = status.accounts?.find(
            (item) => item.id === result.accountId,
          );
          if (!account) throw new Error(t("qoder.loginNotConfirmed"));
          setLogin({
            phase: "success",
            completed: {
              account: { id: account.id, login: accountLabel(account) },
              created: lastTarget.current === undefined,
            },
          });
        } catch (cause) {
          if (current === generation.current)
            setLogin({ phase: "error", error: extractErrorMessage(cause) });
        }
      })();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [edition, flowId, progress.data, progress.error, queryClient, t]);

  const start = async (accountId?: string) => {
    const current = ++generation.current;
    lastTarget.current = accountId;
    setLogin({ phase: "starting" });
    try {
      const id = await qoderApi.startLogin(accountId);
      if (current !== generation.current) {
        await qoderApi.cancelLogin(id);
        return;
      }
      activeFlow.current = id;
      setFlowId(id);
      setLogin({ phase: "polling" });
    } catch (cause) {
      if (current === generation.current)
        setLogin({ phase: "error", error: extractErrorMessage(cause) });
    }
  };

  const cancel = async () => {
    generation.current += 1;
    const id = activeFlow.current;
    activeFlow.current = null;
    setFlowId(null);
    setLogin({ phase: "idle" });
    if (!id) return;
    try {
      await qoderApi.cancelLogin(id);
    } catch (cause) {
      toast.error(extractErrorMessage(cause));
    }
    // 取消时登录可能刚好完成、账号已经收进来了
    void auth.refetch();
  };

  const onError = (cause: unknown) => {
    toast.error(extractErrorMessage(cause));
  };
  const select = useMutation({
    mutationFn: (accountId: string) => qoderApi.useAccount(accountId),
    onSuccess: applyStatus,
    onError,
  });
  const collect = useMutation({
    mutationFn: () => qoderApi.importCurrentAccount(),
    onSuccess: applyStatus,
    onError,
  });
  // 删除失败的原因留在确认框里，可以直接再点一次
  const remove = useMutation({
    mutationFn: (accountId: string) => qoderApi.deleteAccount(accountId),
    onSuccess: async (status) => {
      await applyStatus(status);
      setDeleting(null);
    },
  });

  const accounts = auth.data?.accounts ?? [];
  const installed = auth.data?.installed ?? false;
  const uncollected = auth.data?.uncollectedLogin;

  const rows: GroupAccountRow[] = accounts.map((account) => {
    const login = accountLabel(account);
    return {
      id: account.id,
      login,
      details: [
        account.email !== login ? account.email : null,
        account.plan,
      ].filter(Boolean),
      isDefault: account.isCurrent,
      needsReauth: false,
      users: [],
    };
  });

  const notice = uncollected ? (
    <Notice
      title={t("qoder.uncollectedLogin", { name: uncollected })}
      actions={
        <Button
          type="button"
          variant="neutral"
          size="compact"
          disabled={collect.isPending}
          onClick={() => collect.mutate()}
        >
          {t("qoder.collectAccount")}
        </Button>
      }
    >
      {t("qoder.uncollectedLoginHint")}
    </Notice>
  ) : auth.data?.loggedIn && accounts.length === 0 ? (
    // Qoder 用环境变量里的凭据登着：收录不了，只说明现在是谁
    <Notice
      title={t("qoder.loggedInAs", {
        name: auth.data.email || auth.data.username || "Qoder",
      })}
    >
      {auth.data.plan}
    </Notice>
  ) : undefined;

  const authUrl = flowId ? progress.data?.authUrl : null;

  return (
    <ManagedAccountsGroup
      slug="qoder"
      name={APP_NAME}
      iconName="qoder"
      help={t("authCenter.group.qoderHelp", { app: APP_NAME })}
      helpSide={helpSide}
      subtitle={t("qoder.editionHint", {
        edition: t(
          edition === "cn" ? "qoder.chinaEdition" : "qoder.globalEdition",
        ),
      })}
      accounts={rows}
      status={auth.isError ? "error" : auth.isSuccess ? "ready" : "loading"}
      statusErrorText={
        extractErrorMessage(auth.error) || t("qoder.statusFailed")
      }
      onRetryStatus={() => void auth.refetch()}
      notice={notice}
      loginDisabledReason={
        auth.data && !installed ? t("qoder.loginInstallRequired") : undefined
      }
      emptyText={t("authCenter.empty", { service: APP_NAME })}
      onAdd={() => void start()}
      defaultLabel={t("authCenter.inUseBy", { app: APP_NAME })}
      setDefaultLabel={t("authCenter.switchAppTo", { app: APP_NAME })}
      onSetDefault={(accountId) => select.mutate(accountId)}
      // 切号会覆盖 Qoder 现在的登录：有没收录的号时先收录（上面的提示写了原因），免得它丢掉
      settingDefault={select.isPending || !installed || Boolean(uncollected)}
      canReauth
      onReauth={(accountId) => void start(accountId)}
      onRemove={(accountId) => {
        remove.reset();
        setDeleting(accounts.find((item) => item.id === accountId) ?? null);
      }}
      removing={remove.isPending}
      login={{
        starting: login.phase === "starting",
        polling: login.phase === "polling",
        pollingState: login.phase === "starting" ? "idle" : login.phase,
        // Qoder 没有验证码，只有登录链接
        deviceCode: authUrl
          ? { user_code: "", verification_uri: authUrl }
          : null,
        error: login.phase === "error" ? login.error : null,
        completedLogin: login.phase === "success" ? login.completed : null,
        onCancel: () => void cancel(),
        onRetry: () => void start(lastTarget.current),
      }}
    >
      <ConfirmDialog
        isOpen={Boolean(deleting)}
        title={t("authCenter.removeAccount")}
        message={
          t(
            deleting?.isCurrent
              ? "qoder.deleteCurrentAccountConfirm"
              : "qoder.deleteAccountConfirm",
            { name: deleting ? accountLabel(deleting) : "" },
          ) + (remove.error ? `\n\n${extractErrorMessage(remove.error)}` : "")
        }
        confirmText={t("common.delete")}
        pending={remove.isPending}
        onConfirm={() => {
          if (deleting) remove.mutate(deleting.id);
        }}
        onCancel={() => {
          if (!remove.isPending) setDeleting(null);
        }}
      />
    </ManagedAccountsGroup>
  );
}
