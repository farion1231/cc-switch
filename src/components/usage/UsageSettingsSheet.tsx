import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ChevronRight, Loader2 } from "lucide-react";
import { toast } from "sonner";
import {
  Sheet,
  SheetBody,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { Button } from "@/components/ui/button";
import { HelpTip } from "@/components/ui/help-tip";
import { Switch } from "@/components/ui/switch";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import type { UsageDisplaySettings } from "@/types";
import { useGlobalProxyConfig } from "@/lib/query/proxy";
import { usageApi } from "@/lib/api/usage";
import {
  useGrokDesktopUsageStatus,
  useSetGrokDesktopUsageEnabled,
} from "@/lib/query/usage";
import { extractErrorMessage } from "@/utils/errorUtils";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { KNOWN_APP_TYPES } from "@/types/usage";
import { cn } from "@/lib/utils";
import { getResolvedLang, joinNames } from "./format";
import { UsageDisplaySection } from "./UsageDisplaySection";
import { settingsCardClass, settingsGroupTitleClass } from "./settingsStyles";

interface UsageSettingsSheetProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  sessionAutoSyncEnabled: boolean;
  onSessionAutoSyncEnabledChange?: (next: boolean) => void;
  /** 「刚刚同步」「N 分钟前同步」；还没手动同步过时为空 */
  syncedLabel?: string;
  syncing: boolean;
  onSyncNow: () => void;
  /** 打开设置 → 本地路由（「记录请求用量」开关在那里） */
  onOpenRoutingSettings?: () => void;
  rebuildingCodex: boolean;
  /** 只负责打开确认框；确认框里写清后果 */
  onRebuildCodex: () => void;
  /** 打开用量页时扫描会话日志的间隔 */
  refreshIntervalMs: number;
  refreshIntervalOptions: readonly number[];
  onRefreshIntervalChange: (next: number) => void;
  /** 金额显示币种、侧栏「今日」、趋势图样式（设备级设置） */
  usageDisplay?: UsageDisplaySettings;
  onUsageDisplayChange?: (
    next: UsageDisplaySettings,
  ) => Promise<boolean> | boolean | void;
  /** 打开导出弹窗（抽屉先关掉）；导出范围默认跟随页面当前筛选 */
  onOpenExport: () => void;
  /** 打开定价对话框（抽屉先关掉） */
  onOpenPricing: () => void;
}

/** 抽屉里的一组：小标题 + 内容 */
function SettingsGroup({
  title,
  children,
}: {
  title: string;
  children: ReactNode;
}) {
  return (
    <section className="flex flex-col gap-2">
      <h3 className={settingsGroupTitleClass}>{title}</h3>
      {children}
    </section>
  );
}

/** 标题行：标题和「?」在左，开关 / 状态 / 按钮在右 */
function RowHeader({
  title,
  help,
  trailing,
}: {
  title: string;
  help: { title: string; body: ReactNode };
  trailing?: ReactNode;
}) {
  return (
    <div className="flex min-h-7 items-center gap-3">
      <div className="flex min-w-0 flex-1 items-center gap-0.5">
        <h4 className="m-0 truncate text-strong font-semibold text-fg-1">
          {title}
        </h4>
        <span className="pointer-events-auto flex">
          <HelpTip title={help.title}>{help.body}</HelpTip>
        </span>
      </div>
      {trailing}
    </div>
  );
}

/** 一组里的一行设置：同组几行放进一张卡，行间一道分隔线（不是每个字段一道） */
function SettingsRow({
  title,
  help,
  trailing,
  children,
}: {
  title: string;
  help: { title: string; body: ReactNode };
  trailing?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <section className="flex flex-col gap-2.5 px-4 py-3.5">
      <RowHeader title={title} help={help} trailing={trailing} />
      {children}
    </section>
  );
}

function LoggingStatus() {
  const { t } = useTranslation();
  const { data: config, isLoading } = useGlobalProxyConfig();
  if (isLoading || !config) {
    return (
      <Loader2
        aria-hidden="true"
        className="h-4 w-4 text-fg-3 motion-safe:animate-spin"
      />
    );
  }
  return (
    <span className="text-body text-fg-2">
      {config.enableLogging ? t("usage.sources.on") : t("usage.sources.off")}
    </span>
  );
}

