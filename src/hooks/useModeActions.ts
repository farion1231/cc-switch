import { useCallback, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { showSuccessWithDesktopRestart } from "@/lib/grokDesktopSync";
import type { AppId } from "@/lib/api";
import { appHas } from "@/config/appSpecs";
import { claudeOfficialSwitchToastExtras } from "@/utils/claudeOfficialSwitchHint";
import { showDesktopRestartableToast } from "@/utils/desktopRestartToast";
import { providersApi } from "@/lib/api/providers";
import { proxyApi } from "@/lib/api/proxy";
import { proxyKeys } from "@/lib/query/proxy";
import { invalidateClaudeOfficialLoginCaches } from "@/lib/query/subscription";
import type { AppMode } from "@/types/proxy";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";

/** 进入 / 离开路由和聚合模式。两个方向都先在确认框里确认，出错由确认框就地显示。 */
export function useModeActions(app: AppId) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [pending, setPending] = useState(false);
  const appName = APP_DISPLAY_NAME[app];
  const restartHint = appHas(app, "restartToApply")
    ? t("mode.toast.restartHint", { app: appName })
    : "";

  const refresh = useCallback(async () => {
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: proxyKeys.status }),
      queryClient.invalidateQueries({ queryKey: proxyKeys.takeoverStatus }),
      queryClient.invalidateQueries({ queryKey: ["providers", app] }),
    ]);
    providersApi.updateTrayMenu().catch(() => undefined);
  }, [app, queryClient]);

  /** 进入路由 / 聚合模式；已经在另一种代理模式时后端一次写完，不经过直连。抛出错误给确认框显示。 */
  const enter = useCallback(
    async (
      mode: Exclude<AppMode, "direct">,
      route: string | null,
      routeName?: string,
    ) => {
      setPending(true);
      try {
        await proxyApi.setProxyTakeoverForApp(
          app,
          true,
          mode === "stack",
          route,
        );
        await refresh();
        const message =
          mode === "route"
            ? // Desktop 的模型列表也换成了路由那家的，要重启才看得到；Antigravity 的网关
              // 设置 CLI 和桌面版都只在启动时读
              t("mode.toast.enteredRoute", {
                app: appName,
                provider: routeName ?? "",
              }) +
              (app === "claude-desktop" || app === "agy" ? restartHint : "")
            : t(
                app === "codex"
                  ? "mode.toast.enteredStack"
                  : // Antigravity 也只在启动时读模型列表
                    app === "claude-desktop" || app === "agy"
                    ? "mode.toast.enteredStackDesktop"
                    : "mode.toast.enteredStackLive",
                { app: appName },
              );
        const needsDesktopRestart =
          appHas(app, "desktopApp") && appHas(app, "restartToApply");
        if (needsDesktopRestart) {
          showDesktopRestartableToast({
            app,
            message,
            t,
            options: { closeButton: true },
            queryClient,
            requireRunning: false,
            appendRestartHint:
              mode === "route" && app !== "claude-desktop" && app !== "agy",
          });
        } else {
          showSuccessWithDesktopRestart(app, message, t, { closeButton: true });
        }
      } finally {
        setPending(false);
      }
    },
    [app, appName, queryClient, refresh, restartHint, t],
  );

  /**
   * 回到直连（确认框里确认后调用）。`useProviderId` 不为空时回到直连后改用这家
   * （「回到直连并使用」）。抛出错误给确认框显示。
   */
  const exitToDirect = useCallback(
    async ({
      directProviderId,
      useProviderId,
      providerName,
      toOfficial = false,
    }: {
      directProviderId: string | null;
      useProviderId?: string;
      providerName: string;
      /** 回到直连后用的是官方卡 */
      toOfficial?: boolean;
    }) => {
      setPending(true);
      try {
        await proxyApi.setProxyTakeoverForApp(app, false);
        if (useProviderId && useProviderId !== directProviderId) {
          await providersApi.switch(useProviderId, app);
        }
        await refresh();
        if (app === "claude") {
          await invalidateClaudeOfficialLoginCaches(queryClient);
        }
        const exitMessage = [
          t("mode.toast.exited", { app: appName, provider: providerName }),
          restartHint,
        ]
          .filter(Boolean)
          .join("");
        if (appHas(app, "desktopApp") && appHas(app, "restartToApply")) {
          showDesktopRestartableToast({
            app,
            message: exitMessage,
            t,
            options: { closeButton: true },
            queryClient,
            requireRunning: false,
          });
        } else {
          showSuccessWithDesktopRestart(app, exitMessage, t, {
            closeButton: true,
            ...(app === "claude" && toOfficial
              ? claudeOfficialSwitchToastExtras(t)
              : {}),
          });
        }
      } catch (error) {
        await refresh();
        if (app === "claude") {
          await invalidateClaudeOfficialLoginCaches(queryClient);
        }
        throw error;
      } finally {
        setPending(false);
      }
    },
    [app, appName, queryClient, refresh, restartHint, t],
  );

  return { enter, exitToDirect, pending, restartHint };
}
