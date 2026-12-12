import { useMutation } from "@tanstack/react-query";
import { ExternalLink, RefreshCw } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useVibeAccount } from "@/hooks/useVibe";
import { vibeApi } from "@/lib/api/vibe";
import { Button } from "@/components/ui/button";
import {
  AccountGroupAction,
  AccountGroupPanel,
  AccountGroupStatus,
} from "./AccountGroupPanel";

export function VibeAccountSection({
  helpSide,
}: {
  helpSide?: "top" | "bottom";
}) {
  const { t } = useTranslation();
  const account = useVibeAccount();
  const setup = useMutation({ mutationFn: vibeApi.openSetup });
  const status = account.data;
  const check = () => {
    if (setup.isError) setup.reset();
    void account.refetch();
  };
  return (
    <AccountGroupPanel
      name="Mistral Vibe"
      iconName="mistral"
      helpSide={helpSide}
      help={t("vibe.support.authHint")}
      actions={
        <>
          <Button
            variant="quiet"
            size="icon-compact"
            title={t("vibe.support.checkAuth")}
            aria-label={t("vibe.support.checkAuth")}
            disabled={account.isFetching}
            onClick={check}
          >
            <RefreshCw
              aria-hidden="true"
              className={
                account.isFetching
                  ? "h-3.5 w-3.5 motion-safe:animate-spin"
                  : "h-3.5 w-3.5"
              }
            />
          </Button>
          <AccountGroupAction
            icon={ExternalLink}
            busy={setup.isPending}
            disabled={setup.isPending}
            onClick={() => setup.mutate()}
          >
            {t("vibe.support.setup")}
          </AccountGroupAction>
        </>
      }
    >
      {setup.isError && (
        <AccountGroupStatus
          state="error"
          announce
          message={String(setup.error)}
          onRetry={() => setup.mutate()}
        />
      )}
      {account.isError ? (
        <AccountGroupStatus
          state="error"
          announce
          message={String(account.error)}
          onRetry={check}
        />
      ) : account.isFetching && !status ? (
        <AccountGroupStatus state="loading" announce />
      ) : (
        <AccountGroupStatus state="ready" announce>
          {status ? (
            <>
              <span className="flex-1">
                {t("vibe.support.source")} ·{" "}
                <span className="text-fg-1">
                  {t(
                    status.credentialSource
                      ? "vibe.support." + status.credentialSource
                      : "vibe.support.noCredential",
                  )}
                </span>
              </span>
              <span>
                {t(
                  status.supportsBrowserSignIn
                    ? "vibe.support.browserAvailable"
                    : "vibe.support.browserUnavailable",
                )}
              </span>
            </>
          ) : (
            t("vibe.support.authUnchecked")
          )}
        </AccountGroupStatus>
      )}
    </AccountGroupPanel>
  );
}
