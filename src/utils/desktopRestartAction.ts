import { ask } from "@tauri-apps/plugin-dialog";
import type { TFunction } from "i18next";
import type { AppId } from "@/lib/api/types";
import { proxyApi } from "@/lib/api/proxy";
import { isMac, isWindows } from "@/lib/platform";
import { toast } from "@/lib/toast";
import type { RouteSwitchResult } from "@/types/proxy";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { extractErrorMessage } from "@/utils/errorUtils";

/** Attaches an action to existing desktop restart notifications. */
export function desktopRestartAction(
  app: AppId,
  t: TFunction,
  route?: RouteSwitchResult,
) {
  if (
    (app !== "claude-desktop" && app !== "agy") ||
    (!isWindows() && !isMac()) ||
    route?.kind === "remembered" ||
    (route &&
      !route.clientConfigChanged &&
      !(app === "agy" && route.kind === "route"))
  ) {
    return undefined;
  }
  const name = APP_DISPLAY_NAME[app];
  return {
    label: t("settings.restartNow"),
    onClick: async () => {
      try {
        const confirmed = await ask(t("desktopRestart.confirm"), {
          title: t("desktopRestart.title", { app: name }),
          kind: "warning",
        });
        if (!confirmed) return;
        const result = await proxyApi.restartProviderDesktop(app);
        if (result === "notRunning") {
          toast.info(t("desktopRestart.notRunning", { app: name }));
        } else {
          toast.success(t("desktopRestart.done", { app: name }));
        }
      } catch (error) {
        toast.error(t("desktopRestart.failed", { app: name }), {
          description: extractErrorMessage(error) || undefined,
        });
      }
    },
  };
}
