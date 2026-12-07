import React from "react";
import { useTranslation } from "react-i18next";
import { Check, Copy, ExternalLink, Loader2 } from "lucide-react";
import { settingsApi } from "@/lib/api";
import type { StepcodeRegion } from "@/lib/api/stepcodeAccount";
import { copyText } from "@/lib/clipboard";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Notice } from "@/components/ui/notice";
import { StepcodeAccountQuota } from "@/components/settings/auth/AccountQuota";
import { useStepcodeLiveSession } from "@/lib/query/stepcode";
import { useManagedAuth } from "./hooks/useManagedAuth";
import { StepcodeRegionSelect } from "./StepcodeAccountSection";

interface StepcodeOfficialAccountFieldProps {
  accountId: string | null;
  onAccountChange: (accountId: string, login: string) => void;
  onManageAccounts?: () => void;
  preselectCurrent?: boolean;
}

const ActionButton = ({
  variant = "neutral",
  ...props
}: React.ComponentProps<typeof Button>) => (
  <Button type="button" variant={variant} size="compact" {...props} />
);

export function StepcodeOfficialAccountField({
  accountId,
  onAccountChange,
  onManageAccounts,
  preselectCurrent = false,
}: StepcodeOfficialAccountFieldProps) {
  const { t } = useTranslation();
  const onChangeRef = React.useRef(onAccountChange);
  onChangeRef.current = onAccountChange;
  const invalidateRef = React.useRef<() => void>(() => {});
  const [region, setRegion] = React.useState<StepcodeRegion>("step_plan");

  const auth = useManagedAuth("stepcode_oauth", region, undefined, {
    onLoginComplete: (account) => {
      onChangeRef.current(account.id, account.login);
      invalidateRef.current();
    },
  });
  const { accounts, defaultAccountId, isStatusSuccess } = auth;
  const { live, liveLogin, importCurrent, regionLabel, invalidate } =
    useStepcodeLiveSession(auth.isPolling, auth.refetchStatus, (a) =>
      onChangeRef.current(a.id, a.login),
    );
  invalidateRef.current = () => void invalidate();

  const preselected = React.useRef(false);
  React.useEffect(() => {
    if (
      !preselectCurrent ||
      preselected.current ||
      accountId ||
      !isStatusSuccess
    )
      return;
    preselected.current = true;
    const current =
      accounts.find((a) => a.id === defaultAccountId) ?? accounts[0];
    if (current) onChangeRef.current(current.id, current.login);
  }, [
    preselectCurrent,
    accountId,
    isStatusSuccess,
    accounts,
    defaultAccountId,
  ]);

  const boundMissing =
    isStatusSuccess &&
    Boolean(accountId) &&
    !accounts.some((a) => a.id === accountId);
  const uri = auth.deviceCode?.verification_uri;
  const copyLink = () =>
    uri &&
    copyText(uri).then(
      () => toast.success(t("authCenter.pending.linkCopied")),
      (e) => console.debug("[StepcodeOfficialAccountField] copy link:", e),
    );

  const accountList = auth.isStatusError ? (
    <Notice
      tone="danger"
      title={t("authCenter.stepcode.statusLoadFailed")}
      actions={
        <ActionButton onClick={() => void auth.refetchStatus()}>
          {t("authCenter.retry")}
        </ActionButton>
      }
    />
  ) : !isStatusSuccess ? (
    <div className="flex items-center gap-2 text-sm text-fg-2">
      <Loader2 className="h-4 w-4 animate-spin" />
      {t("stepcode.official.statusLoading")}
    </div>
  ) : accounts.length === 0 ? (
    <div className="rounded-panel border border-dashed border-border px-4 py-3 text-caption text-fg-2">
      {t("authCenter.stepcode.empty")}
    </div>
  ) : (
    <div
      role="radiogroup"
      aria-label={t("stepcode.official.account")}
      className="overflow-hidden rounded-panel border border-border"
    >
      {accounts.map((a, i) => {
        const selected = a.id === accountId;
        const subtitle = [
          regionLabel(a.github_domain || a.account_kind),
          a.requires_reauth && t("authCenter.stepcode.expiredNote"),
        ]
          .filter(Boolean)
          .join(" · ");
        return (
          <div
            key={a.id}
            className={cn(
              "flex min-h-[52px] items-center gap-3 pe-2.5 ps-3",
              i > 0 && "border-t border-border",
              selected && "bg-direct-soft",
            )}
          >
            <button
              type="button"
              role="radio"
              aria-checked={selected}
              onClick={() => onAccountChange(a.id, a.login)}
              className="flex min-w-0 flex-1 items-center gap-3 py-2 text-start"
            >
              <span
                aria-hidden
                className={cn(
                  "flex h-4 w-4 shrink-0 items-center justify-center rounded-full border",
                  selected
                    ? "border-direct-text bg-direct-text text-white"
                    : "border-border-strong",
                )}
              >
                {selected && <Check className="h-3 w-3" strokeWidth={3} />}
              </span>
              <span className="flex min-w-0 flex-1 flex-col">
                <span className="flex min-w-0 items-center gap-1.5">
                  <span
                    className="min-w-0 truncate text-body font-medium text-fg-1"
                    title={a.login}
                  >
                    {a.login}
                  </span>
                  {a.id === defaultAccountId && (
                    <span className="inline-flex h-[18px] shrink-0 items-center rounded-full border border-border-strong px-1.5 text-badge text-fg-2">
                      {t("authCenter.stepcode.current")}
                    </span>
                  )}
                </span>
                <span
                  className={cn(
                    "truncate text-caption",
                    a.requires_reauth ? "text-warning-text" : "text-fg-2",
                  )}
                >
                  {subtitle}
                </span>
              </span>
            </button>
            {!a.requires_reauth && (
              <StepcodeAccountQuota accountId={a.id} login={a.login} />
            )}
          </div>
        );
      })}
    </div>
  );

  return (
    <div className="space-y-3">
      <div className="space-y-1">
        <Label className="text-sm font-medium text-fg-1">
          {t("stepcode.official.account")}
        </Label>
        <p className="text-xs text-fg-2">
          {t("stepcode.official.accountHint")}
        </p>
      </div>
      {boundMissing && (
        <Notice tone="warning" title={t("stepcode.official.accountDeleted")} />
      )}
      {accountList}
      {auth.isPolling ? (
        <Notice
          title={t("authCenter.pending.browserNote", { service: "Step Code" })}
          actions={
            <>
              {uri && (
                <>
                  <ActionButton
                    variant="quiet"
                    className="gap-1"
                    onClick={copyLink}
                  >
                    <Copy className="h-3.5 w-3.5" strokeWidth={1.5} />
                    {t("authCenter.pending.copyLink")}
                  </ActionButton>
                  <ActionButton
                    className="gap-1"
                    onClick={() => void settingsApi.openExternal(uri)}
                  >
                    <ExternalLink className="h-3.5 w-3.5" strokeWidth={1.5} />
                    {t("authCenter.pending.reopen")}
                  </ActionButton>
                </>
              )}
              <ActionButton variant="quiet" onClick={auth.cancelAuth}>
                {t("common.cancel")}
              </ActionButton>
            </>
          }
        />
      ) : (
        <div className="flex flex-wrap items-center gap-2">
          <StepcodeRegionSelect
            value={region}
            onChange={setRegion}
            disabled={auth.isAddingAccount}
          />
          <ActionButton
            disabled={auth.isAddingAccount}
            onClick={auth.addAccount}
          >
            {auth.isAddingAccount && (
              <Loader2 className="me-1 h-3.5 w-3.5 animate-spin" />
            )}
            {t("authCenter.stepcode.login")}
          </ActionButton>
          {live?.status === "uncollected" && (
            <ActionButton
              disabled={importCurrent.isPending}
              onClick={() => importCurrent.mutate()}
            >
              {t("stepcode.official.importCurrent", { login: liveLogin })}
            </ActionButton>
          )}
          {onManageAccounts && (
            <ActionButton variant="quiet" onClick={onManageAccounts}>
              {t("stepcode.official.manageAccounts")}
            </ActionButton>
          )}
        </div>
      )}
      {auth.error && !auth.isPolling && (
        <p role="alert" className="text-xs text-danger-text">
          {auth.error}
        </p>
      )}
    </div>
  );
}
