import { QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { describe, expect, it, vi } from "vitest";
import { useAppDisplayOrder } from "@/hooks/useAppDisplayOrder";
import { useVisibleApps } from "@/hooks/useVisibleApps";
import { CONFIGURED_APPS_QUERY_KEY } from "@/lib/query/queries";
import { createTestQueryClient } from "../utils/testQueryClient";

const api = vi.hoisted(() => ({
  getConfigStatus: vi.fn(),
  isDesktopAppInstalled: vi.fn(),
  getAgyDesktopStatus: vi.fn(async () => ({ installed: false })),
  getGrokBuildDesktopStatus: vi.fn(async () => ({ installed: false })),
  getDshDesktopStatus: vi.fn(async () => ({ installed: false })),
  getOpencodeDesktopStatus: vi.fn(async () => ({ installed: false })),
  getConfiguredApps: vi.fn(async (): Promise<string[]> => []),
}));
vi.mock("@/lib/api", () => ({ settingsApi: api }));
vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true }));
vi.mock("@/lib/api/providers", () => ({
  providersApi: {
    getClaudeDesktopStatus: async () => ({ installed: false }),
    getConfiguredApps: () => api.getConfiguredApps(),
  },
}));
vi.mock("@/components/apps/useToolManagement", async (importOriginal) => {
  const original =
    await importOriginal<
      typeof import("@/components/apps/useToolManagement")
    >();
  const state = {
    toolVersionsCache: null,
    pendingToolVersionRequests: new Map<string, number>(),
    installReports: Object.fromEntries(
      original.TOOL_NAMES.map((tool) => [
        tool,
        { tool, installs: [], is_wsl: false },
      ]),
    ),
  };
  return {
    ...original,
    useToolInstallState: () => state,
    ensureInstallReportsLoaded: async () => {},
  };
});

describe("desktop application display order", () => {
  it.each(["workbuddy", "zcode"])(
    "recognizes an installed %s before its configuration is created",
    async (app) => {
      api.getConfigStatus.mockResolvedValue({ exists: false, path: "" });
      api.isDesktopAppInstalled.mockImplementation(
        async (id: string) => id === app,
      );
      const client = createTestQueryClient();
      const view = renderHook(() => useAppDisplayOrder(), {
        wrapper: ({ children }: { children: ReactNode }) => (
          <QueryClientProvider client={client}>{children}</QueryClientProvider>
        ),
      });
      await waitFor(() => {
        expect(view.result.current.hasInstalledGrouping).toBe(true);
        expect(view.result.current.installedApps).toEqual([app]);
      });
      expect(view.result.current.orderedApps[0]).toBe(app);
      expect(
        client.getQueryData(
          app === "workbuddy"
            ? ["config-status", "workbuddy", "global"]
            : ["config-status", app],
        ),
      ).toEqual({
        connected: false,
        installed: true,
        appFound: true,
        official: null,
      });
    },
  );

  it("marks grokbuild as installed when only Grok Build Desktop is detected", async () => {
    api.getConfigStatus.mockResolvedValue({ exists: false, path: "" });
    api.isDesktopAppInstalled.mockResolvedValue(false);
    api.getGrokBuildDesktopStatus.mockResolvedValueOnce({ installed: true });
    const client = createTestQueryClient();
    const view = renderHook(() => useAppDisplayOrder(), {
      wrapper: ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });
    await waitFor(() => {
      expect(view.result.current.hasInstalledGrouping).toBe(true);
      expect(view.result.current.installedApps).toEqual(["grokbuild"]);
    });
  });

  it("groups DeepSeek Harness as installed when only Desktop is installed", async () => {
    api.getConfigStatus.mockResolvedValue({ exists: false, path: "" });
    api.isDesktopAppInstalled.mockResolvedValue(false);
    api.getDshDesktopStatus.mockResolvedValueOnce({ installed: true });
    const client = createTestQueryClient();
    const view = renderHook(() => useAppDisplayOrder(), {
      wrapper: ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });
    await waitFor(() => {
      expect(view.result.current.hasInstalledGrouping).toBe(true);
      expect(view.result.current.installedApps).toEqual(["dsh"]);
    });
    expect(view.result.current.orderedApps[0]).toBe("dsh");
  });

  it("groups OpenCode as installed when only Desktop is installed", async () => {
    api.getConfigStatus.mockResolvedValue({ exists: false, path: "" });
    api.isDesktopAppInstalled.mockResolvedValue(false);
    api.getOpencodeDesktopStatus.mockResolvedValueOnce({ installed: true });
    const client = createTestQueryClient();
    const view = renderHook(() => useAppDisplayOrder(), {
      wrapper: ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });
    await waitFor(() => {
      expect(view.result.current.hasInstalledGrouping).toBe(true);
      expect(view.result.current.installedApps).toEqual(["opencode"]);
    });
    expect(view.result.current.orderedApps[0]).toBe("opencode");
  });

  it("treats a failed desktop status query as unknown instead of uninstalled", async () => {
    localStorage.removeItem("cc-switch-cache:installed-apps");
    api.getConfigStatus.mockResolvedValue({ exists: false, path: "" });
    api.isDesktopAppInstalled.mockResolvedValue(false);
    api.getDshDesktopStatus.mockRejectedValueOnce(new Error("ipc timeout"));
    const client = createTestQueryClient();
    const view = renderHook(() => useAppDisplayOrder(), {
      wrapper: ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });

    await waitFor(() => {
      expect(client.getQueryState(["dsh-desktop-status"])?.status).toBe(
        "error",
      );
    });

    expect(view.result.current.isLiveResolved).toBe(false);
    expect(view.result.current.hasInstalledGrouping).toBe(false);
    expect(view.result.current.notInstalledApps).toEqual([]);
  });

  it("keeps undetected configured apps visible and fails open if getConfiguredApps rejects", async () => {
    localStorage.removeItem("cc-switch-cache:installed-apps");
    api.getConfigStatus.mockResolvedValue({ exists: false, path: "" });
    api.isDesktopAppInstalled.mockResolvedValue(false);
    api.getDshDesktopStatus.mockResolvedValue({ installed: true });
    api.getConfiguredApps.mockResolvedValueOnce(["codex"]);

    const client = createTestQueryClient();
    const view = renderHook(() => useVisibleApps(), {
      wrapper: ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });

    await waitFor(() => {
      expect(view.result.current.isVisibilityReady).toBe(true);
      expect(view.result.current.hasInstalledGrouping).toBe(true);
    });
    expect(view.result.current.visibleApps.dsh).toBe(true);
    expect(view.result.current.visibleApps.codex).toBe(true);
    expect(view.result.current.visibleApps.pi).toBe(false);

    // 后端查询失败时保守降级为未就绪，不把未检测到的应用隐藏
    api.getConfiguredApps.mockRejectedValueOnce(new Error("db busy"));
    const errorClient = createTestQueryClient();
    const errorView = renderHook(() => useVisibleApps(), {
      wrapper: ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={errorClient}>
          {children}
        </QueryClientProvider>
      ),
    });
    await waitFor(() => {
      expect(errorClient.getQueryState(CONFIGURED_APPS_QUERY_KEY)?.status).toBe(
        "error",
      );
    });
    expect(errorView.result.current.isVisibilityReady).toBe(false);
    expect(errorView.result.current.hasInstalledGrouping).toBe(false);
    expect(errorView.result.current.visibleApps.pi).toBe(true);
  });
});
