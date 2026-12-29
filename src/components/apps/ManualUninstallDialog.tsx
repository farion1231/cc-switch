import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Copy, Search } from "lucide-react";
import { Button } from "@/components/ui/button";
import { SegmentedControl } from "@/components/ui/segmented-control";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { APP_DISPLAY_NAME, AppGlyph } from "@/components/shell/AppGlyph";
import { isToolPresent } from "@/hooks/useAppDisplayOrder";
import { InstalledChannels } from "./InstalledChannels";
import { copyText } from "@/lib/clipboard";
import { isLinux, isMac, isWindows } from "@/lib/platform";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import {
  TOOL_APP_IDS,
  TOOL_NAMES,
  toolDisplayName,
  useToolInstallState,
  type ToolName,
  type ToolVersion,
} from "./useToolManagement";
import {
  UNINSTALL_METHODS,
  uninstallCommandsForTool,
  type UninstallEnvironment,
} from "./toolUninstallCommands";

const ENVIRONMENT_OPTIONS: { value: UninstallEnvironment; label: string }[] = [
  { value: "windows", label: "Windows" },
  { value: "macos", label: "macOS" },
  { value: "linux", label: "Linux / WSL" },
];

const isQoderApp = (app: ToolName) => app === "qoder" || app === "qodercn";
const matchesUninstallApp = (left: ToolName, right: ToolName) =>
  left === right || (isQoderApp(left) && isQoderApp(right));
const uninstallAppName = (app: ToolName) =>
  isQoderApp(app) ? APP_DISPLAY_NAME.qoder : toolDisplayName(app);

const UNINSTALL_APPS: ToolName[] = [...TOOL_NAMES].sort((left, right) =>
  uninstallAppName(left).localeCompare(uninstallAppName(right), "en"),
);

