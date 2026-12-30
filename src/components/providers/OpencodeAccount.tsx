import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { toast } from "@/lib/toast";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Notice } from "@/components/ui/notice";
import { Button } from "@/components/ui/button";
import {
  ManagedAccountsGroup,
  type GroupAccountRow,
} from "@/components/settings/auth/ManagedAccountsGroup";
import { OpencodeAccountQuota } from "@/components/settings/auth/AccountQuota";
import {
  opencodeOAuthApi,
  type OpencodeLoginStart,
  type OpencodeOAuthAccount,
} from "@/lib/api/opencodeOAuth";
import { deliverLoginLink } from "@/lib/authLoginLink";
import { refreshAdditiveLiveState } from "@/lib/query/additiveLiveState";
import { useAccountQuotaPlans } from "@/lib/query/accountPlans";
import { useOpencodeAccountQuota } from "@/lib/query/subscription";
import { extractErrorMessage } from "@/utils/errorUtils";
import { ProviderIconBox } from "@/components/ProviderIconBox";
import { SubscriptionQuotaView } from "@/components/SubscriptionQuotaFooter";
import { useQuotaDisplay } from "@/components/quota/useQuotaDisplay";
import { resolveProviderIcon } from "@/utils/providerIcon";
import { CardChipBadge } from "./ProviderCard";
import { ProviderCardActions } from "./ProviderCardActions";
import type { CardChip } from "./presentation";

export const OPENCODE_OAUTH_STATUS_KEY = ["opencode-oauth-status"] as const;

export function useOpencodeOAuthStatus(enabled = true) {
  return useQuery({
    queryKey: OPENCODE_OAUTH_STATUS_KEY,
    queryFn: opencodeOAuthApi.status,
    staleTime: 30_000,
    refetchOnWindowFocus: true,
    enabled,
  });
}

function useInvalidateOpencodeAuth() {
  const queryClient = useQueryClient();
  return useCallback(
    async (options?: { resetQuotaAccountId?: string | null }) => {
      const quotaTask =
        options?.resetQuotaAccountId !== undefined
          ? queryClient.resetQueries({
              queryKey: options.resetQuotaAccountId
                ? ["opencode_oauth", "quota", options.resetQuotaAccountId]
                : ["opencode_oauth", "quota"],
            })
          : queryClient.invalidateQueries({
              queryKey: ["opencode_oauth", "quota"],
            });
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: OPENCODE_OAUTH_STATUS_KEY }),
        quotaTask,
        queryClient.invalidateQueries({ queryKey: ["providers", "opencode"] }),
        refreshAdditiveLiveState(queryClient, "opencode"),
      ]);
    },
    [queryClient],
  );
}

function formatAccountDisplayName(
  account: OpencodeOAuthAccount | null,
): string {
  if (!account) return "OpenCode";
  if (account.email && account.orgName && account.orgName !== account.email) {
    return `${account.email} (${account.orgName})`;
  }
  return account.email || account.label || "OpenCode";
}

