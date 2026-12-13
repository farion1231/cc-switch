import { invoke } from "@tauri-apps/api/core";
import type { Provider, Settings } from "@/types";

/** 支持多环境写入的应用；其他应用沿用单目录。 */
export const APP_TARGET_APPS = [
  "claude",
  "codex",
  "gemini",
  "opencode",
  "agy",
] as const;
export type AppTargetAppId = (typeof APP_TARGET_APPS)[number];

export const isAppTargetApp = (app: string): app is AppTargetAppId =>
  (APP_TARGET_APPS as readonly string[]).includes(app);

/** `windows` 或 `wsl:<发行版>` */
export type TargetKey = string;
export const WINDOWS_TARGET = "windows";
export const wslTargetKey = (distro: string): TargetKey => `wsl:${distro}`;
export const distroOf = (key: TargetKey): string | undefined =>
  key.startsWith("wsl:") ? key.slice(4) : undefined;
export const sameTarget = (a: TargetKey, b: TargetKey) =>
  a === b ||
  (distroOf(a) !== undefined &&
    distroOf(a)!.toLowerCase() === distroOf(b)?.toLowerCase());

export interface AppTargetsConfig {
  primary: TargetKey;
  /** `route` 保留供旧配置兼容；本 PR 的 WSL 始终跟随 Windows 路由。 */
  windows: { enabled: boolean; dir?: string | null; route?: boolean };
  wsl: {
    distro: string;
    enabled: boolean;
    dir?: string | null;
    route?: boolean;
  }[];
  [extra: string]: unknown;
}

export type ConfigSource = "saved" | "legacy" | "legacyUnresolved";

export type TargetStatus =
  | "ok"
  | "partial"
  | "error"
  | "deferred"
  | "skipped"
  | "external";

export interface TargetRecord {
  status: TargetStatus;
  reason?: string;
  detail?: string;
  providerId?: string;
  fingerprint?: string;
  dir?: string;
  warnings?: string[];
  /** 客户端文件现在是共用路由的代理配置 */
  routed?: boolean;
  at: number;
}

export interface TargetReport extends TargetRecord {
  target: TargetKey;
}

export interface WslEnvironment {
  distro: string;
  available: boolean;
  running: boolean;
  home?: string;
  claudeConfigDir?: string;
  codexHome?: string;
  xdgConfigHome?: string;
  installedApps?: string[];
  cached: boolean;
  detectedAt?: number;
  error?: string;
}

export interface WslInventory {
  hostWindows: boolean;
  wslAvailable: boolean;
  distros: WslEnvironment[];
  error?: string;
}

export interface AppTargetsView {
  app: AppTargetAppId;
  source: ConfigSource;
  config: AppTargetsConfig;
  resolvedDirs: Record<TargetKey, string>;
  records: Record<TargetKey, TargetRecord>;
}

export interface AppTargetsOverview {
  inventory: WslInventory;
  multiEnv: boolean;
  apps: AppTargetsView[];
}

export interface FieldError {
  target?: TargetKey;
  code: string;
}

export interface TargetConflict {
  target: TargetKey;
  dir: string;
  existingProviderId?: string;
  existingProviderName?: string;
  existingHost?: string;
  incomingProviderId?: string;
  incomingProviderName?: string;
}

export interface InspectResult {
  errors: FieldError[];
  /** 保存后的主环境（自动：勾选了 Windows 就是 Windows） */
  primaryTarget: TargetKey;
  resolvedDirs: Record<TargetKey, string>;
  conflicts: TargetConflict[];
  blocked?: string;
}

export type Resolution = "defer" | "overwrite" | "import";

export interface SaveResult extends InspectResult {
  saved: boolean;
  needsResolution: boolean;
  imported: string[];
  primary?: TargetReport;
  targets: TargetReport[];
}

export interface WslRouteInfo {
  distro: string;
  savedHost?: string;
  detectedHost?: string;
  networkingMode?: string;
  listenAddress: string;
  /** 监听只在回环上而这个发行版要经 Windows 网关访问：连不上 */
  listenUnreachable: boolean;
}

export interface SyncResult {
  primary?: TargetReport;
  targets: TargetReport[];
}

export const appTargetsApi = {
  async overview(probeStopped = false): Promise<AppTargetsOverview> {
    return await invoke("get_app_targets_overview", {
      probeStopped,
    });
  },

  async inspect(
    app: AppTargetAppId,
    config: AppTargetsConfig,
  ): Promise<InspectResult> {
    return await invoke("inspect_app_targets", { app, config });
  },

  async save(
    app: AppTargetAppId,
    config: AppTargetsConfig,
    resolutions: Record<TargetKey, Resolution>,
  ): Promise<SaveResult> {
    return await invoke("save_app_targets", { app, config, resolutions });
  },

  async wslRouteInfo(probe = false): Promise<WslRouteInfo[]> {
    return await invoke("get_wsl_route_info", { probe });
  },

  async setWslClientHost(distro: string, host: string): Promise<void> {
    return await invoke("set_wsl_client_host", { distro, host });
  },

  async sync(app: AppTargetAppId, targets?: TargetKey[]): Promise<SyncResult> {
    return await invoke("sync_app_targets", { app, targets });
  },
};

/** 只启用 Windows、Windows 为主环境：和旧单目录行为一样，主页不显示写入目标入口。 */
export const isWindowsOnly = (config: AppTargetsConfig) =>
  config.primary === WINDOWS_TARGET &&
  config.windows.enabled &&
  config.wsl.every((target) => !target.enabled);

