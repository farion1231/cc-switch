import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { toast } from "@/lib/toast";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import {
  ManagedAccountsGroup,
  type GroupAccountRow,
} from "@/components/settings/auth/ManagedAccountsGroup";
import { QuotaRefreshCell } from "@/components/settings/auth/AccountQuota";
import {
  dshApi,
  type DshAccountStatus,
  type DshLoginStart,
  type DshWallet,
} from "@/lib/api/dsh";
import { deliverLoginLink } from "@/lib/authLoginLink";
import { extractErrorMessage } from "@/utils/errorUtils";
import { useQuotaPolicy } from "@/lib/query/quotaPolicy";
import { ProviderIconBox } from "@/components/ProviderIconBox";
import { resolveProviderIcon } from "@/utils/providerIcon";
import { CardChipBadge } from "./ProviderCard";
import { ProviderCardActions } from "./ProviderCardActions";
import type { CardChip } from "./presentation";

/** 授权中心和两个 DeepSeek Harness 供应商页共用一份查询：登录本来就是 Web / Desktop 共用的 */
export const DSH_ACCOUNT_STATUS_KEY = ["dsh-account-status"] as const;

let dshForceRefreshEpoch = 0;

/** 授权中心「全部刷新」时调用：只手动查询时，下一次查询也去平台查资料和余额。 */
export function markDshForceRefresh() {
  dshForceRefreshEpoch += 1;
}

/**
 * 登录状态，自动查询时连同资料和余额。余额算官方额度：只手动查询时只读本机登录，
 * 点 ↻ 或「全部刷新」才去平台查。
 */
export function useDshAccountStatus(enabled = true) {
  const queryClient = useQueryClient();
  const { autoAllowed, manualOnly } = useQuotaPolicy();
  const force = useRef(false);
  const seenForceEpoch = useRef(dshForceRefreshEpoch);
  const query = useQuery({
    queryKey: DSH_ACCOUNT_STATUS_KEY,
    queryFn: async () => {
      const remote =
        autoAllowed ||
        force.current ||
        seenForceEpoch.current !== dshForceRefreshEpoch;
      force.current = false;
      seenForceEpoch.current = dshForceRefreshEpoch;
      const next = await dshApi.accountStatus(remote);
      if (remote || !next.signedIn) return next;
      const prev = queryClient.getQueryData<DshAccountStatus>(
        DSH_ACCOUNT_STATUS_KEY,
      );
      // 同一登录则留下一次 ↻ 的资料和余额，避免本机刷新把它们冲掉
      return prev?.signedIn &&
        prev.queried &&
        prev.grantFingerprint &&
        prev.grantFingerprint === next.grantFingerprint
        ? {
            ...next,
            profile: prev.profile,
            wallets: prev.wallets,
            bonusWallets: prev.bonusWallets,
            queried: true,
            error: prev.error,
            expired: prev.expired,
          }
        : next;
    },
    // 只手动查询时本机登录立刻算过期：切回窗口或重新挂载就会重读，登入登出能马上看到。
    // 余额仍靠下面把同一登录的上次 ↻ 结果补回去，不会被本机刷新冲掉。
    staleTime: manualOnly ? 0 : 60_000,
    refetchOnWindowFocus: true,
    enabled: enabled && (autoAllowed || manualOnly),
  });
  // 开关重新打开后查询本来就是 enabled，60 秒内不会自动重查，行会一直停在「点刷新查询额度」。
  useEffect(() => {
    if (autoAllowed && query.data?.signedIn && query.data.queried === false) {
      void query.refetch();
    }
  }, [autoAllowed, query.data?.signedIn, query.data?.queried, query.refetch]);
  const refresh = () => {
    force.current = true;
    return query.refetch();
  };
  return { ...query, refresh };
}

const CURRENCY_SYMBOL: Record<string, string> = { CNY: "¥", USD: "$" };

function formatWallet({ currency, balance }: DshWallet): string {
  const amount = Number(balance);
  const text = Number.isFinite(amount) ? amount.toFixed(2) : balance;
  const symbol = CURRENCY_SYMBOL[currency];
  return symbol ? `${symbol}${text}` : `${text} ${currency}`;
}

export function accountName(
  status: DshAccountStatus,
  fallback: string,
): string {
  return status.profile?.name ?? status.profile?.contact ?? fallback;
}

/**
 * 右侧额度列：余额一行、赠金一行（DeepSeek Harness 也分开显示，免得把赠金当成充值），
 * 写在别的服务「剩余 xx%」那一格的位置；刷新用各服务共用的「x 分钟前 ↻」。
 */
