import React from "react";
import { useTranslation } from "react-i18next";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  stepcodeAccountApi,
  type StepcodeRegion,
} from "@/lib/api/stepcodeAccount";
import { toast } from "@/lib/toast";
import { Button } from "@/components/ui/button";
import { Notice } from "@/components/ui/notice";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  ManagedAccountRemoveDialog,
  type ManagedAccountRemoveTarget,
} from "./ManagedAccountRemoveDialog";
import { useManagedAuth } from "./hooks/useManagedAuth";
import { useManagedAccountUsers } from "./hooks/useManagedAccountUsers";
import {
  ManagedAccountsGroup,
  type GroupAccountRow,
} from "@/components/settings/auth/ManagedAccountsGroup";
import { signedInDate } from "@/components/settings/auth/accountDetails";
import { StepcodeAccountQuota } from "@/components/settings/auth/AccountQuota";
import { useQuotaPlansByKey } from "@/lib/query/accountPlans";
import {
  STEPCODE_LIVE_KEY,
  stepcodeRegion,
  useStepcodeAccountSwitch,
  useStepcodeRegionLabel,
} from "@/lib/query/stepcode";
import { extractErrorMessage } from "@/utils/errorUtils";

interface StepcodeAccountSectionProps {
  helpSide?: "top" | "bottom";
}

/**
 * Auth Center section for Step Code (Step Plan) accounts.
 * Supports CN (`step_plan`) and Oversea (`step_plan_oversea`) OAuth login,
 * importing the current CLI sign-in, switching Step Code's active account,
 * and displaying per-account Step Plan quota.
 */
