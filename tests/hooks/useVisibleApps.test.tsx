import { describe, expect, it } from "vitest";
import { APP_IDS } from "@/config/appSpecs";
import { DEFAULT_VISIBLE_APPS } from "@/config/appConfig";
import {
  buildVisibilitySettingsUpdate,
  needsVisibleAppsSync,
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
  it("turns off all uninstalled apps by default, even with legacy visibleApps=true", () => {
    const installed: AppId[] = ["claude", "codex"];
    const resolved = resolveVisibleApps({
      visibleApps: {
        ...DEFAULT_VISIBLE_APPS,
        claude: true,
        codex: false,
        pi: true,
        gemini: true,
      },
      orderedApps: makeOrdered(installed),
      installedApps: installed,
      hasInstalledGrouping: true,
    });

    expect(resolved.claude).toBe(true);
    expect(resolved.codex).toBe(false);
    expect(resolved.pi).toBe(false);
    expect(resolved.gemini).toBe(false);
    expect(APP_IDS.filter((app) => resolved[app])).toEqual(["claude"]);
  });

  it("allows manually enabling and disabling an uninstalled app via manualVisibleApps", () => {
    const installed: AppId[] = ["claude"];
    const orderedApps = makeOrdered(installed);
    const initial = resolveVisibleApps({
      visibleApps: undefined,
      manualVisibleApps: undefined,
      orderedApps,
      installedApps: installed,
      hasInstalledGrouping: true,
    });
    expect(initial.pi).toBe(false);

    const enabled = buildVisibilitySettingsUpdate({
      app: "pi",
      visible: true,
      visibleApps: initial,
      manualVisibleApps: undefined,
      installedApps: installed,
      hasInstalledGrouping: true,
    });
    expect(enabled.visibleApps.pi).toBe(true);
    expect(enabled.manualVisibleApps).toEqual(["pi"]);

    const afterEnable = resolveVisibleApps({
      visibleApps: enabled.visibleApps,
      manualVisibleApps: enabled.manualVisibleApps,
      orderedApps,
      installedApps: installed,
      hasInstalledGrouping: true,
    });
    expect(afterEnable.claude).toBe(true);
    expect(afterEnable.pi).toBe(true);
    expect(afterEnable.codex).toBe(false);

    const disabled = buildVisibilitySettingsUpdate({
      app: "pi",
      visible: false,
      visibleApps: afterEnable,
      manualVisibleApps: enabled.manualVisibleApps,
      installedApps: installed,
      hasInstalledGrouping: true,
    });
    expect(disabled.visibleApps.pi).toBe(false);
    expect(disabled.manualVisibleApps).toBeUndefined();
  });

  it("does not automatically enable an app after it transitions from uninstalled to installed", () => {
    const beforeInstall: AppId[] = ["claude"];
    const syncedBefore = resolveVisibleApps({
      visibleApps: undefined,
      manualVisibleApps: undefined,
      orderedApps: makeOrdered(beforeInstall),
      installedApps: beforeInstall,
      hasInstalledGrouping: true,
    });
    expect(syncedBefore.codex).toBe(false);

    // Codex is installed later while syncedBefore.codex === false was persisted.
    const afterInstall: AppId[] = ["claude", "codex"];
    const resolvedAfter = resolveVisibleApps({
      visibleApps: syncedBefore,
      manualVisibleApps: undefined,
      orderedApps: makeOrdered(afterInstall),
      installedApps: afterInstall,
      hasInstalledGrouping: true,
    });
    expect(resolvedAfter.claude).toBe(true);
    expect(resolvedAfter.codex).toBe(false);
  });

  it("turns off an installed app after it is uninstalled unless manually enabled later", () => {
    const syncedInstalled: VisibleApps = {
      ...Object.fromEntries(APP_IDS.map((app) => [app, false])),
      claude: true,
      codex: true,
    } as VisibleApps;

    const afterUninstall: AppId[] = ["claude"];
    const resolved = resolveVisibleApps({
      visibleApps: syncedInstalled,
      manualVisibleApps: undefined,
      orderedApps: makeOrdered(afterUninstall),
      installedApps: afterUninstall,
      hasInstalledGrouping: true,
    });
    expect(resolved.claude).toBe(true);
    expect(resolved.codex).toBe(false);
    expect(
      needsVisibleAppsSync(
        { visibleApps: syncedInstalled, manualVisibleApps: undefined },
        resolved,
        undefined,
      ),
    ).toBe(true);
  });

  it("clears an app from manualVisibleApps once it becomes installed", () => {
    const visibleApps = {
      ...Object.fromEntries(APP_IDS.map((app) => [app, false])),
      claude: true,
      pi: true,
    } as VisibleApps;

    expect(
      normalizeManualVisibleApps(visibleApps, ["claude", "pi"], true, ["pi"]),
    ).toBeUndefined();
    expect(
      needsVisibleAppsSync(
        { visibleApps, manualVisibleApps: ["pi"] },
        visibleApps,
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
      hasInstalledGrouping: true,
    });
    expect(APP_IDS.filter((app) => fallback[app])).toEqual([orderedApps[0]]);

    // Persisting the fallback records it in manualVisibleApps so installing another app
    // does not unexpectedly auto-enable the newly installed app.
    const fallbackManual = normalizeManualVisibleApps(fallback, [], true);
    expect(fallbackManual).toEqual([orderedApps[0]]);

    const afterInstallOther = resolveVisibleApps({
      visibleApps: fallback,
      manualVisibleApps: fallbackManual,
      orderedApps: makeOrdered(["codex"]),
      installedApps: ["codex"],
      hasInstalledGrouping: true,
    });
    expect(afterInstallOther.codex).toBe(false);
    expect(afterInstallOther[orderedApps[0]]).toBe(true);

    // Manually enabling another uninstalled app preserves the fallback app until user turns it off.
    const withCodex = buildVisibilitySettingsUpdate({
      app: "codex",
      visible: true,
      visibleApps: fallback,
      manualVisibleApps: fallbackManual,
      installedApps: [],
      hasInstalledGrouping: true,
    });
    expect(withCodex.visibleApps[orderedApps[0]]).toBe(true);
    expect(withCodex.visibleApps.codex).toBe(true);
    expect(withCodex.manualVisibleApps).toEqual([orderedApps[0], "codex"]);
  });

  it("preserves explicit saved visibleApps before installation grouping is resolved", () => {
    const allHidden = Object.fromEntries(
      APP_IDS.map((app) => [app, false]),
    ) as VisibleApps;
    const resolved = resolveVisibleApps({
      visibleApps: allHidden,
      orderedApps: APP_IDS,
      installedApps: APP_IDS,
      hasInstalledGrouping: false,
    });
    expect(APP_IDS.every((app) => resolved[app] === false)).toBe(true);
  });
});
