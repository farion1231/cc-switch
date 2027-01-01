import { onTestFinished, vi, expect, it, describe, beforeEach } from "vitest";
import {
  act,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import type { DragEndEvent } from "@dnd-kit/core";
import { TOOL_APP_IDS } from "@/components/apps/useToolManagement";
import { APP_IDS } from "@/config/appSpecs";
import {
  mocks,
  mockToolInstallations,
  deferred,
  report,
  candidate,
  missing,
  outdated,
  card,
  isReady,
  rowApps,
  updateButton,
  mountApps,
  openInstallCommands,
  openUninstall,
  renderApps,
  updateAllButton,
} from "./appsPageTestHelpers";
import type { ToolVersions } from "./appsPageTestHelpers";
import userEvent from "@testing-library/user-event";

describe("AppsPage layout, grouping and diagnostics", () => {
  it.each([true, false])(
    "uses the shared cold-start order while probes are pending (cached: %s)",
    async (cached) => {
      mocks.settings = { appOrder: ["qoder", "claude", "codex"] };
      mocks.desktopStatus = {
        supported: true,
        installed: false,
        configured: false,
      };
      mocks.getConfigStatus.mockResolvedValue({ exists: false, path: "" });
      mocks.isDesktopAppInstalled.mockResolvedValue(false);
      const gate = deferred<void>();
      const [{ TOOL_NAMES }, { writeInstalledAppsCache }, { AppsPage }] =
        await Promise.all([
          import("@/components/apps/useToolManagement"),
          import("@/hooks/useAppDisplayOrder"),
          import("@/components/apps/AppsPage"),
        ]);
      for (const name of TOOL_NAMES) if (name !== "codex") missing.add(name);
      const getVersions = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) => {
        await gate.promise;
        return getVersions(tools);
      });
      mocks.listToolInstallations.mockImplementation(
        async (tools: string[]) => {
          await gate.promise;
          return tools.map((tool) => ({
            tool,
            is_wsl: false,
            installs:
              tool === "codex"
                ? [
                    {
                      path: "/bin/codex",
                      source: "system",
                      is_path_default: true,
                    },
                  ]
                : [],
          }));
        },
      );
      mocks.getToolInstallationReports.mockImplementation(
        async (tools: string[]) => {
          await gate.promise;
          return tools.map((tool) =>
            report(tool, {
              installs:
                tool === "codex"
                  ? [candidate(null, { path: "/bin/codex", source: "system" })]
                  : [],
            }),
          );
        },
      );
      if (cached)
        writeInstalledAppsCache(
          Object.fromEntries(APP_IDS.map((app) => [app, app === "codex"])),
        );
      const view = mountApps(AppsPage);
      await act(async () => {});
      const pendingIds = Array.from(
        view.container.querySelectorAll<HTMLElement>("[data-tool-row]"),
        (row) => row.dataset.toolRow,
      );
      const pendingInstalled = screen.queryByRole("region", {
        name: "appsPage.sectionInstalled",
      });
      const pendingInstalledIds = pendingInstalled
        ? Array.from(
            pendingInstalled.querySelectorAll<HTMLElement>("[data-tool-row]"),
            (row) => row.dataset.toolRow,
          )
        : null;
      await act(async () => gate.resolve());
      await waitFor(() =>
        expect(screen.getByText("appsPage.checkUpdates")).toHaveAttribute(
          "aria-hidden",
          "false",
        ),
      );

      if (cached) {
        expect(pendingIds.slice(0, 4)).toEqual([
          "codex",
          "qoder",
          "stepcode",
          "claude",
        ]);
        expect(pendingInstalledIds).toEqual(["codex"]);
      } else {
        expect(pendingIds.slice(0, 5)).toEqual([
          "qoder",
          "stepcode",
          "claude",
          "claude-desktop",
          "codex",
        ]);
        expect(pendingInstalledIds).toBeNull();
      }
      expect(rowApps("appsPage.sectionInstalled")).toEqual(["codex"]);
    },
  );

  it("waits for Codex loading even while the check-updates label is hidden in the DOM", async () => {
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    const codexReady = deferred<void>();
    mocks.getToolVersions.mockImplementation(async (tools: string[]) => {
      if (tools.includes("codex")) await codexReady.promise;
      return getVersions(tools);
    });
    // Finish the first dynamic import before starting a DOM wait. Under the full
    // suite, transforming AppsPage can take longer than findByText's timeout.
    await import("@/components/apps/AppsPage");
    const loading = renderApps();
    expect(await screen.findByText("appsPage.checkUpdates")).toHaveAttribute(
      "aria-hidden",
      "true",
    );
    expect(
      screen.queryByRole("button", { name: "appsPage.checkUpdates" }),
    ).toBeNull();
    expect(
      screen.getByRole("button", { name: "appsPage.checking" }),
    ).toBeDisabled();
    await act(async () => codexReady.resolve());
    await loading;
    expect(updateButton("Codex")).toBeEnabled();
  });
  it("offers uninstall for installed tools and keeps missing tools installable", async () => {
    missing.add("codex");
    await renderApps();
    expect(
      card("Claude Code").getByRole("button", {
        name: "Claude Code",
      }),
    ).toBeEnabled();
    expect(
      card("OpenCode").getByRole("button", {
        name: "OpenCode",
      }),
    ).toBeEnabled();
    expect(
      card("Codex").queryByRole("button", {
        name: "Codex",
      }),
    ).toBeNull();
    expect(
      card("Codex").getByRole("button", { name: "settings.toolInstall" }),
    ).toBeEnabled();
  });

  it("offers a first Step Code install without an anchored update command", async () => {
    // 弹窗按浏览器标识认平台，不固定的话在 Linux、Windows 上测不到 macOS 的渠道
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Macintosh");
    try {
      missing.add("step");
      const versions = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
        ((await versions(tools)) as ToolVersions).map((info) =>
          info.name === "step" ? { ...info, env_type: "macos" } : info,
        ),
      );
      mocks.getToolInstallationReports.mockImplementation(
        async (tools: string[]) =>
          tools.map((tool) =>
            report(
              tool,
              tool === "step"
                ? { unmanaged: true, command: "", anchored: false }
                : {},
            ),
          ),
      );
      await renderApps();
      fireEvent.click(
        card("Step Code").getByRole("button", { name: "settings.toolInstall" }),
      );
      expect(
        await screen.findByRole("button", {
          name: "settings.toolInstall curl",
        }),
      ).toBeEnabled();
    } finally {
      platform.mockRestore();
    }
  });

  it("groups apps into installed and not installed sections", async () => {
    missing.add("codex");
    await renderApps();
    const installed = within(
      screen.getByRole("region", { name: "appsPage.sectionInstalled" }),
    );
    const notInstalled = within(
      screen.getByRole("region", { name: "appsPage.sectionNotInstalled" }),
    );
    expect(installed.getByText("Claude Code")).toBeInTheDocument();
    expect(installed.getByText("Claude Desktop")).toBeInTheDocument();
    expect(installed.queryByText("Codex")).toBeNull();
    expect(notInstalled.getByText("Codex")).toBeInTheDocument();
    expect(notInstalled.queryByText("Claude Code")).toBeNull();
  });

  it("groups Claude Desktop by whether it is installed, not whether it is connected", async () => {
    mocks.desktopStatus = {
      supported: true,
      installed: true,
      configured: false,
    };
    await renderApps();
    expect(rowApps("appsPage.sectionInstalled")).toContain("claude-desktop");
    expect(
      card("Claude Desktop").getByText("appsPage.desktopNotConnected"),
    ).toBeInTheDocument();
  });

  it("shows the verified npm package version even when the CLI cannot run", async () => {
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await getVersions(tools)) as ToolVersions).map((info) =>
        info.name === "claude"
          ? {
              ...info,
              version: null,
              installed_but_broken: true,
              error: "Error: missing optional dependency",
            }
          : info,
      ),
    );
    mocks.getToolInstallationReports.mockImplementation(
      async (tools: string[]) =>
        tools.map((tool) =>
          report(
            tool,
            tool === "claude"
              ? {
                  package_version: "2.1.318",
                  installs: [
                    {
                      path: "/opt/homebrew/bin/claude",
                      version: null,
                      runnable: false,
                      error: "Error: missing optional dependency",
                      source: "npm",
                      is_path_default: true,
                    },
                  ],
                }
              : {},
          ),
        ),
    );
    await renderApps();
    expect(await card("Claude Code").findByText("2.1.318")).toBeInTheDocument();
    expect(card("Claude Code").getByText("npm")).toBeInTheDocument();
    expect(
      card("Claude Code").getByText("appsPage.notRunnable"),
    ).toBeInTheDocument();
  });

  it("shows the signed Claude Desktop bundle separately from Claude Code", async () => {
    missing.add("claude");
    mocks.getOfficialClaudeDesktopInstallation.mockResolvedValue({
      path: "/Applications/Claude.app",
      version: "1.2.3",
    });
    await renderApps();
    expect(
      await card("Claude Desktop").findByText("1.2.3"),
    ).toBeInTheDocument();
    expect(
      card("Claude Desktop").getByText("/Applications/Claude.app"),
    ).toBeInTheDocument();
    expect(
      card("Claude Desktop").queryByRole("button", {
        name: "settings.toolUpdate",
      }),
    ).toBeNull();
    expect(rowApps("appsPage.sectionNotInstalled")).toContain("claude");
  });

  it("detects the official WorkBuddy bundle before configuration exists", async () => {
    mocks.getConfigStatus.mockResolvedValueOnce({
      exists: false,
      path: "/home/me/.workbuddy",
    });
    mocks.getOfficialWorkbuddyInstallation.mockResolvedValue({
      path: "/Applications/WorkBuddy.app",
      version: "5.11.3",
    });
    await renderApps();
    expect(await card("WorkBuddy").findByText("5.11.3")).toBeInTheDocument();
    expect(
      card("WorkBuddy").queryByRole("button", { name: "settings.toolInstall" }),
    ).toBeNull();
    expect(
      card("WorkBuddy").queryByRole("button", { name: "settings.toolUpdate" }),
    ).toBeNull();
    expect(rowApps("appsPage.sectionInstalled")).toContain("workbuddy");
  });

  it("puts Claude Desktop under not installed when it is not on this machine", async () => {
    mocks.desktopStatus = {
      supported: true,
      installed: false,
      configured: false,
    };
    await renderApps();
    expect(rowApps("appsPage.sectionNotInstalled")).toEqual(["claude-desktop"]);
    expect(
      card("Claude Desktop").getByText("appsPage.notDetected"),
    ).toBeInTheDocument();
  });

  it.each([
    ["zcode", "ZCode"],
    ["workbuddy", "WorkBuddy"],
  ])(
    "groups %s as installed when the app is there but was never opened",
    async (app, name) => {
      mocks.getConfigStatus.mockImplementation(async (id?: string) => ({
        exists: id !== app,
        path: "",
      }));
      await renderApps();
      expect(rowApps("appsPage.sectionInstalled")).toContain(app);
      expect(
        card(name).getByText("appsPage.desktopNotConnected"),
      ).toBeInTheDocument();
    },
  );

  it.each([
    ["zcode", "ZCode"],
    ["workbuddy", "WorkBuddy"],
  ])(
    "puts %s under not installed only when neither the app nor its config is found",
    async (app, name) => {
      mocks.isDesktopAppInstalled.mockResolvedValue(false);
      mocks.getConfigStatus.mockImplementation(async (id?: string) => ({
        exists: id !== app,
        path: "",
      }));
      await renderApps();
      expect(rowApps("appsPage.sectionNotInstalled")).toEqual([app]);
      expect(card(name).getByText("appsPage.notDetected")).toBeInTheDocument();
    },
  );

  it.each([
    ["Macintosh", "https://claude.com/download"],
    ["Windows NT 10.0", "https://claude.com/download"],
    [
      "X11; Linux x86_64",
      "https://code.claude.com/docs/en/desktop-linux#install",
    ],
  ])(
    "opens Claude Desktop install options from its app row on %s",
    async (userAgent, downloadUrl) => {
      const platform = vi
        .spyOn(navigator, "userAgent", "get")
        .mockReturnValue(userAgent);
      try {
        mocks.desktopStatus = {
          supported: true,
          installed: false,
          configured: false,
        };
        await renderApps();
        expect(rowApps("appsPage.sectionNotInstalled")).toEqual([
          "claude-desktop",
        ]);
        fireEvent.click(
          card("Claude Desktop").getByRole("button", {
            name: "settings.toolInstall",
          }),
        );
        const dialog = within(screen.getByRole("dialog"));
        expect(
          dialog.getByRole("heading", { name: "Claude Desktop" }),
        ).toBeVisible();
        fireEvent.click(
          dialog.getByRole("button", { name: "appsPage.installOfficialSite" }),
        );
        expect(mocks.openExternal).toHaveBeenLastCalledWith(downloadUrl);
        expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
      } finally {
        platform.mockRestore();
      }
    },
    15000,
  );

  const alphabeticalOrder = [
    "agy",
    "claude",
    "claude-desktop",
    "codex",
    "dsh",
    "gemini",
    "copilot",
    "grokbuild",
    "hermes",
    "kimi",
    "mcode",
    "omp",
    "openclaw",
    "opencode",
    "pi",
    "qoder",
    "stepcode",
    "workbuddy",
    "codebuddy",
    "zcode",
  ];

  it("orders each installation section by APP_IDS by default", async () => {
    missing.add("opencode").add("codex");
    await renderApps();
    expect(rowApps("appsPage.sectionInstalled")).toEqual(
      APP_IDS.filter((app) => !missing.has(app)),
    );
    expect(rowApps("appsPage.sectionNotInstalled")).toEqual([
      "codex",
      "opencode",
    ]);
  });

  it("lets users apply alphabetical order via the header menu", async () => {
    mocks.settings = {
      appOrder: ["workbuddy", ...APP_IDS.filter((app) => app !== "workbuddy")],
    };
    const user = userEvent.setup();
    await renderApps();
    await user.click(
      screen.getByRole("button", { name: "appsPage.moreActions" }),
    );
    await user.click(
      await screen.findByRole("menuitem", { name: "appsPage.sortByName" }),
    );
    expect(mocks.autoSaveSettings).toHaveBeenCalledWith({
      appOrder: alphabeticalOrder,
    });
  });

  it("refreshes desktop installation status with the Apps page refresh", async () => {
    mocks.desktopStatus = {
      supported: true,
      installed: false,
      configured: false,
    };
    mocks.isDesktopAppInstalled.mockImplementation(
      async (app?: string) => app !== "workbuddy",
    );
    mocks.getConfigStatus.mockResolvedValueOnce({
      exists: false,
      path: "/home/me/.workbuddy",
    });
    await renderApps();
    expect(rowApps("appsPage.sectionNotInstalled")).toEqual([
      "claude-desktop",
      "workbuddy",
    ]);
    mocks.desktopStatus = {
      supported: true,
      installed: true,
      configured: false,
    };
    mocks.isDesktopAppInstalled.mockResolvedValue(true);
    fireEvent.click(
      screen.getByRole("button", { name: "appsPage.checkUpdates" }),
    );
    await waitFor(() => {
      expect(rowApps("appsPage.sectionInstalled")).toContain("claude-desktop");
      expect(rowApps("appsPage.sectionInstalled")).toContain("workbuddy");
    });
  });

  it("refreshes Claude Desktop after another page invalidates its shared status query", async () => {
    const { AppsPage } = await import("@/components/apps/AppsPage");
    const { QueryClientProvider } = await import("@tanstack/react-query");
    const { render } = await import("@testing-library/react");
    const { createTestQueryClient } = await import("../utils/testQueryClient");
    const { CLAUDE_DESKTOP_STATUS_QUERY_KEY } = await import(
      "@/lib/query/queries"
    );
    const client = createTestQueryClient();
    mocks.desktopStatus = {
      supported: true,
      installed: true,
      configured: false,
    };
    render(
      <QueryClientProvider client={client}>
        <AppsPage />
      </QueryClientProvider>,
    );
    await waitFor(() => {
      expect(
        card("Claude Desktop").getByText("appsPage.desktopNotConnected"),
      ).toBeInTheDocument();
    });

    mocks.desktopStatus = { ...mocks.desktopStatus, configured: true };
    await act(async () => {
      await client.invalidateQueries({
        queryKey: CLAUDE_DESKTOP_STATUS_QUERY_KEY,
      });
    });
    await waitFor(() => {
      expect(
        card("Claude Desktop").getByText("appsPage.desktopConnected"),
      ).toBeInTheDocument();
    });
  });

  it.each(["version", "installation scan"])(
    "shows a retry instead of installation when the %s cannot access a path",
    async (source) => {
      missing.add("grok");
      const error = "Failed to inspect .grok/bin/grok.exe: os error 448";
      const getVersions = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) => {
        const results = await getVersions(tools);
        return results.map((info: { name: string; error: string | null }) => ({
          ...info,
          error: source === "version" && info.name === "grok" ? error : null,
        }));
      });
      mocks.listToolInstallations.mockImplementation(async (tools: string[]) =>
        tools.map((tool) => ({
          tool,
          installs: [],
          error:
            source === "installation scan" && tool === "grok" ? error : null,
        })),
      );
      await renderApps();
      expect(
        card("Grok Build").getByText("appsPage.detectionFailed"),
      ).toBeInTheDocument();
      expect(card("Grok Build").getByText(error)).toBeInTheDocument();
      expect(
        card("Grok Build").getByRole("button", { name: "common.retry" }),
      ).toBeEnabled();
      expect(
        card("Grok Build").queryByRole("button", {
          name: "settings.toolInstall",
        }),
      ).toBeNull();
      expect(card("Grok Build").queryByText("common.notInstalled")).toBeNull();

      missing.delete("grok");
      mocks.getToolVersions.mockImplementation(getVersions);
      mocks.listToolInstallations.mockResolvedValue([
        { tool: "grok", installs: [], error: null },
      ]);
      fireEvent.click(
        card("Grok Build").getByRole("button", { name: "common.retry" }),
      );
      await waitFor(() => expect(isReady("Grok Build")).toBe(true));
      expect(card("Grok Build").queryByText(error)).toBeNull();
      expect(mocks.listToolInstallations).toHaveBeenLastCalledWith(["grok"]);
      expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    },
  );

  it("shows a retry for a cached version when no native path is accessible", async () => {
    outdated.clear();
    outdated.add("grok");
    const error = "Failed to inspect .grok/bin/grok.exe: os error 448";
    mocks.listToolInstallations.mockResolvedValue([
      { tool: "grok", installs: [], error },
    ]);
    await renderApps();
    const grok = card("Grok Build");
    expect(grok.getByText("1.0.0")).toBeInTheDocument();
    expect(grok.getByText(error)).toBeInTheDocument();
    expect(grok.getByRole("button", { name: "common.retry" })).toBeEnabled();
    expect(
      grok.queryByRole("button", { name: "settings.toolUpdate" }),
    ).toBeNull();
    expect(
      grok.queryByRole("button", { name: "appPage.moreActions" }),
    ).toBeNull();
    expect(
      screen.queryByRole("button", { name: /settings\.updateAllTools/ }),
    ).toBeNull();
  });

  it("keeps update and uninstall available for a working copy after a partial scan", async () => {
    outdated.add("grok");
    mocks.listToolInstallations.mockResolvedValue([
      {
        tool: "grok",
        installs: [{ path: "/bin/grok", source: "npm", is_path_default: true }],
        error: "Failed to inspect .grok/bin/grok.exe: os error 448",
      },
    ]);
    await renderApps();
    expect(
      card("Grok Build").queryByText("appsPage.detectionFailed"),
    ).toBeNull();
    expect(updateButton("Grok Build")).toBeEnabled();
    await openUninstall("Grok Build");
    await waitFor(() =>
      expect(mocks.prepareToolUninstall).toHaveBeenCalledWith(
        "grok",
        expect.anything(),
      ),
    );
  });

  it("orders rows by the saved app order within each section", async () => {
    missing.add("codex").add("hermes");
    mocks.settings = {
      appOrder: [
        "hermes",
        "gemini",
        "claude",
        "claude-desktop",
        "codex",
        ...APP_IDS.filter(
          (app) =>
            !["hermes", "gemini", "claude", "claude-desktop", "codex"].includes(
              app,
            ),
        ),
      ],
    };
    await renderApps();
    expect(rowApps("appsPage.sectionInstalled").slice(0, 4)).toEqual([
      "gemini",
      "claude",
      "claude-desktop",
      "grokbuild",
    ]);
    expect(rowApps("appsPage.sectionNotInstalled")).toEqual([
      "hermes",
      "codex",
    ]);
    // 只有已安装的能拖
    expect(
      within(
        screen.getByRole("region", { name: "appsPage.sectionInstalled" }),
      ).getAllByRole("button", { name: "appsPage.dragHandle" }),
    ).toHaveLength(APP_IDS.length - 2);
    expect(
      within(
        screen.getByRole("region", { name: "appsPage.sectionNotInstalled" }),
      ).queryByRole("button", { name: "appsPage.dragHandle" }),
    ).toBeNull();
  });

  it("saves the new order when a row is dropped onto another in its section", async () => {
    await renderApps();
    // jsdom 不做布局，算不出拖动落点：直接调各组 DndContext 收到的 onDragEnd
    const onDragEnd = mocks.dragEndHandlers.at(-1);
    expect(onDragEnd).toBeDefined();
    act(() => {
      onDragEnd?.({
        active: { id: "claude" },
        over: { id: "codex" },
      } as unknown as DragEndEvent);
    });
    const next = [
      "claude-desktop",
      "codex",
      "claude",
      ...APP_IDS.slice(APP_IDS.indexOf("codex") + 1),
    ];
    expect(mocks.updateSettings).toHaveBeenCalledWith({ appOrder: next });
    expect(mocks.autoSaveSettings).toHaveBeenCalledWith({ appOrder: next });
  });

  it("keeps the header steady while checking for updates", async () => {
    await renderApps();
    expect(updateAllButton()).toBeEnabled();
    const pending = deferred<void>();
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) => {
      await pending.promise;
      return getVersions(tools);
    });
    fireEvent.click(
      screen.getByRole("button", { name: "appsPage.checkUpdates" }),
    );
    // 检查期间各工具都在加载：「全部升级」保持显示（禁用），不先消失再出现
    expect(
      await screen.findByRole("button", { name: "appsPage.checking" }),
    ).toBeDisabled();
    expect(updateAllButton()).toBeDisabled();
    await act(async () => pending.resolve());
    expect(updateAllButton()).toBeEnabled();
    expect(
      screen.getByRole("button", { name: "appsPage.checkUpdates" }),
    ).toBeEnabled();
  });

  it("upgrades CodeBuddy on its own", async () => {
    outdated.add("codebuddy");
    const view = await renderApps();
    const names = Array.from(
      view.container.querySelectorAll("[data-tool-row]"),
      (row) => row.textContent ?? "",
    );
    const codebuddy = names.findIndex((name) =>
      name.includes("WorkBuddy Code"),
    );
    expect(names[codebuddy - 1]).toContain("WorkBuddy");
    expect(names[codebuddy + 1]).toContain("ZCode");
    expect(names[codebuddy + 2]).toContain("Qoder");
    expect(names[codebuddy + 3]).toContain("Step Code");
    expect(codebuddy + 3).toBe(names.length - 1);
    expect(card("WorkBuddy Code").getByText("1.0.0")).toBeInTheDocument();

    fireEvent.click(updateButton("WorkBuddy Code"));
    await waitFor(() => expect(isReady("WorkBuddy Code")).toBe(true));
    expect(mocks.probeToolInstallations).toHaveBeenCalledWith(["codebuddy"]);
    expect(
      mocks.runToolLifecycleAction.mock.calls.map(([tools]) => tools),
    ).toEqual([["codebuddy"]]);
  });

  it("offers to install CodeBuddy when it is missing", async () => {
    missing.add("codebuddy");
    await renderApps();
    expect(
      card("WorkBuddy Code").queryByRole("button", {
        name: "WorkBuddy Code",
      }),
    ).toBeNull();
    fireEvent.click(
      card("WorkBuddy Code").getByRole("button", {
        name: "settings.toolInstall",
      }),
    );
    const dialog = within(await screen.findByRole("dialog"));
    expect(
      dialog.getByText(/npm install -g @tencent-ai\/codebuddy-code/),
    ).toBeInTheDocument();
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
  });

  it("withholds the upgrade when the new version needs a newer Node and leaves it out of update all", async () => {
    const defaultVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      (await defaultVersions(tools)).map(
        (tool: { name: string; version: string | null }) => ({
          ...tool,
          update_blocked_by_node:
            tool.name === "claude" && tool.version === "1.0.0"
              ? { required: ">=24.16.0 <25 || >=26.1.0", current: "22.23.2" }
              : null,
        }),
      ),
    );
    await renderApps();
    await waitFor(() =>
      expect(
        card("Claude Code").getByText("appsPage.updateNeedsNode"),
      ).toBeInTheDocument(),
    );
    expect(
      card("Claude Code").queryByRole("button", {
        name: "settings.toolUpdate",
      }),
    ).toBeNull();
    fireEvent.click(updateAllButton());
    await waitFor(() => expect(isReady("Codex")).toBe(true));
    expect(isReady("Gemini CLI")).toBe(true);
    expect(
      mocks.runToolLifecycleAction.mock.calls.map(([tools]) => tools),
    ).toEqual([["codex"], ["gemini"]]);
  });
  it("shows diagnosed conflicts on the row, refreshes the install report and says so", async () => {
    vi.resetModules();
    const install = (path: string, isDefault: boolean) => ({
      path,
      version: "2.0.0",
      runnable: true,
      error: null,
      source: "npm",
      is_path_default: isDefault,
    });
    // 打开页面时只有一处安装；之后外部又装了一份，诊断才发现
    mocks.probeToolInstallations.mockImplementation(async (tools: string[]) =>
      tools.map((tool) =>
        tool === "claude"
          ? report(tool, {
              is_conflict: true,
              installs: [
                install("/usr/local/bin/claude", true),
                install("/opt/homebrew/bin/claude", false),
              ],
            })
          : report(tool),
      ),
    );
    await renderApps();
    expect(screen.queryByText("/opt/homebrew/bin/claude")).toBeNull();

    await userEvent.click(
      screen.getByRole("button", { name: "appsPage.moreActions" }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", { name: "settings.toolDiagnose" }),
    );

    // 冲突列表直接在行里展开，渠道入口也刷新出来，并有一条提示
    expect(
      await card("Claude Code").findByRole("region", {
        name: "appsPage.inspectInstallations",
      }),
    ).toBeInTheDocument();
    expect(
      card("Claude Code").getByText("/opt/homebrew/bin/claude"),
    ).toBeInTheDocument();
    expect(
      card("Claude Code").getByRole("button", {
        name: "appsPage.otherInstalls",
      }),
    ).toHaveAttribute("aria-expanded", "true");
    expect(mocks.warning).toHaveBeenCalledWith(
      "settings.toolDiagnoseConflicts",
      expect.anything(),
    );
    expect(mocks.info).not.toHaveBeenCalled();
  });

  it.each([true, false])(
    "names failed diagnostics and keeps other results (Claude conflict: %s)",
    async (conflict) => {
      mocks.probeToolInstallations.mockImplementation(
        async (tools: string[]) => {
          if (tools.includes("grok")) throw new Error("os error 448");
          return tools.map((tool) =>
            tool === "claude" && conflict
              ? report(tool, {
                  is_conflict: true,
                  installs: [
                    candidate(null, {
                      path: "/bin/claude",
                      is_path_default: true,
                    }),
                    candidate(null, {
                      path: "/other/claude",
                      is_path_default: false,
                    }),
                  ],
                })
              : report(tool),
          );
        },
      );
      await renderApps();
      await userEvent.click(
        screen.getByRole("button", { name: "appsPage.moreActions" }),
      );
      await userEvent.click(
        await screen.findByRole("menuitem", { name: "settings.toolDiagnose" }),
      );
      await waitFor(() =>
        expect(mocks.warning).toHaveBeenCalledWith(
          "settings.toolDiagnoseFailed",
          {
            description: "Grok Build",
            closeButton: true,
          },
        ),
      );
      expect(mocks.info).not.toHaveBeenCalled();
      if (conflict) {
        expect(
          await card("Claude Code").findByText("/other/claude"),
        ).toBeInTheDocument();
        expect(mocks.warning).toHaveBeenCalledWith(
          "settings.toolDiagnoseConflicts",
          expect.anything(),
        );
      } else {
        expect(mocks.warning).toHaveBeenCalledTimes(1);
      }
    },
  );

  it.each([
    ["claude", "Claude Code", "system", "common.unknown"],
    ["opencode", "OpenCode", "system", "common.unknown"],
    ["opencode", "OpenCode", "npm", "npm"],
    ["opencode", "OpenCode", "curl", "curl"],
  ] as const)(
    "shows the %s channel in CLI details (%s, %s)",
    async (tool, name, source, label) => {
      const path = `/custom/${tool}`;
      mockToolInstallations(tool, [candidate(null, { path, source })]);
      await renderApps();
      const row = card(name);
      expect(await row.findByText(path)).toBeVisible();
      expect(row.queryByText("common.unknown")).toBeNull();
      fireEvent.click(row.getByRole("button", { name }));
      const copy = within(await row.findByRole("listitem"));
      expect(copy.getByText("CLI")).toBeVisible();
      expect(copy.getByText(label)).not.toHaveClass("sr-only");
    },
  );
  it("reuses an in-flight background tool check without duplicate probes and renders completed cards immediately", async () => {
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    const codexReady = deferred<void>();
    mocks.getToolVersions.mockImplementation(async (tools: string[]) => {
      if (tools.includes("codex")) await codexReady.promise;
      return getVersions(tools);
    });
    // 安装清单与版本结果一致（都装在 PATH 默认处），版本先到的卡片不会换组重挂
    mocks.listToolInstallations.mockImplementation(async (tools: string[]) =>
      tools.map((tool) => ({
        tool,
        installs: [
          {
            path: `/usr/local/bin/${tool}`,
            source: "system",
            is_path_default: true,
          },
        ],
        is_wsl: false,
      })),
    );
    const [{ TOOL_NAMES, checkToolUpdatesInBackground }, { AppsPage }] =
      await Promise.all([
        import("@/components/apps/useToolManagement"),
        import("@/components/apps/AppsPage"),
      ]);

    const bgFirst = checkToolUpdatesInBackground();
    const bgSecond = checkToolUpdatesInBackground();
    expect(bgSecond).toBe(bgFirst);

    const view = mountApps(AppsPage);
    // 非阻塞工具各自返回后立刻渲染，不被慢工具（codex）拖住整页。
    // 安装清单到达后各行分组、重新挂载，所以每次重新查卡片
    await waitFor(() =>
      expect(card("Claude Code").getByText("1.0.0")).toBeInTheDocument(),
    );
    expect(card("Codex").getByRole("status")).toBeInTheDocument();
    expect(
      within(view.container).getByText("appsPage.checking"),
    ).toHaveAttribute("aria-hidden", "false");
    expect(mocks.getToolVersions).toHaveBeenCalledTimes(TOOL_NAMES.length);

    await act(async () => {
      codexReady.resolve();
      await bgFirst;
    });

    await waitFor(() =>
      expect(
        within(view.container).getByText("appsPage.checkUpdates"),
      ).toHaveAttribute("aria-hidden", "false"),
    );
    expect(card("Codex").getByText("1.0.0")).toBeInTheDocument();
    expect(mocks.getToolVersions).toHaveBeenCalledTimes(TOOL_NAMES.length);
  });

  it("falls back to a fresh page probe when the in-flight background check fails", async () => {
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    const bgGate = deferred<void>();
    let failBackground = true;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) => {
      if (failBackground) {
        await bgGate.promise;
        throw new Error("background ipc failed");
      }
      return getVersions(tools);
    });
    const [{ TOOL_NAMES, checkToolUpdatesInBackground }, { AppsPage }] =
      await Promise.all([
        import("@/components/apps/useToolManagement"),
        import("@/components/apps/AppsPage"),
      ]);

    const bg = checkToolUpdatesInBackground();
    const view = mountApps(AppsPage);
    expect(mocks.getToolVersions).toHaveBeenCalledTimes(TOOL_NAMES.length);

    await act(async () => {
      failBackground = false;
      bgGate.resolve();
      await bg;
    });

    await waitFor(() =>
      expect(
        within(view.container).getByText("appsPage.checkUpdates"),
      ).toHaveAttribute("aria-hidden", "false"),
    );
    expect(await card("Claude Code").findByText("1.0.0")).toBeInTheDocument();
    expect(mocks.getToolVersions).toHaveBeenCalledTimes(TOOL_NAMES.length * 2);
  });

  it("deduplicates concurrent StrictMode mounts without doubling tool probes", async () => {
    const React = await import("react");
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    const gate = deferred<void>();
    mocks.getToolVersions.mockImplementation(async (tools: string[]) => {
      await gate.promise;
      return getVersions(tools);
    });
    const [{ TOOL_NAMES }, { AppsPage }] = await Promise.all([
      import("@/components/apps/useToolManagement"),
      import("@/components/apps/AppsPage"),
    ]);

    const { render } = await import("@testing-library/react");
    const { QueryClientProvider } = await import("@tanstack/react-query");
    const { createTestQueryClient } = await import("../utils/testQueryClient");
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <React.StrictMode>
          <AppsPage />
        </React.StrictMode>
      </QueryClientProvider>,
    );

    expect(mocks.getToolVersions).toHaveBeenCalledTimes(TOOL_NAMES.length);

    await act(async () => {
      gate.resolve();
    });

    expect(await card("Claude Code").findByText("1.0.0")).toBeInTheDocument();
    expect(mocks.getToolVersions).toHaveBeenCalledTimes(TOOL_NAMES.length);
  });

  it("does not group empty local scans as absent while version probes are pending", async () => {
    const pending = deferred<void>();
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) => {
      await pending.promise;
      return getVersions(tools);
    });
    mocks.listToolInstallations.mockImplementation(async (tools: string[]) =>
      tools.map((tool) =>
        tool === "claude"
          ? {
              tool,
              installs: [
                {
                  path: "/usr/local/bin/claude",
                  source: "system",
                  is_path_default: true,
                },
              ],
              is_wsl: false,
            }
          : { tool, installs: [], is_wsl: false },
      ),
    );
    mocks.getToolInstallationReports.mockResolvedValueOnce([]);
    const { AppsPage } = await import("@/components/apps/AppsPage");
    mountApps(AppsPage);
    // A readable path is positive evidence, but an empty scan must not turn a
    // pending version result into a cached negative status (#8362).
    await waitFor(() => {
      expect(
        card("Claude Code").getByText("/usr/local/bin/claude"),
      ).toBeInTheDocument();
    });
    expect(
      screen.queryByRole("region", { name: "appsPage.sectionNotInstalled" }),
    ).toBeNull();
    expect(
      JSON.parse(localStorage.getItem("cc-switch-cache:installed-apps") ?? "{}")
        .codex,
    ).not.toBe(false);
    expect(card("Codex").queryByText("common.notInstalled")).toBeNull();
    await act(async () => {
      pending.resolve();
    });
    // 版本探到后按结果修正：codex 1.0.0 归回已安装并可升级
    await waitFor(() => expect(updateButton("Codex")).toBeEnabled());
    expect(rowApps("appsPage.sectionInstalled")).toContain("codex");
  });

  it("waits for the version probe before grouping a tool that runs in WSL", async () => {
    const pending = deferred<void>();
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) => {
      await pending.promise;
      return getVersions(tools);
    });
    mocks.listToolInstallations.mockImplementation(async (tools: string[]) =>
      tools.map((tool) => ({ tool, installs: [], is_wsl: tool === "gemini" })),
    );
    const { AppsPage } = await import("@/components/apps/AppsPage");
    mountApps(AppsPage);
    // 本机清单说明不了 WSL 里装没装：不把 gemini 归进「未安装」，但 shell 选择先出来
    await waitFor(() =>
      expect(
        card("Gemini CLI").getByText("appsPage.wslFlag"),
      ).toBeInTheDocument(),
    );
    expect(
      screen.queryByRole("region", { name: "appsPage.sectionNotInstalled" }),
    ).toBeNull();
    await act(async () => {
      pending.resolve();
    });
    await waitFor(() =>
      expect(rowApps("appsPage.sectionInstalled")).toContain("gemini"),
    );
    const gemini = card("Gemini CLI");
    fireEvent.click(gemini.getByRole("button", { name: "Gemini CLI" }));
    expect(
      gemini.getByRole("button", { name: "settings.toolUninstall" }),
    ).toBeEnabled();
  });

  it("allows installing a missing WSL tool despite a Windows scan error", async () => {
    missing.add("gemini");
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) => {
      const results = await getVersions(tools);
      return results.map((info: { name: string }) =>
        info.name === "gemini" ? { ...info, env_type: "wsl" } : info,
      );
    });
    mocks.listToolInstallations.mockImplementation(async (tools: string[]) =>
      tools.map((tool) => ({
        tool,
        installs: [],
        is_wsl: tool === "gemini",
        error: tool === "gemini" ? "Windows path access denied: 448" : null,
      })),
    );
    await renderApps();
    expect(
      card("Gemini CLI").getByRole("button", { name: "settings.toolInstall" }),
    ).toBeEnabled();
    expect(
      card("Gemini CLI").getByText("common.notInstalled"),
    ).toBeInTheDocument();
    expect(
      card("Gemini CLI").queryByText("appsPage.detectionFailed"),
    ).toBeNull();
    expect(rowApps("appsPage.sectionNotInstalled")).toContain("gemini");
  });

  it("shares one install listing between quick remounts", async () => {
    const gate = deferred<void>();
    const list = mocks.listToolInstallations.getMockImplementation()!;
    mocks.listToolInstallations.mockImplementation(async (tools: string[]) => {
      await gate.promise;
      return list(tools);
    });
    const { AppsPage } = await import("@/components/apps/AppsPage");
    const first = mountApps(AppsPage);
    first.unmount();
    mountApps(AppsPage);
    await act(async () => {
      gate.resolve();
    });
    expect(mocks.listToolInstallations).toHaveBeenCalledTimes(1);
  });
});
describe("AppsPage visibility column", () => {
  const chooser = (app: string) =>
    card(app).getByRole("combobox", { name: /appsPage\.appState/ });

  const choose = (app: string, state: "Enabled" | "Hidden" | "Disabled") => {
    fireEvent.keyDown(chooser(app), { key: "Enter" });
    fireEvent.keyDown(
      screen.getByRole("option", { name: `appsPage.state${state}` }),
      {
        key: "Enter",
      },
    );
  };

  it("keeps a download entry when WorkBuddy config exists without an installed client", async () => {
    vi.resetModules();
    mocks.isDesktopAppInstalled.mockImplementation(
      async (app?: string) => app !== "workbuddy",
    );
    await renderApps();
    const row = screen
      .getByText("WorkBuddy", { selector: "span" })
      .closest("[data-tool-row]") as HTMLElement;
    expect(row).not.toBeNull();
    expect(chooser("WorkBuddy")).toHaveTextContent("appsPage.stateEnabled");
    expect(
      await within(row).findByText("appsPage.desktopConnected"),
    ).toBeInTheDocument();
    expect(mocks.getConfigStatus).toHaveBeenCalledWith("workbuddy", "cn");
    expect(
      within(row).getByRole("button", { name: "settings.toolInstall" }),
    ).toBeEnabled();
    // 除了「已安装」组的拖动把手，行内按钮是说明问号、安装按钮和版本切换两个选项
    expect(
      within(row)
        .getAllByRole("button")
        .filter(
          (button) =>
            button.getAttribute("aria-label") !== "appsPage.dragHandle",
        ),
    ).toEqual([
      within(row).getByRole("button", { name: "WorkBuddy" }),
      within(row).getByRole("button", { name: "settings.toolInstall" }),
      within(row).getByRole("button", { name: "workbuddy.globalEdition" }),
      within(row).getByRole("button", { name: "workbuddy.chinaEdition" }),
    ]);
  });

  it("disables CodeBuddy through the backend, not by saving the whole settings", async () => {
    vi.resetModules();
    mocks.updateSettings.mockReset();
    mocks.autoSaveSettings.mockReset().mockResolvedValue(null);
    mocks.setAppManaged.mockClear();
    mocks.success.mockClear();
    await renderApps();
    expect(chooser("WorkBuddy Code")).toHaveTextContent(
      "appsPage.stateEnabled",
    );
    choose("WorkBuddy Code", "Disabled");
    // 名单归后端管：停用前要先退出路由，整份保存带的名单会被忽略
    expect(mocks.setAppManaged).toHaveBeenCalledWith("codebuddy", false);
    expect(mocks.autoSaveSettings).not.toHaveBeenCalled();
    const optimistic = mocks.updateSettings.mock.calls[0][0].managedApps;
    expect(optimistic).not.toContain("codebuddy");
    expect(optimistic).toContain("kimi");
    await waitFor(() =>
      expect(mocks.success).toHaveBeenCalledWith(
        "appsPage.appDisabled",
        expect.objectContaining({ description: "appsPage.appDisabledDesc" }),
      ),
    );
  });

  it("says so when disabling took the app out of route mode first", async () => {
    vi.resetModules();
    mocks.success.mockClear();
    mocks.setAppManaged.mockResolvedValueOnce({
      changed: true,
      exitedRouteMode: true,
    });
    await renderApps();
    choose("Codex", "Disabled");
    await waitFor(() =>
      expect(mocks.success).toHaveBeenCalledWith(
        "appsPage.appDisabled",
        expect.objectContaining({
          description: "appsPage.appDisabledRouteDesc",
        }),
      ),
    );
  });

  it("restores the managed setting and reports the reason when the backend refuses", async () => {
    vi.resetModules();
    mocks.updateSettings.mockReset();
    mocks.error.mockClear();
    mocks.setAppManaged.mockRejectedValueOnce(new Error("refused"));
    await renderApps();
    choose("WorkBuddy Code", "Disabled");
    await waitFor(() => expect(mocks.error).toHaveBeenCalled());
    expect(mocks.updateSettings).toHaveBeenLastCalledWith({
      managedApps: undefined,
    });
  });

  it.each([
    { target: "Enabled", initiallyVisible: false, visible: true },
    { target: "Hidden", initiallyVisible: true, visible: false },
  ] as const)(
    "persists visibility before re-enabling as $target",
    async ({ target, initiallyVisible, visible }) => {
      vi.resetModules();
      mocks.setAppManaged.mockClear();
      mocks.success.mockClear();
      const save = deferred<null>();
      mocks.autoSaveSettings.mockReset().mockReturnValueOnce(save.promise);
      mocks.settings = {
        managedApps: ["claude", "codex"],
        visibleApps: { codebuddy: initiallyVisible },
      };
      const { QueryClient } = await import("@tanstack/react-query");
      const invalidate = vi.spyOn(QueryClient.prototype, "invalidateQueries");
      try {
        await renderApps();
        expect(chooser("WorkBuddy Code")).toHaveTextContent(
          "appsPage.stateDisabled",
        );
        choose("WorkBuddy Code", target);
        expect(mocks.autoSaveSettings).toHaveBeenCalledWith({
          visibleApps: expect.objectContaining({ codebuddy: visible }),
        });
        expect(mocks.setAppManaged).not.toHaveBeenCalled();
        expect(chooser("Codex")).toBeDisabled();
        save.resolve(null);
        await waitFor(() =>
          expect(mocks.success).toHaveBeenCalledWith("appsPage.appEnabled"),
        );
        expect(mocks.setAppManaged).toHaveBeenCalledWith("codebuddy", true);
        expect(invalidate).toHaveBeenCalledWith({ queryKey: ["sessions"] });
      } finally {
        invalidate.mockRestore();
        mocks.settings = {};
      }
    },
  );

  it.each([
    { target: "Enabled", initiallyVisible: false, initialLabel: "Hidden" },
    { target: "Hidden", initiallyVisible: true, initialLabel: "Enabled" },
  ] as const)(
    "changes visibility to $target without changing management",
    async ({ target, initiallyVisible, initialLabel }) => {
      vi.resetModules();
      mocks.setAppManaged.mockClear();
      mocks.autoSaveSettings.mockReset().mockResolvedValue(null);
      mocks.settings = { visibleApps: { codebuddy: initiallyVisible } };
      try {
        await renderApps();
        expect(chooser("WorkBuddy Code")).toHaveTextContent(
          `appsPage.state${initialLabel}`,
        );
        choose("WorkBuddy Code", target);
        expect(mocks.autoSaveSettings).toHaveBeenCalledWith({
          visibleApps: expect.objectContaining({
            codebuddy: !initiallyVisible,
            kimi: true,
          }),
        });
        await waitFor(() => expect(chooser("WorkBuddy Code")).toBeEnabled());
        expect(mocks.setAppManaged).not.toHaveBeenCalled();
      } finally {
        mocks.settings = {};
      }
    },
  );

  it("does not enable a disabled app if saving its new visibility fails", async () => {
    vi.resetModules();
    mocks.setAppManaged.mockClear();
    mocks.autoSaveSettings
      .mockReset()
      .mockRejectedValueOnce(new Error("refused"));
    mocks.updateSettings.mockClear();
    mocks.settings = {
      managedApps: ["claude"],
      visibleApps: { codebuddy: false },
    };
    try {
      await renderApps();
      choose("WorkBuddy Code", "Enabled");
      await waitFor(() => expect(chooser("WorkBuddy Code")).toBeEnabled());
      expect(mocks.setAppManaged).not.toHaveBeenCalled();
      expect(mocks.updateSettings).toHaveBeenLastCalledWith({
        visibleApps: { codebuddy: false },
      });
    } finally {
      mocks.settings = {};
    }
  });

  it("will neither hide nor disable the last visible app", async () => {
    vi.resetModules();
    mocks.updateSettings.mockClear();
    mocks.setAppManaged.mockClear();
    mocks.autoSaveSettings.mockClear();
    mocks.settings = {
      managedApps: ["codebuddy", "codex"],
      visibleApps: { codex: false },
    };
    try {
      await renderApps();
      const trigger = chooser("WorkBuddy Code");
      expect(trigger).toHaveTextContent("appsPage.stateEnabled");
      fireEvent.keyDown(trigger, { key: "Enter" });
      for (const label of ["Hidden", "Disabled"]) {
        const option = screen.getByRole("option", {
          name: `appsPage.state${label}`,
        });
        expect(option).toHaveAttribute("aria-disabled", "true");
        fireEvent.keyDown(option, { key: "Enter" });
      }
      expect(mocks.updateSettings).not.toHaveBeenCalled();
      expect(mocks.autoSaveSettings).not.toHaveBeenCalled();
      expect(mocks.setAppManaged).not.toHaveBeenCalled();
    } finally {
      mocks.settings = {};
    }
  });

  describe("Gemini bundled agy", () => {
    const geminiCli = candidate(null, {
      path: "/Applications/Gemini.app/Contents/Helpers/agy",
      gemini_bundled: true,
      version: "1.5.31",
      source: "desktop",
      is_path_default: false,
    });
    const geminiAlias = {
      ...geminiCli,
      path: "/usr/local/bin/agy",
      real_path: "/Volumes/Test/Gemini 2.app/Contents/Helpers/agy",
      is_path_default: true,
    };
    const failedAlias = { ...geminiAlias, version: null, runnable: false };
    beforeEach(() => {
      mocks.getAgyDesktopStatus.mockImplementation(async () => ({
        ...mocks.agyDesktopStatus,
        geminiCli,
      }));
    });

    it("keeps the CLI row while checking for a standalone agy", async () => {
      missing.add("agy");
      const gate = deferred<void>();
      const getVersions = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) => {
        if (tools.includes("agy")) await gate.promise;
        return getVersions(tools);
      });
      const { AppsPage } = await import("@/components/apps/AppsPage");
      mountApps(AppsPage);
      await waitFor(() =>
        expect(rowApps("appsPage.sectionInstalled")).toContain("agy"),
      );
      const row = card("Antigravity");
      fireEvent.click(row.getByRole("button", { name: "Antigravity" }));
      const loading = row.getByRole("status", { name: "common.loading" });
      expect(loading.parentElement?.parentElement).toHaveTextContent("CLI");
      expect(row.queryByText("settings.toolInstall")).toBeNull();
      await act(async () => gate.resolve());
      expect(await row.findByText("settings.toolInstall")).toBeVisible();
    });

    it.each([false, true])(
      "keeps the helper separate from Desktop (installed: %s)",
      async (desktop) => {
        missing.add("agy");
        if (desktop) {
          Object.assign(mocks.agyDesktopStatus, {
            installed: true,
            version: "2.42.0",
          });
          mockToolInstallations("agy", [
            {
              ...failedAlias,
              real_path: geminiCli.path,
              is_path_default: false,
            },
          ]);
        }
        await renderApps();
        const row = card("Antigravity");
        expect(rowApps("appsPage.sectionInstalled")).toContain("agy");
        expect(row.getByText(desktop ? "2.42.0" : "1.5.31")).toBeVisible();
        expect(row.getByText("CLI")).toBeVisible();
        expect(Boolean(row.queryByText("Desktop"))).toBe(desktop);
        const user = userEvent.setup();
        await user.click(row.getByRole("button", { name: "Antigravity" }));
        expect(row.getByText("Gemini Desktop").closest("li")).toHaveTextContent(
          "1.5.31",
        );
        if (desktop)
          expect(
            row.getByText("settings.toolConflictNotRunnable"),
          ).toBeVisible();
        expect(row.getByText("Gemini Desktop").closest("li")).toHaveTextContent(
          "appsPage.desktopSelfUpdates",
        );
        const help = row.getByRole("button", {
          name: "Gemini Desktop",
        });
        expect(help).toHaveAccessibleDescription("appsPage.geminiDesktopHint");
        await user.click(help);
        expect(await screen.findByRole("tooltip")).toHaveTextContent(
          "appsPage.geminiDesktopHint",
        );
        await user.keyboard("{Escape}");
        expect(row.queryByText("appsPage.bundledCliVersion")).toBeNull();
        expect(row.queryByText("/usr/local/bin/agy")).toBeNull();
        expect(
          row.getByText("common.notInstalled").parentElement,
        ).toHaveTextContent("CLI");
        expect(row.getByText("settings.toolInstall")).toBeVisible();
        expect(row.queryByText("settings.toolUninstall")).toBeNull();
        const dialog = await openInstallCommands(user);
        await user.click(dialog.getByRole("button", { name: "Antigravity" }));
        expect(dialog.getByText("Gemini Desktop")).toBeVisible();
        expect(Boolean(dialog.queryByText("Desktop"))).toBe(desktop);
      },
    );

    it("does not assign an alias from another Gemini bundle to Antigravity Desktop", async () => {
      mocks.agyDesktopStatus.installed = true;
      mocks.getToolVersions.mockResolvedValue([
        {
          name: "agy",
          env_type: "macos",
          version: "1.5.32",
          desktop_managed: true,
        },
      ]);
      mockToolInstallations("agy", [
        {
          ...geminiAlias,
          version: "1.5.32",
        },
      ]);
      await renderApps();
      const row = card("Antigravity");
      await userEvent.click(row.getByRole("button", { name: "Antigravity" }));
      expect(row.getAllByText("Gemini Desktop")).toHaveLength(2);
      expect(row.getByText("1.5.31").closest("li")).toHaveTextContent(
        geminiCli.path,
      );
      expect(row.getByText("1.5.32").closest("li")).toHaveTextContent(
        geminiAlias.real_path,
      );
    });

    it.each([false, true, undefined])(
      "offers a working installer for a PATH-only Gemini helper (curl occupied: %s)",
      async (occupied) => {
        const platform = vi
          .spyOn(navigator, "userAgent", "get")
          .mockReturnValue("Macintosh");
        onTestFinished(() => {
          platform.mockRestore();
        });
        mocks.getToolVersions.mockResolvedValue([
          { name: "agy", version: "2.0.0", env_type: "macos" },
        ]);
        if (occupied === undefined)
          mocks.getAgyDesktopStatus.mockReturnValue(new Promise(() => {}));
        else
          mocks.getAgyDesktopStatus.mockResolvedValue({
            ...mocks.agyDesktopStatus,
            geminiAtCurlTarget: occupied,
          });
        const alias = occupied
          ? { ...failedAlias, path: "/Users/test/.local/bin/agy" }
          : failedAlias;
        mocks.getToolInstallationReports.mockResolvedValue([
          report("agy", { installs: [alias], unmanaged: true }),
        ]);
        await renderApps();
        const row = card("Antigravity");
        expect(row.getByTitle(alias.real_path)).toBeVisible();
        expect(row.getByText("common.unknown")).toBeVisible();
        const user = userEvent.setup();
        await user.click(row.getByRole("button", { name: "Antigravity" }));
        expect(
          row.getByText("Gemini Desktop").closest("li"),
        ).not.toHaveTextContent("2.0.0");
        const dialog = await openInstallCommands(user);
        await user.click(dialog.getByRole("button", { name: "Antigravity" }));
        expect(dialog.getByText("Gemini Desktop")).toBeVisible();
        expect(
          dialog.queryByRole("button", {
            name: "settings.toolInstall curl",
          }) !== null,
        ).toBe(occupied === false);
        expect(
          dialog.getByRole("button", { name: "settings.toolInstall Homebrew" }),
        ).toBeVisible();
      },
    );

    it.each([
      { broken: true, version: "1.0.0" },
      { broken: false, version: "1.0.0" },
      { broken: false, version: null },
    ])(
      "uses the selected agy version $version when Gemini is first on PATH (broken: $broken)",
      async ({ broken, version }) => {
        const path = "/opt/homebrew/bin/agy";
        const cli = candidate(null, {
          path,
          version,
          source: "homebrew",
          is_path_default: false,
        });
        mocks.getToolVersions.mockResolvedValue([
          {
            name: "agy",
            version: broken ? null : "1.5.31",
            installed_but_broken: broken,
            error: broken ? "Helper failed" : null,
            desktop_managed: true,
            env_type: "macos",
          },
        ]);
        mockToolInstallations("agy", [
          {
            ...geminiCli,
            is_path_default: true,
            runnable: !broken,
            version: broken ? null : geminiCli.version,
          },
          cli,
        ]);
        mocks.getPreferredToolInstallation.mockResolvedValue({
          supported: true,
          selected_path: path,
          selection: "auto",
          disabled_paths: [],
        });
        mocks.getToolInstallationUpdates.mockResolvedValue([
          {
            installation: cli,
            latest_version: "2.0.0",
            plan: {
              tool: "agy",
              path,
              real_path: path,
              source: "homebrew",
              command: "brew upgrade --cask antigravity-cli",
            },
          },
        ]);
        await renderApps();
        if (!version) {
          const row = card("Antigravity");
          expect(await row.findByTitle(path)).toBeVisible();
          expect(row.getByText("appsPage.detectedInstalled")).toBeVisible();
          return;
        }
        expect(
          await card("Antigravity").findByRole("button", {
            name: "settings.toolUpdate",
          }),
        ).toBeEnabled();
      },
    );

    it("does not borrow a standalone version for an ambiguous Gemini alias", async () => {
      mocks.getToolVersions.mockResolvedValue([
        { name: "agy", version: "1.6.7", env_type: "macos" },
      ]);
      const installs = [
        failedAlias,
        candidate(null, {
          path: "/opt/homebrew/bin/agy",
          version: "1.6.7",
          is_path_default: false,
        }),
        candidate(null, {
          path: "/Users/test/.local/bin/agy",
          is_path_default: false,
        }),
      ];
      mockToolInstallations("agy", installs);
      const probe = deferred<void>();
      mocks.getToolInstallationUpdates.mockImplementation(async () => {
        await probe.promise;
        return installs.map((copy) => ({
          installation:
            copy.path === failedAlias.path
              ? { ...copy, runnable: true, version: "1.5.32" }
              : copy,
        }));
      });
      mocks.getPreferredToolInstallation.mockResolvedValue({
        supported: true,
        selection: "ambiguous",
        disabled_paths: [],
      });
      await renderApps();
      const row = card("Antigravity");
      expect(await row.findByTitle(failedAlias.path)).toBeVisible();
      expect(row.queryByText("1.6.7")).toBeNull();
      expect(row.getByText("common.unknown")).toBeVisible();
      probe.resolve();
      expect(await row.findByText("1.5.32")).toBeVisible();
    });

    it("keeps the selected Antigravity helper when Desktop is undetected", async () => {
      const path = "/Users/test/.gemini/bin/agy";
      mockToolInstallations("agy", [
        candidate(null, { path, version: "1.6.0", source: "desktop" }),
        geminiCli,
      ]);
      mocks.getPreferredToolInstallation.mockResolvedValue({
        supported: true,
        selected_path: path,
        selection: "automatic",
        disabled_paths: [],
      });
      await renderApps();
      const row = card("Antigravity");
      expect(await row.findByTitle(path)).toBeVisible();
      expect(row.getByText("1.6.0")).toBeVisible();
    });

    it("keeps retry when neither installation report is available", async () => {
      missing.add("agy");
      mocks.listToolInstallations.mockRejectedValue(new Error("offline"));
      mocks.getToolInstallationReports.mockRejectedValue(new Error("offline"));
      mocks.probeToolInstallations.mockRejectedValue(new Error("offline"));
      await renderApps();
      const row = card("Antigravity");
      await userEvent.click(row.getByRole("button", { name: "Antigravity" }));
      expect(row.getByRole("button", { name: "common.retry" })).toBeVisible();
    });

    it("retains retry when the standalone scan fails", async () => {
      missing.add("agy");
      mocks.listToolInstallations.mockResolvedValue([
        { tool: "agy", installs: [], error: "Cannot inspect CLI path" },
      ]);
      await renderApps();
      expect(rowApps("appsPage.sectionInstalled")).toContain("agy");
      const row = card("Antigravity");
      await userEvent.click(row.getByRole("button", { name: "Antigravity" }));
      expect(row.getByRole("button", { name: "common.retry" })).toBeVisible();
      expect(row.queryByText("common.notInstalled")).toBeNull();
    });

    it.each([true, false])(
      "only probes a Gemini alias missing its version after a sidebar scan (known: %s)",
      async (known) => {
        const tools = await import("@/components/apps/useToolManagement");
        if (!known)
          mocks.getAgyDesktopStatus.mockResolvedValue(mocks.agyDesktopStatus);
        const alias = known
          ? { ...geminiAlias, real_path: geminiCli.path }
          : geminiAlias;
        mocks.listToolInstallations.mockResolvedValue([
          { tool: "agy", installs: [alias] },
        ]);
        mocks.getToolInstallationUpdates.mockResolvedValue([
          { installation: alias },
        ]);
        await tools.ensureInstallReportsLoaded();
        await renderApps();
        expect(await card("Antigravity").findByText("1.5.31")).toBeVisible();
        expect(
          mocks.getToolInstallationUpdates.mock.calls.filter(
            ([tool]) => tool === "agy",
          ),
        ).toEqual(known ? [] : [["agy", undefined, false]]);
      },
    );

    it("keeps the only standalone version when neither copy is on PATH", async () => {
      const path = "/opt/homebrew/bin/agy";
      mocks.getToolVersions.mockResolvedValue([
        { name: "agy", version: "1.6.7", env_type: "macos" },
      ]);
      mockToolInstallations("agy", [
        candidate(null, {
          path,
          version: null,
          source: "homebrew",
          is_path_default: false,
        }),
      ]);
      mocks.getPreferredToolInstallation.mockResolvedValue({
        supported: true,
        selected_path: path,
        selection: "auto",
        disabled_paths: [],
      });
      await renderApps();
      const row = card("Antigravity");
      expect(await row.findByTitle(path)).toBeVisible();
      expect(row.getByText("1.6.7")).toBeVisible();
    });

    it("keeps only standalone agy removable", async () => {
      mocks.agyDesktopStatus.installed = true;
      const path = "/usr/local/bin/agy";
      mockToolInstallations("agy", [
        candidate(null, { path, version: "2.0.0", source: "curl" }),
      ]);
      await renderApps();
      const row = card("Antigravity");
      expect(row.getByText("2.0.0")).toBeVisible();
      expect(row.getByText("Desktop")).toBeVisible();
      expect(row.getByText("CLI")).toBeVisible();
      await userEvent.click(
        row.getByRole("button", { name: "appsPage.otherInstalls" }),
      );
      expect(row.getByText("Gemini Desktop")).toBeVisible();
      expect(
        row.getByText("settings.toolUninstall").closest("li"),
      ).toHaveTextContent(path);
      expect(row.queryByText("settings.toolInstall")).toBeNull();
    });
  });

  describe.each([
    ["agy", "Antigravity", "agyDesktopStatus", "getAgyDesktopStatus"],
    [
      "grok",
      "Grok Build",
      "grokBuildDesktopStatus",
      "getGrokBuildDesktopStatus",
    ],
    ["dsh", "DeepSeek Harness", "dshDesktopStatus", "getDshDesktopStatus"],
    [
      "opencode",
      "OpenCode",
      "opencodeDesktopStatus",
      "getOpencodeDesktopStatus",
    ],
  ] as const)("%s components", (tool, name, status, lookup) => {
    const app = TOOL_APP_IDS[tool];
    it("keeps a failed CLI scan retryable alongside an installed Desktop", async () => {
      missing.add(tool);
      mocks[status].installed = true;
      mocks.listToolInstallations.mockResolvedValue([
        { tool, installs: [], error: "Cannot inspect CLI path" },
      ]);
      await renderApps();
      const row = card(name);
      await userEvent.click(row.getByRole("button", { name }));
      expect(row.getByText("appsPage.detectionFailed")).toBeVisible();
      expect(row.queryByText("common.notInstalled")).toBeNull();
      expect(
        row.queryByRole("button", { name: "settings.toolInstall" }),
      ).toBeNull();
      await userEvent.click(row.getByRole("button", { name: "common.retry" }));
      expect(mocks.listToolInstallations).toHaveBeenLastCalledWith([tool]);
    });

    it("shows the Desktop version and keeps CLI installation inside the shared row", async () => {
      missing.clear();
      missing.add(tool);
      const path = "/Applications/" + name + ".app";
      mocks[status] = {
        supported: true,
        installed: true,
        version: "2.6.4",
        installPath: path,
      };
      mocks.setAppManaged.mockClear();
      await renderApps();
      expect(rowApps("appsPage.sectionInstalled")).toContain(app);
      const row = card(name);
      const toggle = row.getByRole("button", { name });
      expect(chooser(name)).toHaveTextContent("appsPage.stateEnabled");
      expect(row.getByText("2.6.4")).toBeVisible();
      expect(row.getByText(path)).toBeVisible();
      expect(row.queryByText("common.notInstalled")).toBeNull();
      expect(
        row.queryByRole("button", { name: "settings.toolInstall" }),
      ).toBeNull();
      await userEvent.click(toggle);
      expect(row.getByText("CLI")).toBeVisible();
      expect(
        row.getByRole("button", { name: "settings.toolInstall" }),
      ).toBeVisible();
      expect(
        row.getByRole("button", { name: name + " Desktop" }),
      ).toBeVisible();
      await userEvent.click(toggle);
      choose(name, "Disabled");
      expect(mocks.setAppManaged).toHaveBeenCalledWith(app, false);
    });
    it.each([true, false])(
      "keeps one installed row with CLI present (Desktop: %s)",
      async (present) => {
        missing.clear();
        mocks[status].installed = present;
        await renderApps();
        expect(rowApps("appsPage.sectionInstalled")).toContain(app);
        const row = card(name);
        expect(chooser(name)).toHaveTextContent("appsPage.stateEnabled");
        expect(Boolean(row.queryByText("Desktop"))).toBe(present);
      },
    );
    it("keeps both missing components in one row and refreshes Desktop", async () => {
      missing.clear();
      missing.add(tool);
      await renderApps();
      expect(rowApps("appsPage.sectionNotInstalled")).toEqual([app]);
      await userEvent.click(card(name).getByRole("button", { name }));
      expect(card(name).getByText("appsPage.notDetected")).toBeVisible();
      const calls = mocks[lookup].mock.calls.length;
      await userEvent.click(
        screen.getByRole("button", { name: /appsPage\.checkUpdates/ }),
      );
      await waitFor(() =>
        expect(mocks[lookup].mock.calls.length).toBeGreaterThan(calls),
      );
    });
  });

  it("reports a broken CLI bundled with DeepSeek Harness Desktop without offering to change it", async () => {
    missing.clear();
    mocks.dshDesktopStatus = {
      supported: true,
      installed: true,
      version: "2.6.4",
      installPath: "/Applications/DeepSeek Harness.app",
    };
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await getVersions(tools)) as ToolVersions).map((tool) =>
        tool.name === "dsh"
          ? {
              ...tool,
              version: null,
              latest_version: null,
              installed_but_broken: true,
              error: "dsh exited with code 1",
            }
          : tool,
      ),
    );
    mocks.getToolInstallationReports.mockImplementation(
      async (tools: string[]) =>
        tools.map((tool) =>
          tool === "dsh"
            ? {
                ...report(tool),
                unmanaged: true,
                update_plan: null,
                installs: [
                  {
                    path: "/usr/local/bin/dsh",
                    version: null,
                    runnable: false,
                    error: null,
                    source: "desktop",
                    is_path_default: true,
                  },
                ],
              }
            : report(tool),
        ),
    );
    await renderApps();

    const row = card("DeepSeek Harness");
    expect(row.getByRole("button", { name: "DeepSeek Harness" })).toBeVisible();
    expect(row.getByText("appsPage.notRunnable")).toBeVisible();
    expect(row.getByText(/dsh exited with code 1/)).toBeVisible();
    expect(
      row.queryByRole("button", {
        name: /settings\.tool(Install|Update|Uninstall)/,
      }),
    ).toBeNull();
    await userEvent.click(
      row.getByRole("button", { name: "DeepSeek Harness" }),
    );
    expect(row.getAllByText("Desktop")).toHaveLength(2);
    expect(
      row.getByText("appsPage.bundledCli").closest("[data-desktop-subrow]"),
    ).toBeTruthy();
    expect(
      row.getByRole("button", { name: "settings.toolInstall" }),
    ).toBeVisible();
  });

  it.each([
    ["windows", false],
    ["wsl", false],
    ["wsl", true],
  ])(
    "keeps local Desktop separate from %s CLI state (CLI installed: %s)",
    async (env_type, cliInstalled) => {
      const platform = vi
        .spyOn(navigator, "userAgent", "get")
        .mockReturnValue("Windows NT 10.0");
      missing.clear();
      if (cliInstalled) outdated.add("dsh");
      else missing.add("dsh");
      mocks.dshDesktopStatus = {
        supported: true,
        installed: true,
        version: "2.6.4",
        installPath: "C:/Programs/dsh.exe",
      };
      const getVersions = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
        ((await getVersions(tools)) as ToolVersions).map((tool) =>
          tool.name === "dsh"
            ? {
                ...tool,
                env_type,
                wsl_distro: env_type === "wsl" ? "Ubuntu" : null,
              }
            : tool,
        ),
      );
      try {
        const user = userEvent.setup();
        await renderApps();
        if (env_type === "wsl") {
          const row = card("DeepSeek Harness");
          expect(row.getByText("C:/Programs/dsh.exe")).toBeVisible();
          expect(row.queryByText(/Ubuntu/)).toBeNull();
          expect(row.queryByText(/appsPage\.newVersion/) !== null).toBe(
            cliInstalled,
          );
          await user.click(
            row.getByRole("button", { name: "DeepSeek Harness" }),
          );
          expect(row.getByText(/Ubuntu/)).toBeVisible();
          expect(
            row.getByRole("button", {
              name: cliInstalled
                ? "settings.toolUpdate"
                : "settings.toolInstall",
            }),
          ).toBeVisible();
        }
        const dialog = await openInstallCommands(user);
        await user.click(
          dialog.getByRole("button", { name: "DeepSeek Harness" }),
        );
        if (env_type === "wsl")
          await user.click(dialog.getByRole("button", { name: "WSL" }));
        expect(
          dialog.queryByText("appsPage.installAlreadyInstalled") !== null,
        ).toBe(env_type === "windows" || cliInstalled);
      } finally {
        platform.mockRestore();
      }
    },
  );
});