function DshBalance({
  login,
  status,
  queriedAt,
  loading,
  onRefresh,
}: {
  login: string;
  status: DshAccountStatus;
  queriedAt: number | null;
  loading: boolean;
  onRefresh: () => void;
}) {
  const { t } = useTranslation();
  const wallets = status.wallets.map(formatWallet).join(" · ");
  const bonus = status.bonusWallets.map(formatWallet).join(" · ");
  const cell = "max-w-[220px] truncate text-caption tabular-nums";
  return (
    <>
      <div className="flex min-w-0 shrink-0 flex-col items-end justify-center gap-0.5 text-end">
        {!status.queried ? (
          <span className={`${cell} text-fg-3`}>{t("quota.manualIdle")}</span>
        ) : status.error ? (
          <span className={`${cell} text-fg-3`}>
            {t("dsh.account.balanceFailed")}
          </span>
        ) : (
          <>
            <span className={`${cell} text-fg-1`}>
              {t("dsh.account.balance", { amount: wallets || "—" })}
            </span>
            {bonus && (
              <span className={`${cell} text-fg-2`}>
                {t("dsh.account.bonus", { amount: bonus })}
              </span>
            )}
          </>
        )}
      </div>
      <QuotaRefreshCell
        login={login}
        queriedAt={queriedAt}
        loading={loading}
        onRefresh={onRefresh}
      />
    </>
  );
}

const POLL_INTERVAL_MS = 2_000;

/**
 * 浏览器登录：后端起本机回调、向平台登记，这里打开授权页并轮询，直到登录写进共用的凭据文件。
 */
function useDshLogin(onSignedIn: () => void) {
  const { t } = useTranslation();
  const [flow, setFlow] = useState<DshLoginStart | null>(null);
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const flowRef = useRef<DshLoginStart | null>(null);
  flowRef.current = flow;

  const start = useCallback(async () => {
    setError(null);
    setStarting(true);
    try {
      const next = await dshApi.loginStart();
      setFlow(next);
      void deliverLoginLink(next.authUrl, t);
    } catch (e) {
      setFlow(null);
      setError(extractErrorMessage(e) || t("dsh.account.signInFailed"));
    } finally {
      setStarting(false);
    }
  }, [t]);

  const cancel = useCallback(() => {
    const current = flowRef.current;
    if (current) void dshApi.loginCancel(current.flowId).catch(() => {});
    setFlow(null);
    setError(null);
  }, []);

  useEffect(() => {
    if (!flow || error) return;
    const timer = window.setInterval(() => {
      dshApi
        .loginPoll(flow.flowId)
        .then((done) => {
          if (!done || flowRef.current?.flowId !== flow.flowId) return;
          setFlow(null);
          toast.success(t("dsh.account.signedIn"));
          onSignedIn();
        })
        .catch((e) =>
          setError(extractErrorMessage(e) || t("dsh.account.signInFailed")),
        );
    }, POLL_INTERVAL_MS);
    return () => window.clearInterval(timer);
  }, [flow, error, onSignedIn, t]);

  // 离开页面时撤下还在等的登录，本机回调端口随之关闭
  useEffect(
    () => () => {
      const current = flowRef.current;
      if (current) void dshApi.loginCancel(current.flowId).catch(() => {});
    },
    [],
  );

  return {
    start,
    login: {
      starting,
      polling: Boolean(flow) && !error,
      pollingState: error
        ? ("error" as const)
        : flow
          ? ("polling" as const)
          : ("idle" as const),
      // 没有验证码：等待块只显示「在浏览器里继续」和打开授权页的按钮
      deviceCode: flow
        ? { user_code: "", verification_uri: flow.authUrl }
        : null,
      error,
      onCancel: cancel,
      onRetry: () => void start(),
    },
  };
}

interface DshAccountLoginProps {
  helpSide?: "top" | "bottom";
}

/**
 * 授权中心的 DeepSeek 账号组。登录和 DeepSeek Harness Web 走同一套浏览器授权，结果写进
 * `$DSH_HOME/.credentials.yaml`，Web 与 Desktop 共用（运行中的 DeepSeek Harness 会自动重新读取）；
 * 这里显示账号和余额，可以退出（两端同时退出）。
 */
