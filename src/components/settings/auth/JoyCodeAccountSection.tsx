import { useMutation, useQuery } from "@tanstack/react-query";
import { ExternalLink } from "lucide-react";
import { useTranslation } from "react-i18next";
import { ProviderIcon } from "@/components/ProviderIcon";
import { Button } from "@/components/ui/button";
import { HelpTip } from "@/components/ui/help-tip";
import { joyCodeAccountQuery, openJoyCodeAccount } from "@/lib/api/joycode";
import { extractErrorMessage } from "@/utils/errorUtils";

export function JoyCodeAccountSection({
  helpSide,
}: {
  helpSide: "top" | "bottom";
}) {
  const { t } = useTranslation();
  const status = useQuery({
    ...joyCodeAccountQuery,
    staleTime: 0,
    refetchOnWindowFocus: true,
  });
  const open = useMutation({ mutationFn: openJoyCodeAccount });
  const account = status.data;
  const displayName =
    account?.name ?? account?.account ?? t("joycode.accountSignedIn");
  const details = [
    account?.account === displayName ? null : account?.account,
    account?.tenant,
  ]
    .filter(Boolean)
    .join(" · ");
  return (
    <section
      aria-label="JoyCode"
      className="auth-group shrink-0 rounded-panel border border-border bg-surface"
    >
      <div className="flex h-[52px] items-center gap-3 pe-2.5 ps-4">
        <span
          aria-hidden="true"
          className="flex h-7 w-7 items-center justify-center"
        >
          <ProviderIcon icon="joycode" name="JoyCode" size={20} />
        </span>
        <div className="flex min-w-0 flex-1 items-center gap-0.5">
          <h2 className="m-0 text-strong font-semibold text-fg-1">JoyCode</h2>
          <HelpTip
            title={t("authCenter.group.helpTitle", { service: "JoyCode" })}
            side={helpSide}
          >
            {t("joycode.accountHelp")}
          </HelpTip>
        </div>
        <Button
          type="button"
          size="compact"
          variant="neutral"
          disabled={open.isPending}
          onClick={() => open.mutate()}
        >
          <ExternalLink className="h-3.5 w-3.5" />
          {t(
            status.isSuccess && !account
              ? "joycode.accountSignIn"
              : "joycode.accountManage",
          )}
        </Button>
      </div>
      <div className="space-y-1 border-t border-border px-4 py-3 text-body text-fg-2">
        {status.isError ? (
          <div role="alert" className="flex items-center justify-between gap-2">
            <span>{t("joycode.accountReadFailed")}</span>
            <Button
              size="compact"
              variant="quiet"
              onClick={() => void status.refetch()}
            >
              {t("common.retry")}
            </Button>
          </div>
        ) : status.isPending ? (
          t("common.loading")
        ) : account ? (
          <>
            <div className="font-semibold text-fg-1">{displayName}</div>
            {details && <div className="text-caption">{details}</div>}
          </>
        ) : (
          t("joycode.accountSignedOut")
        )}
        {open.isError && (
          <p role="alert" className="text-caption text-destructive">
            {t("joycode.accountOpenFailed")} {extractErrorMessage(open.error)}
          </p>
        )}
      </div>
    </section>
  );
}
