import React from "react";
import { useTranslation } from "react-i18next";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Check, Copy, ExternalLink, Loader2 } from "lucide-react";
import { settingsApi } from "@/lib/api";
import {
  stepcodeAccountApi,
  type StepcodeRegion,
} from "@/lib/api/stepcodeAccount";
import { copyText } from "@/lib/clipboard";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Notice } from "@/components/ui/notice";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { StepcodeAccountQuota } from "@/components/settings/auth/AccountQuota";
import {
  STEPCODE_LIVE_KEY,
  useStepcodeRegionLabel,
} from "@/lib/query/stepcode";
import { extractErrorMessage } from "@/utils/errorUtils";
import { useManagedAuth } from "./hooks/useManagedAuth";

interface StepcodeOfficialAccountFieldProps {
  accountId: string | null;
  onAccountChange: (accountId: string, login: string) => void;
  onManageAccounts?: () => void;
  preselectCurrent?: boolean;
}

/**
 * Account binding field for Step Code "Step Plan (Official Account)" cards.
 * Lets the user pick a signed-in Step Code account, sign in to a new CN/Oversea
 * account directly, import the active CLI sign-in, or jump to Auth Center.
 */
export function StepcodeOfficialAccountField({
  accountId,
  onAccountChange,
  onManageAccounts,
  preselectCurrent = false,
}: StepcodeOfficialAccountFieldProps) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const onChangeRef = React.useRef(onAccountChange);
  onChangeRef.current = onAccountChange;
  const [region, setRegion] = React.useState<StepcodeRegion>("step_plan");

  const auth = useManagedAuth("stepcode_oauth", region, undefined, {
    onLoginComplete: (account) => {
      onChangeRef.current(account.id, account.login);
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
    isPolling,
    isAddingAccount,
    deviceCode,
    error,
    addAccount,
    cancelAuth,
    refetchStatus,
  } = auth;

  const liveQuery = useQuery({
    queryKey: STEPCODE_LIVE_KEY,
    queryFn: stepcodeAccountApi.live,
    refetchInterval: isPolling ? false : 15_000,
  });
  const live = liveQuery.data;

  const preselected = React.useRef(false);
  React.useEffect(() => {
    if (!preselectCurrent || preselected.current || accountId) return;
    if (!isStatusSuccess) return;
    preselected.current = true;
    const current =
      accounts.find((account) => account.id === defaultAccountId) ??
      accounts[0];
    if (current) onChangeRef.current(current.id, current.login);
  }, [
    preselectCurrent,
    accountId,
    isStatusSuccess,
    accounts,
    defaultAccountId,
  ]);

  const importCurrent = useMutation({
    mutationFn: stepcodeAccountApi.importCurrent,
    onSuccess: async (account) => {
      toast.success(
        t("authCenter.stepcode.imported", {
          login: account.login,
        }),
      );
      onChangeRef.current(account.id, account.login);
      await refetchStatus();
      await queryClient.invalidateQueries({ queryKey: STEPCODE_LIVE_KEY });
    },
    onError: (e) => {
      toast.error(extractErrorMessage(e) || String(e));
    },
  });

  const regionLabel = useStepcodeRegionLabel();
  const boundMissing =
    isStatusSuccess &&
    Boolean(accountId) &&
    !accounts.some((account) => account.id === accountId);
  const canImport = live?.status === "uncollected";

  const copyLink = async () => {
    const uri = deviceCode?.verification_uri;
    if (!uri) return;
    try {
      await copyText(uri);
      toast.success(t("authCenter.pending.linkCopied"));
    } catch (e) {
      console.debug("[StepcodeOfficialAccountField] Failed to copy link:", e);
    }
  };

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

      {isStatusError ? (
        <Notice
          tone="danger"
          title={t("authCenter.stepcode.statusLoadFailed")}
          actions={
            <Button
              type="button"
              variant="neutral"
              size="compact"
              onClick={() => void refetchStatus()}
            >
              {t("authCenter.retry")}
            </Button>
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
          {accounts.map((account, index) => {
            const selected = account.id === accountId;
            const details = [
              regionLabel(account.github_domain || account.account_kind),
            ];
            if (account.requires_reauth) {
              details.push(t("authCenter.stepcode.expiredNote"));
            }
            return (
              <div
                key={account.id}
                className={cn(
                  "flex min-h-[52px] items-center gap-3 pe-2.5 ps-3",
                  index > 0 && "border-t border-border",
                  selected && "bg-direct-soft",
                )}
              >
                <button
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  onClick={() => onAccountChange(account.id, account.login)}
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
                        title={account.login}
                      >
                        {account.login}
                      </span>
                      {account.id === defaultAccountId && (
                        <span className="inline-flex h-[18px] shrink-0 items-center rounded-full border border-border-strong px-1.5 text-badge text-fg-2">
                          {t("authCenter.stepcode.current")}
                        </span>
                      )}
                    </span>
                    <span
                      className={cn(
                        "truncate text-caption",
                        account.requires_reauth
                          ? "text-warning-text"
                          : "text-fg-2",
                      )}
                    >
                      {details.filter(Boolean).join(" · ")}
                    </span>
                  </span>
                </button>
                {!account.requires_reauth && (
                  <StepcodeAccountQuota
                    accountId={account.id}
                    login={account.login}
                  />
                )}
              </div>
            );
          })}
        </div>
      )}

      {isPolling ? (
        <Notice
          title={t("authCenter.pending.browserNote", { service: "Step Code" })}
          actions={
            <>
              {deviceCode?.verification_uri && (
                <>
                  <Button
                    type="button"
                    variant="quiet"
                    size="compact"
                    className="gap-1"
                    onClick={() => void copyLink()}
                  >
                    <Copy className="h-3.5 w-3.5" strokeWidth={1.5} />
                    {t("authCenter.pending.copyLink")}
                  </Button>
                  <Button
                    type="button"
                    variant="neutral"
                    size="compact"
                    className="gap-1"
                    onClick={() =>
                      void settingsApi.openExternal(deviceCode.verification_uri)
                    }
                  >
                    <ExternalLink className="h-3.5 w-3.5" strokeWidth={1.5} />
                    {t("authCenter.pending.reopen")}
                  </Button>
                </>
              )}
              <Button
                type="button"
                variant="quiet"
                size="compact"
                onClick={cancelAuth}
              >
                {t("common.cancel")}
              </Button>
            </>
          }
        />
      ) : (
        <div className="flex flex-wrap items-center gap-2">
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
            <SelectContent>
              <SelectItem value="step_plan">
                {t("authCenter.stepcode.regionCn")}
              </SelectItem>
              <SelectItem value="step_plan_oversea">
                {t("authCenter.stepcode.regionOversea")}
              </SelectItem>
            </SelectContent>
          </Select>
          <Button
            type="button"
            variant="neutral"
            size="compact"
            disabled={isAddingAccount}
            onClick={addAccount}
          >
            {isAddingAccount && (
              <Loader2 className="me-1 h-3.5 w-3.5 animate-spin" />
            )}
            {t("authCenter.stepcode.login")}
          </Button>
          {canImport && (
            <Button
              type="button"
              variant="neutral"
              size="compact"
              disabled={importCurrent.isPending}
              onClick={() => importCurrent.mutate()}
            >
              {t("stepcode.official.importCurrent", {
                login:
                  [live?.login, regionLabel(live?.profile)]
                    .filter(Boolean)
                    .join(" · ") || t("common.unknown"),
              })}
            </Button>
          )}
          {onManageAccounts && (
            <Button
              type="button"
              variant="quiet"
              size="compact"
              onClick={onManageAccounts}
            >
              {t("stepcode.official.manageAccounts")}
            </Button>
          )}
        </div>
      )}

      {error && !isPolling && (
        <p role="alert" className="text-xs text-danger-text">
          {error}
        </p>
      )}
    </div>
  );
}
