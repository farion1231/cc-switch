import { act, renderHook, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { APP_IDS } from "@/config/appSpecs";
import type { ToolVersion } from "@/components/apps/useToolManagement";
import { createTestQueryClient } from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({
  listToolInstallations: vi.fn(),
  getToolVersions: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => true }));
vi.mock("@/lib/api", () => ({
  settingsApi: {
    ...mocks,
    getConfigStatus: async () => ({ exists: false, path: "" }),
    isDesktopAppInstalled: async () => false,
    getAgyDesktopStatus: async () => ({ supported: false, installed: false }),
    getGrokBuildDesktopStatus: async () => ({
      supported: false,
      installed: false,
    }),
    getDshDesktopStatus: async () => ({ supported: false, installed: false }),
    getOpencodeDesktopStatus: async () => ({
      supported: false,
      installed: false,
    }),
  },
}));
vi.mock("@/lib/api/providers", () => ({
  providersApi: {
    getClaudeDesktopStatus: async () => ({
      supported: false,
      installed: false,
    }),
  },
}));

function version(name: string, installed = false): ToolVersion {
  return {
    name,
    version: installed ? "1.0.0" : null,
    latest_version: null,
    error: null,
    installed_but_broken: false,
    env_type: name === "codex" ? "wsl" : "macos",
    wsl_distro: name === "codex" ? "Ubuntu" : null,
    update_blocked_by_node: null,
  };
}

beforeEach(() => {
  localStorage.removeItem("cc-switch-cache:installed-apps");
  vi.resetModules();
  mocks.getToolVersions.mockReset();
  mocks.listToolInstallations
    .mockReset()
    .mockImplementation(async (tools: string[]) =>
      tools.map((tool) => ({ tool, installs: [], is_wsl: tool === "codex" })),
    );
});

describe("useAppDisplayOrder during asynchronous probes", () => {
  it.each([
    { cached: true, tool: "codex", app: "codex" },
    { cached: false, tool: "codex", app: "codex" },
    { cached: true, tool: "grok", app: "grokbuild" },
    { cached: false, tool: "grok", app: "grokbuild" },
  ] as const)(
    "preserves pending $tool status after an empty scan (cached: $cached)",
    async ({ cached, tool, app }) => {
      const { useAppDisplayOrder, writeInstalledAppsCache } = await import(
        "@/hooks/useAppDisplayOrder"
      );
      const { checkToolUpdatesInBackground, TOOL_NAMES } = await import(
        "@/components/apps/useToolManagement"
      );
      if (cached) {
        writeInstalledAppsCache(
          Object.fromEntries(APP_IDS.map((id) => [id, id === app])),
        );
      }
      const replies = new Map<string, (data: ToolVersion[]) => void>();
      mocks.getToolVersions.mockImplementation(
        (tools: string[]) =>
          new Promise<ToolVersion[]>((resolve) =>
            replies.set(tools[0], resolve),
          ),
      );
      const client = createTestQueryClient();
      const view = renderHook(
        () => useAppDisplayOrder({ appOrder: ["claude", app], language: "en" }),
        {
          wrapper: ({ children }) => (
            <QueryClientProvider client={client}>
              {children}
            </QueryClientProvider>
          ),
        },
      );
      await waitFor(() => {
        expect(client.getQueryData(["agy-desktop-status"])).toBeDefined();
        expect(client.getQueryData(["dsh-desktop-status"])).toBeDefined();
        expect(client.getQueryData(["opencode-desktop-status"])).toBeDefined();
      });
      const originalCache = localStorage.getItem(
        "cc-switch-cache:installed-apps",
      );
      let done!: Promise<void>;
      act(() => {
        done = checkToolUpdatesInBackground();
      });
      await act(async () => replies.get("claude")!([version("claude")]));
      const pendingOrder = view.result.current;
      const pendingCache = localStorage.getItem(
        "cc-switch-cache:installed-apps",
      );
      await act(async () => {
        for (const name of TOOL_NAMES) {
          if (name !== "claude") replies.get(name)!([version(name)]);
        }
        await done;
      });

      expect(pendingCache).toBe(originalCache);
      expect(pendingOrder.hasInstalledGrouping).toBe(cached);
      if (cached) expect(pendingOrder.installedApps).toEqual([app]);
      // A completed negative probe is authoritative, even when the old cache says installed.
      expect(view.result.current.hasInstalledGrouping).toBe(true);
      expect(view.result.current.notInstalledApps).toContain(app);
      expect(
        JSON.parse(localStorage.getItem("cc-switch-cache:installed-apps")!)[
          app
        ],
      ).toBe(false);
      expect(replies.has(tool)).toBe(true);
    },
  );

  it("preserves the last known installation on access errors and clears it only after a complete negative probe", async () => {
    const { useAppDisplayOrder, writeInstalledAppsCache } = await import(
      "@/hooks/useAppDisplayOrder"
    );
    const { checkToolUpdatesInBackground } = await import(
      "@/components/apps/useToolManagement"
    );
    writeInstalledAppsCache(
      Object.fromEntries(APP_IDS.map((app) => [app, app === "grokbuild"])),
    );
    let blocked = true;
    const error = "Failed to inspect .grok/bin/grok.exe: os error 448";
    mocks.listToolInstallations.mockImplementation(async (tools: string[]) =>
      tools.map((tool) => ({
        tool,
        installs: [],
        is_wsl: tool === "codex",
        error: blocked && tool === "grok" ? error : null,
      })),
    );
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      tools.map((tool) => ({
        ...version(tool),
        error: blocked && tool === "grok" ? error : null,
      })),
    );
    const client = createTestQueryClient();
    const view = renderHook(() => useAppDisplayOrder({ language: "en" }), {
      wrapper: ({ children }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });
    await act(async () => checkToolUpdatesInBackground());
    await waitFor(() =>
      expect(view.result.current.installedApps).toContain("grokbuild"),
    );
    expect(
      JSON.parse(localStorage.getItem("cc-switch-cache:installed-apps")!)
        .grokbuild,
    ).toBe(true);
    blocked = false;
    const clock = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 31_000);
    try {
      await act(async () => checkToolUpdatesInBackground());
      await waitFor(() =>
        expect(view.result.current.notInstalledApps).toContain("grokbuild"),
      );
      expect(
        JSON.parse(localStorage.getItem("cc-switch-cache:installed-apps")!)
          .grokbuild,
      ).toBe(false);
    } finally {
      clock.mockRestore();
    }
  });
});
