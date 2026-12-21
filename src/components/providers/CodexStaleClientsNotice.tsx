import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { RotateCw } from "lucide-react";
import { useTranslation } from "react-i18next";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { Button } from "@/components/ui/button";
import { Notice } from "@/components/ui/notice";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { desktopAppApi } from "@/lib/api/desktopApp";
import {
  useAcknowledgeCodexStaleClients,
  useRestartCodexAppServerDaemon,
} from "@/lib/query/proxy";
import type { CodexStaleClients } from "@/types/proxy";
import {
  executeDesktopAppRestart,
  setSkipDesktopRestartConfirm,
  shouldSkipDesktopRestartConfirm,
} from "@/utils/desktopRestartToast";

interface CodexStaleClientsNoticeProps {
  staleClients: CodexStaleClients;
  onDismiss?: () => void;
}

/**
 * Codex 客户端可能缓存着旧账号或模型列表（模型目录只在启动时读，切换账号或直连、路由、聚合
 * 模式后都会变）。命令行连的守护进程确认后一键重启；若检测到本机已安装 Codex 桌面版，也提供
 * 可选的一键重启桌面端按钮，未安装时仍只提示用户彻底退出再开。重启会中断正在运行的任务，
 * 执行期间确认框保持打开。看不到桌面版、编辑器插件进程时（Windows），只能说「可能」，关掉
 * 提示时让后端记下现在这份，同一份不再提示。
 */
export function CodexStaleClientsNotice({
  staleClients,
  onDismiss,
}: CodexStaleClientsNoticeProps) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [confirmingDaemon, setConfirmingDaemon] = useState(false);
  const [confirmingDesktop, setConfirmingDesktop] = useState(false);
  const [desktopRestarting, setDesktopRestarting] = useState(false);
  const restartDaemon = useRestartCodexAppServerDaemon();
  const acknowledge = useAcknowledgeCodexStaleClients();
  const { data: desktopStatus } = useQuery({
    queryKey: ["desktop-app-status", "codex"],
    queryFn: () => desktopAppApi.getStatus("codex", false),
    staleTime: 10_000,
    refetchOnWindowFocus: true,
  });

  const showDesktopRestart =
    Boolean(staleClients.others || staleClients.unverified) &&
    Boolean(desktopStatus?.supported && desktopStatus.installed);
  const desktopDisplayName =
    desktopStatus?.displayName || APP_DISPLAY_NAME.codex;

  const dismiss = () => {
    if (staleClients.unverified) acknowledge.mutate();
    onDismiss?.();
  };

  const runDesktopRestart = async () => {
    if (desktopRestarting) return;
    setDesktopRestarting(true);
    try {
      await executeDesktopAppRestart({
        app: "codex",
        displayName: desktopDisplayName,
        t,
        queryClient,
      });
    } finally {
      setDesktopRestarting(false);
    }
  };

  const handleDesktopRestartClick = async () => {
    if (desktopRestarting) return;
    let latestRunning = Boolean(desktopStatus?.running);
    try {
      const latest = await desktopAppApi.getStatus("codex", false);
      if (!latest.supported || !latest.installed) {
        await queryClient.invalidateQueries({
          queryKey: ["desktop-app-status", "codex"],
        });
        return;
      }
      latestRunning = latest.running;
    } catch {
      // Fall back to cached running status if live check fails.
    }
    if (latestRunning && !shouldSkipDesktopRestartConfirm()) {
      setConfirmingDesktop(true);
      return;
    }
    void runDesktopRestart();
  };

  const actions =
    staleClients.daemon || showDesktopRestart ? (
      <div className="flex flex-wrap items-center gap-2">
        {staleClients.daemon && (
          <Button
            variant="neutral"
            size="compact"
            disabled={restartDaemon.isPending}
            onClick={() => setConfirmingDaemon(true)}
          >
            <RotateCw
              className={`h-3.5 w-3.5 ${restartDaemon.isPending ? "animate-spin" : ""}`}
            />
            {t("proxy.stackMode.codexStale.restart")}
          </Button>
        )}
        {showDesktopRestart && (
          <Button
            variant="neutral"
            size="compact"
            disabled={desktopRestarting}
            onClick={() => void handleDesktopRestartClick()}
          >
            <RotateCw
              className={`h-3.5 w-3.5 ${desktopRestarting ? "animate-spin" : ""}`}
            />
            {t("proxy.stackMode.codexStale.restartDesktop")}
          </Button>
        )}
      </div>
    ) : undefined;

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
        actions={actions}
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
        isOpen={confirmingDaemon}
        title={t("proxy.stackMode.codexStale.confirmTitle")}
        message={t("proxy.stackMode.codexStale.confirmMessage")}
        confirmText={t("proxy.stackMode.codexStale.confirm")}
        pending={restartDaemon.isPending}
        onConfirm={() =>
          restartDaemon.mutate(undefined, {
            onSettled: () => setConfirmingDaemon(false),
          })
        }
        onCancel={() => setConfirmingDaemon(false)}
      />
      <ConfirmDialog
        isOpen={confirmingDesktop}
        title={t("appPage.desktopApp.confirmRestartTitle", {
          name: desktopDisplayName,
        })}
        message={t("appPage.desktopApp.confirmRestartMessage", {
          name: desktopDisplayName,
        })}
        confirmText={t("appPage.desktopApp.confirmRestart")}
        checkboxLabel={t("appPage.desktopApp.dontAskAgain")}
        pending={desktopRestarting}
        onConfirm={(skipNextTime) => {
          if (skipNextTime) {
            setSkipDesktopRestartConfirm(true);
          }
          setConfirmingDesktop(false);
          void runDesktopRestart();
        }}
        onCancel={() => setConfirmingDesktop(false)}
      />
    </>
  );
}
