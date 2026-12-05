import { useState, useEffect } from "react";
import { useTranslation } from "react-i18next";
import { Copy, Download, ExternalLink, Loader2, Search } from "lucide-react";
import { Button } from "@/components/ui/button";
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
import type { InstallMethod, ToolInstallationReport } from "@/lib/api/settings";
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
  type InstallApp,
} from "./installCommands";
import {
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
const installAppName = (app: InstallApp) =>
  isDesktopInstallApp(app) ? APP_DISPLAY_NAME[app] : toolDisplayName(app);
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
  qoderTool = "qoder",
  manualUpdateRequested = false,
  onClose,
  toolVersionByName,
  installationReports,
  lastCheckedAt = null,
  officialClaudeDesktop = false,
  officialWorkbuddy = false,
  isAppInstalled,
  onInstall,
  isInstallBusy,
  isInstallQueued,
}: {
  initialTool: InstallApp;
  qoderTool?: "qoder" | "qodercn";
  manualUpdateRequested?: boolean;
  onClose: () => void;
  toolVersionByName: ReadonlyMap<string, ToolVersion>;
  installationReports?: Partial<
    Record<ToolName, ToolInstallationReport>
  > | null;
  lastCheckedAt?: number | null;
  officialClaudeDesktop?: boolean;
  officialWorkbuddy?: boolean;
  isAppInstalled?: (app: InstallApp) => boolean;
  onInstall: (app: InstallApp, method: InstallMethod) => Promise<void>;
  isInstallBusy: (app: InstallApp) => boolean;
  isInstallQueued: (app: InstallApp) => boolean;
}) {
  const { t } = useTranslation();
  const [availability, setAvailability] = useState<Record<string, boolean>>();
  const [tool, setTool] = useState(initialTool);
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
      installAppName(name).toLowerCase().includes(query),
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
  const requiresManualUpdate =
    environment?.manual_update_only &&
    environment.env_type === selectedEnvironment;
  const manualUpdate =
    manualUpdateRequested && tool === initialTool && requiresManualUpdate;
  const prereleaseUpdate = Boolean(
    manualUpdate &&
      tool === "opencode" &&
      isPrereleaseVersion(environment?.version),
  );
  const detectedInSelectedEnvironment = environment
    ? environment.env_type === selectedEnvironment ||
      (environment.env_type === "unknown" && !isWsl)
    : !isWsl;
  const installed =
    detectedInSelectedEnvironment &&
    (isAppInstalled?.(tool) ??
      Boolean(
        environment?.version ||
          environment?.installed_but_broken ||
          environment?.desktop_installation,
      ));
  const report = isDesktopInstallApp(tool)
    ? undefined
    : installationReports?.[tool];
  const desktopCliReport = useDesktopCliInstallations(
    tool,
    lastCheckedAt,
    Boolean(environment?.desktop_installation) &&
      detectedInSelectedEnvironment &&
      !report,
  );
  const officialClient = Boolean(
    environment?.desktop_installation ||
      (tool === "claude-desktop" && officialClaudeDesktop) ||
      (tool === "workbuddy" && officialWorkbuddy),
  );
  const installedChannels = installed
    ? [
        ...new Set([
          ...(officialClient ? ["Official"] : []),
          ...(report?.installs ?? desktopCliReport.data?.installs ?? []).map(
            ({ source }) =>
              source === "desktop"
                ? officialClient
                  ? "Official"
                  : t("appsPage.desktopInstallation")
                : (getToolInstallSourceLabel(source) ??
                  t("appsPage.installSourceUnknown")),
          ),
        ]),
      ]
    : [];
  const channels = prereleaseUpdate ? [] : getInstallChannels(tool, platform);
  useEffect(() => {
    let cancelled = false;
    setAvailability(undefined);
    const methods = getInstallChannels(tool, platform).flatMap((channel) =>
      channel.method ? [channel.method] : [],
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
  }, [tool, platform, isWsl]);
  const pages =
    tool === "claude-desktop" && platform === "linux"
      ? "https://code.claude.com/docs/en/desktop-linux#install"
      : OFFICIAL_INSTALL_PAGES[tool];
  const wslSetupRequired =
    canSelectEnvironment && isWsl && environment?.env_type !== "wsl";
  const downloadLinks =
    typeof pages === "string"
      ? [{ url: pages, label: t("appsPage.installOfficialSite") }]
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
      <DialogContent className="max-w-3xl">
        <DialogHeader>
          <DialogTitle>{t("appsPage.manualCommands")}</DialogTitle>
          <DialogDescription>
            {t("settings.oneClickInstallHint")}
          </DialogDescription>
        </DialogHeader>
        <div className="grid min-h-0 gap-4 px-6 sm:grid-cols-[12rem_minmax(0,1fr)]">
          <div className="min-w-0 overflow-hidden rounded-panel border border-border">
            <label className="flex items-center gap-2 border-b border-border px-3 py-2 text-fg-2 focus-within:bg-subtle focus-within:text-fg">
              <Search className="size-4 shrink-0" aria-hidden="true" />
              <input
                className="w-full min-w-0 bg-transparent text-body placeholder:text-fg-3 focus-visible:outline-none"
                type="search"
                aria-label={t("appsPage.installCommandApp")}
                placeholder={t("appsPage.installCommandApp")}
                value={search}
                onChange={(event) => setSearch(event.target.value)}
              />
            </label>
            <ul
              aria-label={t("appsPage.manualCommands")}
              className="max-h-28 space-y-1 overflow-y-auto p-1.5 sm:max-h-[48vh]"
            >
              {visibleTools.map((name) => (
                <li key={name}>
                  <button
                    type="button"
                    aria-pressed={name === tool}
                    className={cn(
                      "flex w-full items-center gap-2 rounded-control px-2 py-2 text-left text-body outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
                      name === tool
                        ? "bg-accent font-medium text-fg"
                        : "text-fg-2 hover:bg-subtle hover:text-fg",
                    )}
                    onClick={() => {
                      if (tool !== name) setManualEnvironment(null);
                      setTool(name);
                    }}
                  >
                    <AppGlyph app={installAppId(name)} size={16} />
                    <span className="min-w-0">{installAppName(name)}</span>
                  </button>
                </li>
              ))}
              {visibleTools.length === 0 && (
                <li role="status" className="p-2 text-caption text-fg-2">
                  {t("appsPage.installAppNotFound")}
                </li>
              )}
            </ul>
          </div>
          <section aria-labelledby="install-selected-app" className="min-w-0">
            <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
              <div className="min-w-0">
                <h3
                  id="install-selected-app"
                  className="text-body font-semibold"
                >
                  {installAppName(tool)}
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
            {canSelectEnvironment && (
              <div className="mb-3 flex flex-wrap gap-2">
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
            {wslSetupRequired && (
              <p className="mb-3 text-caption text-fg-2">
                {t("appsPage.installWslDetectionHint")}
              </p>
            )}
            {manualUpdate && (
              <p className="mb-3 rounded-panel border border-border bg-subtle p-3 text-body text-fg-2">
                {t(
                  prereleaseUpdate
                    ? "appsPage.installPrereleaseUpdate"
                    : "appsPage.installManualUpdate",
                )}
              </p>
            )}
            {installed && !waitingForEnvironment && (
              <div className="mb-3 flex flex-wrap items-center gap-2 text-caption text-fg-2">
                <span>{t("appsPage.installAlreadyInstalled")}</span>
                {installedChannels.map((channel) => (
                  <span
                    key={channel}
                    className="rounded-full border border-border-strong px-1.5 text-badge"
                  >
                    {channel === "Official"
                      ? t("appsPage.installedFromOfficialClient")
                      : channel}
                  </span>
                ))}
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
              <ul className="max-h-[30vh] divide-y divide-border overflow-y-auto rounded-panel border border-border sm:max-h-[42vh]">
                {channels.map((channel) => {
                  if (channel.command === undefined) {
                    const { guide, name } = channel;
                    return (
                      <li
                        key={name}
                        className="flex flex-wrap items-center justify-between gap-2 px-3 py-3"
                      >
                        <span className="text-body font-medium">{name}</span>
                        <Button
                          variant="neutral"
                          size="compact"
                          aria-label={`${t("appsPage.installDownload")} ${name}`}
                          onClick={() => openInstallPage(guide)}
                        >
                          <ExternalLink className="size-3.5" />
                          {t("appsPage.installDownload")}
                        </Button>
                      </li>
                    );
                  }
                  const { command, method } = channel;
                  const source = method?.startsWith("npm-")
                    ? "npm"
                    : method === "pnpm-build"
                      ? "pnpm"
                      : method;
                  const alreadyInstalled = Boolean(
                    source &&
                      installed &&
                      (
                        report?.installs ??
                        desktopCliReport.data?.installs ??
                        []
                      ).some(
                        (copy) =>
                          copy.runnable &&
                          copy.source === source &&
                          (tool !== "opencode" ||
                            !method ||
                            (method === "npm"
                              ? copy.version?.startsWith("1.")
                              : copy.version?.startsWith("2."))),
                      ),
                  );
                  const missing =
                    source &&
                    availability &&
                    (availability[source] === false ||
                      (method && availability[method] === false) ||
                      (source === "npm" && availability.node === false));
                  const installing =
                    installation?.app === tool &&
                    installation.method === method;
                  return (
                    <li
                      key={channel.name}
                      className="space-y-2.5 px-3 py-3"
                      aria-busy={installing}
                    >
                      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
                        <span className="text-body font-medium">
                          {channel.name}
                        </span>
                        <div className="ml-auto flex items-center gap-1.5">
                          <Button
                            variant="neutral"
                            size="compact"
                            aria-label={`${t("common.copy")} ${channel.name}`}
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
                          {(!alreadyInstalled ||
                            (method !== "curl" && method !== "homebrew")) &&
                            method &&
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
                                          method === "yarn"
                                            ? "Yarn Classic (1.x)"
                                            : channel.name,
                                      })
                                    : undefined
                                }
                                aria-label={`${t("settings.toolInstall")} ${channel.name}`}
                                onClick={() => void install(method)}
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
