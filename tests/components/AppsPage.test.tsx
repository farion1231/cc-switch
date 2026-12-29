import { vi, expect, it, describe } from "vitest";
import {
  act,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import type { DragEndEvent } from "@dnd-kit/core";
import { APP_IDS } from "@/config/appSpecs";
import {
  mocks,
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
        name: "appPage.moreActions",
      }),
    ).toBeEnabled();
    expect(
      card("OpenCode").getByRole("button", {
        name: "appPage.moreActions",
      }),
    ).toBeEnabled();
    expect(
      card("Codex").queryByRole("button", {
        name: "appPage.moreActions",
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
    "codebuddy",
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
    const codebuddy = names.findIndex((name) => name.includes("CodeBuddy"));
    expect(names[codebuddy - 1]).toContain("WorkBuddy");
    expect(names[codebuddy + 1]).toContain("ZCode");
    expect(names[codebuddy + 2]).toContain("Qoder");
    expect(names[codebuddy + 3]).toContain("Step Code");
    expect(codebuddy + 3).toBe(names.length - 1);
    expect(card("CodeBuddy CLI").getByText("1.0.0")).toBeInTheDocument();

    fireEvent.click(updateButton("CodeBuddy CLI"));
    await waitFor(() => expect(isReady("CodeBuddy CLI")).toBe(true));
    expect(mocks.probeToolInstallations).toHaveBeenCalledWith(["codebuddy"]);
    expect(
      mocks.runToolLifecycleAction.mock.calls.map(([tools]) => tools),
    ).toEqual([["codebuddy"]]);
  });

  it("offers to install CodeBuddy when it is missing", async () => {
    missing.add("codebuddy");
    await renderApps();
    expect(
      card("CodeBuddy CLI").queryByRole("button", {
        name: "appPage.moreActions",
      }),
    ).toBeNull();
    fireEvent.click(
      card("CodeBuddy CLI").getByRole("button", {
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

  it("does not render installSourceUnknown on the main row when source is system", async () => {
    mocks.getToolInstallationReports.mockImplementation(
      async (tools: string[]) =>
        tools.map((tool) =>
          report(
            tool,
            tool === "claude"
              ? {
                  installs: [
                    {
                      path: "C:/custom/claude.exe",
                      version: "1.0.0",
                      runnable: true,
                      error: null,
                      source: "system",
                      is_path_default: true,
                    },
                  ],
                }
              : {},
          ),
        ),
    );
    await renderApps();
    const claude = card("Claude Code");
    expect(await claude.findByText("C:/custom/claude.exe")).toBeInTheDocument();
    expect(claude.queryByText("appsPage.installSourceUnknown")).toBeNull();
  });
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
  it("renders the enable switches small with the action color", async () => {
    vi.resetModules();
    await renderApps();
    const switches = screen.getAllByRole("switch", {
      name: /appsPage\.enableApp/,
    });
    expect(switches.length).toBeGreaterThan(0);
    for (const element of switches) {
      expect(element).toHaveAttribute("data-size", "sm");
      expect(element).not.toHaveAttribute("data-tone");
    }
  });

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
    expect(within(row).getByRole("switch")).toBeInTheDocument();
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
    const toggle = card("CodeBuddy CLI").getByRole("switch", {
      name: /appsPage\.enableApp/,
    });
    expect(toggle).toBeChecked();
    fireEvent.click(toggle);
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
    fireEvent.click(
      card("Codex").getByRole("switch", { name: /appsPage\.enableApp/ }),
    );
    await waitFor(() =>
      expect(mocks.success).toHaveBeenCalledWith(
        "appsPage.appDisabled",
        expect.objectContaining({
          description: "appsPage.appDisabledRouteDesc",
        }),
      ),
    );
  });

  it("puts the switch back and reports the reason when the backend refuses", async () => {
    vi.resetModules();
    mocks.updateSettings.mockReset();
    mocks.error.mockClear();
    mocks.setAppManaged.mockRejectedValueOnce(new Error("refused"));
    await renderApps();
    fireEvent.click(
      card("CodeBuddy CLI").getByRole("switch", {
        name: /appsPage\.enableApp/,
      }),
    );
    await waitFor(() => expect(mocks.error).toHaveBeenCalled());
    expect(mocks.updateSettings).toHaveBeenLastCalledWith({
      managedApps: undefined,
    });
  });

  it("defaults uninstalled app switches to off while allowing manual enable without polluting other visibleApps", async () => {
    vi.resetModules();
    missing.add("codex").add("grok");
    mocks.updateSettings.mockReset();
    mocks.autoSaveSettings.mockReset().mockResolvedValue(null);
    await renderApps();

    const codexSwitch = card("Codex").getByRole("switch", {
      name: /appsPage\.enableApp/,
    });
    expect(codexSwitch).not.toBeChecked();
    expect(codexSwitch).toBeEnabled();

    fireEvent.click(codexSwitch);
    expect(mocks.updateSettings).toHaveBeenCalledWith({
      visibleApps: expect.objectContaining({ codex: true, grokbuild: true }),
      manualVisibleApps: ["codex"],
      autoHiddenApps: ["grokbuild"],
    });
    expect(mocks.autoSaveSettings).toHaveBeenCalledWith({
      visibleApps: expect.objectContaining({ codex: true, grokbuild: true }),
      manualVisibleApps: ["codex"],
      autoHiddenApps: ["grokbuild"],
    });
  });

  it("keeps a manually enabled uninstalled app on and clears manualVisibleApps when toggled off", async () => {
    vi.resetModules();
    missing.add("codex");
    mocks.settings = {
      visibleApps: { claude: true, codex: true },
      manualVisibleApps: ["codex"],
    };
    mocks.updateSettings.mockReset();
    mocks.autoSaveSettings.mockReset().mockResolvedValue(null);
    mocks.setAppManaged.mockClear();
    try {
      await renderApps();
      const codexSwitch = card("Codex").getByRole("switch", {
        name: /appsPage\.enableApp/,
      });
      expect(codexSwitch).toBeChecked();

      fireEvent.click(codexSwitch);
      expect(mocks.setAppManaged).toHaveBeenCalledWith("codex", false);
      expect(mocks.updateSettings).toHaveBeenCalledWith({
        managedApps: expect.not.arrayContaining(["codex"]),
        manualVisibleApps: undefined,
      });
      await waitFor(() =>
        expect(mocks.autoSaveSettings).toHaveBeenCalledWith({
          manualVisibleApps: undefined,
        }),
      );
    } finally {
      mocks.settings = {};
    }
  });

  it("enables a disabled uninstalled app and marks it manually visible without an EyeOff button", async () => {
    vi.resetModules();
    missing.add("codex");
    mocks.settings = {
      managedApps: ["claude"],
    };
    mocks.updateSettings.mockReset();
    mocks.autoSaveSettings.mockReset().mockResolvedValue(null);
    mocks.setAppManaged.mockClear();
    try {
      await renderApps();
      const codexRow = card("Codex");
      expect(
        codexRow.queryByRole("button", { name: /appsPage\.showInSidebar/ }),
      ).toBeNull();
      const codexSwitch = codexRow.getByRole("switch", {
        name: /appsPage\.enableApp/,
      });
      expect(codexSwitch).not.toBeChecked();

      fireEvent.click(codexSwitch);
      expect(mocks.setAppManaged).toHaveBeenCalledWith("codex", true);
      await waitFor(() =>
        expect(mocks.autoSaveSettings).toHaveBeenCalledWith({
          visibleApps: expect.objectContaining({ codex: true }),
          manualVisibleApps: ["codex"],
        }),
      );
    } finally {
      mocks.settings = {};
    }
  });

  it("keeps one fallback app visible and disabled when no apps are installed", async () => {
    vi.resetModules();
    const { TOOL_NAMES } = await import("@/components/apps/useToolManagement");
    for (const tool of TOOL_NAMES) missing.add(tool);
    mocks.desktopStatus = {
      supported: true,
      installed: false,
      configured: false,
    };
    mocks.getConfigStatus.mockResolvedValue({ exists: false, path: "" });
    mocks.isDesktopAppInstalled.mockResolvedValue(false);

    await renderApps();

    const claudeSwitch = card("Claude Code").getByRole("switch", {
      name: /appsPage\.enableApp/,
    });
    const codexSwitch = card("Codex").getByRole("switch", {
      name: /appsPage\.enableApp/,
    });
    expect(claudeSwitch).toBeChecked();
    expect(claudeSwitch).toBeDisabled();
    expect(codexSwitch).not.toBeChecked();
    expect(codexSwitch).toBeEnabled();
  });

  it("recovers visibility after a missed probe while keeping an explicitly hidden app off", async () => {
    vi.resetModules();
    missing.add("codex").add("grok");
    mocks.settings = {
      visibleApps: Object.fromEntries(
        APP_IDS.map((app) => [app, app !== "codex"]),
      ),
    };
    try {
      await renderApps();
      expect(rowApps("appsPage.sectionNotInstalled")).toEqual(
        expect.arrayContaining(["codex", "grokbuild"]),
      );
      expect(
        card("Codex").getByRole("switch", { name: /appsPage\.enableApp/ }),
      ).not.toBeChecked();
      expect(
        card("Grok Build").getByRole("switch", {
          name: /appsPage\.enableApp/,
        }),
      ).not.toBeChecked();

      // Simulate detection recovering for both codex (explicitly hidden) and grok (auto-hidden).
      missing.delete("codex");
      missing.delete("grok");
      await userEvent.click(
        screen.getByRole("button", { name: /appsPage\.checkUpdates/ }),
      );
      await waitFor(() =>
        expect(rowApps("appsPage.sectionInstalled")).toEqual(
          expect.arrayContaining(["codex", "grokbuild"]),
        ),
      );
      // Explicitly hidden codex stays off; auto-hidden grok recovers automatically.
      expect(
        card("Codex").getByRole("switch", { name: /appsPage\.enableApp/ }),
      ).not.toBeChecked();
      expect(
        card("Grok Build").getByRole("switch", {
          name: /appsPage\.enableApp/,
        }),
      ).toBeChecked();
    } finally {
      mocks.settings = {};
    }
  });

  it("shows a disabled app as off and enables it again", async () => {
    vi.resetModules();
    mocks.setAppManaged.mockClear();
    mocks.success.mockClear();
    mocks.settings = { managedApps: ["claude", "codex"] };
    const { QueryClient } = await import("@tanstack/react-query");
    const invalidate = vi.spyOn(QueryClient.prototype, "invalidateQueries");
    try {
      await renderApps();
      expect(
        card("Codex").getByRole("switch", { name: /appsPage\.enableApp/ }),
      ).toBeChecked();
      const toggle = card("CodeBuddy CLI").getByRole("switch", {
        name: /appsPage\.enableApp/,
      });
      expect(toggle).not.toBeChecked();
      fireEvent.click(toggle);
      expect(mocks.setAppManaged).toHaveBeenCalledWith("codebuddy", true);
      await waitFor(() =>
        expect(mocks.success).toHaveBeenCalledWith("appsPage.appEnabled"),
      );
      // 会话列表只扫启用的应用：名单变了，缓存着的列表要重扫
      expect(invalidate).toHaveBeenCalledWith({ queryKey: ["sessions"] });
    } finally {
      invalidate.mockRestore();
      mocks.settings = {};
    }
  });

  it("shows an enabled app that is hidden from the sidebar as off without EyeOff and restores it via the switch", async () => {
    vi.resetModules();
    mocks.updateSettings.mockReset();
    mocks.autoSaveSettings.mockReset().mockResolvedValue(null);
    mocks.settings = { visibleApps: { codebuddy: false } };
    try {
      await renderApps();
      const row = card("CodeBuddy CLI");
      expect(
        row.queryByRole("button", { name: /appsPage\.showInSidebar/ }),
      ).toBeNull();
      const toggle = row.getByRole("switch", { name: /appsPage\.enableApp/ });
      expect(toggle).not.toBeChecked();
      fireEvent.click(toggle);
      expect(mocks.autoSaveSettings).toHaveBeenCalledWith({
        visibleApps: expect.objectContaining({ codebuddy: true, kimi: true }),
      });
    } finally {
      mocks.settings = {};
    }
  });

  it("keeps CodeBuddy on when it is the last visible app", async () => {
    vi.resetModules();
    mocks.updateSettings.mockReset();
    mocks.settings = {
      visibleApps: Object.fromEntries(
        [
          "claude",
          "claude-desktop",
          "codex",
          "gemini",
          "grokbuild",
          "opencode",
          "openclaw",
          "hermes",
          "pi",
          "mcode",
          "kimi",
          "dsh",
          "agy",
          "omp",
          "copilot",
          "workbuddy",
          "zcode",
          "qoder",
          "stepcode",
        ].map((app) => [app, false]),
      ),
    };
    try {
      await renderApps();
      const toggle = card("CodeBuddy CLI").getByRole("switch", {
        name: /appsPage\.enableApp/,
      });
      expect(toggle).toBeChecked();
      expect(toggle).toBeDisabled();
      fireEvent.click(toggle);
      expect(mocks.updateSettings).not.toHaveBeenCalled();
      expect(mocks.setAppManaged).not.toHaveBeenCalled();
    } finally {
      mocks.settings = {};
    }
  });

  it.each([false, true])(
    "shows Desktop under an installed Antigravity CLI only when Desktop is installed (%s)",
    async (desktopInstalled) => {
      missing.clear();
      mocks.agyDesktopStatus.installed = desktopInstalled;

      await renderApps();

      expect(rowApps("appsPage.sectionInstalled")).toContain("agy");
      const row = card("Antigravity CLI");
      expect(row.getAllByRole("switch")).toHaveLength(1);
      expect(row.queryByText("Antigravity Desktop") !== null).toBe(
        desktopInstalled,
      );
    },
  );

  it("attaches Antigravity Desktop detection under Antigravity CLI and shares the single sidebar switch", async () => {
    vi.resetModules();
    missing.clear();
    missing.add("agy");
    mocks.agyDesktopStatus = {
      supported: true,
      installed: true,
      version: "2.34.0",
      installPath: "/Applications/Antigravity.app",
    };
    mocks.settings = { visibleApps: { claude: true, agy: true } };

    await renderApps();

    // 仅安装桌面版时：Antigravity 共用行归入「已安装」，不拆成独立行
    expect(rowApps("appsPage.sectionInstalled")).toContain("agy");
    expect(
      screen.queryByRole("region", { name: "appsPage.sectionNotInstalled" }),
    ).toBeNull();

    const agyRow = card("Antigravity CLI");
    // 整行只有一个启用开关，CLI 和桌面版一起启用 / 停用
    const switches = agyRow.getAllByRole("switch");
    expect(switches).toHaveLength(1);
    // CLI 未安装仍保留安装入口，下方挂载 Antigravity Desktop 本机探测结果
    expect(
      agyRow.getByRole("button", { name: "settings.toolInstall" }),
    ).toBeInTheDocument();
    const subRow = document.querySelector(
      '[data-tool-row="agy"] [data-desktop-subrow="agy"]',
    ) as HTMLElement;
    expect(subRow).not.toBeNull();
    const glyphs = Array.from(
      document.querySelectorAll('[data-tool-row="agy"] [data-app-glyph="agy"]'),
    );
    expect(glyphs).toHaveLength(2);
    expect(glyphs[0]).toHaveAttribute("data-app-glyph-badge", "terminal");
    const desktopGlyph = subRow.querySelector('[data-app-glyph="agy"]');
    expect(desktopGlyph).toBe(glyphs[1]);
    expect(desktopGlyph).toHaveAttribute("data-app-glyph-badge", "desktop");
    expect(subRow.firstElementChild?.className).not.toContain("ps-9");
    expect(within(subRow).getByText("Antigravity Desktop")).toBeInTheDocument();
    expect(within(subRow).getByText("2.34.0")).toBeInTheDocument();
    expect(
      within(subRow).getByText("/Applications/Antigravity.app"),
    ).toBeInTheDocument();
    expect(
      within(subRow).getByRole("button", { name: "Antigravity Desktop" }),
    ).toBeInTheDocument();

    const user = userEvent.setup();
    await user.click(switches[0]);
    expect(mocks.setAppManaged).toHaveBeenCalledWith("agy", false);
  });

  it("groups Antigravity under not-installed when neither CLI nor Desktop is present and refreshes Desktop status on check", async () => {
    vi.resetModules();
    missing.clear();
    missing.add("agy");
    mocks.agyDesktopStatus = {
      supported: true,
      installed: false,
      version: null,
      installPath: null,
    };

    await renderApps();

    expect(rowApps("appsPage.sectionNotInstalled")).toEqual(["agy"]);
    const subRow = document.querySelector(
      '[data-tool-row="agy"] [data-desktop-subrow="agy"]',
    ) as HTMLElement;
    expect(subRow).not.toBeNull();
    expect(
      within(subRow).getByText("appsPage.notDetected"),
    ).toBeInTheDocument();

    const callsBefore = mocks.getAgyDesktopStatus.mock.calls.length;
    await userEvent.click(
      screen.getByRole("button", { name: /appsPage\.checkUpdates/ }),
    );
    await waitFor(() =>
      expect(mocks.getAgyDesktopStatus.mock.calls.length).toBeGreaterThan(
        callsBefore,
      ),
    );
  });

  it("shows Grok Build under installed when only Grok Build Desktop is detected and refreshes status on check", async () => {
    vi.resetModules();
    missing.clear();
    missing.add("grok");
    mocks.grokBuildDesktopStatus = {
      supported: true,
      installed: true,
      version: "3.33.38",
      installPath: "D:\\GrokBuild\\Cursor.exe",
    };

    await renderApps();

    expect(rowApps("appsPage.sectionInstalled")).toContain("grokbuild");
    const subRow = document.querySelector(
      '[data-tool-row="grokbuild"] [data-desktop-subrow="grokbuild"]',
    ) as HTMLElement;
    expect(subRow).not.toBeNull();
    expect(within(subRow).getByText("Grok Build Desktop")).toBeInTheDocument();
    expect(within(subRow).getByText("3.33.38")).toBeInTheDocument();
    expect(
      within(subRow).getByText("D:\\GrokBuild\\Cursor.exe"),
    ).toBeInTheDocument();
    expect(
      within(subRow).getByRole("button", { name: "Grok Build Desktop" }),
    ).toBeInTheDocument();

    const callsBefore = mocks.getGrokBuildDesktopStatus.mock.calls.length;
    await userEvent.click(
      screen.getByRole("button", { name: /appsPage\.checkUpdates/ }),
    );
    await waitFor(() =>
      expect(mocks.getGrokBuildDesktopStatus.mock.calls.length).toBeGreaterThan(
        callsBefore,
      ),
    );
  });

  it.each([false, true])(
    "shows Desktop under an installed DeepSeek Harness CLI only when Desktop is installed (%s)",
    async (desktopInstalled) => {
      missing.clear();
      mocks.dshDesktopStatus.installed = desktopInstalled;

      await renderApps();

      expect(rowApps("appsPage.sectionInstalled")).toContain("dsh");
      const row = card("DeepSeek Harness");
      expect(row.getAllByRole("switch")).toHaveLength(1);
      expect(row.queryByText("DeepSeek Harness Desktop") !== null).toBe(
        desktopInstalled,
      );
    },
  );

  it("attaches DeepSeek Harness Desktop detection under DeepSeek Harness and shares the single sidebar switch", async () => {
    vi.resetModules();
    missing.clear();
    missing.add("dsh");
    mocks.dshDesktopStatus = {
      supported: true,
      installed: true,
      version: "0.3.0-rc.2",
      installPath: "/Applications/DeepSeek Harness.app",
    };
    mocks.settings = { visibleApps: { claude: true, dsh: true } };

    await renderApps();

    expect(rowApps("appsPage.sectionInstalled")).toContain("dsh");
    expect(
      screen.queryByRole("region", { name: "appsPage.sectionNotInstalled" }),
    ).toBeNull();

    const dshRow = card("DeepSeek Harness");
    const switches = dshRow.getAllByRole("switch");
    expect(switches).toHaveLength(1);
    expect(
      dshRow.getByRole("button", { name: "settings.toolInstall" }),
    ).toBeInTheDocument();
    const subRow = document.querySelector(
      '[data-tool-row="dsh"] [data-desktop-subrow="dsh"]',
    ) as HTMLElement;
    expect(subRow).not.toBeNull();
    const glyphs = Array.from(
      document.querySelectorAll('[data-tool-row="dsh"] [data-app-glyph="dsh"]'),
    );
    expect(glyphs).toHaveLength(2);
    expect(glyphs[0]).toHaveAttribute("data-app-glyph-badge", "terminal");
    const desktopGlyph = subRow.querySelector('[data-app-glyph="dsh"]');
    expect(desktopGlyph).toBe(glyphs[1]);
    expect(desktopGlyph).toHaveAttribute("data-app-glyph-badge", "desktop");
    expect(subRow.firstElementChild?.className).not.toContain("ps-9");
    expect(
      within(subRow).getByText("DeepSeek Harness Desktop"),
    ).toBeInTheDocument();
    expect(within(subRow).getByText("0.3.0-rc.2")).toBeInTheDocument();
    expect(
      within(subRow).getByText("/Applications/DeepSeek Harness.app"),
    ).toBeInTheDocument();
    expect(
      within(subRow).getByRole("button", { name: "DeepSeek Harness Desktop" }),
    ).toBeInTheDocument();

    const user = userEvent.setup();
    await user.click(switches[0]);
    expect(mocks.setAppManaged).toHaveBeenCalledWith("dsh", false);
  });

  it("groups DeepSeek Harness under not-installed when neither CLI nor Desktop is present and refreshes Desktop status on check", async () => {
    vi.resetModules();
    missing.clear();
    missing.add("dsh");
    mocks.dshDesktopStatus = {
      supported: true,
      installed: false,
      version: null,
      installPath: null,
    };

    await renderApps();

    expect(rowApps("appsPage.sectionNotInstalled")).toEqual(["dsh"]);
    const subRow = document.querySelector(
      '[data-tool-row="dsh"] [data-desktop-subrow="dsh"]',
    ) as HTMLElement;
    expect(subRow).not.toBeNull();
    expect(
      within(subRow).getByText("appsPage.notDetected"),
    ).toBeInTheDocument();

    const callsBefore = mocks.getDshDesktopStatus.mock.calls.length;
    await userEvent.click(
      screen.getByRole("button", { name: /appsPage\.checkUpdates/ }),
    );
    await waitFor(() =>
      expect(mocks.getDshDesktopStatus.mock.calls.length).toBeGreaterThan(
        callsBefore,
      ),
    );
  });

  it.each([false, true])(
    "shows Desktop under an installed OpenCode CLI only when Desktop is installed (%s)",
    async (desktopInstalled) => {
      missing.clear();
      mocks.opencodeDesktopStatus.installed = desktopInstalled;

      await renderApps();

      expect(rowApps("appsPage.sectionInstalled")).toContain("opencode");
      const row = card("OpenCode");
      expect(row.getAllByRole("switch")).toHaveLength(1);
      expect(row.queryByText("OpenCode Desktop") !== null).toBe(
        desktopInstalled,
      );
    },
  );

  it("groups OpenCode as installed when only Desktop is installed and keeps the CLI installable", async () => {
    vi.resetModules();
    missing.clear();
    missing.add("opencode");
    mocks.opencodeDesktopStatus = {
      supported: true,
      installed: true,
      version: "2.6.4",
      installPath: "/Applications/OpenCode.app",
    };

    await renderApps();

    expect(rowApps("appsPage.sectionInstalled")).toContain("opencode");
    const row = card("OpenCode");
    expect(row.getAllByRole("switch")).toHaveLength(1);
    expect(
      row.getByRole("button", { name: "settings.toolInstall" }),
    ).toBeInTheDocument();
    const subRow = document.querySelector(
      '[data-tool-row="opencode"] [data-desktop-subrow="opencode"]',
    ) as HTMLElement;
    expect(subRow).not.toBeNull();
    expect(within(subRow).getByText("OpenCode Desktop")).toBeInTheDocument();
    expect(within(subRow).getByText("2.6.4")).toBeInTheDocument();
    expect(
      within(subRow).getByText("/Applications/OpenCode.app"),
    ).toBeInTheDocument();
  });

  it("groups OpenCode under not-installed when neither CLI nor Desktop is present and refreshes Desktop status on check", async () => {
    vi.resetModules();
    missing.clear();
    missing.add("opencode");

    await renderApps();

    expect(rowApps("appsPage.sectionNotInstalled")).toEqual(["opencode"]);
    const subRow = document.querySelector(
      '[data-tool-row="opencode"] [data-desktop-subrow="opencode"]',
    ) as HTMLElement;
    expect(subRow).not.toBeNull();
    expect(
      within(subRow).getByText("appsPage.notDetected"),
    ).toBeInTheDocument();

    const callsBefore = mocks.getOpencodeDesktopStatus.mock.calls.length;
    await userEvent.click(
      screen.getByRole("button", { name: /appsPage\.checkUpdates/ }),
    );
    await waitFor(() =>
      expect(mocks.getOpencodeDesktopStatus.mock.calls.length).toBeGreaterThan(
        callsBefore,
      ),
    );
  });

  it("reports a broken CLI bundled with DeepSeek Harness Desktop without offering to change it", async () => {
    missing.clear();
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
    expect(await row.findByText("DeepSeek Harness Desktop")).toBeVisible();
    expect(row.getByText("appsPage.notRunnable")).toBeVisible();
    expect(row.getByText(/dsh exited with code 1/)).toBeVisible();
    expect(
      row.queryByRole("button", {
        name: /settings\.tool(Install|Update|Uninstall)/,
      }),
    ).toBeNull();
  });

  it.each([
    ["windows", true],
    ["wsl", false],
  ])(
    "counts Desktop as installed in the install dialog on %s: %s",
    async (env_type, expected) => {
      const platform = vi
        .spyOn(navigator, "userAgent", "get")
        .mockReturnValue("Windows NT 10.0");
      missing.clear();
      missing.add("dsh");
      mocks.dshDesktopStatus.installed = true;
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
        const dialog = await openInstallCommands(user);
        await user.click(
          dialog.getByRole("button", { name: "DeepSeek Harness" }),
        );
        if (env_type === "wsl")
          await user.click(dialog.getByRole("button", { name: "WSL" }));
        expect(
          dialog.queryByText("appsPage.installAlreadyInstalled") !== null,
        ).toBe(expected);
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