function CodexLongContextSwitch() {
  const { t } = useTranslation();
  const client = useQueryClient();
  const queryKey = ["codex-long-context-pricing"] as const;
  const pricing = useQuery({
    queryKey,
    queryFn: usageApi.getCodexLongContextPricing,
  });
  const save = useMutation({
    mutationFn: usageApi.setCodexLongContextPricing,
    // 统计由后端 usage-log-recorded 事件统一刷新。
    onSuccess: (_, enabled) => client.setQueryData(queryKey, enabled),
    onError: () => toast.error(t("usage.settings.codexLongContextSaveFailed")),
  });

  if (pricing.isError) {
    return (
      <Button
        size="compact"
        variant="neutral"
        disabled={pricing.isFetching}
        onClick={() => void pricing.refetch()}
      >
        {t("common.retry")}
      </Button>
    );
  }
  if (pricing.isPending) {
    return (
      <Loader2
        className="h-4 w-4 motion-safe:animate-spin"
        aria-label={t("common.loading")}
      />
    );
  }
  return (
    <Switch
      checked={pricing.data}
      disabled={save.isPending || pricing.isFetching}
      onCheckedChange={save.mutate}
      aria-label={t("usage.settings.codexLongContextTitle")}
    />
  );
}

/** Grok Build Desktop 的用量要靠 hook 记；没装桌面端时整行不显示 */
function GrokDesktopUsageRow({ open }: { open: boolean }) {
  const { t } = useTranslation();
  const { data: status } = useGrokDesktopUsageStatus(open);
  const setEnabled = useSetGrokDesktopUsageEnabled();
  if (!status?.available) return null;
  const title = t("usage.sources.grokDesktopTitle");
  return (
    <SettingsRow
      title={title}
      help={{
        title: t("usage.sources.grokDesktopHelpTitle"),
        body: t("usage.sources.grokDesktopHelp"),
      }}
      trailing={
        <Switch
          checked={status.enabled}
          disabled={setEnabled.isPending || (status.blocked && !status.enabled)}
          onCheckedChange={(next) =>
            setEnabled.mutate(next, {
              onError: (error) =>
                toast.error(
                  t("usage.sources.grokDesktopFailed", {
                    error: extractErrorMessage(error),
                  }),
                ),
            })
          }
          aria-label={title}
        />
      }
    >
      <p className="m-0 text-caption text-fg-2">
        {status.blocked
          ? t("usage.sources.grokDesktopBlocked")
          : t("usage.sources.grokDesktopNote")}
      </p>
    </SettingsRow>
  );
}

/** 会话日志扫描说明卡正文：定义 + 扫描频率 + 覆盖应用范围（全部用 span，兼容 HelpTip 内部的 sr-only span） */
function ScanHelpBody({
  summary,
  cadenceTitle,
  cadenceBackground,
  cadenceForeground,
  supportedLabel,
  supportedApps,
  unsupportedLabel,
  unsupportedApps,
}: {
  summary: string;
  cadenceTitle: string;
  cadenceBackground: string;
  cadenceForeground: string;
  supportedLabel: string;
  supportedApps: string;
  unsupportedLabel: string;
  unsupportedApps: string;
}) {
  return (
    <>
      <span className="block">{summary}</span>
      <span className="mt-1.5 flex flex-col gap-0.5 border-t border-border/60 pt-1.5 text-fg-2">
        <span className="block font-medium text-fg-1">{cadenceTitle}</span>
        <span className="block">{cadenceBackground}</span>
        <span className="block">{cadenceForeground}</span>
      </span>
      <span className="mt-1.5 flex flex-col gap-1 border-t border-border/60 pt-1.5 text-fg-2">
        <span className="block">
          <span className="font-medium text-fg-1">{supportedLabel}</span>
          {supportedApps}
        </span>
        <span className="block">
          <span className="font-medium text-fg-1">{unsupportedLabel}</span>
          {unsupportedApps}
        </span>
      </span>
    </>
  );
}