describe("AppsPage Qoder edition", () => {
  it("shows the CLI of the edition chosen in settings and saves a switch", async () => {
    mocks.settings = { qoderEdition: "global" } as typeof mocks.settings;
    try {
      const view = await renderApps();
      const names = Array.from(
        view.container.querySelectorAll("[data-tool-row]"),
        (row) => row.textContent ?? "",
      );
      expect(names.some((name) => name.includes("Qoder CLI CN"))).toBe(false);
      const row = card("Qoder CLI");
      const edition = row.getByRole("group", { name: "qoder.edition" });
      expect(
        within(edition).getByRole("button", { name: "qoder.globalEdition" }),
      ).toHaveAttribute("aria-pressed", "true");
      fireEvent.click(
        within(edition).getByRole("button", { name: "qoder.chinaEdition" }),
      );
      await waitFor(() =>
        expect(mocks.autoSaveSettings).toHaveBeenCalledWith({
          qoderEdition: "cn",
        }),
      );
      expect(mocks.updateSettings).toHaveBeenCalledWith({
        qoderEdition: "cn",
      });
    } finally {
      mocks.settings = {};
    }
  });

  it("keeps the inactive Qoder edition out of batch updates", async () => {
    mocks.settings = { qoderEdition: "global" } as typeof mocks.settings;
    outdated.clear();
    outdated.add("qoder").add("qodercn");
    try {
      await renderApps();
      fireEvent.click(updateAllButton());
      await waitFor(() => expect(isReady("Qoder CLI")).toBe(true));
      expect(
        mocks.runToolLifecycleAction.mock.calls.map(([tools]) => tools),
      ).toEqual([["qoder"]]);
    } finally {
      mocks.settings = {};
    }
  });

  it("defaults to the China edition for a Chinese interface", async () => {
    await renderApps();
    expect(card("Qoder CLI CN").getByRole("group")).toBeInTheDocument();
  });
});

