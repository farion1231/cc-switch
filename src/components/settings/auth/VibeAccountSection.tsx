import { useMutation } from "@tanstack/react-query";
import { ExternalLink, Loader2, RefreshCw } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useVibeAccount } from "@/hooks/useVibe";
import { vibeApi } from "@/lib/api/vibe";
import { Button } from "@/components/ui/button";
import { AccountGroupPanel } from "./AccountGroupPanel";

export function VibeAccountSection({
  helpSide,
}: {
  helpSide?: "top" | "bottom";
}) {
  const { t } = useTranslation();
  const account = useVibeAccount();
  const setup = useMutation({ mutationFn: vibeApi.openSetup });
  const status = account.isError ? undefined : account.data;
  const failure = setup.error || account.error;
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
            onClick={() => {
              setup.reset();
              void account.refetch();
            }}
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
          <Button
            variant="neutral"
            size="compact"
            className="gap-1.5 pe-3 ps-2.5"
            disabled={setup.isPending}
            onClick={() => setup.mutate()}
          >
            {setup.isPending ? (
              <Loader2
                aria-hidden="true"
                className="h-3.5 w-3.5 motion-safe:animate-spin"
              />
            ) : (
              <ExternalLink aria-hidden="true" className="h-3.5 w-3.5" />
            )}
            {t("vibe.support.setup")}
          </Button>
        </>
      }
    >
      {failure && (
        <p
          role="alert"
          className="m-0 border-t border-border py-3 pe-3 ps-4 text-caption text-danger-text"
        >
          {String(failure)}
        </p>
      )}
      <div
        role="status"
        aria-live="polite"
        className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 border-t border-border py-3.5 pe-3 ps-4 text-caption text-fg-2"
      >
        {status ? (
          <>
            <span>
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
        ) : account.isFetching ? (
          t("authCenter.statusLoading")
        ) : (
          t("vibe.support.authUnchecked")
        )}
      </div>
    </AccountGroupPanel>
  );
}