export function useOpencodeOAuth() {
  const { t } = useTranslation();
  const status = useOpencodeOAuthStatus(true);
  const invalidate = useInvalidateOpencodeAuth();
  const [flow, setFlow] = useState<OpencodeLoginStart | null>(null);
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [retryable, setRetryable] = useState(false);
  const [lastTargetId, setLastTargetId] = useState<string | undefined>(
    undefined,
  );
  const flowRef = useRef<OpencodeLoginStart | null>(null);
  flowRef.current = flow;
  const pollDelayRef = useRef(5000);

  const start = useCallback(
    async (accountId?: string) => {
      setError(null);
      setRetryable(false);
      setLastTargetId(accountId);
      setStarting(true);
      try {
        const next = await opencodeOAuthApi.start(accountId);
        pollDelayRef.current = Math.max(next.interval || 5, 2) * 1000;
        setFlow(next);
        void deliverLoginLink(next.verificationUri, t);
      } catch (e) {
        setFlow(null);
        setError(extractErrorMessage(e) || t("opencode.oauth.signInFailed"));
      } finally {
        setStarting(false);
      }
    },
    [t],
  );

  const cancel = useCallback(() => {
    const current = flowRef.current;
    if (current) {
      void opencodeOAuthApi.cancel(current.flowId).catch(() => {});
    }
    setFlow(null);
    setError(null);
    setRetryable(false);
  }, []);

  const retry = useCallback(() => {
    setError(null);
    setRetryable(false);
  }, []);

  useEffect(() => {
    if (!flow || error) return;
    let active = true;
    let timer = 0;

    const tick = () => {
      opencodeOAuthApi
        .poll(flow.flowId)
        .then((res) => {
          if (!active || flowRef.current?.flowId !== flow.flowId) return;
          if (res.authenticated) {
            setFlow(null);
            setError(null);
            setRetryable(false);
            toast.success(t("opencode.oauth.signedIn"));
            void invalidate({ resetQuotaAccountId: res.accountId ?? null });
            return;
          }
          if (res.ended) {
            setFlow(null);
            setRetryable(false);
            setError(t("opencode.oauth.signInFailed"));
            return;
          }
          if (res.interval > 0) {
            pollDelayRef.current = Math.max(res.interval, 2) * 1000;
          }
          timer = window.setTimeout(tick, pollDelayRef.current);
        })
        .catch((e) => {
          if (!active || flowRef.current?.flowId !== flow.flowId) return;
          setRetryable(true);
          setError(extractErrorMessage(e) || t("opencode.oauth.signInFailed"));
        });
    };

    timer = window.setTimeout(tick, pollDelayRef.current);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [flow, error, invalidate, t]);

  useEffect(
    () => () => {
      const current = flowRef.current;
      if (current) {
        void opencodeOAuthApi.cancel(current.flowId).catch(() => {});
      }
    },
    [],
  );

  const useAccount = useMutation({
    mutationFn: opencodeOAuthApi.useAccount,
    onSuccess: async () => {
      toast.success(t("opencode.oauth.switched"));
      await invalidate();
    },
    onError: (e) => {
      toast.error(t("opencode.oauth.switchFailed"), {
        description: extractErrorMessage(e) || undefined,
      });
      void invalidate();
    },
  });

  const remove = useMutation({
    mutationFn: opencodeOAuthApi.remove,
    onSuccess: async () => {
      await invalidate();
    },
    onError: (e) => {
      toast.error(t("opencode.oauth.removeFailed"), {
        description: extractErrorMessage(e) || undefined,
      });
    },
  });

  return {
    status,
    flow,
    starting,
    error,
    retryable,
    lastTargetId,
    start,
    cancel,
    retry,
    useAccount,
    remove,
  };
}

interface OpencodeAccountLoginProps {
  helpSide?: "top" | "bottom";
}

export function OpencodeAccountLogin({ helpSide }: OpencodeAccountLoginProps) {
  const { t } = useTranslation();
  const auth = useOpencodeOAuth();
  const [confirmRemove, setConfirmRemove] =
    useState<OpencodeOAuthAccount | null>(null);
  const accounts = auth.status.data?.accounts ?? [];
  const currentId = auth.status.data?.currentAccountId ?? null;
  const activeIsApiKey = auth.status.data?.activeIsApiKey ?? false;
  const v2Required = auth.status.data?.v2Required ?? false;

  useEffect(() => {
    if (auth.remove.isSuccess) setConfirmRemove(null);
  }, [auth.remove.isSuccess]);

  const plans = useAccountQuotaPlans(
    "opencode_oauth",
    accounts.map((account) => account.id),
  );

  const rows: GroupAccountRow[] = accounts.map((account) => {
    const primaryName = account.email || account.label;
    const orgDetail =
      account.orgName && account.orgName !== primaryName
        ? account.orgName
        : null;
    const details = account.authenticated
      ? [plans[account.id], orgDetail].filter(Boolean)
      : [orgDetail, t("opencode.oauth.expired")].filter(Boolean);

    return {
      id: account.id,
      login: primaryName,
      avatarUrl: null,
      details,
      isDefault: account.id === currentId,
      needsReauth: !account.authenticated,
      users: [],
      quota: account.authenticated ? (
        <OpencodeAccountQuota accountId={account.id} login={primaryName} />
      ) : undefined,
      removeLabel: t("opencode.oauth.removeAccount"),
    };
  });

  return (
    <ManagedAccountsGroup
      slug="opencode"
      name="OpenCode"
      iconName="opencode"
      help={t("opencode.oauth.help")}
      helpSide={helpSide}
      loginDisabledReason={
        v2Required ? t("opencode.oauth.requiresV2") : undefined
      }
      notice={
        activeIsApiKey && accounts.length > 0 ? (
          <Notice
            tone="neutral"
            title={t("opencode.oauth.apiKeyActiveNotice")}
          />
        ) : undefined
      }
      accounts={rows}
      status={
        auth.status.isError
          ? "error"
          : auth.status.isSuccess
            ? "ready"
            : "loading"
      }
      statusErrorText={t("opencode.oauth.statusFailed")}
      onRetryStatus={() => void auth.status.refetch()}
      emptyText={t("opencode.oauth.empty")}
      onAdd={() => void auth.start()}
      defaultLabel={t("authCenter.inUseBy", {
        defaultValue: "{{app}} 在用",
        app: "OpenCode",
      })}
      setDefaultLabel={t("authCenter.switchAppTo", {
        defaultValue: "切换 {{app}} 到这个账号",
        app: "OpenCode",
      })}
      canReauth
      onReauth={(accountId) => void auth.start(accountId)}
      onSetDefault={(accountId) => {
        void auth.useAccount.mutateAsync(accountId).catch(() => {});
      }}
      settingDefault={auth.useAccount.isPending}
      onRemove={(accountId) =>
        setConfirmRemove(accounts.find((a) => a.id === accountId) ?? null)
      }
      removing={auth.remove.isPending}
      login={{
        starting: auth.starting,
        polling: Boolean(auth.flow) && !auth.error,
        pollingState: auth.error ? "error" : auth.flow ? "polling" : "idle",
        deviceCode: auth.flow
          ? {
              user_code: auth.flow.userCode,
              verification_uri: auth.flow.verificationUri,
            }
          : null,
        error: auth.error,
        onCancel: auth.cancel,
        onRetry: () => {
          if (auth.retryable) auth.retry();
          else void auth.start(auth.lastTargetId);
        },
      }}
    >
      <ConfirmDialog
        isOpen={confirmRemove !== null}
        title={t("opencode.oauth.removeAccount")}
        message={t("opencode.oauth.removeConfirm", {
          name: formatAccountDisplayName(confirmRemove),
        })}
        pending={auth.remove.isPending}
        confirmText={t("opencode.oauth.removeAccount")}
        onConfirm={() => {
          if (confirmRemove) auth.remove.mutate(confirmRemove.id);
        }}
        onCancel={() => setConfirmRemove(null)}
      />
    </ManagedAccountsGroup>
  );
}

export function OpencodeAccountCard({
  account,
  onManageAccounts,
}: {
  account: OpencodeOAuthAccount;
  onManageAccounts?: () => void;
}) {
  const { t } = useTranslation();
  const name = account.orgName || account.email || account.label;
  const subtitle =
    account.email && account.orgName && account.orgName !== account.email
      ? `${account.email} · ${account.orgName}`
      : t("opencode.oauth.cardSubtitle");
  const display = useQuotaDisplay();
  const {
    data: quota,
    isFetching,
    refetch,
    manualIdle,
  } = useOpencodeAccountQuota(account.id, {
    enabled: account.authenticated,
    autoQuery: true,
  });

  const chips: CardChip[] = [
    {
      key: "official",
      label: t("providerCard.chip.official"),
      tone: "outline",
    },
  ];
  if (!account.authenticated) {
    chips.push({
      key: "expired",
      label: t("opencode.oauth.expiredChip"),
      tone: "warning",
      title: t("opencode.oauth.expired"),
    });
  } else if (quota?.success && quota.tiers.length > 0) {
    chips.push({
      key: "plan",
      label: quota.planName || "Go",
      tone: "outline",
    });
  }

  return (
    <div
      data-tour="provider-card"
      className="group relative rounded-panel border border-border bg-surface transition-[border-color,box-shadow,background-color] duration-150 hover:border-border-strong hover:shadow-v7-sm"
    >
      <div className="flex min-h-[58px] items-center gap-3 py-2.5 pe-3 ps-2">
        <span className="w-4 shrink-0" />
        <ProviderIconBox
          icon={resolveProviderIcon("opencode", "opencode", "#211E1E")}
          name={name}
          color="#211E1E"
          className="bg-transparent text-fg-1"
          fallbackClassName="bg-transparent text-fg-2"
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
            {subtitle}
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          {account.authenticated && (
            <SubscriptionQuotaView
              quota={quota}
              loading={isFetching}
              refetch={refetch}
              idle={manualIdle}
              inline
              display={display}
            />
          )}
          {onManageAccounts && (
            <Button
              type="button"
              variant="quiet"
              size="compact"
              onClick={onManageAccounts}
            >
              {t("opencode.oauth.manageAccounts")}
            </Button>
          )}
          <ProviderCardActions
            providerName={name}
            presentation={{
              buttons: [],
              chips,
              editDisabledReason: t("opencode.oauth.editDisabled"),
              deleteDisabledReason: t("opencode.oauth.managedHint"),
            }}
            onEdit={() => undefined}
            onDelete={() => undefined}
          />
        </div>
      </div>
    </div>
  );
}