/**
 * 用量页唯一的设置入口：数据来源（会话日志扫描与间隔、路由请求日志、Grok Build Desktop、Codex 用量维护）、
 * 导出（打开导出弹窗）、显示（币种、侧栏「今日」、趋势图样式）、定价（打开定价对话框）。
 */
export function UsageSettingsSheet({
  open,
  onOpenChange,
  sessionAutoSyncEnabled,
  onSessionAutoSyncEnabledChange,
  syncedLabel,
  syncing,
  onSyncNow,
  onOpenRoutingSettings,
  rebuildingCodex,
  onRebuildCodex,
  refreshIntervalMs,
  refreshIntervalOptions,
  onRefreshIntervalChange,
  usageDisplay,
  onUsageDisplayChange,
  onOpenExport,
  onOpenPricing,
}: UsageSettingsSheetProps) {
  const { t, i18n } = useTranslation();
  const lang = getResolvedLang(i18n);
  const coveredApps = joinNames(
    KNOWN_APP_TYPES.map((app) => APP_DISPLAY_NAME[app]),
    lang,
  );
  const unsupportedApps = joinNames(
    [APP_DISPLAY_NAME.hermes, APP_DISPLAY_NAME.openclaw],
    lang,
  );
  const coverageSummary = t("usage.sources.coverageSummary", {
    total: KNOWN_APP_TYPES.length,
  });

  const scanSubtitle = sessionAutoSyncEnabled
    ? syncedLabel
      ? `${coverageSummary} · ${syncedLabel}`
      : coverageSummary
    : syncedLabel
      ? `${t("usage.sources.cadenceOff")} · ${syncedLabel}`
      : t("usage.sources.cadenceOff");

  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent
        width={440}
        closeLabel={t("common.close")}
        dismissOnOutsideClick
      >
        <SheetHeader className="pb-3">
          <SheetTitle>{t("usage.settings.title")}</SheetTitle>
          <SheetDescription className="sr-only">
            {t("usage.settings.title")}
          </SheetDescription>
        </SheetHeader>
        <SheetBody className="flex flex-col gap-6 border-t border-border">
          <SettingsGroup title={t("usage.dataSources")}>
            <div className="divide-y divide-border overflow-hidden rounded-panel border border-border">
              <SettingsRow
                title={t("usage.sources.scanTitle")}
                help={{
                  title: t("usage.sources.scanHelpTitle"),
                  body: (
                    <ScanHelpBody
                      summary={t("usage.sources.scanHelp")}
                      cadenceTitle={t("usage.sources.cadenceTitle")}
                      cadenceBackground={t("usage.sources.cadenceBackground")}
                      cadenceForeground={t("usage.sources.cadenceForeground")}
                      supportedLabel={t("usage.sources.supportedLabel", {
                        total: KNOWN_APP_TYPES.length,
                      })}
                      supportedApps={coveredApps}
                      unsupportedLabel={t("usage.sources.unsupportedLabel")}
                      unsupportedApps={unsupportedApps}
                    />
                  ),
                }}
                trailing={
                  <Switch
                    checked={sessionAutoSyncEnabled}
                    onCheckedChange={(value) =>
                      onSessionAutoSyncEnabledChange?.(value)
                    }
                    aria-label={t("usage.sources.scanTitle")}
                  />
                }
              >
                <p className="m-0 text-caption text-fg-2">{scanSubtitle}</p>
                <div className="flex items-center justify-between gap-3">
                  {sessionAutoSyncEnabled ? (
                    <Select
                      value={String(refreshIntervalMs)}
                      onValueChange={(next) => {
                        const ms = Number(next);
                        if (refreshIntervalOptions.includes(ms)) {
                          onRefreshIntervalChange(ms);
                        }
                      }}
                    >
                      <SelectTrigger
                        className="h-7 w-auto min-w-[120px] text-body"
                        aria-label={t("usage.refreshInterval")}
                      >
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {refreshIntervalOptions.map((ms) => (
                          <SelectItem key={ms} value={String(ms)}>
                            {t("usage.refreshMenu.label", {
                              seconds: ms / 1000,
                            })}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  ) : (
                    <span />
                  )}
                  <Button
                    type="button"
                    variant="neutral"
                    size="compact"
                    disabled={syncing}
                    onClick={onSyncNow}
                  >
                    {syncing && (
                      <Loader2
                        aria-hidden="true"
                        className="h-3.5 w-3.5 motion-safe:animate-spin"
                      />
                    )}
                    {t("usage.sessionSync.syncNow")}
                  </Button>
                </div>
              </SettingsRow>

              {/* 只读状态 + 去别处修改：整行就是入口（「已开启 ›」），不再单放一个按钮 */}
              <div className="relative">
                {onOpenRoutingSettings && (
                  <button
                    type="button"
                    aria-label={t("usage.sources.editLogging")}
                    className="absolute inset-0 transition-colors hover:bg-subtle focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
                    onClick={() => {
                      onOpenChange(false);
                      onOpenRoutingSettings();
                    }}
                  />
                )}
                <div className="pointer-events-none relative px-4 py-3.5">
                  <RowHeader
                    title={t("routingSettings.logging")}
                    help={{
                      title: t("usage.sources.loggingHelpTitle"),
                      body: t("usage.sources.loggingHelp"),
                    }}
                    trailing={
                      <span className="flex items-center gap-0.5">
                        {open ? <LoggingStatus /> : null}
                        {onOpenRoutingSettings && (
                          <ChevronRight
                            aria-hidden="true"
                            className="h-4 w-4 text-fg-3"
                          />
                        )}
                      </span>
                    }
                  />
                </div>
              </div>

              <GrokDesktopUsageRow open={open} />

              <SettingsRow
                title={t("usage.rebuildCodex.title")}
                help={{
                  title: t("usage.sources.codexHelpTitle"),
                  body: t("usage.rebuildCodex.description"),
                }}
                trailing={
                  <Button
                    type="button"
                    variant="neutral"
                    size="compact"
                    className="shrink-0"
                    disabled={rebuildingCodex}
                    onClick={onRebuildCodex}
                  >
                    {rebuildingCodex && (
                      <Loader2
                        aria-hidden="true"
                        className="h-3.5 w-3.5 motion-safe:animate-spin"
                      />
                    )}
                    {t("usage.rebuildCodex.actionEllipsis")}
                  </Button>
                }
              >
                <p className="m-0 text-caption text-fg-2">
                  {t("usage.rebuildCodex.warning")}
                </p>
              </SettingsRow>
            </div>
          </SettingsGroup>

          <SettingsGroup title={t("usage.export.title")}>
            <div className={cn(settingsCardClass, "flex-row items-center")}>
              <p className="m-0 min-w-0 flex-1 text-caption text-fg-2">
                {t("usage.settings.exportSummary")}
              </p>
              <Button
                type="button"
                variant="neutral"
                size="compact"
                aria-haspopup="dialog"
                onClick={() => {
                  onOpenChange(false);
                  onOpenExport();
                }}
              >
                {t("usage.export.button")}
              </Button>
            </div>
          </SettingsGroup>

          {onUsageDisplayChange && (
            <UsageDisplaySection
              value={usageDisplay}
              onChange={onUsageDisplayChange}
            />
          )}

          <SettingsGroup title={t("usage.tabs.pricing")}>
            <div className="divide-y divide-border overflow-hidden rounded-panel border border-border">
              <div className="flex items-center gap-3 px-4 py-3.5">
                <p className="m-0 min-w-0 flex-1 text-caption text-fg-2">
                  {t("usage.settings.pricingSummary")}
                </p>
                <Button
                  type="button"
                  variant="neutral"
                  size="compact"
                  onClick={() => {
                    onOpenChange(false);
                    onOpenPricing();
                  }}
                >
                  {t("usage.settings.managePricing")}
                </Button>
              </div>
              <SettingsRow
                title={t("usage.settings.codexLongContextTitle")}
                help={{
                  title: t("usage.settings.codexLongContextTitle"),
                  body: t("usage.settings.codexLongContextHelp"),
                }}
                trailing={<CodexLongContextSwitch />}
              >
                <p className="m-0 text-caption text-fg-2">
                  {t("usage.settings.codexLongContextSummary")}
                </p>
              </SettingsRow>
            </div>
          </SettingsGroup>
        </SheetBody>
      </SheetContent>
    </Sheet>
  );
}
