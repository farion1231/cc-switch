import { act, cleanup, renderHook } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ToolVersion } from "@/components/apps/useToolManagement";
import type { ToolInstallationReport } from "@/lib/api/settings";
import { createTestQueryClient } from "../utils/testQueryClient";

const api = vi.hoisted(() => ({
  getToolVersions: vi.fn(),
  refreshToolProbeEnv: vi.fn(),
  listToolInstallations: vi.fn(),
  probeToolInstallations: vi.fn(),
  runToolLifecycleAction: vi.fn(),
}));
vi.mock("@/lib/api", () => ({ settingsApi: api }));
vi.mock("@/lib/toast", () => ({
  toast: { info: vi.fn(), warning: vi.fn(), success: vi.fn(), error: vi.fn() },
}));

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

function version(name: string, found = true): ToolVersion {
  return {
    name,
    version: found ? "1.0.0" : null,
    latest_version: "1.0.0",
    error: found ? null : "not installed or not executable",
    installed_but_broken: false,
    env_type: "windows",
    wsl_distro: null,
    update_blocked_by_node: null,
  };
}

function installationReport(
  overrides: Partial<ToolInstallationReport> = {},
): ToolInstallationReport {
  return {
    tool: "grok",
    installs: [
      {
        path: "E:/tools/grok.exe",
        version: "1.0.0",
        runnable: true,
        error: null,
        source: "system",
        is_path_default: true,
      },
    ],
    is_conflict: false,
    needs_confirmation: false,
    command: "grok update",
    anchored: true,
    unmanaged: false,
    ...overrides,
  };
}

async function mountTools() {
  const { useToolManagement } = await import(
    "@/components/apps/useToolManagement"
  );
  const queryClient = createTestQueryClient();
  const wrapper = ({ children }: { children: ReactNode }) =>
    createElement(QueryClientProvider, { client: queryClient }, children);
  const view = renderHook(() => useToolManagement(), { wrapper });
  await act(async () => {});
  return view;
}

async function advance(ms: number) {
  await act(async () => vi.advanceTimersByTimeAsync(ms));
}