describe("AppsPage WorkBuddy edition", () => {
  it("queries the selected edition instead of showing the domestic version on WorkBuddy AI", async () => {
    mocks.settings = { workbuddyEdition: "global" } as typeof mocks.settings;
    mocks.getOfficialWorkbuddyInstallation.mockImplementation(
      async (edition) =>
        edition === "global"
          ? { path: "/Applications/WorkBuddy AI.app", version: "6.0.1" }
          : { path: "/Applications/WorkBuddy.app", version: "5.11.3" },
    );
    await renderApps();
    const row = card("WorkBuddy AI");
    expect(row.queryByText("5.11.3")).not.toBeInTheDocument();
    expect(await row.findByText("6.0.1")).toBeVisible();
  });

  it("hides Install when WorkBuddy AI is installed without signed version metadata", async () => {
    mocks.settings = { workbuddyEdition: "global" } as typeof mocks.settings;
    mocks.getConfigStatus.mockResolvedValue({ exists: false, path: "" });
    mocks.isDesktopAppInstalled.mockResolvedValue(true);
    await renderApps();
    expect(rowApps("appsPage.sectionInstalled")).toContain("workbuddy");
    expect(
      card("WorkBuddy AI").queryByRole("button", {
        name: "settings.toolInstall",
      }),
    ).toBeNull();
  });

  it("shows the edition chosen in settings and saves a switch", async () => {
    mocks.settings = { workbuddyEdition: "global" } as typeof mocks.settings;
    try {
      await renderApps();
      const row = card("WorkBuddy AI");
      const edition = row.getByRole("group", { name: "workbuddy.edition" });
      expect(
        within(edition).getByRole("button", {
          name: "workbuddy.globalEdition",
        }),
      ).toHaveAttribute("aria-pressed", "true");
      fireEvent.click(
        within(edition).getByRole("button", { name: "workbuddy.chinaEdition" }),
      );
      await waitFor(() =>
        expect(mocks.autoSaveSettings).toHaveBeenCalledWith({
          workbuddyEdition: "cn",
        }),
      );
      expect(mocks.updateSettings).toHaveBeenCalledWith({
        workbuddyEdition: "cn",
      });
    } finally {
      mocks.settings = {};
    }
  });

  it("defaults to the China edition for a Chinese interface", async () => {
    await renderApps();
    expect(card("WorkBuddy").getByRole("group")).toBeInTheDocument();
  });
});
