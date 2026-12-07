import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
import { AlertCircle, ChevronDown, RefreshCw } from "lucide-react";
import {
  DropdownMenu,
  DropdownMenuTrigger,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuCheckboxItem,
  DropdownMenuItem,
} from "@/components/ui/dropdown-menu";
import { Button } from "@/components/ui/button";
import { fieldClass } from "@/components/ui/input";
import { cn } from "@/lib/utils";
import { detectAvailableTerminals } from "@/lib/api/terminals";
import { isMac, isWindows, isLinux } from "@/lib/platform";

// Terminal options per platform
const MACOS_TERMINALS = [
  { value: "terminal", labelKey: "settings.terminal.options.macos.terminal" },
  { value: "iterm2", labelKey: "settings.terminal.options.macos.iterm2" },
  { value: "alacritty", labelKey: "settings.terminal.options.macos.alacritty" },
  { value: "kitty", labelKey: "settings.terminal.options.macos.kitty" },
  { value: "ghostty", labelKey: "settings.terminal.options.macos.ghostty" },
  { value: "otty", labelKey: "settings.terminal.options.macos.otty" },
  { value: "wezterm", labelKey: "settings.terminal.options.macos.wezterm" },
  { value: "kaku", labelKey: "settings.terminal.options.macos.kaku" },
  { value: "warp", labelKey: "settings.terminal.options.macos.warp" },
] as const;

const WINDOWS_TERMINALS = [
  { value: "cmd", labelKey: "settings.terminal.options.windows.cmd" },
  {
    value: "powershell",
    labelKey: "settings.terminal.options.windows.powershell",
  },
  { value: "wt", labelKey: "settings.terminal.options.windows.wt" },
] as const;

const LINUX_TERMINALS = [
  {
    value: "gnome-terminal",
    labelKey: "settings.terminal.options.linux.gnomeTerminal",
  },
  { value: "konsole", labelKey: "settings.terminal.options.linux.konsole" },
  {
    value: "xfce4-terminal",
    labelKey: "settings.terminal.options.linux.xfce4Terminal",
  },
  { value: "alacritty", labelKey: "settings.terminal.options.linux.alacritty" },
  { value: "kitty", labelKey: "settings.terminal.options.linux.kitty" },
  { value: "ghostty", labelKey: "settings.terminal.options.linux.ghostty" },
  { value: "ptyxis", labelKey: "settings.terminal.options.linux.ptyxis" },
  { value: "kgx", labelKey: "settings.terminal.options.linux.gnomeConsole" },
  {
    value: "terminator",
    labelKey: "settings.terminal.options.linux.terminator",
  },
  { value: "wezterm", labelKey: "settings.terminal.options.linux.wezterm" },
  { value: "foot", labelKey: "settings.terminal.options.linux.foot" },
] as const;

// Get terminals for the current platform
function getTerminalOptions() {
  if (isMac()) {
    return MACOS_TERMINALS;
  }
  if (isWindows()) {
    return WINDOWS_TERMINALS;
  }
  if (isLinux()) {
    return LINUX_TERMINALS;
  }
  // Fallback to macOS options
  return MACOS_TERMINALS;
}

// Get default terminal for the current platform
function getDefaultTerminal(): string {
  if (isMac()) {
    return "terminal";
  }
  if (isWindows()) {
    return "cmd";
  }
  if (isLinux()) {
    return "gnome-terminal";
  }
  return "terminal";
}

export interface TerminalSettingsProps {
  value?: string;
  onChange: (value: string) => void;
}

