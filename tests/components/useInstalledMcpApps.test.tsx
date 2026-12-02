import type { ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AppIdWith } from "@/config/appSpecs";
import type { ToolInstallationOverview } from "@/lib/api/settings";
import { createTestQueryClient } from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({
  listToolInstallations: vi.fn(),
  getConfigStatus: vi.fn(),
  getAgyDesktopStatus: vi.fn(),
}));

vi.mock("@/lib/api", () => ({
  settingsApi: {
    listToolInstallations: mocks.listToolInstallations,
    getConfigStatus: mocks.getConfigStatus,
    getAgyDesktopStatus: mocks.getAgyDesktopStatus,
  },
}));

async function runHook(
  visibleAppIds: readonly AppIdWith<"mcp">[],
  enabled = true,
) {
  const { useInstalledMcpApps } = await import(
    "@/components/mcp/useInstalledMcpApps"
  );
  const client = createTestQueryClient();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  return renderHook(() => useInstalledMcpApps(visibleAppIds, enabled), {
    wrapper,
  });
}

describe("useInstalledMcpApps", () => {
  beforeEach(() => {
    vi.resetModules();
    mocks.listToolInstallations.mockReset().mockResolvedValue([]);
    mocks.getConfigStatus.mockReset().mockResolvedValue({
      exists: false,
      path: "",
    });
    mocks.getAgyDesktopStatus.mockReset().mockResolvedValue({
      supported: true,
      installed: false,
      version: null,
      installPath: null,
      dataDirExists: false,
    });
  });

  it("detects installed CLI apps including grok -> grokbuild mapping", async () => {
    const reports: ToolInstallationOverview[] = [
      {
        tool: "claude",
        installs: [
          { path: "/bin/claude", source: "npm", is_path_default: true },
        ],
      },
      {
        tool: "grok",
        installs: [{ path: "/bin/grok", source: "npm", is_path_default: true }],
      },
      {
        tool: "codex",
        installs: [],
      },
    ];
    mocks.listToolInstallations.mockResolvedValue(reports);

    const { result } = await runHook(["claude", "codex", "grokbuild"]);
    await waitFor(() => expect(result.current.isLoading).toBe(false));
    expect(result.current.installedAppIds).toEqual(["claude", "grokbuild"]);
  });

  it("includes agy via desktop fallback when agy CLI is not installed", async () => {
    mocks.listToolInstallations.mockResolvedValue([
      { tool: "agy", installs: [] },
    ]);
    mocks.getAgyDesktopStatus.mockResolvedValue({
      supported: true,
      installed: true,
      version: "1.0.0",
      installPath: "/Applications/Antigravity.app",
      dataDirExists: true,
    });

    const { result } = await runHook(["claude", "agy"]);
    await waitFor(() => expect(result.current.isLoading).toBe(false));
    expect(result.current.installedAppIds).toEqual(["agy"]);
  });

  it("checks workbuddy and zcode via getConfigStatus", async () => {
    mocks.listToolInstallations.mockResolvedValue([]);
    mocks.getConfigStatus.mockImplementation(async (app: string) => ({
      exists: app === "workbuddy",
      path: `/home/test/.${app}`,
    }));

    const { result } = await runHook(["workbuddy", "zcode"]);
    await waitFor(() => expect(result.current.isLoading).toBe(false));
    expect(result.current.installedAppIds).toEqual(["workbuddy"]);
  });

  it("returns installedAppIds as undefined when CLI detection fails", async () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      mocks.listToolInstallations.mockRejectedValue(new Error("probe failed"));

      const { result } = await runHook(["claude", "codex"]);
      await waitFor(() => expect(result.current.isLoading).toBe(false));
      expect(result.current.installedAppIds).toBeUndefined();
    } finally {
      errorSpy.mockRestore();
    }
  });
});
