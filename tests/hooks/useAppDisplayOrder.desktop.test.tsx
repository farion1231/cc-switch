import { QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { describe, expect, it, vi } from "vitest";
import { useAppDisplayOrder } from "@/hooks/useAppDisplayOrder";
import { createTestQueryClient } from "../utils/testQueryClient";

const api = vi.hoisted(() => ({
  getConfigStatus: vi.fn(),
  isDesktopAppInstalled: vi.fn(),
  getAgyDesktopStatus: vi.fn(async () => ({ installed: false })),
  getDshDesktopStatus: vi.fn(async () => ({ installed: false })),
}));
vi.mock("@/lib/api", () => ({ settingsApi: api }));
vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true }));
vi.mock("@/lib/api/providers", () => ({
  providersApi: {
    getClaudeDesktopStatus: async () => ({ installed: false }),
  },
}));
vi.mock("@/components/apps/useToolManagement", async (importOriginal) => {
  const original =
    await importOriginal<
      typeof import("@/components/apps/useToolManagement")
    >();
  const state = {
    toolVersionsCache: null,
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
        appDetectionSupported: true,
      });
    },
  );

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

  it("does not treat JoyCode's leftover config as an installed desktop app", async () => {
    api.getConfigStatus.mockImplementation(async (id: string) => ({
      exists: id === "joycode",
      path: "",
    }));
    api.isDesktopAppInstalled.mockResolvedValue(false);
    const client = createTestQueryClient();
    const view = renderHook(() => useAppDisplayOrder(), {
      wrapper: ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });
    await waitFor(() => {
      expect(view.result.current.hasInstalledGrouping).toBe(true);
    });
    expect(view.result.current.installedApps).not.toContain("joycode");
    expect(client.getQueryData(["config-status", "joycode"])).toEqual({
      connected: true,
      installed: false,
      appFound: false,
      official: null,
      appDetectionSupported: true,
    });
  });

  it("falls back to JoyCode's config when the platform cannot detect the app", async () => {
    api.getConfigStatus.mockResolvedValue({ exists: true, path: "" });
    api.isDesktopAppInstalled.mockResolvedValue(null);
    const client = createTestQueryClient();
    const view = renderHook(() => useAppDisplayOrder(), {
      wrapper: ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });
    await waitFor(() => {
      expect(view.result.current.hasInstalledGrouping).toBe(true);
    });
    expect(view.result.current.installedApps).toContain("joycode");
    expect(client.getQueryData(["config-status", "joycode"])).toEqual({
      connected: true,
      installed: true,
      appFound: false,
      official: null,
      appDetectionSupported: false,
    });
  });
});
