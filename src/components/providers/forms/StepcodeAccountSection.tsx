import React from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import type { StepcodeRegion } from "@/lib/api/stepcodeAccount";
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
import { invalidateManagedAuthQuotaCaches } from "@/lib/query/subscription";
import {
  stepcodeRegion,
  useStepcodeAccountSwitch,
  useStepcodeLiveSession,
} from "@/lib/query/stepcode";

export function StepcodeRegionSelect(props: {
  value: StepcodeRegion;
  onChange: (region: StepcodeRegion) => void;
  disabled?: boolean;
  align?: "start" | "center" | "end";
}) {
  const { t } = useTranslation();
  return (
    <Select
      value={props.value}
      onValueChange={(v) => props.onChange(v as StepcodeRegion)}
      disabled={props.disabled}
    >
      <SelectTrigger
        aria-label={t("authCenter.stepcode.regionLabel")}
        className="h-7 w-[156px]"
      >
        <SelectValue />
      </SelectTrigger>
      <SelectContent align={props.align}>
        <SelectItem value="step_plan">
          {t("authCenter.stepcode.regionCn")}
        </SelectItem>
        <SelectItem value="step_plan_oversea">
          {t("authCenter.stepcode.regionOversea")}
        </SelectItem>
      </SelectContent>
    </Select>
  );
}

export const StepcodeAccountSection: React.FC<{
  helpSide?: "top" | "bottom";
}> = ({ helpSide }) => {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const [region, setRegion] = React.useState<StepcodeRegion>("step_plan");
  const invalidateRef = React.useRef<(accountId?: string) => void>(() => {});
  const auth = useManagedAuth("stepcode_oauth", region, undefined, {
    onLoginComplete: (account) => invalidateRef.current(account.id),
  });
  const { accounts, defaultAccountId } = auth;
  const { live, liveLogin, importCurrent, regionLabel, invalidate } =
    useStepcodeLiveSession(auth.isPolling, auth.refetchStatus);
  invalidateRef.current = (accountId) => {
    void invalidate();
    if (accountId) {
      void invalidateManagedAuthQuotaCaches(queryClient, "stepcode_oauth", {
        accountId,
      });
    }
  };
  const accountUsers = useManagedAccountUsers(
    "stepcode_oauth",
    defaultAccountId,
  );
  const { switchToAccount, switching } = useStepcodeAccountSwitch();
  const [removeTarget, setRemoveTarget] =
    React.useState<ManagedAccountRemoveTarget | null>(null);

  const accountKey = accounts.map((a) => a.id).join(",");
  React.useEffect(() => {
    void invalidate(true);
  }, [accountKey, defaultAccountId, invalidate]);

  const plans = useQuotaPlansByKey(
    accounts.map((a) => [a.id, ["stepcodeAccountQuota", a.id]]),
    (data) => (data as { planName?: string | null }).planName,
  );

  const rows: GroupAccountRow[] = accounts.map((a) => {
    const date = signedInDate(a.authenticated_at, i18n.language);
    return {
      id: a.id,
      login: a.login,
      avatarUrl: a.avatar_url,
      details: [
        a.requires_reauth ? null : plans[a.id],
        regionLabel(a.github_domain || a.account_kind),
        a.requires_reauth
          ? t("authCenter.stepcode.expiredNote")
          : date && t("authCenter.signedInOn", { date }),
      ].filter(Boolean),
      isDefault: defaultAccountId === a.id,
      needsReauth: a.requires_reauth,
      users: accountUsers([a.id]),
      quota: <StepcodeAccountQuota accountId={a.id} login={a.login} />,
    };
  });

  const status = auth.isStatusError
    ? "error"
    : auth.isStatusSuccess
      ? "ready"
      : "loading";
  const notice =
    live?.status === "uncollected" ? (
      <Notice
        title={t("authCenter.stepcode.uncollected", { login: liveLogin })}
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
    ) : live?.status === "platform" ? (
      <Notice title={t("authCenter.stepcode.platformSignIn")} />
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
      status={status}
      statusErrorText={t("authCenter.stepcode.statusLoadFailed")}
      onRetryStatus={() => void auth.refetchStatus()}
      notice={notice}
      emptyText={t("authCenter.stepcode.empty")}
      onAdd={auth.addAccount}
      loginControl={
        <StepcodeRegionSelect
          value={region}
          onChange={setRegion}
          disabled={auth.isAddingAccount}
          align="end"
        />
      }
      defaultLabel={t("authCenter.stepcode.current")}
      setDefaultLabel={t("authCenter.switchAppTo", { app: "Step Code" })}
      onSetDefault={(id) =>
        switchToAccount(id, accounts.find((a) => a.id === id)?.login ?? id)
      }
      settingDefault={switching}
      canReauth
      onReauth={(id) => {
        const a = accounts.find((item) => item.id === id);
        auth.reauthAccount(
          id,
          stepcodeRegion(a?.github_domain || a?.account_kind) ?? region,
        );
      }}
      onRemove={(accountId, login) =>
        setRemoveTarget({ kind: "one", accountId, login })
      }
      removing={auth.isRemovingAccount}
      login={{
        starting: auth.isAddingAccount && !auth.isPolling,
        polling: auth.isPolling,
        pollingState: auth.pollingState,
        deviceCode: auth.deviceCode,
        error: auth.error,
        completedLogin: auth.lastCompletedLogin,
        onCancel: auth.cancelAuth,
        onRetry: auth.retryAuth,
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
        pending={auth.isRemovingAccount}
        onConfirm={() => {
          if (removeTarget?.kind === "one")
            auth.removeAccount(removeTarget.accountId);
          setRemoveTarget(null);
        }}
        onCancel={() => setRemoveTarget(null)}
      />
    </ManagedAccountsGroup>
  );
};
