import { describe, expect, it } from "vitest";
import { APP_IDS } from "@/config/appSpecs";
import { DEFAULT_VISIBLE_APPS } from "@/config/appConfig";
import {
  buildVisibilitySettingsUpdate,
  computeAutoHiddenApps,
  needsAutoVisibilitySync,
  normalizeManualVisibleApps,
  resolveVisibleApps,
} from "@/hooks/useVisibleApps";
import type { AppId } from "@/lib/api/types";
import type { VisibleApps } from "@/types";

const makeOrdered = (installed: readonly AppId[]): AppId[] => [
  ...installed,
  ...APP_IDS.filter((app) => !installed.includes(app)),
];

describe("useVisibleApps helpers", () => {
  it("auto-hides uninstalled unconfigured apps without touching explicit visibleApps", () => {
    const installed: AppId[] = ["claude", "codex"];
    const savedVisibleApps: VisibleApps = {
      ...DEFAULT_VISIBLE_APPS,
      claude: true,
      codex: false,
      pi: true,
      gemini: true,
    };
    const resolved = resolveVisibleApps({
      visibleApps: savedVisibleApps,
      orderedApps: makeOrdered(installed),
      installedApps: installed,
      configuredApps: [],
      hasInstalledGrouping: true,
    });

    expect(resolved.claude).toBe(true);
    expect(resolved.codex).toBe(false);
    expect(resolved.pi).toBe(false);
    expect(resolved.gemini).toBe(false);
    expect(APP_IDS.filter((app) => resolved[app])).toEqual(["claude"]);

    // 自动隐藏列表排除用户显式关闭的 codex，只包含因未安装且未配置而自动隐藏的应用
    const autoHidden = computeAutoHiddenApps(savedVisibleApps, resolved, true);
    expect(autoHidden).toContain("pi");
    expect(autoHidden).toContain("gemini");
    expect(autoHidden).not.toContain("claude");
    expect(autoHidden).not.toContain("codex");
  });

  it("recovers automatically after a transient missed detection because auto-hide never writes visibleApps=false", () => {
    const missedInstalled: AppId[] = ["claude"];
    const resolvedOnMiss = resolveVisibleApps({
      visibleApps: undefined,
      manualVisibleApps: undefined,
      orderedApps: makeOrdered(missedInstalled),
      installedApps: missedInstalled,
      configuredApps: [],
      hasInstalledGrouping: true,
    });
    expect(resolvedOnMiss.grokbuild).toBe(false);
    const autoHiddenOnMiss = computeAutoHiddenApps(
      undefined,
      resolvedOnMiss,
      true,
    );
    expect(autoHiddenOnMiss).toContain("grokbuild");

    // 下次探测恢复检测到 grokbuild；因为 visibleApps 从未被改写成 false，grokbuild 自动恢复显示
    const recoveredInstalled: AppId[] = ["claude", "grokbuild"];
    const resolvedOnRecover = resolveVisibleApps({
      visibleApps: undefined,
      manualVisibleApps: undefined,
      orderedApps: makeOrdered(recoveredInstalled),
      installedApps: recoveredInstalled,
      configuredApps: [],
      hasInstalledGrouping: true,
    });
    expect(resolvedOnRecover.grokbuild).toBe(true);
    const autoHiddenOnRecover = computeAutoHiddenApps(
      undefined,
      resolvedOnRecover,
      true,
    );
    expect(autoHiddenOnRecover).not.toContain("grokbuild");
    expect(
      needsAutoVisibilitySync(
        { autoHiddenApps: autoHiddenOnMiss, manualVisibleApps: undefined },
        autoHiddenOnRecover,
        undefined,
      ),
    ).toBe(true);
  });

  it("keeps undetected apps visible when they have user providers or are in use (configuredApps)", () => {
    const installed: AppId[] = ["claude"];
    const configured: AppId[] = ["codex"];
    const resolved = resolveVisibleApps({
      visibleApps: undefined,
      manualVisibleApps: undefined,
      orderedApps: makeOrdered(installed),
      installedApps: installed,
      configuredApps: configured,
      hasInstalledGrouping: true,
    });

    expect(resolved.claude).toBe(true);
    expect(resolved.codex).toBe(true);
    expect(resolved.pi).toBe(false);

    // 用户显式关掉仍会隐藏
    const explicitlyHidden = resolveVisibleApps({
      visibleApps: { ...DEFAULT_VISIBLE_APPS, codex: false },
      manualVisibleApps: undefined,
      orderedApps: makeOrdered(installed),
      installedApps: installed,
      configuredApps: configured,
      hasInstalledGrouping: true,
    });
    expect(explicitlyHidden.codex).toBe(false);
  });

  it("toggling one app does not write false into visibleApps for other auto-hidden apps", () => {
    const installed: AppId[] = ["claude"];
    const orderedApps = makeOrdered(installed);
    const initial = resolveVisibleApps({
      visibleApps: undefined,
      manualVisibleApps: undefined,
      orderedApps,
      installedApps: installed,
      configuredApps: [],
      hasInstalledGrouping: true,
    });
    expect(initial.pi).toBe(false);
    expect(initial.grokbuild).toBe(false);

    const enabled = buildVisibilitySettingsUpdate({
      app: "pi",
      visible: true,
      savedVisibleApps: undefined,
      effectiveVisibleApps: initial,
      manualVisibleApps: undefined,
      orderedApps,
      installedApps: installed,
      configuredApps: [],
      hasInstalledGrouping: true,
    });
    expect(enabled.visibleApps.pi).toBe(true);
    // 其他未安装应用在 visibleApps 中仍保持 true（只靠 autoHiddenApps 自动隐藏）
    expect(enabled.visibleApps.grokbuild).toBe(true);
    expect(enabled.manualVisibleApps).toEqual(["pi"]);
    expect(enabled.autoHiddenApps).not.toContain("pi");
    expect(enabled.autoHiddenApps).toContain("grokbuild");

    const afterEnable = resolveVisibleApps({
      visibleApps: enabled.visibleApps,
      manualVisibleApps: enabled.manualVisibleApps,
      orderedApps,
      installedApps: installed,
      configuredApps: [],
      hasInstalledGrouping: true,
    });
    expect(afterEnable.claude).toBe(true);
    expect(afterEnable.pi).toBe(true);
    expect(afterEnable.grokbuild).toBe(false);

    const disabled = buildVisibilitySettingsUpdate({
      app: "pi",
      visible: false,
      savedVisibleApps: enabled.visibleApps,
      effectiveVisibleApps: afterEnable,
      manualVisibleApps: enabled.manualVisibleApps,
      orderedApps,
      installedApps: installed,
      configuredApps: [],
      hasInstalledGrouping: true,
    });
    expect(disabled.visibleApps.pi).toBe(false);
    expect(disabled.visibleApps.grokbuild).toBe(true);
    expect(disabled.manualVisibleApps).toBeUndefined();
    expect(disabled.autoHiddenApps).not.toContain("pi");
  });

  it("clears an app from manualVisibleApps once it becomes installed or configured", () => {
    const visibleApps = {
      ...Object.fromEntries(APP_IDS.map((app) => [app, false])),
      claude: true,
      pi: true,
    } as VisibleApps;

    expect(
      normalizeManualVisibleApps(visibleApps, ["claude", "pi"], [], true, [
        "pi",
      ]),
    ).toBeUndefined();
    expect(
      normalizeManualVisibleApps(visibleApps, ["claude"], ["pi"], true, ["pi"]),
    ).toBeUndefined();
    expect(
      needsAutoVisibilitySync(
        { autoHiddenApps: undefined, manualVisibleApps: ["pi"] },
        undefined,
        undefined,
      ),
    ).toBe(true);
  });

  it("keeps one fallback app visible when 0 apps are installed and preserves it when another is toggled on", () => {
    const orderedApps = makeOrdered([]);
    const fallback = resolveVisibleApps({
      visibleApps: undefined,
      manualVisibleApps: undefined,
      orderedApps,
      installedApps: [],
      configuredApps: [],
      hasInstalledGrouping: true,
    });
    expect(APP_IDS.filter((app) => fallback[app])).toEqual([orderedApps[0]]);

    // 后台归一化不会把自动兜底项写进 manualVisibleApps
    expect(
      normalizeManualVisibleApps(fallback, [], [], true, undefined),
    ).toBeUndefined();

    const fallbackAutoHidden = computeAutoHiddenApps(undefined, fallback, true);
    expect(fallbackAutoHidden).not.toContain(orderedApps[0]);
    expect(fallbackAutoHidden).toContain("codex");

    // 用户手动开启另一个未安装应用时保留原兜底项不被暗中关掉
    const withCodex = buildVisibilitySettingsUpdate({
      app: "codex",
      visible: true,
      savedVisibleApps: undefined,
      effectiveVisibleApps: fallback,
      manualVisibleApps: undefined,
      orderedApps,
      installedApps: [],
      configuredApps: [],
      hasInstalledGrouping: true,
    });
    expect(withCodex.visibleApps[orderedApps[0]]).toBe(true);
    expect(withCodex.visibleApps.codex).toBe(true);
    expect(withCodex.manualVisibleApps).toEqual([orderedApps[0], "codex"]);
    expect(withCodex.autoHiddenApps).not.toContain(orderedApps[0]);
    expect(withCodex.autoHiddenApps).not.toContain("codex");
  });

  it("preserves explicit saved visibleApps before installation grouping is resolved", () => {
    const allHidden = Object.fromEntries(
      APP_IDS.map((app) => [app, false]),
    ) as VisibleApps;
    const resolved = resolveVisibleApps({
      visibleApps: allHidden,
      orderedApps: APP_IDS,
      installedApps: APP_IDS,
      configuredApps: [],
      hasInstalledGrouping: false,
    });
    expect(APP_IDS.every((app) => resolved[app] === false)).toBe(true);
  });

  it("masks out disabled apps even when installed, configured, or manually visible, and excludes them from autoHiddenApps and fallback", () => {
    const installed: AppId[] = ["claude", "codex"];
    const orderedApps = makeOrdered(installed);
    const resolved = resolveVisibleApps({
      visibleApps: DEFAULT_VISIBLE_APPS,
      managedApps: ["codex", "pi"],
      manualVisibleApps: ["claude", "gemini", "pi"],
      orderedApps,
      installedApps: installed,
      configuredApps: ["gemini"],
      hasInstalledGrouping: true,
    });

    expect(resolved.claude).toBe(false);
    expect(resolved.gemini).toBe(false);
    expect(resolved.codex).toBe(true);
    expect(resolved.pi).toBe(true);

    const autoHidden = computeAutoHiddenApps(
      DEFAULT_VISIBLE_APPS,
      resolved,
      true,
      ["codex", "pi"],
    );
    // Disabled apps must not appear in autoHiddenApps.
    expect(autoHidden).toBeUndefined();

    // With 0 installed apps, fallback chooses the first enabled app in orderedApps.
    const fallback = resolveVisibleApps({
      visibleApps: DEFAULT_VISIBLE_APPS,
      managedApps: ["pi", "gemini"],
      orderedApps: ["claude", "codex", "gemini", "pi"],
      installedApps: [],
      configuredApps: [],
      hasInstalledGrouping: true,
    });
    expect(APP_IDS.filter((app) => fallback[app])).toEqual(["gemini"]);
  });
});