describe("tool detection recovery", () => {
  let toolCount: number;

  beforeEach(async () => {
    vi.resetModules();
    const { TOOL_NAMES } = await import("@/components/apps/useToolManagement");
    toolCount = TOOL_NAMES.length;
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-10-16T12:00:00Z"));
    api.refreshToolProbeEnv.mockReset().mockResolvedValue(undefined);
    api.getToolVersions
      .mockReset()
      .mockImplementation(async (names: string[]) =>
        names.map((name) => version(name, name !== "grok")),
      );
    api.listToolInstallations.mockReset().mockResolvedValue([]);
    api.probeToolInstallations.mockReset().mockResolvedValue([]);
    api.runToolLifecycleAction.mockReset().mockResolvedValue(undefined);
  });

  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("retries once, then rechecks only the expired failure when focused", async () => {
    await mountTools();
    await advance(1999);
    expect(api.getToolVersions).toHaveBeenCalledTimes(toolCount);
    await advance(1);
    expect(api.getToolVersions).toHaveBeenCalledTimes(toolCount + 1);
    await advance(29_999);
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(api.getToolVersions).toHaveBeenCalledTimes(toolCount + 1);
    await advance(1);
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(api.getToolVersions).toHaveBeenCalledTimes(toolCount + 2);
    expect(api.getToolVersions).toHaveBeenLastCalledWith(["grok"], {});
    await advance(60_000);
    expect(api.getToolVersions).toHaveBeenCalledTimes(toolCount + 2);
  });

  it("rechecks an inaccessible installation report when the version probe recovers", async () => {
    const error = "Failed to inspect .grok/bin/grok.exe: os error 448";
    api.listToolInstallations.mockResolvedValue([
      { tool: "grok", installs: [], error },
    ]);
    const view = await mountTools();
    expect(view.result.current.overviews?.grok?.error).toBe(error);
    api.listToolInstallations.mockResolvedValue([
      { tool: "grok", installs: [], error: null },
    ]);
    api.getToolVersions.mockImplementation(async (names: string[]) =>
      names.map((name) => version(name)),
    );
    await advance(2_000);
    expect(view.result.current.toolVersionByName.get("grok")?.version).toBe(
      "1.0.0",
    );
    expect(view.result.current.overviews?.grok?.error).toBeNull();
    expect(api.listToolInstallations).toHaveBeenLastCalledWith(["grok"]);
  });

  it("rechecks failed installation scans on remount even with a healthy cached version", async () => {
    api.getToolVersions.mockImplementation(async (names: string[]) =>
      names.map((name) => version(name)),
    );
    api.listToolInstallations.mockResolvedValue([
      { tool: "grok", installs: [], error: "os error 448" },
    ]);
    const first = await mountTools();
    first.unmount();
    api.listToolInstallations
      .mockClear()
      .mockResolvedValue([{ tool: "grok", installs: [], error: null }]);
    const second = await mountTools();
    expect(api.listToolInstallations).toHaveBeenCalledTimes(1);
    expect(api.listToolInstallations).toHaveBeenCalledWith(["grok"]);
    expect(second.result.current.overviews?.grok?.error).toBeNull();
  });

  it("cleans up its retry and focus listeners when the page unmounts", async () => {
    const view = await mountTools();
    view.unmount();
    await advance(31_000);
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(api.getToolVersions).toHaveBeenCalledTimes(toolCount);
  });

  it("does not overlap an automatic or focus retry with a pending manual probe", async () => {
    const view = await mountTools();
    const pending = deferred<ToolVersion[]>();
    api.getToolVersions.mockImplementationOnce(() => pending.promise);
    let manual!: Promise<ToolVersion[]>;
    act(() => {
      manual = view.result.current.retryToolDetection("grok");
    });
    await advance(31_000);
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(api.getToolVersions).toHaveBeenCalledTimes(toolCount + 1);
    await act(async () => {
      pending.resolve([version("grok")]);
      await manual;
    });
    expect(view.result.current.toolVersionByName.get("grok")?.version).toBe(
      "1.0.0",
    );
  });

  it("defers the short retry while hidden and resumes it when visible", async () => {
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    await mountTools();
    await advance(5000);
    expect(api.getToolVersions).toHaveBeenCalledTimes(toolCount);
    hidden.mockReturnValue(false);
    await act(async () =>
      document.dispatchEvent(new Event("visibilitychange")),
    );
    await advance(0);
    expect(api.getToolVersions).toHaveBeenCalledTimes(toolCount + 1);
  });

  it("recovers failures cached by the startup background check", async () => {
    const { checkToolUpdatesInBackground } = await import(
      "@/components/apps/useToolManagement"
    );
    await checkToolUpdatesInBackground();
    expect(api.getToolVersions).toHaveBeenCalledTimes(toolCount);
    api.getToolVersions.mockImplementation(async (names: string[]) =>
      names.map((name) => version(name)),
    );
    const view = await mountTools();
    await advance(2000);
    expect(api.getToolVersions).toHaveBeenCalledTimes(toolCount + 1);
    expect(api.getToolVersions).toHaveBeenLastCalledWith(["grok"], {});
    expect(view.result.current.toolVersionByName.get("grok")?.version).toBe(
      "1.0.0",
    );
  });

  it("does not extend healthy caches when a failed tool recovers", async () => {
    await mountTools();
    await advance(2000);
    api.getToolVersions.mockImplementation(async (names: string[]) =>
      names.map((name) => version(name)),
    );
    await advance(31_000);
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(api.getToolVersions).toHaveBeenCalledTimes(toolCount + 2);
    await advance(10 * 60_000 - 33_000);
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(api.getToolVersions).toHaveBeenCalledTimes(2 * toolCount + 2);
  });

  it("allows one new automatic retry after success ends a previous failure episode", async () => {
    const view = await mountTools();
    api.getToolVersions.mockResolvedValueOnce([version("grok")]);
    await advance(2000);
    expect(view.result.current.toolVersionByName.get("grok")?.version).toBe(
      "1.0.0",
    );
    api.getToolVersions.mockResolvedValueOnce([version("grok", false)]);
    await act(async () => view.result.current.retryToolDetection("grok"));
    api.getToolVersions.mockResolvedValueOnce([version("grok")]);
    await advance(2000);
    expect(view.result.current.toolVersionByName.get("grok")?.version).toBe(
      "1.0.0",
    );
    expect(api.getToolVersions).toHaveBeenCalledTimes(toolCount + 3);
  });

  it("ignores a late failure after a newer probe has recovered the tool", async () => {
    const view = await mountTools();
    const oldProbe = deferred<ToolVersion[]>();
    api.getToolVersions.mockImplementationOnce(() => oldProbe.promise);
    let old!: Promise<ToolVersion[]>;
    act(() => {
      old = view.result.current.retryToolDetection("grok");
    });
    api.getToolVersions.mockResolvedValueOnce([version("grok")]);
    await act(async () => view.result.current.retryToolDetection("grok"));
    await act(async () => {
      oldProbe.resolve([version("grok", false)]);
      await old;
    });
    expect(view.result.current.toolVersionByName.get("grok")?.version).toBe(
      "1.0.0",
    );
    await advance(2000);
    expect(api.getToolVersions).toHaveBeenCalledTimes(toolCount + 2);
  });

  it("rechecks an expired failed tool while a different focus probe is pending", async () => {
    api.getToolVersions.mockImplementation(async (names: string[]) =>
      names.map((name) => version(name, name !== "grok" && name !== "pi")),
    );
    const view = await mountTools();
    await advance(2000);
    const pendingPi = deferred<ToolVersion[]>();
    api.getToolVersions.mockImplementation((names: string[]) =>
      names[0] === "pi"
        ? pendingPi.promise
        : Promise.resolve(names.map((name) => version(name, name !== "grok"))),
    );
    await advance(30_000);
    await act(async () => window.dispatchEvent(new Event("focus")));
    const grokCalls = () =>
      api.getToolVersions.mock.calls.filter(([names]) =>
        (names as string[]).includes("grok"),
      ).length;
    const beforeRefocus = grokCalls();
    await advance(31_000);
    await act(async () => window.dispatchEvent(new Event("focus")));
    const afterRefocus = grokCalls();
    expect(view.result.current.isLoadingTools).toBe(true);
    await act(async () => pendingPi.resolve([version("pi")]));
    expect(afterRefocus).toBe(beforeRefocus + 1);
    expect(view.result.current.isLoadingTools).toBe(false);
  });

  it("allows a recovered tool to settle while another automatic retry is slow", async () => {
    api.getToolVersions.mockImplementation(async (names: string[]) =>
      names.map((name) => version(name, name !== "gemini" && name !== "grok")),
    );
    const view = await mountTools();
    const pendingGemini = deferred<void>();
    api.getToolVersions.mockImplementation(async (names: string[]) => {
      const result: ToolVersion[] = [];
      for (const name of names) {
        if (name === "gemini") await pendingGemini.promise;
        result.push(version(name));
      }
      return result;
    });
    await advance(2000);
    const grokWhileGeminiPending =
      view.result.current.toolVersionByName.get("grok")?.version;
    await act(async () => pendingGemini.resolve());
    expect(grokWhileGeminiPending).toBe("1.0.0");
  });

  it("schedules recovery after a pending manual probe finishes on an unmounted page", async () => {
    const first = await mountTools();
    const pending = deferred<ToolVersion[]>();
    api.getToolVersions.mockImplementationOnce(() => pending.promise);
    let manual!: Promise<ToolVersion[]>;
    act(() => {
      manual = first.result.current.retryToolDetection("grok");
    });
    first.unmount();
    const second = await mountTools();
    expect(api.getToolVersions).toHaveBeenCalledTimes(toolCount + 1);
    await act(async () => {
      pending.resolve([version("grok", false)]);
      await manual;
    });
    api.getToolVersions.mockResolvedValueOnce([version("grok")]);
    await advance(2000);
    expect(second.result.current.toolVersionByName.get("grok")?.version).toBe(
      "1.0.0",
    );
  });

  it("keeps newer installation reports when earlier scans arrive late", async () => {
    const initialScan = deferred<ToolInstallationReport[]>();
    api.listToolInstallations.mockImplementationOnce(() => initialScan.promise);
    const view = await mountTools();
    const recovered = installationReport({ installs: [] });
    api.listToolInstallations.mockResolvedValueOnce([recovered]);
    api.getToolVersions.mockResolvedValueOnce([version("grok")]);
    await advance(2000);
    expect(view.result.current.installReports?.grok).toEqual(recovered);

    await act(async () =>
      initialScan.resolve([
        installationReport({ command: "", anchored: false }),
      ]),
    );
    expect(view.result.current.installReports?.grok).toEqual(recovered);

    const freshDiagnostic = installationReport({
      is_conflict: true,
      needs_confirmation: true,
    });
    const slowRecovery = deferred<ToolInstallationReport[]>();
    api.getToolVersions.mockResolvedValueOnce([version("grok", false)]);
    await act(async () => view.result.current.retryToolDetection("grok"));
    api.listToolInstallations.mockImplementationOnce(
      () => slowRecovery.promise,
    );
    api.getToolVersions.mockResolvedValueOnce([version("grok")]);
    await advance(2000);
    api.probeToolInstallations.mockResolvedValueOnce([freshDiagnostic]);
    await act(async () => view.result.current.handleDiagnoseAll());
    await act(async () => slowRecovery.resolve([installationReport()]));
    expect(view.result.current.installReports?.grok).toEqual(freshDiagnostic);
  });

  it("keeps the last conflict until a successful diagnosis clears it", async () => {
    const view = await mountTools();
    const conflict = installationReport({ is_conflict: true });
    api.probeToolInstallations.mockResolvedValueOnce([conflict]);
    await act(async () => view.result.current.handleDiagnoseAll());

    api.probeToolInstallations.mockImplementation(async (names: string[]) => {
      if (names.includes("grok")) throw new Error("os error 448");
      return names.map((tool) => installationReport({ tool, installs: [] }));
    });
    await act(async () => view.result.current.handleDiagnoseAll());
    expect(view.result.current.toolDiagnostics.grok).toEqual(conflict.installs);
    expect(view.result.current.installReports?.grok).toEqual(conflict);

    api.probeToolInstallations.mockResolvedValueOnce([installationReport()]);
    await act(async () => view.result.current.handleDiagnoseAll());
    expect(view.result.current.toolDiagnostics.grok).toBeUndefined();
    expect(view.result.current.installReports?.grok?.is_conflict).toBe(false);
  });

  it("retains an initial scan when automatic retry or a newer diagnostic fails", async () => {
    const initialScan = deferred<ToolInstallationReport[]>();
    api.listToolInstallations.mockImplementationOnce(() => initialScan.promise);
    const view = await mountTools();
    await advance(2000);
    api.probeToolInstallations.mockRejectedValueOnce(new Error("scan failed"));
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    await act(async () => view.result.current.handleDiagnoseAll());
    const report = installationReport();
    await act(async () => initialScan.resolve([report]));
    expect(view.result.current.installReports?.grok).toEqual(report);
    expect(log).toHaveBeenCalled();
  });

  it.each(["present", "scan failure"])(
    "retains a cached path when failed detection is followed by %s",
    async (result) => {
      api.getToolVersions.mockImplementation(async (names: string[]) =>
        names.map((name) => version(name)),
      );
      const report = installationReport();
      api.listToolInstallations.mockResolvedValueOnce([report]);
      const view = await mountTools();
      api.getToolVersions.mockResolvedValueOnce([version("grok", false)]);
      const log = vi.spyOn(console, "error").mockImplementation(() => {});
      if (result === "present") {
        api.listToolInstallations.mockResolvedValueOnce([report]);
      } else {
        api.listToolInstallations.mockRejectedValueOnce(
          new Error("scan failed"),
        );
      }
      await act(async () => view.result.current.retryToolDetection("grok"));
      expect(
        view.result.current.toolVersionByName.get("grok")?.version,
      ).toBeNull();
      expect(view.result.current.installReports?.grok).toEqual(report);
      expect(api.listToolInstallations).toHaveBeenLastCalledWith(["grok"]);
      expect(view.result.current.loadingTools.grok).toBe(false);
      if (result === "scan failure") expect(log).toHaveBeenCalled();
    },
  );

  it("refreshes a stale installation path when background detection loses the version", async () => {
    api.getToolVersions.mockImplementation(async (names: string[]) =>
      names.map((name) => version(name)),
    );
    api.listToolInstallations.mockResolvedValueOnce([installationReport()]);
    const view = await mountTools();
    await advance(600_001);
    api.getToolVersions.mockImplementation(async (names: string[]) =>
      names.map((name) => version(name, name !== "grok")),
    );
    api.listToolInstallations.mockResolvedValueOnce([
      installationReport({ installs: [] }),
    ]);
    const { checkToolUpdatesInBackground } = await import(
      "@/components/apps/useToolManagement"
    );
    await act(async () => checkToolUpdatesInBackground());
    expect(
      view.result.current.toolVersionByName.get("grok")?.version,
    ).toBeNull();
    expect(view.result.current.installReports?.grok?.installs).toEqual([]);
    expect(api.listToolInstallations).toHaveBeenLastCalledWith(["grok"]);
    await advance(3000);
    expect(api.getToolVersions).toHaveBeenCalledTimes(2 * toolCount + 1);
  });

  it("does not resurrect an uninstalled path from an earlier scan", async () => {
    api.getToolVersions.mockImplementation(async (names: string[]) =>
      names.map((name) => version(name)),
    );
    const initialScan = deferred<ToolInstallationReport[]>();
    api.listToolInstallations.mockImplementationOnce(() => initialScan.promise);
    const view = await mountTools();
    const versionRefresh = deferred<ToolVersion[]>();
    api.getToolVersions.mockImplementationOnce(() => versionRefresh.promise);
    let uninstall!: Promise<void>;
    await act(async () => {
      uninstall = view.result.current.handleRunToolAction(
        ["grok"],
        "uninstall",
      );
    });
    await act(async () => initialScan.resolve([installationReport()]));
    expect(view.result.current.installReports?.grok).toBeUndefined();
    await act(async () => {
      versionRefresh.resolve([version("grok", false)]);
      await uninstall;
    });
    expect(view.result.current.installReports?.grok).toBeUndefined();
    expect(view.result.current.busyTools.has("grok")).toBe(false);
  });

  it.each(["mounted", "remounted"])(
    "schedules short retry after a background failure and delayed scan (%s)",
    async (mode) => {
      api.getToolVersions.mockImplementation(async (names: string[]) =>
        names.map((name) => version(name)),
      );
      api.listToolInstallations.mockResolvedValueOnce([installationReport()]);
      const first = await mountTools();
      if (mode === "remounted") first.unmount();
      await advance(600_001);
      api.getToolVersions.mockImplementation(async (names: string[]) =>
        names.map((name) => version(name, name !== "grok")),
      );
      const pendingScan = deferred<ToolInstallationReport[]>();
      api.listToolInstallations.mockImplementationOnce(
        () => pendingScan.promise,
      );
      const { checkToolUpdatesInBackground } = await import(
        "@/components/apps/useToolManagement"
      );
      let background!: Promise<void>;
      await act(async () => {
        background = checkToolUpdatesInBackground();
      });
      const active = mode === "remounted" ? await mountTools() : first;
      expect(
        active.result.current.toolVersionByName.get("grok")?.version,
      ).toBeNull();
      if (mode === "mounted") await advance(3000);
      expect(api.getToolVersions).toHaveBeenCalledTimes(2 * toolCount);
      await act(async () => {
        pendingScan.resolve([installationReport()]);
        await background;
      });
      await advance(3000);
      expect(api.getToolVersions).toHaveBeenCalledTimes(2 * toolCount + 1);
    },
  );

  it("does not suppress reinstall with an initial scan older than the latest failed retry", async () => {
    const initialScan = deferred<ToolInstallationReport[]>();
    api.listToolInstallations.mockImplementationOnce(() => initialScan.promise);
    const view = await mountTools();
    await advance(2000);
    api.listToolInstallations.mockResolvedValueOnce([
      installationReport({ installs: [] }),
    ]);
    await act(async () => view.result.current.retryToolDetection("grok"));
    await act(async () => initialScan.resolve([installationReport()]));
    expect(view.result.current.installReports?.grok?.installs).toEqual([]);
    expect(api.listToolInstallations).toHaveBeenLastCalledWith(["grok"]);
  });

  it("refreshes probe env only on manual actions and continues when it rejects", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const view = await mountTools();
    await advance(2000);
    // Automatic 2s retry must not force-refresh the login shell env.
    expect(api.refreshToolProbeEnv).not.toHaveBeenCalled();

    const order: string[] = [];
    api.refreshToolProbeEnv.mockImplementation(async () => {
      order.push("refresh");
    });
    api.getToolVersions.mockImplementation(async (names: string[]) => {
      order.push(`versions:${names.join(",")}`);
      return names.map((name) => version(name));
    });
    api.probeToolInstallations.mockImplementation(async (names: string[]) => {
      order.push(`probe:${names.length}`);
      return names.map((tool) => installationReport({ tool }));
    });

    await act(async () => view.result.current.checkForUpdates());
    expect(api.refreshToolProbeEnv).toHaveBeenCalledTimes(1);
    expect(order[0]).toBe("refresh");
    expect(order.some((step) => step.startsWith("versions:"))).toBe(true);

    order.length = 0;
    await act(async () => view.result.current.handleDiagnoseAll());
    expect(api.refreshToolProbeEnv).toHaveBeenCalledTimes(2);
    expect(order[0]).toBe("refresh");
    expect(order[1]).toBe(`probe:${toolCount}`);

    order.length = 0;
    api.refreshToolProbeEnv.mockRejectedValueOnce(new Error("boom"));
    await act(async () => view.result.current.retryToolDetection("grok"));
    expect(api.refreshToolProbeEnv).toHaveBeenCalledTimes(3);
    expect(warn).toHaveBeenCalledWith(
      "[useToolManagement] refreshToolProbeEnv failed",
      expect.any(Error),
    );
    expect(order[0]).toBe("versions:grok");
    expect(view.result.current.toolVersionByName.get("grok")?.version).toBe(
      "1.0.0",
    );
  });
});