/** Device-local detection only changes the choices, never the saved preference. */
export function TerminalSelect({
  value,
  onChange,
  className,
}: TerminalSettingsProps & { className?: string }) {
  const { t } = useTranslation();
  const [showAll, setShowAll] = useState(false);
  const statusId = useId();
  const detection = useQuery({
    queryKey: ["terminal-availability"],
    queryFn: detectAvailableTerminals,
    staleTime: 60_000,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const terminals = getTerminalOptions();
  const currentValue = value || getDefaultTerminal();
  const current = terminals.find((item) => item.value === currentValue);
  const installed = new Map(
    (detection.isError ? [] : detection.data)?.map((item) => [
      item.id,
      item.installed,
    ]),
  );
  const missing = installed.get(currentValue) === false;
  const visible = terminals.filter(
    (item) =>
      showAll ||
      detection.isError ||
      !detection.data ||
      installed.get(item.value) !== false ||
      item.value === currentValue,
  );
  const message = detection.isError
    ? t("settings.terminal.detectionFailed")
    : missing
      ? t("settings.terminal.preferredMissing")
      : null;

  return (
    <div className="flex min-w-0 flex-col items-end gap-1.5">
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            variant="neutral"
            className={cn(
              fieldClass,
              "flex h-control items-center justify-between gap-2 text-start font-normal",
              className ?? "w-[200px]",
            )}
            aria-label={t("settings.terminal.title")}
            aria-describedby={message ? statusId : undefined}
            aria-busy={detection.isFetching || undefined}
          >
            <span className="min-w-0 flex-1 truncate">
              {current ? t(current.labelKey) : currentValue}
            </span>
            {missing && (
              <AlertCircle
                aria-hidden="true"
                className="h-3.5 w-3.5 shrink-0 text-warning-text"
              />
            )}
            <ChevronDown
              aria-hidden="true"
              className="h-4 w-4 shrink-0 text-fg-3"
            />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent
          align="end"
          className="w-64 max-w-[calc(100vw-2rem)] max-h-[var(--radix-dropdown-menu-content-available-height)] overflow-y-auto"
        >
          <DropdownMenuRadioGroup
            value={currentValue}
            onValueChange={onChange}
            aria-label={t("settings.terminal.title")}
          >
            {!current && (
              <DropdownMenuRadioItem
                value={currentValue}
                disabled
                className="pl-8 pr-2"
              >
                {currentValue}
              </DropdownMenuRadioItem>
            )}
            {visible.map((terminal) => {
              const available = installed.get(terminal.value);
              return (
                <DropdownMenuRadioItem
                  key={terminal.value}
                  value={terminal.value}
                  disabled={available === false && !showAll}
                  className="gap-4 py-2 pl-8 pr-2 data-[disabled]:text-fg-2 data-[disabled]:opacity-100"
                >
                  <span className="min-w-0 flex-1">{t(terminal.labelKey)}</span>
                  {(available === false || detection.isError) && (
                    <span className="shrink-0 text-caption text-fg-2">
                      {t(
                        available === false
                          ? "settings.terminal.notDetected"
                          : "settings.terminal.unknown",
                      )}
                    </span>
                  )}
                </DropdownMenuRadioItem>
              );
            })}
          </DropdownMenuRadioGroup>
          <DropdownMenuSeparator />
          <DropdownMenuCheckboxItem
            checked={showAll}
            onCheckedChange={setShowAll}
            onSelect={(event) => event.preventDefault()}
          >
            {t("settings.terminal.showAll")}
          </DropdownMenuCheckboxItem>
          <DropdownMenuItem
            disabled={detection.isFetching}
            onSelect={(event) => {
              event.preventDefault();
              void detection.refetch();
            }}
            className="gap-2"
          >
            <RefreshCw
              aria-hidden="true"
              className={cn(
                "h-3.5 w-3.5",
                detection.isFetching && "motion-safe:animate-spin",
              )}
            />
            {t(
              detection.isFetching
                ? "settings.terminal.detecting"
                : "settings.terminal.refresh",
            )}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      {message && (
        <p
          id={statusId}
          role="status"
          className="max-w-60 text-end text-caption text-fg-2"
        >
          {message}
        </p>
      )}
    </div>
  );
}
