import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import {
  dismissDesktopRestartRequest,
  executeDesktopAppRestart,
  setSkipDesktopRestartConfirm,
  useDesktopRestartRequest,
} from "@/utils/desktopRestartToast";

export function DesktopAppRestartHost() {
  const { t } = useTranslation();
  const request = useDesktopRestartRequest();
  const [pending, setPending] = useState(false);

  useEffect(() => {
    setPending(false);
  }, [request?.app, request?.displayName]);

  return (
    <ConfirmDialog
      isOpen={Boolean(request)}
      title={
        request
          ? t("appPage.desktopApp.confirmRestartTitle", {
              name: request.displayName,
            })
          : ""
      }
      message={
        request
          ? t("appPage.desktopApp.confirmRestartMessage", {
              name: request.displayName,
            })
          : ""
      }
      confirmText={t("appPage.desktopApp.confirmRestart")}
      checkboxLabel={t("appPage.desktopApp.dontAskAgain")}
      pending={pending}
      onConfirm={async (skipNextTime) => {
        if (!request || pending) return;
        if (skipNextTime) {
          setSkipDesktopRestartConfirm(true);
        }
        setPending(true);
        try {
          await executeDesktopAppRestart({
            app: request.app,
            displayName: request.displayName,
            t,
            queryClient: request.queryClient,
          });
        } finally {
          setPending(false);
          dismissDesktopRestartRequest();
        }
      }}
      onCancel={() => {
        if (!pending) {
          dismissDesktopRestartRequest();
        }
      }}
    />
  );
}