export const StepcodeAccountSection: React.FC<StepcodeAccountSectionProps> = ({
  helpSide,
}) => {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const [region, setRegion] = React.useState<StepcodeRegion>("step_plan");
  const auth = useManagedAuth("stepcode_oauth", region, undefined, {
    onLoginComplete: () => {
      void queryClient.invalidateQueries({ queryKey: STEPCODE_LIVE_KEY });
      void queryClient.invalidateQueries({
        queryKey: ["stepcode", "currentState"],
      });
    },
  });
  const {
    accounts,
    defaultAccountId,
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
    cancelAuth,
    removeAccount,
    refetchStatus,
  } = auth;

  const liveQuery = useQuery({
    queryKey: STEPCODE_LIVE_KEY,
    queryFn: stepcodeAccountApi.live,
    refetchInterval: isPolling ? false : 15_000,
  });
  const live = liveQuery.data;

  const accountUsers = useManagedAccountUsers(
    "stepcode_oauth",
    defaultAccountId,
  );
  const { switchToAccount, switching } = useStepcodeAccountSwitch();
  const [removeTarget, setRemoveTarget] =
    React.useState<ManagedAccountRemoveTarget | null>(null);

  const accountKey = accounts.map((account) => account.id).join(",");
  React.useEffect(() => {
    void queryClient.invalidateQueries({ queryKey: STEPCODE_LIVE_KEY });
  }, [accountKey, defaultAccountId, queryClient]);

  const importCurrent = useMutation({
    mutationFn: stepcodeAccountApi.importCurrent,
    onSuccess: async (account) => {
      toast.success(
        t("authCenter.stepcode.imported", {
          login: account.login,
        }),
      );
      await refetchStatus();
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: STEPCODE_LIVE_KEY }),
        queryClient.invalidateQueries({
          queryKey: ["stepcode", "currentState"],
        }),
      ]);
    },
    onError: (e) => {
      toast.error(extractErrorMessage(e) || String(e));
    },
  });

  const regionLabel = useStepcodeRegionLabel();

  const confirmRemove = () => {
    const target = removeTarget;
    setRemoveTarget(null);
    if (target?.kind === "one") removeAccount(target.accountId);
  };

  const plans = useQuotaPlansByKey(
    accounts.map((account) => [
      account.id,
      ["stepcodeAccountQuota", account.id],
    ]),
    (data) => (data as { planName?: string | null }).planName,
  );

  const rows: GroupAccountRow[] = accounts.map((account) => {
    const date = signedInDate(account.authenticated_at, i18n.language);
    const regionValue = account.github_domain || account.account_kind;
    const details: React.ReactNode[] = [
      account.requires_reauth ? null : plans[account.id],
      regionLabel(regionValue),
    ];
    if (account.requires_reauth) {
      details.push(t("authCenter.stepcode.expiredNote"));
    } else if (date) {
      details.push(
        t("authCenter.signedInOn", {
          date,
        }),
      );
    }
    return {
      id: account.id,
      login: account.login,
      avatarUrl: account.avatar_url,
      details: details.filter(Boolean),
      isDefault: defaultAccountId === account.id,
      needsReauth: account.requires_reauth,
      users: accountUsers([account.id]),
      quota: (
        <StepcodeAccountQuota accountId={account.id} login={account.login} />
      ),
    };
  });

  const notice =
    live?.status === "uncollected" ? (
      <Notice
        title={t("authCenter.stepcode.uncollected", {
          login:
            [live.login, regionLabel(live.profile)]
              .filter(Boolean)
              .join(" · ") || t("common.unknown"),
        })}
        actions={
          <Button
            type="button"
            variant="neutral"
            size="compact"
            disabled={importCurrent.isPending}
            onClick={() => importCurrent.mutate()}
          >
            {t("authCenter.stepcode.importCurrent")}
          </Button>
        }
      />
    ) : live?.status === "invalid" ? (
      <Notice tone="warning" title={t("authCenter.stepcode.invalid")} />
    ) : undefined;

  return (
    <ManagedAccountsGroup
      slug="stepcode"
      name="Step Code"
      iconName="stepfun"
      help={t("authCenter.group.stepcodeHelp")}
      helpSide={helpSide}
      accounts={rows}
      status={isStatusError ? "error" : isStatusSuccess ? "ready" : "loading"}
      statusErrorText={t("authCenter.stepcode.statusLoadFailed")}
      onRetryStatus={() => void refetchStatus()}
      notice={notice}
      emptyText={t("authCenter.stepcode.empty")}
      onAdd={addAccount}
      loginControl={
        <Select
          value={region}
          onValueChange={(value) => setRegion(value as StepcodeRegion)}
          disabled={isAddingAccount}
        >
          <SelectTrigger
            aria-label={t("authCenter.stepcode.regionLabel")}
            className="h-7 w-[156px]"
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent align="end">
            <SelectItem value="step_plan">
              {t("authCenter.stepcode.regionCn")}
            </SelectItem>
            <SelectItem value="step_plan_oversea">
              {t("authCenter.stepcode.regionOversea")}
            </SelectItem>
          </SelectContent>
        </Select>
      }
      defaultLabel={t("authCenter.stepcode.current")}
      setDefaultLabel={t("authCenter.switchAppTo", { app: "Step Code" })}
      onSetDefault={(accountId) => {
        const login =
          accounts.find((account) => account.id === accountId)?.login ??
          accountId;
        switchToAccount(accountId, login);
      }}
      settingDefault={switching}
      canReauth
      onReauth={(accountId) => {
        const account = accounts.find((item) => item.id === accountId);
        const accountRegion =
          stepcodeRegion(account?.github_domain || account?.account_kind) ??
          region;
        reauthAccount(accountId, accountRegion);
      }}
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
      }}
    >
      <p className="m-0 border-t border-border py-2.5 pe-3 ps-4 text-caption text-fg-2">
        {t("authCenter.stepcode.localOnly")}
      </p>
      <ManagedAccountRemoveDialog
        target={removeTarget}
        serviceName="Step Code"
        users={
          removeTarget?.kind === "one"
            ? accountUsers([removeTarget.accountId])
            : []
        }
        othersRemain={accounts.length > 1}
        note={t("authCenter.stepcode.removeNote")}
        pending={isRemovingAccount}
        onConfirm={confirmRemove}
        onCancel={() => setRemoveTarget(null)}
      />
    </ManagedAccountsGroup>
  );
};