export const enabledTargetKeys = (config: AppTargetsConfig): TargetKey[] => [
  ...(config.windows.enabled ? [WINDOWS_TARGET] : []),
  ...config.wsl.filter((t) => t.enabled).map((t) => wslTargetKey(t.distro)),
];

/** Windows 页面只展示当前运行中的 WSL；保存的目标配置保持完整。 */
export const runningWslDistros = (
  inventory?: WslInventory,
): WslEnvironment[] =>
  inventory?.hostWindows && inventory.wslAvailable
    ? inventory.distros.filter((env) => env.available && env.running)
    : [];

export const isTargetRunning = (key: TargetKey, inventory?: WslInventory) => {
  // 运行状态筛选仅适用于 Windows；其他平台和尚未确定平台时沿用原显示。
  if (inventory?.hostWindows !== true) return true;
  const distro = distroOf(key);
  return (
    !distro ||
    runningWslDistros(inventory).some(
      (env) => env.distro.toLowerCase() === distro.toLowerCase(),
    )
  );
};

export const visibleTargetKeys = (
  config: AppTargetsConfig,
  inventory?: WslInventory,
) => enabledTargetKeys(config).filter((key) => isTargetRunning(key, inventory));

/** 隐藏已关闭 WSL 导入的卡片，保留本机及其他运行中环境仍使用的共享卡片。 */
export function isTargetProviderVisible(
  provider: Provider,
  view: AppTargetsView | undefined,
  inventory: WslInventory | undefined,
  sharedProviderIds: ReadonlySet<string>,
): boolean {
  if (inventory?.hostWindows !== true || !view) return true;

  let source = provider.meta?.importedFromTarget;
  if (!source) {
    // 兼容尚未记录导入来源的旧卡片：只识别已保存发行版的自动导入名称。
    const distro = /^WSL · ([A-Za-z0-9_.-]{1,64})(?: · |$)/.exec(
      provider.name,
    )?.[1];
    if (
      !distro ||
      !view.config.wsl.some(
        (target) => target.distro.toLowerCase() === distro.toLowerCase(),
      )
    )
      return true;
    source = wslTargetKey(distro);
  }
  if (
    !distroOf(source) ||
    isTargetRunning(source, inventory) ||
    sharedProviderIds.has(provider.id)
  )
    return true;

  return visibleTargetKeys(view.config, inventory).some((key) =>
    Object.entries(view.records).some(
      ([recordKey, record]) =>
        sameTarget(recordKey, key) && record.providerId === provider.id,
    ),
  );
}

/**
 * 列出运行中的发行版，不执行客户端安装探测。
 */
export function wslCandidates(
  config: AppTargetsConfig,
  overview: Pick<AppTargetsOverview, "inventory"> | undefined,
  _app: string,
): string[] {
  const saved = config.wsl
    .filter((target) =>
      isTargetRunning(wslTargetKey(target.distro), overview?.inventory),
    )
    .map((target) => target.distro);
  const detected = runningWslDistros(overview?.inventory)
    .map((env) => env.distro)
    .filter(
      (distro) => !saved.some((s) => s.toLowerCase() === distro.toLowerCase()),
    );
  return [...saved, ...detected];
}

export const recordFor = (
  records: Record<TargetKey, TargetRecord> | undefined,
  key: TargetKey,
): TargetRecord | undefined =>
  Object.entries(records ?? {}).find(([k]) => sameTarget(k, key))?.[1];

export const dirFor = (
  dirs: Record<TargetKey, string> | undefined,
  key: TargetKey,
): string | undefined =>
  Object.entries(dirs ?? {}).find(([k]) => sameTarget(k, key))?.[1];

export function isAppInstalledInWsl(
  env: WslEnvironment | undefined,
  app: string,
): boolean | undefined {
  if (!env || env.installedApps === undefined) return undefined;
  return env.installedApps.includes(app);
}

const LEGACY_DIR_FIELD: Record<AppTargetAppId, keyof Settings> = {
  claude: "claudeConfigDir",
  codex: "codexConfigDir",
  gemini: "geminiConfigDir",
  opencode: "opencodeConfigDir",
  agy: "agyConfigDir",
};

export function looksLikeWslUnc(path?: string | null): boolean {
  if (!path) return false;
  const normalized = path.trim().replace(/\//g, "\\");
  return /^(?:\\\\\?\\unc\\|\\\\)(?:wsl\$|wsl\.localhost)(?:\\|$)/i.test(
    normalized,
  );
}

export function isWslPrimaryConfigured(
  settings: Partial<Settings> | undefined,
  app: AppTargetAppId,
): boolean {
  const saved = settings?.appTargets?.[app];
  if (saved) {
    return Boolean(saved.primary?.startsWith("wsl:"));
  }
  const legacyDir = settings?.[LEGACY_DIR_FIELD[app]];
  return typeof legacyDir === "string" && looksLikeWslUnc(legacyDir);
}

export function hasWslTargetConfigured(
  settings: Partial<Settings> | undefined,
  app: AppTargetAppId,
): boolean {
  if (isWslPrimaryConfigured(settings, app)) return true;
  const saved = settings?.appTargets?.[app];
  return Boolean(saved?.wsl?.some((target) => target.enabled));
}

export function hasAnyWslTargetConfigured(
  settings: Partial<Settings> | undefined,
): boolean {
  return APP_TARGET_APPS.some((app) => hasWslTargetConfigured(settings, app));
}