export function ManualUninstallDialog({
  initialTool = "claude",
  appOrder,
  qoderTool = "qoder",
  onClose,
  toolVersionByName,
}: {
  initialTool?: ToolName;
  appOrder?: readonly string[];
  qoderTool?: "qoder" | "qodercn";
  onClose: () => void;
  toolVersionByName: ReadonlyMap<string, ToolVersion>;
}) {
  const { t } = useTranslation();
  const [tool, setTool] = useState<ToolName>(initialTool);
  const [search, setSearch] = useState("");
  // Keep detection as an internal value so choosing the displayed environment
  // still registers as a manual override, even before detection finishes.
  const [environmentChoice, setEnvironmentChoice] = useState<
    UninstallEnvironment | "auto"
  >("auto");

  const detailsScrollRef = useRef<HTMLDivElement | null>(null);
  const toolButtonRefs = useRef<
    Partial<Record<ToolName, HTMLButtonElement | null>>
  >({});
  const scrolledInitialToolRef = useRef<ToolName | null>(null);
  const scrollInitialTool = (
    target: ToolName,
    node: HTMLButtonElement | null,
  ) => {
    if (
      !node ||
      !matchesUninstallApp(target, initialTool) ||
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

  const query = search.trim().toLowerCase();
  const visibleTools = UNINSTALL_APPS.filter(
    (name) =>
      (!isQoderApp(name) || name === qoderTool) &&
      uninstallAppName(name).toLowerCase().includes(query),
  );
  if (appOrder) {
    visibleTools.sort(
      (left, right) =>
        appOrder.indexOf(TOOL_APP_IDS[left]) -
        appOrder.indexOf(TOOL_APP_IDS[right]),
    );
  }

  // Reuse the app page's per-tool detection, including the configured WSL distro.
  // Until a result is available, the host platform supplies the native fallback.
  const hostEnvironment: UninstallEnvironment | undefined = isWindows()
    ? "windows"
    : isMac()
      ? "macos"
      : isLinux()
        ? "linux"
        : undefined;
  const detectedInfo = toolVersionByName.get(tool);
  const detectedEnvironment =
    detectedInfo?.env_type === "wsl"
      ? "linux"
      : detectedInfo?.env_type === "unknown"
        ? hostEnvironment
        : detectedInfo?.env_type;
  const activeEnvironment =
    environmentChoice === "auto"
      ? (detectedEnvironment ?? hostEnvironment)
      : environmentChoice;
  const environmentLabel = (() => {
    if (environmentChoice === "auto" && detectedInfo?.env_type === "wsl") {
      return detectedInfo.wsl_distro
        ? `WSL · ${detectedInfo.wsl_distro}`
        : "WSL";
    }
    if (!activeEnvironment) return t("common.unknown");
    return {
      windows: "Windows",
      macos: "macOS",
      linux: environmentChoice === "linux" ? "Linux / WSL" : "Linux",
    }[activeEnvironment];
  })();

  const { installReports, overviews } = useToolInstallState();
  const nativeSelected =
    !!hostEnvironment && activeEnvironment === hostEnvironment;
  const overview = nativeSelected ? overviews?.[tool] : undefined;
  const details = nativeSelected ? installReports?.[tool] : undefined;
  // Diagnose refreshes only the detailed report, which omits native paths for WSL tools.
  const usesWsl = overview?.is_wsl ?? detectedInfo?.env_type === "wsl";
  const report = usesWsl ? (overview ?? details) : (details ?? overview);
  const selectedInfo =
    activeEnvironment && activeEnvironment === detectedEnvironment
      ? detectedInfo
      : undefined;
  const officialClient =
    nativeSelected &&
    Boolean(selectedInfo?.desktop_installation || overview?.desktop_installed);
  const commands = uninstallCommandsForTool(tool, activeEnvironment);

  const copyCommand = async (command: string) => {
    try {
      await copyText(command);
      toast.success(t("settings.uninstallCommandCopied"), {
        closeButton: true,
      });
    } catch {
      toast.error(t("settings.uninstallCommandCopyFailed"));
    }
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogContent className="h-[min(600px,82vh)] max-w-3xl overflow-hidden">
        <DialogHeader>
          <DialogTitle>{t("settings.manualUninstallCommands")}</DialogTitle>
          <DialogDescription>
            {t("settings.manualUninstallHint")}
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
              aria-label={t("settings.manualUninstallCommands")}
              className="max-h-36 min-h-0 flex-1 space-y-0.5 overflow-y-auto overscroll-contain p-1.5 sm:max-h-none"
            >
              {visibleTools.map((name) => {
                const selected = matchesUninstallApp(name, tool);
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
                        setTool(name);
                      }}
                    >
                      <AppGlyph
                        app={TOOL_APP_IDS[name]}
                        size={16}
                        badgeClassName={selected ? "bg-selected" : "bg-sidebar"}
                      />
                      <span className="min-w-0 flex-1 truncate">
                        {uninstallAppName(name)}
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
            aria-labelledby="uninstall-selected-app"
            className="flex min-h-0 min-w-0 flex-col"
          >
            <div className="mb-3 flex shrink-0 flex-wrap items-center justify-between gap-2">
              <div className="min-w-0">
                <h3
                  id="uninstall-selected-app"
                  className="text-body font-semibold"
                >
                  {uninstallAppName(tool)}
                </h3>
                <p className="text-caption text-fg-2">{environmentLabel}</p>
              </div>
            </div>
            <div className="mb-3 flex shrink-0 flex-wrap items-center gap-3">
              <div
                role="group"
                aria-label={t("settings.manualUninstallEnvironment")}
                className="flex flex-wrap gap-2"
              >
                {ENVIRONMENT_OPTIONS.map(({ value, label }) => {
                  const selected = activeEnvironment === value;
                  return (
                    <Button
                      key={value}
                      variant={selected ? "solid" : "neutral"}
                      size="compact"
                      aria-pressed={selected}
                      onClick={() => setEnvironmentChoice(value)}
                    >
                      {label}
                    </Button>
                  );
                })}
              </div>
              {isQoderApp(tool) && (
                <SegmentedControl
                  size="sm"
                  aria-label={t("qoder.edition")}
                  className="ms-1 max-w-full"
                  value={tool}
                  items={(
                    [
                      ["qoder", t("qoder.globalEdition")],
                      ["qodercn", t("qoder.chinaEdition")],
                    ] as const
                  ).map(([value, label]) => ({ value, label }))}
                  onValueChange={(editionTool) => {
                    if (tool === editionTool) return;
                    setTool(editionTool);
                  }}
                />
              )}
            </div>
            {(officialClient || isToolPresent(selectedInfo, report)) && (
              <InstalledChannels
                officialClient={officialClient}
                installs={report?.installs}
              />
            )}
            <div
              ref={detailsScrollRef}
              className="min-h-0 flex-1 space-y-3 overflow-y-auto overscroll-contain"
            >
              {tool === "openclaw" && (
                <p className="rounded-panel border border-border bg-subtle p-3 text-caption text-fg-2">
                  {t("settings.manualUninstallOpenClawHint")}
                </p>
              )}
              {commands.length > 0 ? (
                <>
                  <ul className="divide-y divide-border rounded-panel border border-border">
                    {commands.map(({ method, command, variant }) => {
                      const methodLabel = variant
                        ? `${UNINSTALL_METHODS[method]} (${variant})`
                        : UNINSTALL_METHODS[method];
                      return (
                        <li key={command} className="space-y-2.5 px-3 py-3">
                          <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
                            <span className="text-body font-medium">
                              {methodLabel}
                            </span>
                            <Button
                              variant="neutral"
                              size="compact"
                              aria-label={t(
                                "settings.copyToolUninstallCommand",
                                {
                                  tool: `${uninstallAppName(tool)} (${methodLabel})`,
                                },
                              )}
                              onClick={() => void copyCommand(command)}
                            >
                              <Copy className="size-3.5" />
                              {t("common.copy")}
                            </Button>
                          </div>
                          {tool === "openclaw" && method === "bun" && (
                            <p className="text-caption text-fg-2">
                              {t("settings.manualUninstallBunLauncherHint")}
                            </p>
                          )}
                          <pre className="select-text whitespace-pre-wrap break-words rounded-control bg-subtle px-3 py-2 font-mono text-caption">
                            <code>{command}</code>
                          </pre>
                        </li>
                      );
                    })}
                  </ul>
                  <div className="space-y-1.5 text-caption text-fg-2">
                    <p>{t("settings.manualUninstallEnvironmentHint")}</p>
                    <p>{t("settings.manualUninstallOtherMethods")}</p>
                  </div>
                </>
              ) : (
                <p className="rounded-panel border border-border bg-subtle p-3 text-body text-fg-2">
                  {t("settings.manualUninstallOtherMethods")}
                </p>
              )}
            </div>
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
