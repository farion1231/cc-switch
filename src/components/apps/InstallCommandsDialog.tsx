import { useState, useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { Copy, Download, ExternalLink, Loader2, Search } from "lucide-react";
import { Button } from "@/components/ui/button";
import { SegmentedControl } from "@/components/ui/segmented-control";
import {
  workbuddyAppName,
  workbuddyEdition as defaultWorkbuddyEdition,
  type WorkBuddyEdition,
} from "@/config/workbuddy";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { APP_DISPLAY_NAME, AppGlyph } from "@/components/shell/AppGlyph";
import { settingsApi } from "@/lib/api";
import { isToolPresent, useWorkbuddyStatus } from "@/hooks/useAppDisplayOrder";
import type {
  InstallMethod,
  ToolInstallation,
  ToolInstallationReport,
} from "@/lib/api/settings";
import { getToolInstallSourceLabel } from "@/components/settings/ToolInstallRow";
import { copyText } from "@/lib/clipboard";
import { isLinux, isWindows } from "@/lib/platform";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { isPrereleaseVersion } from "@/lib/version";
import {
  getInstallChannels,
  isDesktopInstallApp,
  OFFICIAL_INSTALL_PAGES,
  OPENCODE_V2_MIGRATION_URL,
  type InstallApp,
} from "./installCommands";
import {
  isGeminiAgyCopy,
  TOOL_APP_IDS,
  TOOL_NAMES,
  toolDisplayName,
  useDesktopCliInstallations,
  type ToolName,
  type ToolVersion,
} from "./useToolManagement";

const PLATFORM_LABELS = { macos: "macOS", windows: "Windows", linux: "Linux" };

const installAppId = (app: InstallApp) =>
  isDesktopInstallApp(app) ? app : TOOL_APP_IDS[app];
const isOpenCodeV2Version = (version?: string | null) =>
  Boolean(version && /^v?([2-9]|\d{2,})(?:\.|$)/i.test(version.trim()));
const isQoderApp = (app: InstallApp) => app === "qoder" || app === "qodercn";
const isTerminalInstallMethod = (
  method: InstallMethod | undefined,
): method is "powershell" | "cmd" =>
  method === "powershell" || method === "cmd";
const matchesInstallApp = (left: InstallApp, right: InstallApp) =>
  left === right || (isQoderApp(left) && isQoderApp(right));
const installAppName = (app: InstallApp) =>
  isDesktopInstallApp(app) || isQoderApp(app) || app === "agy"
    ? APP_DISPLAY_NAME[installAppId(app)]
    : toolDisplayName(app);
const INSTALL_APPS: InstallApp[] = [
  ...TOOL_NAMES,
  "workbuddy",
  "claude-desktop",
  "zcode",
];
INSTALL_APPS.sort((left, right) =>
  installAppName(left).localeCompare(installAppName(right), "en"),
);

export function InstallCommandsDialog({
  initialTool,
  trigger,
  qoderTool = "qoder",
  workbuddyEdition,
  manualUpdateRequested = false,
  preferredTerminal = "cmd",
  onClose,
  toolVersionByName,
  installationReports,
  lastCheckedAt = null,
  geminiCli,
  agyCurlBlocked,
  hasDesktop,
  isAppInstalled,
  onInstall,
  isInstallBusy,
  isInstallQueued,
}: {
  initialTool: InstallApp;
  trigger?: HTMLButtonElement | null;
  qoderTool?: "qoder" | "qodercn";
  workbuddyEdition?: WorkBuddyEdition;
  manualUpdateRequested?: boolean;
  preferredTerminal?: string | null;
  onClose: () => void;
  toolVersionByName: ReadonlyMap<string, ToolVersion>;
  installationReports?: Partial<
    Record<ToolName, ToolInstallationReport>
  > | null;
  lastCheckedAt?: number | null;
  geminiCli?: ToolInstallation | null;
  agyCurlBlocked?: boolean;
  hasDesktop?: (app: InstallApp) => boolean;
  isAppInstalled?: (app: Exclude<InstallApp, "workbuddy">) => boolean;
  onInstall: (app: InstallApp, method: InstallMethod) => Promise<void>;
  isInstallBusy: (app: InstallApp) => boolean;
  isInstallQueued: (app: InstallApp) => boolean;
}) {
  const { t, i18n } = useTranslation();
  const activeWorkbuddyEdition =
    workbuddyEdition ?? defaultWorkbuddyEdition(null, i18n?.language);
  const [downloadEdition, setDownloadEdition] = useState(
    activeWorkbuddyEdition,
  );
  const displayAppName = (app: InstallApp) =>
    app === "workbuddy"
      ? workbuddyAppName(downloadEdition)
      : installAppName(app);
  const [availability, setAvailability] = useState<Record<string, boolean>>();
  const [tool, setTool] = useState(initialTool);
  const detailsScrollRef = useRef<HTMLDivElement | null>(null);
  const toolButtonRefs = useRef<
    Partial<Record<InstallApp, HTMLButtonElement | null>>
  >({});
  const scrolledInitialToolRef = useRef<InstallApp | null>(null);
  const scrollInitialTool = (
    target: InstallApp,
    node: HTMLButtonElement | null,
  ) => {
    if (
      !node ||
      !matchesInstallApp(target, initialTool) ||
      scrolledInitialToolRef.current === initialTool
    ) {
      return;
    }
    scrolledInitialToolRef.current = initialTool;
    node.scrollIntoView?.({ block: "center" });
  };
  useEffect(() => {
    setTool(initialTool);
    if (scrolledInitialToolRef.current === initialTool) return;
    scrolledInitialToolRef.current = null;
    scrollInitialTool(
      initialTool,
      toolButtonRefs.current[initialTool] ??
        (isQoderApp(initialTool)
          ? (toolButtonRefs.current[qoderTool] ?? null)
          : null),
    );
  }, [initialTool]);
  useEffect(() => {
    if (detailsScrollRef.current) {
      detailsScrollRef.current.scrollTop = 0;
    }
  }, [tool]);
  useEffect(() => {
    setDownloadEdition(activeWorkbuddyEdition);
  }, [initialTool, activeWorkbuddyEdition]);
  const [installation, setInstallation] = useState<{
    app: InstallApp;
    method: InstallMethod;
  } | null>(null);
  const install = async (method: InstallMethod) => {
    setInstallation({ app: tool, method });
    try {
      await onInstall(tool, method);
    } finally {
      setInstallation(null);
    }
  };
  const [search, setSearch] = useState("");
  const [manualEnvironment, setManualEnvironment] = useState<
    "windows" | "wsl" | null
  >(null);
  const query = search.trim().toLowerCase();
  const visibleTools = INSTALL_APPS.filter(
    (name) =>
      (!(name === "qoder" || name === "qodercn") || name === qoderTool) &&
      (displayAppName(name).toLowerCase().includes(query) ||
        (name === "codebuddy" && "codebuddy cli".includes(query)) ||
        (!isDesktopInstallApp(name) &&
          toolDisplayName(name).toLowerCase().includes(query))),
  );
  const environment = toolVersionByName.get(tool);
  const canSelectEnvironment = isWindows() && !isDesktopInstallApp(tool);
  const waitingForEnvironment =
    canSelectEnvironment && !environment && !manualEnvironment;
  const isWsl = manualEnvironment
    ? manualEnvironment === "wsl"
    : environment?.env_type === "wsl";
  const platform =
    isWsl || (!isWindows() && isLinux())
      ? "linux"
      : isWindows()
        ? "windows"
        : "macos";
  const platformLabel = isWsl
    ? environment?.wsl_distro
      ? `WSL · ${environment.wsl_distro}`
      : "WSL"
    : PLATFORM_LABELS[platform];

  const selectedEnvironment = isWsl ? "wsl" : platform;
  const matchesDetectedEnvironment =
    Boolean(environment) && environment?.env_type === selectedEnvironment;
  const manualUpdate = Boolean(
    manualUpdateRequested && tool === initialTool && matchesDetectedEnvironment,
  );
  const report = isDesktopInstallApp(tool)
    ? undefined
    : installationReports?.[tool];
  const prereleaseUpdate = Boolean(
    manualUpdate &&
      tool === "opencode" &&
      isPrereleaseVersion(environment?.version),
  );
  const detectedInSelectedEnvironment = environment
    ? environment.env_type === selectedEnvironment ||
      (environment.env_type === "unknown" && !isWsl)
    : !isWsl;
  const { data: workbuddyStatus } = useWorkbuddyStatus(
    downloadEdition,
    tool === "workbuddy",
  );
  const desktopInstalled =
    !isWsl &&
    Boolean(
      environment?.desktop_installation ||
        hasDesktop?.(tool) ||
        (tool === "workbuddy" && workbuddyStatus?.official),
    );
  const desktopCliEnabled =
    Boolean(environment?.desktop_installation) &&
    detectedInSelectedEnvironment &&
    !report;
  const desktopCliReport = useDesktopCliInstallations(
    tool,
    lastCheckedAt,
    desktopCliEnabled,
  );
  const desktopCliInstalls = desktopCliEnabled
    ? desktopCliReport.data?.installs
    : undefined;
  const copies = detectedInSelectedEnvironment
    ? (report?.installs ?? desktopCliInstalls ?? [])
    : [];
  const hasGemini =
    tool === "agy" &&
    !isWsl &&
    (Boolean(geminiCli) || copies.some(isGeminiAgyCopy));
  const installed =
    desktopInstalled ||
    hasGemini ||
    (tool === "workbuddy"
      ? workbuddyStatus?.appFound
      : detectedInSelectedEnvironment &&
        (isAppInstalled?.(tool) ??
          Boolean(environment?.version || environment?.installed_but_broken)));
  // A standalone install does not update the Desktop-owned CLI.
  // Codex Desktop may keep its CLI off PATH, which leaves the report empty.
  const bundledOnly =
    (desktopInstalled || hasGemini) &&
    (copies.length > 0
      ? copies.every((copy) => copy.source === "desktop")
      : Boolean(environment?.desktop_installation || hasGemini) &&
        !environment?.version &&
        !environment?.installed_but_broken);
  const requiresManualUpdate = Boolean(
    manualUpdate ||
      (matchesDetectedEnvironment &&
        !bundledOnly &&
        (environment?.manual_update_only ||
          // Step Code requires a verified update target even when no CLI is installed.
          (report?.unmanaged &&
            (tool !== "step" || isToolPresent(environment, report))) ||
          isPrereleaseVersion(environment?.version))),
  );
  const hasOpenCodeV2 =
    tool === "opencode" &&
    detectedInSelectedEnvironment &&
    (isOpenCodeV2Version(environment?.version) ||
      isOpenCodeV2Version(environment?.desktop_installation?.version) ||
      (!isWsl &&
        copies.some(
          (copy) => copy.runnable && isOpenCodeV2Version(copy.version),
        )));
  const showOpenCodeV2Notice =
    tool === "opencode" &&
    !waitingForEnvironment &&
    !prereleaseUpdate &&
    !hasOpenCodeV2;
  const installedChannels = new Set<string>();
  if (desktopInstalled) installedChannels.add("Desktop");
  if (hasGemini) installedChannels.add("Gemini Desktop");
  for (const copy of copies) {
    const { source } = copy;
    if (hasGemini && isGeminiAgyCopy(copy)) continue;
    if (source === "desktop" || source === "official") {
      if (!isWsl) installedChannels.add("Desktop");
    } else {
      const label = getToolInstallSourceLabel(source);
      if (label) installedChannels.add(label);
    }
  }
  // The curl installer exits successfully without replacing an existing ~/.local/bin/agy.
  const skipCurl = tool === "agy" && platform === "macos" && agyCurlBlocked;
  const channels = prereleaseUpdate
    ? []
    : getInstallChannels(tool, platform).filter(
        ({ method }) => !skipCurl || method !== "curl",
      );
  const activeTerminal = preferredTerminal?.trim() || null;
  const canInstallMethod = (method: InstallMethod | undefined) => {
    if (!method) return false;
    if (!isTerminalInstallMethod(method)) return true;
    return (
      platform === "windows" &&
      (activeTerminal === method || activeTerminal === "wt")
    );
  };
  useEffect(() => {
    let cancelled = false;
    setAvailability(undefined);
    const methods = getInstallChannels(tool, platform).flatMap((channel) =>
      channel.method && canInstallMethod(channel.method)
        ? [channel.method]
        : [],
    );
    if (isWsl || !methods.length) return;
    void settingsApi
      .getInstallManagerAvailability(methods)
      .then((result) => {
        if (!cancelled) setAvailability(result);
      })
      .catch(() => {
        if (!cancelled) setAvailability({});
      });
    return () => {
      cancelled = true;
    };
  }, [tool, platform, isWsl, activeTerminal]);
  const pages =
    tool === "claude-desktop" && platform === "linux"
      ? "https://code.claude.com/docs/en/desktop-linux#install"
      : OFFICIAL_INSTALL_PAGES[tool];
  const wslSetupRequired =
    canSelectEnvironment && isWsl && environment?.env_type !== "wsl";
  const downloadLinks =
    typeof pages === "string"
      ? [{ url: pages, label: t("appsPage.installOfficialSite") }]
      : tool === "workbuddy"
        ? [
            {
              url: pages[downloadEdition === "cn" ? "china" : "global"],
              label: t("appsPage.installOfficialSite"),
            },
          ]
        : [
            { url: pages.china, label: t("appsPage.installDownloadChina") },
            { url: pages.global, label: t("appsPage.installDownloadGlobal") },
          ];

  const openInstallPage = (url: string) =>
    void settingsApi
      .openExternal(url)
      .catch(() => toast.error(t("settings.installDocsOpenFailed")));

  const copyCommand = async (command: string) => {
    try {
      await copyText(command);
      toast.success(t("settings.installCommandsCopied"));
    } catch {
      toast.error(t("settings.installCommandsCopyFailed"));
    }
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogContent
        className="h-[min(600px,82vh)] max-w-3xl overflow-hidden"
        onCloseAutoFocus={(event) => {
          if (trigger?.isConnected && !trigger.disabled) {
            event.preventDefault();
            trigger.focus({ preventScroll: true });
          }
        }}
      >
        <DialogHeader>
          <DialogTitle>{t("appsPage.manualCommands")}</DialogTitle>
          <DialogDescription>
            {t("settings.oneClickInstallHint")}
          </DialogDescription>
        </DialogHeader>
        <div className="grid min-h-0 flex-1 grid-rows-[auto_minmax(0,1fr)] gap-4 overflow-hidden px-6 sm:grid-cols-[13.5rem_minmax(0,1fr)] sm:grid-rows-[minmax(0,1fr)]">
          <div className="flex min-h-0 min-w-0 flex-col overflow-hidden rounded-panel border border-border bg-sidebar">
            <label className="flex shrink-0 items-center gap-2 border-b border-border bg-surface px-3 py-2 text-fg-3 focus-within:text-fg-1">
              <Search className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
              <input
                className="w-full min-w-0 bg-transparent text-body text-fg-1 placeholder:text-fg-3 focus-visible:outline-none"
                type="search"
                aria-label={t("appsPage.installCommandApp")}
                placeholder={t("appsPage.installCommandApp")}
                value={search}
                onChange={(event) => setSearch(event.target.value)}
              />
            </label>
            <ul
              aria-label={t("appsPage.manualCommands")}
              className="max-h-36 min-h-0 flex-1 space-y-0.5 overflow-y-auto overscroll-contain p-1.5 sm:max-h-none"
            >
              {visibleTools.map((name) => {
                const selected =
                  name === tool || (isQoderApp(name) && isQoderApp(tool));
                return (
                  <li key={name}>
                    <button
                      ref={(node) => {
                        toolButtonRefs.current[name] = node;
                        scrollInitialTool(name, node);
                      }}
                      type="button"
                      aria-pressed={selected}
                      className={cn(
                        "flex h-nav-row w-full items-center gap-2 rounded-control px-2 text-left text-body outline-none transition-colors focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
                        selected
                          ? "bg-selected font-medium text-fg-1"
                          : "text-fg-2 hover:bg-subtle hover:text-fg-1",
                      )}
                      onClick={() => {
                        if (selected) return;
                        setManualEnvironment(null);
                        setTool(name);
                      }}
                    >
                      <AppGlyph
                        app={installAppId(name)}
                        size={16}
                        badgeClassName={selected ? "bg-selected" : "bg-sidebar"}
                      />
                      <span className="min-w-0 flex-1 truncate">
                        {displayAppName(name)}
                      </span>
                    </button>
                  </li>
                );
              })}
              {visibleTools.length === 0 && (
                <li role="status" className="p-2 text-caption text-fg-2">
                  {t("appsPage.installAppNotFound")}
                </li>
              )}
            </ul>
          </div>
          <section
            aria-labelledby="install-selected-app"
            className="flex min-h-0 min-w-0 flex-col"
          >
            <div className="mb-3 flex shrink-0 flex-wrap items-center justify-between gap-2">
              <div className="min-w-0">
                <h3
                  id="install-selected-app"
                  className="text-body font-semibold"
                >
                  {displayAppName(tool)}
                </h3>
                {!waitingForEnvironment && (
                  <p className="text-caption text-fg-2">{platformLabel}</p>
                )}
              </div>
              <div className="flex flex-wrap gap-2">
                {downloadLinks.map(({ url, label }) => (
                  <Button
                    key={url}
                    variant="neutral"
                    size="compact"
                    onClick={() => openInstallPage(url)}
                  >
                    <ExternalLink className="size-3.5" />
                    {label}
                  </Button>
                ))}
              </div>
            </div>
            {(canSelectEnvironment ||
              isQoderApp(tool) ||
              tool === "workbuddy") && (
              <div className="mb-3 flex shrink-0 flex-wrap items-center gap-3">
                {canSelectEnvironment && (
                  <div className="flex flex-wrap gap-2">
                    {(["windows", "wsl"] as const).map((target) => {
                      const selected =
                        !waitingForEnvironment &&
                        (isWsl ? "wsl" : "windows") === target;
                      return (
                        <Button
                          key={target}
                          variant={selected ? "solid" : "neutral"}
                          size="compact"
                          aria-pressed={selected}
                          onClick={() => setManualEnvironment(target)}
                        >
                          {target === "windows" ? "Windows" : "WSL"}
                        </Button>
                      );
                    })}
                  </div>
                )}
                {isQoderApp(tool) && (
                  <SegmentedControl
                    size="sm"
                    aria-label={t("qoder.edition")}
                    className={cn("max-w-full", canSelectEnvironment && "ms-1")}
                    value={tool}
                    items={(
                      [
                        ["qoder", t("qoder.globalEdition")],
                        ["qodercn", t("qoder.chinaEdition")],
                      ] as const
                    ).map(([value, label]) => ({ value, label }))}
                    onValueChange={(editionTool) => {
                      if (tool === editionTool) return;
                      if (
                        canSelectEnvironment &&
                        !manualEnvironment &&
                        !toolVersionByName.get(editionTool)
                      ) {
                        setManualEnvironment(isWsl ? "wsl" : "windows");
                      }
                      setTool(editionTool);
                    }}
                  />
                )}
                {tool === "workbuddy" && (
                  <SegmentedControl
                    size="sm"
                    aria-label={t("workbuddy.edition")}
                    value={downloadEdition}
                    onValueChange={setDownloadEdition}
                    items={(["global", "cn"] as const).map((value) => ({
                      value,
                      label: t(
                        value === "cn"
                          ? "workbuddy.chinaEdition"
                          : "workbuddy.globalEdition",
                      ),
                    }))}
                  />
                )}
              </div>
            )}
            {wslSetupRequired && (
              <p className="mb-3 shrink-0 text-caption text-fg-2">
                {t("appsPage.installWslDetectionHint")}
              </p>
            )}
            {manualUpdate && (
              <p className="mb-3 shrink-0 rounded-panel border border-border bg-subtle p-3 text-body text-fg-2">
                {t(
                  prereleaseUpdate
                    ? "appsPage.installPrereleaseUpdate"
                    : "appsPage.installManualUpdate",
                )}
              </p>
            )}
            {installed && !waitingForEnvironment && (
              <div className="mb-3 flex shrink-0 flex-wrap items-center gap-2 text-caption text-fg-2">
                <span>{t("appsPage.installAlreadyInstalled")}</span>
                {[...installedChannels].map((channel) => (
                  <span
                    key={channel}
                    className="rounded-full border border-border-strong px-1.5 text-badge"
                  >
                    {channel}
                  </span>
                ))}
              </div>
            )}
            {showOpenCodeV2Notice && (
              <div className="mb-3 flex shrink-0 flex-wrap items-center justify-between gap-2 rounded-panel border border-border bg-subtle p-3">
                <p className="min-w-0 flex-1 text-caption text-fg-2">
                  {t("appsPage.opencodeV2Notice")}
                </p>
                <Button
                  variant="neutral"
                  size="compact"
                  className="shrink-0"
                  onClick={() => openInstallPage(OPENCODE_V2_MIGRATION_URL)}
                >
                  <ExternalLink className="size-3.5" />
                  {t("appsPage.opencodeV2MigrationGuide")}
                </Button>
              </div>
            )}
            {waitingForEnvironment ? (
              <p
                role="status"
                className="rounded-panel border border-border bg-subtle p-3 text-body text-fg-2"
              >
                {t("appsPage.installEnvironmentPending")}
              </p>
            ) : channels.length ? (
              <div
                ref={detailsScrollRef}
                className="min-h-0 flex-1 overflow-y-auto overscroll-contain"
              >
                <ul className="divide-y divide-border rounded-panel border border-border">
                  {channels.map((channel) => {
                    const label = channel.labelKey
                      ? t(`appsPage.installChannelLabels.${channel.labelKey}`, {
                          defaultValue: channel.name,
                        })
                      : channel.name;
                    if (channel.command === undefined) {
                      const { guide, name, destination } = channel;
                      const action =
                        destination === "download"
                          ? t("appsPage.installDownloadPage")
                          : destination === "release"
                            ? t("appsPage.installReleasePage")
                            : t("appsPage.installDownload");
                      return (
                        <li
                          key={name}
                          className="flex flex-wrap items-center justify-between gap-2 px-3 py-3"
                        >
                          <span className="text-body font-medium">{label}</span>
                          <Button
                            variant="neutral"
                            size="compact"
                            aria-label={`${action} ${label}`}
                            onClick={() => openInstallPage(guide)}
                          >
                            <ExternalLink className="size-3.5" />
                            {action}
                          </Button>
                        </li>
                      );
                    }
                    const { command, method } = channel;
                    const executableMethod = canInstallMethod(method)
                      ? method
                      : undefined;
                    const availabilityKey = executableMethod?.startsWith("npm-")
                      ? "npm"
                      : executableMethod === "pnpm-build"
                        ? "pnpm"
                        : executableMethod;
                    const detectedSource = method?.startsWith("npm-")
                      ? "npm"
                      : method === "pnpm-build"
                        ? "pnpm"
                        : method === "cmd"
                          ? "powershell"
                          : method;
                    const alreadyInstalled = Boolean(
                      detectedSource &&
                        installed &&
                        copies.some(
                          (copy) =>
                            copy.runnable &&
                            copy.source === detectedSource &&
                            (tool !== "opencode" ||
                              !method ||
                              isOpenCodeV2Version(copy.version)),
                        ),
                    );
                    const missing =
                      availabilityKey &&
                      availability &&
                      (availability[availabilityKey] === false ||
                        (executableMethod &&
                          availability[executableMethod] === false) ||
                        (availabilityKey === "npm" &&
                          availability.node === false));
                    const installing =
                      Boolean(executableMethod) &&
                      installation?.app === tool &&
                      installation.method === executableMethod;
                    return (
                      <li
                        key={channel.name}
                        className="space-y-2.5 px-3 py-3"
                        aria-busy={installing}
                      >
                        <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
                          <span className="text-body font-medium">{label}</span>
                          <div className="ml-auto flex items-center gap-1.5">
                            <Button
                              variant="neutral"
                              size="compact"
                              aria-label={`${t("common.copy")} ${label}`}
                              onClick={() => void copyCommand(command)}
                            >
                              <Copy className="size-3.5" />
                              {t("common.copy")}
                            </Button>
                            {alreadyInstalled && !installing && (
                              <span className="text-caption text-fg-2">
                                {t("appsPage.installAlreadyInstalled")}
                              </span>
                            )}
                            {executableMethod &&
                              !requiresManualUpdate &&
                              !isWsl && (
                                <Button
                                  variant="solid"
                                  size="compact"
                                  disabled={
                                    Boolean(installation) ||
                                    isInstallBusy(tool) ||
                                    Boolean(missing)
                                  }
                                  title={
                                    missing
                                      ? t("appsPage.installManagerMissing", {
                                          defaultValue:
                                            "{{manager}} or its runtime is unavailable in PATH",
                                          manager:
                                            executableMethod === "yarn"
                                              ? "Yarn Classic (1.x)"
                                              : label,
                                        })
                                      : undefined
                                  }
                                  aria-label={`${t("settings.toolInstall")} ${label}`}
                                  onClick={() => void install(executableMethod)}
                                >
                                  {installing ? (
                                    <Loader2 className="size-3.5 motion-safe:animate-spin" />
                                  ) : (
                                    <Download className="size-3.5" />
                                  )}
                                  {t("settings.toolInstall")}
                                </Button>
                              )}
                          </div>
                        </div>
                        <pre className="select-text whitespace-pre-wrap break-words rounded-control bg-subtle px-3 py-2 font-mono text-caption">
                          {command}
                        </pre>
                        {installing && isInstallQueued(tool) && (
                          <p role="status" className="text-caption text-fg-2">
                            {t("appsPage.toolQueued")}
                          </p>
                        )}
                      </li>
                    );
                  })}
                </ul>
              </div>
            ) : !manualUpdate && !installed ? (
              <p className="rounded-panel border border-border bg-subtle p-3 text-body text-fg-2">
                {t("appsPage.installDownloadRequired")}
              </p>
            ) : null}
          </section>
        </div>
        <DialogFooter>
          <Button variant="neutral" size="regular" onClick={onClose}>
            {t("common.close")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
