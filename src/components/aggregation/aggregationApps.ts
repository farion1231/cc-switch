import type { AppId } from "@/lib/api";
import type { UniversalProviderApps } from "@/types";

export const COMPATIBLE_APP_IDS: readonly AppId[] = [
  "claude",
  "claude-desktop",
  "codex",
  "gemini",
  "grokbuild",
  "opencode",
  "openclaw",
  "hermes",
  "pi",
  "omp",
  "mcode",
  "kimi",
  "dsh",
  "copilot",
  "workbuddy",
  "agy",
  "codebuddy",
  "zcode",
];

export const APP_FLAG_KEY: Partial<Record<AppId, keyof UniversalProviderApps>> =
  {
    claude: "claude",
    "claude-desktop": "claudeDesktop",
    codex: "codex",
    gemini: "gemini",
    grokbuild: "grokbuild",
    opencode: "opencode",
    openclaw: "openclaw",
    hermes: "hermes",
    pi: "pi",
    omp: "omp",
    mcode: "mcode",
    kimi: "kimi",
    dsh: "dsh",
    copilot: "copilot",
    workbuddy: "workbuddy",
    agy: "agy",
    codebuddy: "codebuddy",
    zcode: "zcode",
  };

/**
 * 构造仅包含可见兼容应用的开关对象；未在应用页面开启显示的应用一律置为 `false`（不配置）。
 * 默认 `defaultEnabled = false`，要求显式指定哪些应用使用该外部供应商，而非默认兼容全应用。
 */
export function buildVisibleUniversalApps(
  visibleIds: readonly AppId[],
  seed?: Partial<UniversalProviderApps>,
  defaultEnabled = false,
): UniversalProviderApps {
  const visibleSet = new Set<AppId>(visibleIds);
  const result: UniversalProviderApps = {
    claude: false,
    claudeDesktop: false,
    codex: false,
    gemini: false,
    grokbuild: false,
    opencode: false,
    openclaw: false,
    hermes: false,
    pi: false,
    omp: false,
    mcode: false,
    kimi: false,
    dsh: false,
    copilot: false,
    workbuddy: false,
    agy: false,
    codebuddy: false,
    zcode: false,
  };

  for (const appId of COMPATIBLE_APP_IDS) {
    const flag = APP_FLAG_KEY[appId];
    if (!flag) continue;
    if (!visibleSet.has(appId)) {
      result[flag] = false;
      continue;
    }
    result[flag] = seed?.[flag] ?? defaultEnabled;
  }
  return result;
}

export function universalAppsFromAppIds(
  selectedIds: readonly AppId[],
  visibleIds: readonly AppId[],
): UniversalProviderApps {
  const selectedSet = new Set<AppId>(selectedIds);
  const seed: Partial<UniversalProviderApps> = {};
  for (const appId of COMPATIBLE_APP_IDS) {
    const flag = APP_FLAG_KEY[appId];
    if (flag) {
      seed[flag] = selectedSet.has(appId);
    }
  }
  return buildVisibleUniversalApps(visibleIds, seed, false);
}

export function getVisibleEnabledUniversalApps(
  apps: UniversalProviderApps,
  visibleIds: readonly AppId[],
): AppId[] {
  const result: AppId[] = [];
  for (const appId of visibleIds) {
    const flag = APP_FLAG_KEY[appId];
    if (flag && apps[flag]) {
      result.push(appId);
    }
  }
  return result;
}

export function countVisibleEnabledUniversalApps(
  apps: UniversalProviderApps,
  visibleSet: ReadonlySet<string>,
): number {
  let count = 0;
  for (const appId of COMPATIBLE_APP_IDS) {
    if (!visibleSet.has(appId)) continue;
    const flag = APP_FLAG_KEY[appId];
    if (flag && apps[flag]) {
      count += 1;
    }
  }
  return count;
}
