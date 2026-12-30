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
import { opencodeOAuthStatusQuery } from "@/lib/query/managedAuth";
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

const quotaKey = ["opencode_oauth", "quota"];

function formatAccountDisplayName(
  account: OpencodeOAuthAccount | null,
): string {
  if (!account) return "OpenCode";
  if (account.email && account.orgName && account.orgName !== account.email) {
    return `${account.email} (${account.orgName})`;
  }
  return account.email || account.label || "OpenCode";
}

export function OpencodeAccountLogin({
  helpSide,
}: {
  helpSide?: "top" | "bottom";
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const status = useQuery(opencodeOAuthStatusQuery);
  const {
    accounts = [],
    currentAccountId,
    activeIsApiKey,
    v2Required,
  } = status.data ?? {};
  const [confirmRemove, setConfirmRemove] =
    useState<OpencodeOAuthAccount | null>(null);
  const [flow, setFlow] = useState<OpencodeLoginStart | null>(null);
  const [error, setError] = useState<string | null>(null);
  const pollDelay = useRef(5000);
  const activeFlow = useRef<{ id?: string } | null>(null);

  const refresh = useCallback(
    async (loginId?: string | null) => {
      await Promise.all([
        refreshAdditiveLiveState(queryClient, "opencode"),
        // Re-login must clear expired quota even when automatic queries are off.
        loginId === undefined
          ? queryClient.invalidateQueries({ queryKey: quotaKey })
          : queryClient.resetQueries({
              queryKey: loginId ? [...quotaKey, loginId] : quotaKey,
            }),
      ]);
    },
    [queryClient],
  );

  const cancelFlow = useCallback(() => {
    const id = activeFlow.current?.id;
    activeFlow.current = null;
    if (id) void opencodeOAuthApi.cancel(id).catch(() => {});
  }, []);
  useEffect(() => cancelFlow, [cancelFlow]);

  const start = useMutation({
    mutationFn: opencodeOAuthApi.start,
    onMutate: () => {
      cancelFlow();
      setFlow(null);
      setError(null);
      const attempt: { id?: string } = {};
      activeFlow.current = attempt;
      return attempt;
    },
    onSuccess: (next, _, attempt) => {
      // Cancel can happen before the server returns a device code.
      if (activeFlow.current !== attempt) {
        void opencodeOAuthApi.cancel(next.flowId).catch(() => {});
        return;
      }
      attempt.id = next.flowId;
      pollDelay.current = Math.max(next.interval || 5, 2) * 1000;
      setFlow(next);
      void deliverLoginLink(next.verificationUri, t);
    },
    onError: (e, _, attempt) => {
      if (activeFlow.current === attempt) {
        setError(extractErrorMessage(e) || t("opencode.oauth.signInFailed"));
      }
    },
  });

  useEffect(() => {
    if (!flow || error) return;
    let active = true;
    const tick = async () => {
      try {
        const res = await opencodeOAuthApi.poll(flow.flowId);
        if (!active || activeFlow.current?.id !== flow.flowId) return;
        if (res.authenticated || res.ended) {
          activeFlow.current = null;
          setFlow(null);
          if (res.authenticated) {
            toast.success(t("opencode.oauth.signedIn"));
            void refresh(res.accountId);
          } else {
            setError(t("opencode.oauth.signInFailed"));
          }
          return;
        }
        if (res.interval > 0)
          pollDelay.current = Math.max(res.interval, 2) * 1000;
        timer = window.setTimeout(tick, pollDelay.current);
      } catch (e) {
        if (!active || activeFlow.current?.id !== flow.flowId) return;
        setError(extractErrorMessage(e) || t("opencode.oauth.signInFailed"));
      }
    };
    let timer = window.setTimeout(tick, pollDelay.current);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [flow, error, refresh, t]);

  const switchAccount = useMutation({
    mutationFn: opencodeOAuthApi.useAccount,
    onSuccess: () => {
      toast.success(t("opencode.oauth.switched"));
    },
    onError: (e) => {
      toast.error(t("opencode.oauth.switchFailed"), {
        description: extractErrorMessage(e) || undefined,
      });
    },
    onSettled: () => refresh(),
  });

  const remove = useMutation({
    mutationFn: opencodeOAuthApi.remove,
    onSuccess: () => {
      setConfirmRemove(null);
      return refresh();
    },
    onError: (e) => {
      toast.error(t("opencode.oauth.removeFailed"), {
        description: extractErrorMessage(e) || undefined,
      });
    },
  });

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
      isDefault: account.id === currentAccountId,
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
      status={status.isError ? "error" : status.isSuccess ? "ready" : "loading"}
      statusErrorText={t("opencode.oauth.statusFailed")}
      onRetryStatus={() => void status.refetch()}
      emptyText={t("opencode.oauth.empty")}
      onAdd={() => start.mutate(undefined)}
      defaultLabel={t("authCenter.inUseBy", {
        defaultValue: "{{app}} 在用",
        app: "OpenCode",
      })}
      setDefaultLabel={t("authCenter.switchAppTo", {
        defaultValue: "切换 {{app}} 到这个账号",
        app: "OpenCode",
      })}
      canReauth
      onReauth={start.mutate}
      onSetDefault={switchAccount.mutate}
      settingDefault={switchAccount.isPending}
      onRemove={(accountId) =>
        setConfirmRemove(accounts.find((a) => a.id === accountId) ?? null)
      }
      removing={remove.isPending}
      login={{
        starting: start.isPending,
        polling: Boolean(flow) && !error,
        pollingState: error ? "error" : flow ? "polling" : "idle",
        deviceCode: flow
          ? {
              user_code: flow.userCode,
              verification_uri: flow.verificationUri,
            }
          : null,
        error,
        onCancel: () => {
          cancelFlow();
          start.reset();
          setFlow(null);
          setError(null);
        },
        onRetry: () => {
          if (flow) setError(null);
          else start.mutate(start.variables);
        },
      }}
    >
      <ConfirmDialog
        isOpen={confirmRemove !== null}
        title={t("opencode.oauth.removeAccount")}
        message={t("opencode.oauth.removeConfirm", {
          name: formatAccountDisplayName(confirmRemove),
        })}
        pending={remove.isPending}
        confirmText={t("opencode.oauth.removeAccount")}
        onConfirm={() => {
          if (confirmRemove) remove.mutate(confirmRemove.id);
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
