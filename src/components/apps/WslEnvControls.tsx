import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
import { ArrowUpCircle, Check, Download, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { settingsApi } from "@/lib/api/settings";
import { ENV_TOOL_APPS, wslToolEnv } from "@/lib/api/appEnv";
import {
  useAppEnvsQuery,
  useConnectAppWslMutation,
  useDisconnectAppEnvMutation,
  useSetWslDetectDistroMutation,
  useWslDistrosQuery,
} from "@/lib/query/appEnv";
import { isUpdateAvailable } from "@/lib/version";
import { isWindows } from "@/lib/platform";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import type { WslShellPreference } from "./useToolManagement";

const DETECT_OFF = "__off__";

/** 「应用」页同时检测的 WSL 发行版；当前用户主目录只有 Windows 版有意义 */
export function useWslDetectDistro(): string | null {
  const { data } = useAppEnvsQuery();
  return isWindows() ? (data?.detectDistro ?? null) : null;
}

/** 页头的「同时检测 WSL · 发行版」下拉框。没有 WSL 发行版时不出现 */
export function WslDetectSelect() {
  const { t } = useTranslation();
  const { data: distros = [] } = useWslDistrosQuery();
  const detectDistro = useWslDetectDistro();
  const setDistro = useSetWslDetectDistroMutation();
  if (!isWindows() || (distros.length === 0 && !detectDistro)) return null;

  const names = distros.map((distro) => distro.name);
  if (detectDistro && !names.includes(detectDistro)) names.push(detectDistro);

  return (
    <div className="flex items-center gap-2 text-caption text-fg-2">
      <span className="whitespace-nowrap">{t("appEnv.detectLabel")}</span>
      <Select
        value={detectDistro ?? DETECT_OFF}
        onValueChange={(value) => {
          // Radix 在选项列表变化时可能回报空串，不当作用户的选择。
          if (!value) return;
          setDistro.mutate(value === DETECT_OFF ? null : value);
        }}
      >
        <SelectTrigger className="h-8 w-auto min-w-[140px] text-caption">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          <SelectItem value={DETECT_OFF}>{t("appEnv.detectOff")}</SelectItem>
          {names.map((name) => (
            <SelectItem key={name} value={name}>
              {t("appEnv.envLabel", { distro: name })}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </div>
  );
}

/**
 * 应用行下面的 WSL 那一行：发行版里装没装、版本、安装 / 升级，以及接入状态。
 * 接入只记下发行版里的配置目录，之后在供应商页右上角切换；不改动任何文件。
 */
export function WslToolLine({
  tool,
  distro,
  wslShellByTool,
}: {
  tool: string;
  distro: string;
  wslShellByTool: Record<string, WslShellPreference>;
}) {
  const { t } = useTranslation();
  const app = ENV_TOOL_APPS[tool];
  const pref = wslShellByTool[tool];
  const { data: distros = [] } = useWslDistrosQuery();
  // 列表还没回来、或列表里没有这个发行版时都按没运行处理。
  const running = distros.find((d) => d.name === distro)?.running ?? false;
  // 检测会把没运行的发行版拉起来：没运行时等用户点「检测」（只算点的那个发行版）。
  const [probeApprovedFor, setProbeApprovedFor] = useState<string | null>(null);
  const shouldProbe = running || probeApprovedFor === distro;

  const versionQuery = useQuery({
    queryKey: [
      "wslToolVersion",
      tool,
      distro,
      pref?.wslShell ?? null,
      pref?.wslShellFlag ?? null,
    ],
    queryFn: async () => {
      const [info] = await settingsApi.getToolVersions(
        [tool],
        pref ? { [tool]: pref } : undefined,
        wslToolEnv(distro),
      );
      return info ?? null;
    },
    enabled: shouldProbe,
    staleTime: 5 * 60_000,
  });

  const { data: envs } = useAppEnvsQuery();
  const view = envs?.apps.find((entry) => entry.app === app);
  const connection =
    view?.active.distro === distro
      ? "active"
      : view?.other?.distro === distro
        ? "parked"
        : "none";
  const connect = useConnectAppWslMutation();
  const disconnect = useDisconnectAppEnvMutation();
  const [busy, setBusy] = useState<"install" | "update" | null>(null);

  const info = versionQuery.data;
  const installed = Boolean(info?.version);
  const outdated = isUpdateAvailable(info?.version, info?.latest_version);

  const runAction = async (action: "install" | "update") => {
    setBusy(action);
    try {
      await settingsApi.runToolLifecycleAction(
        [tool],
        action,
        pref ? { [tool]: pref } : undefined,
        undefined,
        wslToolEnv(distro),
      );
      await versionQuery.refetch();
      if (action === "install" && connection === "none") {
        connect.mutate({ appType: app, distro });
      }
    } catch (error) {
      toast.error(
        t("appEnv.actionFailed", {
          detail: extractErrorMessage(error) || t("common.unknown"),
        }),
        { closeButton: true },
      );
    } finally {
      setBusy(null);
    }
  };

  let status: React.ReactNode;
  if (!shouldProbe) {
    status = <span className="text-fg-3">{t("appEnv.notRunning")}</span>;
  } else if (versionQuery.isFetching && !info) {
    status = (
      <Loader2
        role="status"
        aria-label={t("common.loading")}
        className="h-3.5 w-3.5 animate-spin text-fg-3"
      />
    );
  } else if (installed) {
    status = (
      <span className="font-mono tabular-nums text-fg-1">
        {info?.version}
        {outdated && info?.latest_version && (
          <span className="ms-2 font-sans text-fg-2">
            {t("appsPage.newVersion", { version: info.latest_version })}
          </span>
        )}
      </span>
    );
  } else if (info?.installed_but_broken) {
    status = (
      <span className="text-warning-text">{t("appsPage.notRunnable")}</span>
    );
  } else {
    status = <span className="text-fg-3">{t("common.notInstalled")}</span>;
  }

  return (
    <div
      data-wsl-tool-line={tool}
      className="flex min-w-0 items-center gap-3 text-caption"
    >
      <span className="shrink-0 text-fg-2">
        {t("appEnv.envLabel", { distro })}
      </span>
      <span className="min-w-0 truncate">{status}</span>
      <div className="ms-auto flex shrink-0 items-center gap-2">
        {!shouldProbe && (
          <Button
            variant="neutral"
            size="compact"
            onClick={() => setProbeApprovedFor(distro)}
          >
            {t("appEnv.detect")}
          </Button>
        )}
        {shouldProbe && info && !installed && !info.installed_but_broken && (
          <Button
            variant="neutral"
            size="compact"
            disabled={busy !== null}
            aria-busy={busy === "install"}
            onClick={() => void runAction("install")}
          >
            {busy === "install" ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Download className="h-3.5 w-3.5" />
            )}
            {t("appEnv.installToWsl")}
          </Button>
        )}
        {installed && outdated && !info?.update_blocked_by_node && (
          <Button
            variant="neutral"
            size="compact"
            disabled={busy !== null}
            aria-busy={busy === "update"}
            onClick={() => void runAction("update")}
          >
            {busy === "update" ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <ArrowUpCircle className="h-3.5 w-3.5" />
            )}
            {t("settings.toolUpdate")}
          </Button>
        )}
        {connection === "active" && (
          <HoverTip content={t("appEnv.activeHint")}>
            <span className="inline-flex items-center gap-1 text-fg-2">
              <Check className="h-3.5 w-3.5" />
              {t("appEnv.current")}
            </span>
          </HoverTip>
        )}
        {connection === "parked" && (
          <>
            <span className="inline-flex items-center gap-1 text-fg-2">
              <Check className="h-3.5 w-3.5" />
              {t("appEnv.connected")}
            </span>
            <Button
              variant="quiet"
              size="compact"
              disabled={disconnect.isPending}
              onClick={() => disconnect.mutate(app)}
            >
              {t("appEnv.disconnect")}
            </Button>
          </>
        )}
        {connection === "none" && installed && (
          <HoverTip content={t("appEnv.connectHint")}>
            <Button
              variant="neutral"
              size="compact"
              disabled={connect.isPending}
              aria-busy={connect.isPending}
              onClick={() => connect.mutate({ appType: app, distro })}
            >
              {connect.isPending && (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              )}
              {t("appEnv.connect")}
            </Button>
          </HoverTip>
        )}
      </div>
    </div>
  );
}
