import { createPortal } from "react-dom";
import { badgeVariants } from "@/components/ui/badge";
import { HoverTip } from "@/components/ui/hover-tip";
import { cn } from "@/lib/utils";
import { useEffect, useMemo, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { toast } from "@/lib/toast";
import type { Provider } from "@/types";
import type { AppMode, StartupAttachFailure } from "@/types/proxy";
import { settingsApi } from "@/lib/api";
import { providersApi } from "@/lib/api/providers";
import { proxyApi } from "@/lib/api/proxy";
import { useSettingsQuery } from "@/lib/query";
import {
  proxyKeys,
  useAdoptCodexStackCatalog,
  useAppMode,
  useProxyStack,
  useProxyStatusQuery,
  useSetProxyStackMember,
} from "@/lib/query/proxy";
import {
  useAddToFailoverQueue,
  useAutoFailoverEnabled,
  useFailoverQueue,
  useRemoveFromFailoverQueue,
  useSetAutoFailoverEnabled,
} from "@/lib/query/failover";
import { useModeActions } from "@/hooks/useModeActions";
import { getRoutingReason } from "@/utils/routingReason";
import { CODEX_OFFICIAL_PROVIDER_ID } from "@/utils/providerCapabilities";
import { syncCurrentProvidersLiveSafe } from "@/utils/postChangeSync";
import {
  routeSwitchNeedsRestart,
  routeSwitchNotification,
} from "@/utils/routeSwitchNotification";
import { showDesktopRestartableToast } from "@/utils/desktopRestartToast";
import { DESKTOP_CAPABLE_APPS } from "@/lib/api/desktopApp";
import { extractErrorMessage } from "@/utils/errorUtils";
import { Button } from "@/components/ui/button";
import { Notice } from "@/components/ui/notice";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { ProviderList } from "@/components/providers/ProviderList";
import { CodexStaleClientsNotice } from "@/components/providers/CodexStaleClientsNotice";
import {
  dismissCodexStaleRevision,
  readDismissedCodexStaleRevision,
} from "@/components/providers/mode/codexStaleDismiss";
import {
  blockedFromRouting,
  queueMoveSortUpdates,
} from "@/components/providers/presentation";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { ModeTabs, MODE_TONE } from "./ModeTabs";
import { ModeDialog, type ModeDialogState } from "./ModeDialog";
import {
  sameStackSubagent,
  stackSubagentSettings,
  stackSubagentValue,
  type StackSubagentValue,
} from "./StackSubagentFields";
import { RouteSettingsSheet } from "./RouteSettingsSheet";
import { StackSettingsSheet } from "./StackSettingsSheet";
import { ClaudeStackSettingsSheet } from "./ClaudeStackSettingsSheet";
import { useCodexPauseOfficialLogin } from "./CodexPauseOfficialLogin";
import { useDesktopConfigMessages } from "./useDesktopConfigMessages";
import { type AppIdWith, appHas } from "@/config/appSpecs";

type ListCallbacks = Pick<
  React.ComponentProps<typeof ProviderList>,
  | "onEdit"
  | "onDelete"
  | "onDuplicate"
  | "onConfigureUsage"
  | "onOpenWebsite"
  | "onOpenTerminal"
  | "onCreate"
  | "onOpenAppConfigSettings"
  | "searchOpen"
  | "onSearchOpenChange"
>;

const CLAUDE_ENV_DIR_DISMISS_KEY = "cc-switch:dismissed-claude-env-dir";

function readDismissedClaudeEnvDir(): string | null {
  try {
    return window.localStorage.getItem(CLAUDE_ENV_DIR_DISMISS_KEY);
  } catch {
    return null;
  }
}

function saveDismissedClaudeEnvDir(dir: string): void {
  try {
    window.localStorage.setItem(CLAUDE_ENV_DIR_DISMISS_KEY, dir);
  } catch {
    // 隐私模式或存储不可用时仅在本次会话内关闭
  }
}

interface SwitchModePanelProps extends ListCallbacks {
  app: AppIdWith<"routeMode">;
  statusSlot?: HTMLDivElement | null;
  providers: Record<string, Provider>;
  currentProviderId: string;
  isLoading: boolean;
  scrollRef?: RefObject<HTMLDivElement>;
  onSwitch: (
    provider: Provider,
    options?: { acknowledgedRouting?: boolean },
  ) => unknown;
  onOpenRoutingSettings: () => void;
  startupFailure?: StartupAttachFailure;
  onDismissStartupFailure?: () => void;
  /** 托盘里点了直连下需要路由的那家：到这页后弹同一个「需要路由」对话框 */
  needsRouteRequest?: { providerId: string; nonce: number };
  onNeedsRouteHandled?: () => void;
  /** 正在看的那格变了：新增 / 编辑供应商按它选表单布局。需要是稳定的回调 */
  onViewChange?: (app: AppIdWith<"routeMode">, view: AppMode) => void;
}

/** Gemini CLI、Grok Build 没有聚合模式（Q6）：那一格隐藏，前两格位置不变。 */
const modesFor = (app: AppIdWith<"routeMode">): AppMode[] =>
  appHas(app, "stack") ? ["direct", "route", "stack"] : ["direct", "route"];

/**
 * 切换式应用的供应商页（v7 S1–S3）：模式行 → 通知槽 → 按查看的模式分区的列表。
 * tab 只负责查看；要生效必须点写明后果的按钮（确认框），回到直连也一样。
 */
export function SwitchModePanel({
  statusSlot,
  app,
  providers,
  currentProviderId,
  isLoading,
  scrollRef,
  onSwitch,
  onOpenRoutingSettings,
  startupFailure,
  onDismissStartupFailure,
  needsRouteRequest,
  onNeedsRouteHandled,
  onViewChange,
  ...listCallbacks
}: SwitchModePanelProps) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const appName = APP_DISPLAY_NAME[app];
  const modes = modesFor(app);

  const { data: modeView } = useAppMode(app);
  const active: AppMode =
    modeView && modes.includes(modeView.mode) ? modeView.mode : "direct";
  const directId = modeView?.directProviderId ?? null;
  const routeId = modeView?.routeProviderId ?? null;

  // 离开页面再回来、或生效的模式变了，一律落在生效的那格（「查看中」不持久化）
  const [view, setView] = useState<AppMode>(active);
  const [searchSlot, setSearchSlot] = useState<HTMLDivElement | null>(null);
  useEffect(() => {
    setView(active);
  }, [app, active]);
  useEffect(() => {
    onViewChange?.(app, view);
  }, [app, view, onViewChange]);

  const { data: proxyStatus } = useProxyStatusQuery();
  const serviceRunning = proxyStatus?.running ?? false;
  const { data: settings } = useSettingsQuery();
  const pauseOfficialLogin = useCodexPauseOfficialLogin();
  // Claude Desktop 没有故障转移和路由设置（没有 proxy_config 行）
  const hasFailover = appHas(app, "localProxy");
  const { data: failoverOn = false } = useAutoFailoverEnabled(app, hasFailover);
  const { data: queue } = useFailoverQueue(app, hasFailover);
  const setFailover = useSetAutoFailoverEnabled();
  const addToQueue = useAddToFailoverQueue();
  const removeFromQueue = useRemoveFromFailoverQueue();
  const { data: stack } = useProxyStack(app, appHas(app, "stack"));
  const setStackMember = useSetProxyStackMember();
  const adoptCatalog = useAdoptCodexStackCatalog();
  const modeActions = useModeActions(app);
  const desktopMessages = useDesktopConfigMessages(app === "claude-desktop");
  const { data: agyAdminGatewayPath } = useQuery({
    queryKey: ["agyAdminGatewayPath"],
    queryFn: () => settingsApi.getAgyAdminGatewayPath(),
    refetchInterval: 5000,
    enabled: app === "agy",
  });
  const canCheckClaudeEnvDir =
    app === "claude" && settings !== undefined && !settings.claudeConfigDir;
  const { data: claudeEnvHintRaw } = useQuery({
    queryKey: ["claudeEnvConfigHint", settings?.claudeConfigDir ?? ""],
    queryFn: () => settingsApi.detectClaudeConfigDirEnv(),
    enabled: canCheckClaudeEnvDir,
    staleTime: 60_000,
  });
  const claudeEnvHint = canCheckClaudeEnvDir
    ? (claudeEnvHintRaw ?? null)
    : null;
  const [applyingClaudeEnvDir, setApplyingClaudeEnvDir] = useState(false);
  const [dismissedClaudeEnvDir, setDismissedClaudeEnvDir] = useState<
    string | null
  >(readDismissedClaudeEnvDir);

  const [dialog, setDialog] = useState<ModeDialogState | null>(null);
  const [routeSettingsOpen, setRouteSettingsOpen] = useState(false);
  const [stackSettingsOpen, setStackSettingsOpen] = useState(false);
  const [confirmFailover, setConfirmFailover] = useState(false);
  // 关掉的是哪一代（staleRevision）。面板按应用卸载，所以记在组件外面。
  // 只切换应用、目录和登录都没换代，保持关闭。切走再切回会换代，重新显示。
  const [staleDismissed, setStaleDismissed] = useState<string | null>(
    readDismissedCodexStaleRevision,
  );
  const staleRevision = stack?.staleRevision ?? "";

  // 供应商还没加载完时先等着，到了再弹
  useEffect(() => {
    if (!needsRouteRequest) return;
    const provider = providers[needsRouteRequest.providerId];
    if (!provider) return;
    setDialog({
      kind: "needsRoute",
      providerId: provider.id,
      reason: getRoutingReason(app, provider, t) ?? "",
    });
    onNeedsRouteHandled?.();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [needsRouteRequest?.nonce, providers]);

  const providerList = useMemo(() => Object.values(providers), [providers]);
  const claudeEnvHasSettingsFile = Boolean(
    claudeEnvHint && /[\\/]settings\.json$/i.test(claudeEnvHint.settingsPath),
  );
  const claudeEnvNeedsDirect = active !== "direct";
  const applyClaudeEnvDir = async () => {
    if (!claudeEnvHint || applyingClaudeEnvDir) return;
    if (active !== "direct") {
      setDialog({ kind: "exit" });
      return;
    }
    setApplyingClaudeEnvDir(true);
    try {
      const current = await settingsApi.get();
      const { webdavSync: _w, s3Sync: _s, ...rest } = current;
      await settingsApi.save({
        ...rest,
        claudeConfigDir: claudeEnvHint.dir,
      });

      let imported = false;
      try {
        imported = await providersApi.importClaudeLiveConfig();
      } catch (error) {
        await settingsApi
          .save({
            ...rest,
            claudeConfigDir: current.claudeConfigDir,
          })
          .catch(() => {});
        await Promise.all([
          queryClient.invalidateQueries({ queryKey: ["settings"] }),
          queryClient.invalidateQueries({
            queryKey: ["claudeEnvConfigHint"],
          }),
        ]);
        toast.error(extractErrorMessage(error) || t("settings.importFailed"));
        return;
      }

      const syncResult = await syncCurrentProvidersLiveSafe();
      if (!syncResult.ok) {
        console.warn(
          "[SwitchModePanel] Failed to sync live config after applying CLAUDE_CONFIG_DIR",
          syncResult.error,
        );
      }

      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["settings"] }),
        queryClient.invalidateQueries({ queryKey: ["providers", "claude"] }),
        queryClient.invalidateQueries({ queryKey: ["claudeEnvConfigHint"] }),
        queryClient.invalidateQueries({
          queryKey: ["configStatus", "claude"],
        }),
        queryClient.invalidateQueries({ queryKey: ["claude-login-switch"] }),
      ]);
      void providersApi.updateTrayMenu().catch(() => {});
      if (!syncResult.ok) {
        toast.warning(
          t(
            imported
              ? "provider.claudeEnvDir.importedSyncWarning"
              : "provider.claudeEnvDir.appliedSyncWarning",
          ),
        );
      } else if (imported) {
        toast.success(t("provider.claudeEnvDir.importedSuccess"));
      } else {
        toast.success(t("provider.claudeEnvDir.appliedNoImport"));
      }
    } catch (error) {
      toast.error(
        extractErrorMessage(error) ||
          t("settings.saveFailedGeneric", { defaultValue: "保存失败，请重试" }),
      );
    } finally {
      setApplyingClaudeEnvDir(false);
    }
  };
  const nameOf = (id: string | null) =>
    (id && providers[id]?.name) || t("mode.noProvider");

  const stackMembers = useMemo(() => {
    const members = new Map<string, number>();
    for (const member of stack?.members ?? []) {
      members.set(member.providerId, member.modelIds.length);
    }
    return members;
  }, [stack?.members]);

  const queueIds = useMemo(
    () => (queue ?? []).map((item) => item.providerId),
    [queue],
  );

  const exitAndUse = (provider: Provider) =>
    setDialog({ kind: "exit", useProviderId: provider.id });

  const queueMove = async (provider: Provider, delta: -1 | 1) => {
    const updates = queueMoveSortUpdates(
      queue ?? [],
      providers,
      provider.id,
      delta,
    );
    if (!updates) return;
    const target = updates.findIndex((update) => update.id === provider.id);
    try {
      await providersApi.updateSortOrder(updates, app);
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["failoverQueue", app] }),
        queryClient.invalidateQueries({ queryKey: ["providers", app] }),
      ]);
      toast.success(
        t("mode.queueMoved", { name: provider.name, position: target + 1 }),
      );
    } catch (error) {
      toast.error(extractErrorMessage(error) || t("provider.sortUpdateFailed"));
    }
  };

  const rememberDefault = async (provider: Provider) => {
    try {
      const result = await proxyApi.setProxyRoute(app, provider.id);
      await queryClient.invalidateQueries({ queryKey: ["providers", app] });
      const message = routeSwitchNotification(result, app, provider.name, t);
      if (
        DESKTOP_CAPABLE_APPS.has(app) &&
        routeSwitchNeedsRestart(result, app)
      ) {
        showDesktopRestartableToast({
          app,
          message,
          t,
          options: { closeButton: true },
          queryClient,
          requireRunning: false,
        });
      } else {
        toast.success(message, {
          closeButton: true,
        });
      }
    } catch (error) {
      toast.error(
        t("mode.toast.failed", {
          detail: extractErrorMessage(error) || t("common.unknown"),
        }),
      );
    }
  };

  const switchMode = {
    active,
    view,
    directId,
    routeId,
    failoverOn,
    queue: queueIds,
    stackMembers,
    serviceRunning,
    routingReason: (provider: Provider) =>
      getRoutingReason(app, provider, t) ?? "",
    actions: {
      switchDirect: (provider: Provider) => void onSwitch(provider),
      needsRouteDialog: (provider: Provider) =>
        setDialog({
          kind: "needsRoute",
          providerId: provider.id,
          reason: getRoutingReason(app, provider, t) ?? "",
        }),
      exitAndUse,
      routeTo: (provider: Provider) => void onSwitch(provider),
      queueAdd: (provider: Provider) =>
        addToQueue.mutate({ appType: app, providerId: provider.id }),
      queueRemove: (provider: Provider) =>
        removeFromQueue.mutate({ appType: app, providerId: provider.id }),
      queueMove: (provider: Provider, delta: -1 | 1) =>
        void queueMove(provider, delta),
      stackAdd: (provider: Provider) => {
        setStackMember.mutate({
          appType: app,
          providerId: provider.id,
          enabled: true,
        });
      },
      stackRemove: (provider: Provider) => {
        setStackMember.mutate({
          appType: app,
          providerId: provider.id,
          enabled: false,
        });
      },
      // 聚合生效时换默认当场生效（同切换供应商）；没生效时只记下选择，切换时的确认框预选它
      stackSetDefault: (provider: Provider) =>
        active === "stack"
          ? void onSwitch(provider)
          : void rememberDefault(provider),
    },
  };

  // 页头始终显示实际生效的连接，不跟随正在浏览的模式页签。
  const routeTarget = failoverOn ? t("mode.status.byQueue") : nameOf(routeId);
  const otherMembers = (stack?.members ?? []).filter(
    (member) => member.providerId !== routeId,
  );
  const otherModels = otherMembers.reduce(
    (sum, member) => sum + member.modelIds.length,
    0,
  );
  const status =
    active === "direct"
      ? { lead: t("mode.status.directLead"), value: nameOf(directId) }
      : active === "route"
        ? {
            lead: t("mode.status.routeLead"),
            value: routeTarget,
          }
        : {
            lead: t("mode.status.stackLead"),
            value: t("mode.status.stackValue", {
              name: nameOf(routeId),
              count: otherMembers.length,
              models: otherModels,
            }),
          };

  const handleFailoverChange = (enabled: boolean) => {
    if (enabled && !settings?.failoverConfirmed) {
      setConfirmFailover(true);
      return;
    }
    setFailover.mutate({ appType: app, enabled });
  };

  const confirmFailoverOn = async () => {
    setConfirmFailover(false);
    try {
      const current = await settingsApi.get();
      await settingsApi.save({
        ...current,
        failoverConfirmed: true,
      });
      await queryClient.invalidateQueries({ queryKey: ["settings"] });
    } catch (error) {
      console.error(
        "[SwitchModePanel] Failed to save failover confirmation",
        error,
      );
    }
    setFailover.mutate({ appType: app, enabled: true });
  };

  const enterMode = async (
    target: Exclude<AppMode, "direct">,
    pick: string,
    subagent?: StackSubagentValue,
  ) => {
    // 框里改了子代理设置就先存（聚合还没生效时后端只存不写），进入聚合时随契约一起写进去
    if (
      subagent &&
      !sameStackSubagent(subagent, stackSubagentValue(settings))
    ) {
      const current = await settingsApi.get();
      await settingsApi.save({
        ...current,
        ...stackSubagentSettings(subagent),
      });
      await queryClient.invalidateQueries({ queryKey: ["settings"] });
    }
    await modeActions.enter(target, pick, providers[pick]?.name);
  };

  const eligibleIds = providerList
    .filter((provider) => !blockedFromRouting(app, provider))
    .map((provider) => provider.id);

  const startService = async () => {
    try {
      await proxyApi.startProxyServer();
      await queryClient.invalidateQueries({ queryKey: proxyKeys.status });
    } catch (error) {
      toast.error(
        t("proxy.server.startFailed", {
          detail: extractErrorMessage(error) || t("common.unknown"),
        }),
      );
    }
  };

  const notices: React.ReactNode[] = [];
  if (active !== "direct" && proxyStatus !== undefined && !serviceRunning) {
    notices.push(
      <Notice
        key="broken"
        tone="warning"
        title={t("mode.notice.serviceDown", {
          app: appName,
          mode: t(`mode.names.${active}`),
        })}
        actions={
          <>
            <Button
              variant="neutral"
              size="compact"
              onClick={() => void startService()}
            >
              {t("mode.notice.startService")}
            </Button>
            <Button
              variant="neutral"
              size="compact"
              onClick={() => setDialog({ kind: "exit" })}
            >
              {t("mode.notice.backToDirect")}
            </Button>
          </>
        }
      />,
    );
  }
  if (claudeEnvHint && dismissedClaudeEnvDir !== claudeEnvHint.dir) {
    notices.push(
      <Notice
        key="claudeEnvConfigDir"
        tone="direct"
        title={t("provider.claudeEnvDir.title")}
        onDismiss={() => {
          saveDismissedClaudeEnvDir(claudeEnvHint.dir);
          setDismissedClaudeEnvDir(claudeEnvHint.dir);
        }}
        dismissLabel={t("common.close")}
        actions={
          <>
            <Button
              type="button"
              variant="solid"
              size="compact"
              disabled={applyingClaudeEnvDir}
              onClick={() => void applyClaudeEnvDir()}
            >
              {t(
                claudeEnvNeedsDirect
                  ? "mode.notice.backToDirect"
                  : claudeEnvHasSettingsFile
                    ? "provider.claudeEnvDir.useAndImport"
                    : "provider.claudeEnvDir.useDirectory",
              )}
            </Button>
            {listCallbacks.onOpenAppConfigSettings && (
              <Button
                type="button"
                variant="neutral"
                size="compact"
                onClick={listCallbacks.onOpenAppConfigSettings}
              >
                {t("provider.openDirectorySettings")}
              </Button>
            )}
          </>
        }
      >
        <span className="block break-all">
          {t(
            claudeEnvNeedsDirect
              ? "provider.claudeEnvDir.bodyNeedsDirect"
              : !claudeEnvHasSettingsFile
                ? "provider.claudeEnvDir.bodyDirectoryOnly"
                : claudeEnvHint.hasThirdPartyConfig
                  ? "provider.claudeEnvDir.bodyThirdParty"
                  : "provider.claudeEnvDir.body",
            { path: claudeEnvHint.settingsPath },
          )}
        </span>
      </Notice>,
    );
  }
  if (desktopMessages.length > 0) {
    notices.push(
      <Notice
        key="desktopConfig"
        tone="warning"
        title={t("claudeDesktop.statusTitle")}
      >
        {desktopMessages.map((message) => (
          <span key={message} className="block">
            {message}
          </span>
        ))}
      </Notice>,
    );
  }
  // 管理员下发的系统级配置优先于 CC Switch 写的文件，直连、路由、聚合和 Google 登录都受影响
  if (app === "agy" && agyAdminGatewayPath) {
    notices.push(
      <Notice
        key="agyAdminGateway"
        tone="warning"
        title={t("mode.notice.agyAdminGateway")}
      >
        <span className="block break-words">
          {t("mode.notice.agyAdminGatewayBody", { path: agyAdminGatewayPath })}
        </span>
      </Notice>,
    );
  }
  if (startupFailure) {
    notices.push(
      <Notice
        key="startup"
        tone="warning"
        title={t("mode.notice.attachFailed", {
          app: appName,
          mode: t(`mode.names.${startupFailure.stack ? "stack" : "route"}`),
        })}
        onDismiss={onDismissStartupFailure}
        dismissLabel={t("common.close")}
        actions={
          <Button
            variant="neutral"
            size="compact"
            onClick={() =>
              void modeActions
                .enter(
                  startupFailure.stack ? "stack" : "route",
                  routeId,
                  nameOf(routeId),
                )
                .then(() => onDismissStartupFailure?.())
                .catch((error) =>
                  toast.error(
                    t("mode.toast.failed", {
                      detail: extractErrorMessage(error) || t("common.unknown"),
                    }),
                  ),
                )
            }
          >
            {t("common.retry")}
          </Button>
        }
      >
        {startupFailure.error}
      </Notice>,
    );
  }
  if (view === "stack" && active === "stack" && stack?.notice) {
    notices.push(
      <Notice
        key="stackNotice"
        tone="warning"
        title={t(`provider.${stack.notice}`)}
        actions={
          stack.notice === "routeOwnsCatalog" ? (
            <Button
              variant="neutral"
              size="compact"
              disabled={adoptCatalog.isPending}
              onClick={() => adoptCatalog.mutate()}
            >
              {t("provider.adoptCatalog")}
            </Button>
          ) : undefined
        }
      >
        {stack.noticeReasons?.length
          ? stack.noticeReasons.map((reason) => (
              <div key={reason}>
                {t(`provider.officialModelsReason.${reason}`)}
              </div>
            ))
          : undefined}
      </Notice>,
    );
  }
  if (
    app === "codex" &&
    stack?.staleClients &&
    (stack.staleClients.daemon || stack.staleClients.others) &&
    staleDismissed !== staleRevision
  ) {
    notices.push(
      <CodexStaleClientsNotice
        key="stale"
        staleClients={stack.staleClients}
        onDismiss={() => {
          dismissCodexStaleRevision(staleRevision);
          setStaleDismissed(staleRevision);
        }}
      />,
    );
  }
  // 暂停使用官方登录只在路由 / 聚合下生效；开着就一直提示，免得额度恢复后忘了关
  if (app === "codex" && active !== "direct" && pauseOfficialLogin.paused) {
    notices.push(
      <Notice
        key="officialLoginPaused"
        tone="warning"
        title={t("mode.notice.officialLoginPaused")}
        actions={
          <Button
            variant="neutral"
            size="compact"
            disabled={pauseOfficialLogin.saving}
            onClick={() => void pauseOfficialLogin.setPaused(false)}
          >
            {t("mode.notice.resumeOfficialLogin")}
          </Button>
        }
      >
        {t("mode.notice.officialLoginPausedBody")}
      </Notice>,
    );
  }
  if (view !== active) {
    const cta =
      view === "route"
        ? t("mode.activate.route")
        : view === "stack"
          ? t("mode.activate.stack")
          : t("mode.activate.direct");
    notices.push(
      <Notice
        key="activate"
        tone="neutral"
        title={t("mode.activate.viewing", {
          view: t(`mode.names.${view}`),
          app: appName,
          active: t(`mode.names.${active}`),
        })}
        actions={
          <Button
            variant={view}
            size="regular"
            disabled={modeActions.pending}
            onClick={() =>
              setDialog(
                view === "direct"
                  ? { kind: "exit" }
                  : { kind: "enter", target: view },
              )
            }
          >
            {cta}
          </Button>
        }
      />,
    );
  }

  return (
    <>
      {statusSlot &&
        createPortal(
          <HoverTip content={`${status.lead} ${status.value}`}>
            <span
              tabIndex={0}
              aria-label={`${status.lead} ${status.value}`}
              className={cn(
                badgeVariants({ variant: "outline" }),
                "max-w-full gap-1 border-border bg-surface px-2.5 py-1 text-body font-normal",
              )}
            >
              <span
                aria-hidden="true"
                className={cn(
                  "me-1 h-1.5 w-1.5 shrink-0 rounded-full",
                  (
                    active === "direct"
                      ? Boolean(directId && providers[directId])
                      : serviceRunning &&
                        modeView?.attached &&
                        Boolean(routeId && providers[routeId])
                  )
                    ? MODE_TONE[active].dot
                    : "bg-fg-3",
                )}
              />
              <span className="shrink-0 text-fg-2">
                {t(`mode.names.${active}`)}
              </span>
              <span aria-hidden="true" className="text-fg-3">
                ·
              </span>
              <span className="min-w-0 truncate font-medium text-fg-1">
                {active === "stack" ? nameOf(routeId) : status.value}
              </span>
            </span>
          </HoverTip>,
          statusSlot,
        )}
      <ModeTabs
        modes={modes}
        active={active}
        view={view}
        onView={setView}
        failover={
          hasFailover && view === "route" && active === "route"
            ? {
                enabled: failoverOn,
                disabled: setFailover.isPending,
                onChange: handleFailoverChange,
              }
            : undefined
        }
        onOpenRouteSettings={
          hasFailover && view === "route" && active === "route"
            ? () => setRouteSettingsOpen(true)
            : undefined
        }
        onOpenStackSettings={
          // Claude Code 的档位绑定可以在进入聚合之前先设好
          view === "stack" &&
          (app === "claude" || (app === "codex" && active === "stack"))
            ? () => setStackSettingsOpen(true)
            : undefined
        }
        searchSlotRef={setSearchSlot}
      />
      <div
        ref={scrollRef}
        id="main-content"
        className="min-h-0 flex-1 overflow-y-auto scroll-stable overflow-x-hidden px-6 pb-12 pt-3"
      >
        {notices.length > 0 && (
          <div role="status" className="mb-3 flex flex-col gap-2">
            {notices}
          </div>
        )}
        <ProviderList
          {...listCallbacks}
          providers={providers}
          currentProviderId={currentProviderId}
          appId={app}
          isLoading={isLoading}
          onSwitch={(provider) => void onSwitch(provider)}
          switchMode={switchMode}
          searchSlot={searchSlot}
        />
      </div>

      <ModeDialog
        app={app}
        state={dialog}
        active={active}
        providers={providerList}
        directId={directId}
        eligibleIds={eligibleIds}
        defaultPick={routeId ?? directId}
        stackMembers={(stack?.members ?? []).map((member) => ({
          id: member.providerId,
          name: nameOf(member.providerId),
          models: member.memberModels,
        }))}
        stackSubagent={
          app === "codex" && settings
            ? {
                models: stack?.subagentModels ?? [],
                value: stackSubagentValue(settings),
              }
            : undefined
        }
        onClose={() => setDialog(null)}
        onEnter={enterMode}
        onExit={(useProviderId) =>
          modeActions.exitToDirect({
            directProviderId: directId,
            useProviderId,
            providerName: nameOf(useProviderId ?? directId),
          })
        }
        onSwitchDirect={(providerId) => {
          const provider = providers[providerId];
          if (provider) void onSwitch(provider, { acknowledgedRouting: true });
        }}
      />

      {appHas(app, "localProxy") && (
        <RouteSettingsSheet
          app={app}
          open={routeSettingsOpen}
          onOpenChange={setRouteSettingsOpen}
          onOpenSettings={onOpenRoutingSettings}
        />
      )}

      {app === "codex" && (
        <StackSettingsSheet
          open={stackSettingsOpen}
          onOpenChange={setStackSettingsOpen}
          // 官方默认供应商使用已发布的不带前缀的模型。
          models={(stack?.subagentModels ?? []).filter(
            (model) =>
              model.providerId !== routeId || !model.id.startsWith("ccs-"),
          )}
          // 官方做默认那家时，合并目录里有官方的 codex-auto-review，自动审批默认用它
          routeOfficial={
            !!routeId &&
            (routeId === CODEX_OFFICIAL_PROVIDER_ID ||
              providers[routeId]?.category === "official")
          }
        />
      )}

      {app === "claude" && (
        <ClaudeStackSettingsSheet
          open={stackSettingsOpen}
          onOpenChange={setStackSettingsOpen}
        />
      )}

      <ConfirmDialog
        isOpen={confirmFailover}
        variant="info"
        title={t("confirm.failover.title")}
        message={t("confirm.failover.message")}
        confirmText={t("confirm.failover.confirm")}
        onConfirm={() => void confirmFailoverOn()}
        onCancel={() => setConfirmFailover(false)}
      />
    </>
  );
}
