import { useState } from "react";
import { RotateCw } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Notice } from "@/components/ui/notice";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import {
  useAcknowledgeCodexStaleClients,
  useRestartCodexAppServerDaemon,
  useRestartCodexDesktops,
} from "@/lib/query/proxy";
import type { CodexDesktopClient, CodexStaleClients } from "@/types/proxy";

interface CodexStaleClientsNoticeProps {
  staleClients: CodexStaleClients;
  desktopTargets?: CodexDesktopClient[];
  onDismiss?: () => void;
}

function desktopRestartLabel(desktops: CodexDesktopClient[]) {
  if (desktops.length > 1) return "restartDesktops";
  return desktops[0]?.edition === "beta"
    ? "restartDesktopBeta"
    : "restartDesktop";
}

export function CodexStaleClientsNotice({
  staleClients,
  desktopTargets: desktops = [],
  onDismiss,
}: CodexStaleClientsNoticeProps) {
  const { t } = useTranslation();
  const [targets, setTargets] = useState<
    "daemon" | CodexDesktopClient[] | null
  >(null);
  const restartDaemon = useRestartCodexAppServerDaemon();
  const restartDesktops = useRestartCodexDesktops();
  const pending = restartDaemon.isPending || restartDesktops.isPending;
  const hasDesktopTargets = desktops.length > 0;
  const acknowledge = useAcknowledgeCodexStaleClients();
  const dismiss = () => {
    if (staleClients.unverified) acknowledge.mutate();
    onDismiss?.();
  };
  const confirmationLabel =
    targets === "daemon" ? "restart" : desktopRestartLabel(targets ?? desktops);
  const close = () => setTargets(null);

  return (
    <>
      <Notice
        tone="warning"
        title={t(
          staleClients.unverified
            ? "proxy.stackMode.codexStale.unverifiedTitle"
            : staleClients.auth
              ? "proxy.stackMode.codexStale.authTitle"
              : "proxy.stackMode.codexStale.title",
        )}
        onDismiss={onDismiss || staleClients.unverified ? dismiss : undefined}
        dismissLabel={t("common.close")}
        actions={
          (hasDesktopTargets || staleClients.daemon) && (
            <Button
              variant="neutral"
              size="compact"
              disabled={pending}
              onClick={() =>
                setTargets(hasDesktopTargets ? desktops : "daemon")
              }
            >
              <RotateCw
                aria-hidden="true"
                className={`h-3.5 w-3.5 ${pending ? "animate-spin" : ""}`}
              />
              {t(
                `proxy.stackMode.codexStale.${
                  hasDesktopTargets ? desktopRestartLabel(desktops) : "restart"
                }`,
              )}
            </Button>
          )
        }
      >
        {staleClients.daemon && (
          <span className="block">
            {t("proxy.stackMode.codexStale.daemon")}
          </span>
        )}
        {staleClients.others && (
          <span className="block">
            {t("proxy.stackMode.codexStale.others")}
          </span>
        )}
        {staleClients.unverified && (
          <span className="block">
            {t("proxy.stackMode.codexStale.unverifiedHint")}
          </span>
        )}
      </Notice>
      <ConfirmDialog
        isOpen={targets !== null}
        title={t(
          `proxy.stackMode.codexStale.${
            confirmationLabel === "restartDesktops"
              ? "confirmAllTitle"
              : confirmationLabel === "restart"
                ? "confirmTitle"
                : confirmationLabel
          }`,
        )}
        message={t(
          confirmationLabel === "restartDesktops"
            ? "proxy.stackMode.codexStale.confirmAllMessage"
            : confirmationLabel === "restart"
              ? "proxy.stackMode.codexStale.confirmMessage"
              : "proxy.stackMode.codexStale.confirmDesktopMessage",
        )}
        confirmText={t("proxy.stackMode.codexStale.confirm")}
        pending={pending}
        onConfirm={() => {
          if (targets === "daemon") {
            restartDaemon.mutate(undefined, { onSettled: close });
          } else if (targets) {
            restartDesktops.mutate(
              targets.map(({ id }) => id),
              { onSettled: close },
            );
          }
        }}
        onCancel={close}
      />
    </>
  );
}
