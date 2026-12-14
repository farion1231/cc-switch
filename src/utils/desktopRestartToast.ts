import { useSyncExternalStore } from "react";
import type { QueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import type { ExternalToast } from "sonner";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { DESKTOP_CAPABLE_APPS, desktopAppApi } from "@/lib/api/desktopApp";
import type { AppId } from "@/lib/api/types";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";

export const SKIP_DESKTOP_RESTART_CONFIRM_KEY =
  "cc-switch:skip-desktop-restart-confirm";

const RESTART_TOAST_MIN_DURATION_MS = 8000;

export interface DesktopRestartRequest {
  app: AppId;
  displayName: string;
  queryClient?: QueryClient;
}

let activeRequest: DesktopRestartRequest | null = null;
const requestListeners = new Set<() => void>();
const restartingApps = new Set<AppId>();

function emitRequestChange() {
  for (const listener of requestListeners) {
    listener();
  }
}

export function subscribeDesktopRestartRequest(listener: () => void) {
  requestListeners.add(listener);
  return () => {
    requestListeners.delete(listener);
  };
}

export function getDesktopRestartRequest(): DesktopRestartRequest | null {
  return activeRequest;
}

export function useDesktopRestartRequest(): DesktopRestartRequest | null {
  return useSyncExternalStore(
    subscribeDesktopRestartRequest,
    getDesktopRestartRequest,
    () => null,
  );
}

export function dismissDesktopRestartRequest(): void {
  if (activeRequest === null) return;
  activeRequest = null;
  emitRequestChange();
}

export function shouldSkipDesktopRestartConfirm(): boolean {
  try {
    return (
      window.localStorage.getItem(SKIP_DESKTOP_RESTART_CONFIRM_KEY) === "1"
    );
  } catch {
    return false;
  }
}

export function setSkipDesktopRestartConfirm(skip: boolean): void {
  try {
    if (skip) {
      window.localStorage.setItem(SKIP_DESKTOP_RESTART_CONFIRM_KEY, "1");
    } else {
      window.localStorage.removeItem(SKIP_DESKTOP_RESTART_CONFIRM_KEY);
    }
  } catch {
    // Ignore storage errors in restricted environments.
  }
}

export async function executeDesktopAppRestart({
  app,
  displayName,
  t,
  queryClient,
}: {
  app: AppId;
  displayName: string;
  t: TFunction;
  queryClient?: QueryClient;
}): Promise<void> {
  if (restartingApps.has(app)) {
    return;
  }
  restartingApps.add(app);
  try {
    await desktopAppApi.restart(app);
    toast.success(t("appPage.desktopApp.restarted", { name: displayName }), {
      closeButton: true,
    });
    if (queryClient) {
      await queryClient.invalidateQueries({
        queryKey: ["desktop-app-status", app],
      });
      if (app === "codex") {
        await queryClient.invalidateQueries({
          queryKey: ["providers", "codex"],
        });
      }
    }
  } catch (error) {
    const message = extractErrorMessage(error) || t("common.unknown");
    toast.error(
      t("appPage.desktopApp.restartFailed", {
        name: displayName,
        error: message,
      }),
    );
    if (queryClient) {
      await queryClient.invalidateQueries({
        queryKey: ["desktop-app-status", app],
      });
    }
  } finally {
    restartingApps.delete(app);
  }
}

export function requestDesktopAppRestart({
  app,
  displayName,
  running,
  t,
  queryClient,
}: {
  app: AppId;
  displayName: string;
  running: boolean;
  t: TFunction;
  queryClient?: QueryClient;
}): void {
  if (restartingApps.has(app)) {
    return;
  }
  if (running && !shouldSkipDesktopRestartConfirm()) {
    activeRequest = { app, displayName, queryClient };
    emitRequestChange();
    return;
  }
  void executeDesktopAppRestart({ app, displayName, t, queryClient });
}

/**
 * Show a success toast immediately, and if the app has an installed desktop client
 * (and is running when `requireRunning` is set), attach a "Restart app" action in-place.
 */
export function showDesktopRestartableToast({
  app,
  message,
  t,
  options,
  queryClient,
  requireRunning = false,
  appendRestartHint = false,
}: {
  app: AppId;
  message: string;
  t: TFunction;
  options?: ExternalToast;
  queryClient?: QueryClient;
  requireRunning?: boolean;
  appendRestartHint?: boolean;
}): string | number {
  const id = toast.success(message, options);
  if (!DESKTOP_CAPABLE_APPS.has(app) || options?.action) {
    return id;
  }

  void desktopAppApi
    .getStatus(app, false)
    .then((status) => {
      if (!status.supported || !status.installed) {
        return;
      }
      if (requireRunning && !status.running) {
        return;
      }
      const displayName = status.displayName || APP_DISPLAY_NAME[app];
      const description =
        options?.description ??
        (appendRestartHint
          ? t("mode.toast.restartHint", { app: displayName }).trim() ||
            undefined
          : undefined);
      toast.success(message, {
        ...options,
        ...(id !== undefined ? { id } : {}),
        ...(description ? { description } : {}),
        duration: Math.max(
          options?.duration ?? 0,
          RESTART_TOAST_MIN_DURATION_MS,
        ),
        closeButton: options?.closeButton ?? true,
        action: {
          label: t("appPage.desktopApp.restartApp"),
          onClick: () => {
            requestDesktopAppRestart({
              app,
              displayName,
              running: status.running,
              t,
              queryClient,
            });
          },
        },
      });
    })
    .catch(() => {
      // Desktop detection failure must never break the primary config toast.
    });

  return id;
}