export function DshAccountLogin({ helpSide }: DshAccountLoginProps) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const status = useDshAccountStatus();
  const [confirmSignOut, setConfirmSignOut] = useState(false);
  const refreshStatus = useCallback(
    () =>
      void queryClient.invalidateQueries({ queryKey: DSH_ACCOUNT_STATUS_KEY }),
    [queryClient],
  );
  const { start, login } = useDshLogin(refreshStatus);
  const signOut = useMutation({
    mutationFn: dshApi.accountSignOut,
    onSuccess: async () => {
      setConfirmSignOut(false);
      await queryClient.invalidateQueries({ queryKey: DSH_ACCOUNT_STATUS_KEY });
    },
    onError: (error) =>
      toast.error(t("dsh.account.signOutFailed"), {
        description: extractErrorMessage(error) || undefined,
      }),
  });

  const data = status.data;
  const name = data ? accountName(data, t("dsh.account.unnamed")) : "";
  const rows: GroupAccountRow[] =
    data?.signedIn === true
      ? [
          {
            id: "default",
            login: name,
            avatarUrl: data.profile?.avatarUrl,
            details: data.expired
              ? [t("dsh.account.expired")]
              : [
                  data.profile?.name ? data.profile.contact : null,
                  t("dsh.account.shared"),
                ].filter(Boolean),
            isDefault: false,
            needsReauth: data.expired,
            users: [],
            quota: data.expired ? undefined : (
              <DshBalance
                login={name}
                status={data}
                queriedAt={data.queried ? status.dataUpdatedAt : null}
                loading={status.isFetching}
                onRefresh={() => void status.refresh()}
              />
            ),
            removeLabel: t("dsh.account.signOut"),
          },
        ]
      : [];

  return (
    <ManagedAccountsGroup
      slug="dsh"
      name="DeepSeek Harness"
      iconName="deepseek"
      help={t("dsh.account.help")}
      helpSide={helpSide}
      accounts={rows}
      status={status.isError ? "error" : status.isSuccess ? "ready" : "loading"}
      statusErrorText={t("dsh.account.statusFailed")}
      onRetryStatus={() => void status.refetch()}
      emptyText={t("dsh.account.empty")}
      onAdd={() => void start()}
      canReauth
      reauthOnlyWhenExpired
      onReauth={() => void start()}
      settingDefault={false}
      onRemove={() => setConfirmSignOut(true)}
      removing={signOut.isPending}
      login={login}
    >
      <ConfirmDialog
        isOpen={confirmSignOut}
        title={t("dsh.account.signOut")}
        message={t("dsh.account.signOutConfirm", { name })}
        pending={signOut.isPending}
        confirmText={t("dsh.account.signOut")}
        onConfirm={() => signOut.mutate()}
        onCancel={() => setConfirmSignOut(false)}
      />
    </ManagedAccountsGroup>
  );
}

/**
 * DeepSeek Harness 供应商页「已添加」里的官方账号卡：登录了才有。账号下的模型由 DeepSeek Harness
 * 自带的账号插件提供，不写进 profile，所以这张卡不是供应商行，也不能移除；登录、退出在授权中心。
 */
export function DshAccountCard({ status }: { status: DshAccountStatus }) {
  const { t } = useTranslation();
  const name = accountName(status, t("dsh.account.unnamed"));
  const chips: CardChip[] = [
    {
      key: "official",
      label: t("providerCard.chip.official"),
      tone: "outline",
    },
  ];
  if (status.expired) {
    chips.push({
      key: "expired",
      label: t("dsh.account.expiredChip"),
      tone: "warning",
      title: t("dsh.account.expired"),
    });
  }
  const balance = status.wallets.map(formatWallet).join(" · ");
  return (
    <div
      data-tour="provider-card"
      className="group relative rounded-panel border border-border bg-surface transition-[border-color,box-shadow,background-color] duration-150 hover:border-border-strong hover:shadow-v7-sm"
    >
      <div className="flex min-h-[58px] items-center gap-3 py-2.5 pe-3 ps-2">
        <span className="w-4 shrink-0" />
        <ProviderIconBox
          icon={resolveProviderIcon("dsh", "deepseek")}
          name={name}
          className="bg-white text-neutral-900"
          fallbackClassName="bg-transparent text-neutral-600"
        />
        <div className="min-w-0 flex-1">
          <div className="flex min-w-0 items-center gap-1.5">
            <h3
              className="m-0 min-w-0 truncate text-strong text-fg-1"
              title={name}
            >
              {name}
            </h3>
            {chips.map((chip) => (
              <CardChipBadge key={chip.key} chip={chip} />
            ))}
          </div>
          <div className="mt-0.5 truncate text-caption text-fg-2">
            {t("dsh.account.cardSubtitle")}
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-3">
          {balance && !status.error && !status.expired && (
            <span className="max-w-[208px] truncate text-caption tabular-nums text-fg-2">
              {t("dsh.account.balance", { amount: balance })}
            </span>
          )}
          <ProviderCardActions
            providerName={name}
            presentation={{
              buttons: [],
              chips,
              editDisabledReason: t("dsh.account.editDisabled"),
              deleteDisabledReason: t("dsh.account.managedHint"),
            }}
            onEdit={() => undefined}
            onDelete={() => undefined}
          />
        </div>
      </div>
    </div>
  );
}
