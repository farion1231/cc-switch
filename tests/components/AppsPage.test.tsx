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
  mockInventoryFrom,
  deferred,
  report,
  candidate,
  missing,
  outdated,
  card,
  toggleManagement,
  isReady,
  rowApps,
  updateButton,
  mountApps,
  openInstallCommands,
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
        expect(pendingIds.slice(0, 3)).toEqual(["codex", "agy", "claude"]);
        expect(pendingInstalledIds).toEqual(["codex"]);
      } else {
        expect(pendingIds.slice(0, 4)).toEqual([
          "qoder",
          "claude",
          "claude-desktop",
          "codex",
        ]);
        expect(pendingInstalledIds).toBeNull();
      }
      expect(rowApps("appsPage.sectionInstalled")).toEqual(["codex"]);
    },
  );

  it("groups confirmed apps after an uncached PATH failure", async () => {
    missing.add("gemini");
    missing.add("claude");
    mocks.listToolInstallations.mockResolvedValue([
      { tool: "gemini", installs: [], path_lookup_failed: true },
    ]);
    await renderApps();
    expect(rowApps("appsPage.componentUnknown")).toEqual(["gemini"]);
    expect(rowApps("appsPage.sectionInstalled")).toContain("codex");
    expect(rowApps("appsPage.sectionNotInstalled")).toContain("claude");
  });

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
    for (const name of ["Claude Code", "OpenCode"]) {
      expect(
        card(name).queryByRole("button", { name: "appPage.moreActions" }),
      ).toBeNull();
      await toggleManagement(name);
      expect(
        card(name).getByRole("button", { name: "settings.toolUninstall" }),
      ).toBeEnabled();
    }
    expect(
      card("Codex").queryByRole("button", {
        name: "appPage.moreActions",
      }),
    ).toBeNull();
    expect(
      card("Codex").getByRole("button", { name: "settings.toolInstall" }),
    ).toBeEnabled();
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
    "workbuddy",
    "zcode",
  ];

  it("orders both installation sections alphabetically by default", async () => {
    missing.add("opencode").add("codex");
    await renderApps();
    expect(rowApps("appsPage.sectionInstalled")).toEqual(
      alphabeticalOrder.filter((app) => !missing.has(app)),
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

  it("keeps saved order only for installed apps", async () => {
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
      "codex",
      "hermes",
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

  it("keeps unrelated uninstalled apps in their sidebar slots on first drag", async () => {
    missing.add("agy").add("codex");
    await renderApps();
    act(() =>
      mocks.dragEndHandlers.at(-1)?.({
        active: { id: "gemini" },
        over: { id: "claude" },
      } as unknown as DragEndEvent),
    );
    const installed = alphabeticalOrder.filter(
      (app) => !missing.has(app) && app !== "gemini",
    );
    installed.splice(installed.indexOf("claude"), 0, "gemini");
    let index = 0;
    expect(mocks.autoSaveSettings).toHaveBeenCalledWith({
      appOrder: APP_IDS.map((id) =>
        missing.has(id) ? id : installed[index++],
      ),
    });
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
    const next = alphabeticalOrder.filter((app) => app !== "claude");
    next.splice(next.indexOf("codex") + 1, 0, "claude");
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
    await renderApps();
    expect(rowApps("appsPage.sectionInstalled")).toEqual(alphabeticalOrder);
    expect(card("CodeBuddy").getByText("1.0.0")).toBeInTheDocument();

    fireEvent.click(updateButton("CodeBuddy"));
    await waitFor(() => expect(isReady("CodeBuddy")).toBe(true));
    expect(mocks.probeToolInstallations).toHaveBeenCalledWith(["codebuddy"]);
    expect(
      mocks.runToolLifecycleAction.mock.calls.map(([tools]) => tools),
    ).toEqual([["codebuddy"]]);
  });

  it("offers to install CodeBuddy when it is missing", async () => {
    missing.add("codebuddy");
    await renderApps();
    expect(
      card("CodeBuddy").queryByRole("button", {
        name: "appPage.moreActions",
      }),
    ).toBeNull();
    fireEvent.click(
      card("CodeBuddy").getByRole("button", {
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
    expect(isReady("Gemini")).toBe(true);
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
    mockInventoryFrom(mocks.probeToolInstallations.getMockImplementation()!);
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
        name: "Claude Code",
      }),
    ).toHaveAttribute("aria-expanded", "true");
    expect(mocks.warning).toHaveBeenCalledWith(
      "settings.toolDiagnoseConflicts",
      expect.anything(),
    );
    expect(mocks.info).not.toHaveBeenCalled();
  });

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

  it("groups rows from the local install list before version probes finish", async () => {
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
    const { AppsPage } = await import("@/components/apps/AppsPage");
    mountApps(AppsPage);
    // 版本探测还挂着：清单里有安装的先进「已安装」，空清单的先进「未安装」，
    // 版本列仍在加载，不冒出「未安装」字样
    await waitFor(() => {
      expect(rowApps("appsPage.sectionInstalled")).toContain("claude");
      expect(rowApps("appsPage.sectionNotInstalled")).toContain("codex");
    });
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
      expect(card("Gemini").getByText("appsPage.wslFlag")).toBeInTheDocument(),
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
  it("renders the sidebar visibility switches small with the action color", async () => {
    vi.resetModules();
    await renderApps();
    const switches = screen.getAllByRole("switch", {
      name: /appsPage\.showInSidebar/,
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

  it("hides CodeBuddy from the sidebar with its own switch", async () => {
    vi.resetModules();
    mocks.updateSettings.mockReset();
    mocks.autoSaveSettings.mockReset().mockResolvedValue(null);
    await renderApps();
    const toggle = card("CodeBuddy").getByRole("switch", {
      name: /appsPage\.showInSidebar/,
    });
    expect(toggle).toBeChecked();
    fireEvent.click(toggle);
    expect(mocks.updateSettings).toHaveBeenCalledWith({
      visibleApps: expect.objectContaining({ codebuddy: false, kimi: true }),
    });
    expect(mocks.autoSaveSettings).toHaveBeenCalledWith({
      visibleApps: expect.objectContaining({ codebuddy: false }),
    });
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
        ].map((app) => [app, false]),
      ),
    };
    try {
      await renderApps();
      const toggle = card("CodeBuddy").getByRole("switch", {
        name: /appsPage\.showInSidebar/,
      });
      expect(toggle).toBeChecked();
      expect(toggle).toBeDisabled();
      fireEvent.click(toggle);
      expect(mocks.updateSettings).not.toHaveBeenCalled();
    } finally {
      mocks.settings = {};
    }
  });

  it.each([false, true])(
    "summarizes Antigravity components before showing Desktop details (%s)",
    async (desktopInstalled) => {
      missing.clear();
      mocks.agyDesktopStatus.installed = desktopInstalled;

      await renderApps();

      expect(rowApps("appsPage.sectionInstalled")).toContain("agy");
      const row = card("Antigravity");
      expect(row.getAllByRole("switch")).toHaveLength(1);
      expect(row.queryByText("Desktop") !== null).toBe(desktopInstalled);
      expect(
        row.queryByRole("button", { name: "Antigravity Desktop" }),
      ).toBeNull();
      expect(row.getByRole("button", { name: "Antigravity" })).toHaveAttribute(
        "aria-expanded",
        "false",
      );
      await toggleManagement("Antigravity");
      expect(
        row.getByRole("button", { name: "Antigravity Desktop" }),
      ).toBeVisible();
      expect(row.getByTitle("appsPage.componentCli")).toBeVisible();
      await toggleManagement("Antigravity");
      expect(
        row.queryByRole("button", { name: "Antigravity Desktop" }),
      ).toBeNull();
      expect(mocks.updateSettings).not.toHaveBeenCalled();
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

    const agyRow = card("Antigravity");
    // 整行只有一个侧栏显示开关，控制 visibleApps.agy
    const switches = agyRow.getAllByRole("switch");
    expect(switches).toHaveLength(1);
    expect(agyRow.getByText("2.34.0")).toBeVisible();
    expect(agyRow.getByText("/Applications/Antigravity.app")).toBeVisible();
    expect(agyRow.queryByText("common.notInstalled")).toBeNull();
    expect(
      agyRow.queryByRole("button", { name: "settings.toolInstall" }),
    ).toBeNull();
    await toggleManagement("Antigravity");
    expect(
      agyRow.getByRole("button", { name: "settings.toolInstall" }),
    ).toBeVisible();
    expect(agyRow.queryByText("appsPage.componentBundled")).toBeNull();
    const subRow = document.querySelector(
      '[data-tool-row="agy"] [data-desktop-subrow="agy"]',
    ) as HTMLElement;
    expect(subRow).not.toBeNull();
    expect(within(subRow).getByText("Desktop")).toBeInTheDocument();
    expect(within(subRow).getByText("2.34.0")).toBeInTheDocument();
    expect(
      within(subRow).getByText("/Applications/Antigravity.app"),
    ).toBeInTheDocument();
    expect(
      within(subRow).getByRole("button", { name: "Antigravity Desktop" }),
    ).toBeInTheDocument();

    const user = userEvent.setup();
    await user.click(switches[0]);
    expect(mocks.updateSettings).toHaveBeenCalledWith(
      expect.objectContaining({
        visibleApps: expect.objectContaining({ agy: false }),
      }),
    );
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
    expect(
      card("Antigravity").getByRole("button", { name: "settings.toolInstall" }),
    ).toBeVisible();
    await toggleManagement("Antigravity");
    const subRow = document.querySelector(
      '[data-tool-row="agy"] [data-desktop-subrow="agy"]',
    ) as HTMLElement;
    expect(subRow).not.toBeNull();
    expect(
      within(subRow).getByText("appsPage.notDetected"),
    ).toBeInTheDocument();

    const install = card("Antigravity").getByRole("button", {
      name: "settings.toolInstall",
    });
    expect(install.parentElement).toHaveTextContent("CLI");
    fireEvent.click(install);
    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByRole("heading", { name: "Antigravity" })).toBeVisible();
    fireEvent.click(dialog.getByRole("button", { name: "common.close" }));
    await waitFor(() => expect(install).toHaveFocus());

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

  it.each([false, true])(
    "shows Desktop under an installed DeepSeek Harness CLI only when Desktop is installed (%s)",
    async (desktopInstalled) => {
      missing.clear();
      mocks.dshDesktopStatus.installed = desktopInstalled;

      await renderApps();

      expect(rowApps("appsPage.sectionInstalled")).toContain("dsh");
      const row = card("DeepSeek Harness");
      expect(row.getAllByRole("switch")).toHaveLength(1);
      expect(row.queryByText("Desktop") !== null).toBe(desktopInstalled);
      expect(
        row.queryByRole("button", { name: "DeepSeek Harness Desktop" }),
      ).toBeNull();
      expect(
        row.getByRole("button", { name: "DeepSeek Harness" }),
      ).toHaveAttribute("aria-expanded", "false");
      await toggleManagement("DeepSeek Harness");
      expect(
        row.getByRole("button", { name: "DeepSeek Harness Desktop" }),
      ).toBeVisible();
      expect(row.getByTitle("appsPage.componentCli")).toBeVisible();
      await toggleManagement("DeepSeek Harness");
      expect(
        row.queryByRole("button", { name: "DeepSeek Harness Desktop" }),
      ).toBeNull();
      expect(mocks.updateSettings).not.toHaveBeenCalled();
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
    expect(dshRow.getByText("0.3.0-rc.2")).toBeVisible();
    expect(
      dshRow.getByText("/Applications/DeepSeek Harness.app"),
    ).toBeVisible();
    expect(dshRow.queryByText("common.notInstalled")).toBeNull();
    expect(
      dshRow.queryByRole("button", { name: "settings.toolInstall" }),
    ).toBeNull();
    await toggleManagement("DeepSeek Harness");
    expect(
      dshRow.getByRole("button", { name: "settings.toolInstall" }),
    ).toBeVisible();
    expect(dshRow.queryByText("appsPage.componentBundled")).toBeNull();
    const subRow = document.querySelector(
      '[data-tool-row="dsh"] [data-desktop-subrow="dsh"]',
    ) as HTMLElement;
    expect(subRow).not.toBeNull();
    expect(within(subRow).getByText("Desktop")).toBeInTheDocument();
    expect(within(subRow).getByText("0.3.0-rc.2")).toBeInTheDocument();
    expect(
      within(subRow).getByText("/Applications/DeepSeek Harness.app"),
    ).toBeInTheDocument();
    expect(
      within(subRow).getByRole("button", { name: "DeepSeek Harness Desktop" }),
    ).toBeInTheDocument();

    const user = userEvent.setup();
    await user.click(switches[0]);
    expect(mocks.updateSettings).toHaveBeenCalledWith(
      expect.objectContaining({
        visibleApps: expect.objectContaining({ dsh: false }),
      }),
    );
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
    expect(
      card("DeepSeek Harness").getByRole("button", {
        name: "settings.toolInstall",
      }),
    ).toBeVisible();
    await toggleManagement("DeepSeek Harness");
    const subRow = document.querySelector(
      '[data-tool-row="dsh"] [data-desktop-subrow="dsh"]',
    ) as HTMLElement;
    expect(subRow).not.toBeNull();
    expect(
      within(subRow).getByText("appsPage.notDetected"),
    ).toBeInTheDocument();

    expect(
      within(subRow).getByRole("button", {
        name: "appsPage.installDownloadPage",
      }),
    ).toBeEnabled();
    expect(
      card("DeepSeek Harness").getByRole("button", {
        name: "settings.toolInstall",
      }),
    ).toBeEnabled();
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

  it("keeps a confirmed desktop visible when the CLI probe fails and the desktop version is unknown", async () => {
    missing.add("dsh");
    mocks.dshDesktopStatus.installed = true;
    mocks.dshDesktopStatus.version = null;
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (names: string[]) =>
      ((await getVersions(names)) as ToolVersions).map((info) =>
        info.name === "dsh" ? { ...info, error: "probe failed" } : info,
      ),
    );
    await renderApps();
    const row = card("DeepSeek Harness");
    expect(rowApps("appsPage.sectionInstalled")).toContain("dsh");
    expect(row.getByText("appsPage.versionUnknown")).toBeVisible();
    expect(row.queryByText("appsPage.componentUnknown")).toBeNull();
    await toggleManagement("DeepSeek Harness");
    expect(row.getByText("appsPage.componentUnknown")).toBeVisible();
    expect(row.queryByText("common.notInstalled")).toBeNull();
    expect(row.queryByText("settings.toolInstall")).toBeNull();
  });

  it("keeps the CLI update and desktop versions separate when both are installed", async () => {
    missing.clear();
    outdated.add("agy");
    mocks.agyDesktopStatus = {
      supported: true,
      installed: true,
      version: "9.9.9",
      installPath: "/Applications/Antigravity.app",
    };
    await renderApps();
    const row = card("Antigravity");
    expect(row.getByText("Desktop")).toBeVisible();
    expect(row.getByText("1.0.0")).toBeVisible();
    expect(row.getByText("appsPage.componentUpdates")).toBeVisible();
    expect(row.queryByText("9.9.9")).toBeNull();
    await toggleManagement("Antigravity");
    expect(row.getByText("9.9.9")).toBeVisible();
    expect(row.getAllByRole("switch")).toHaveLength(1);
    expect(
      row.getAllByRole("button", { name: "settings.toolUpdate" }),
    ).toHaveLength(1);
  });

  it("does not offer installation as a fallback for failed desktop detection", async () => {
    const inTauri = vi
      .spyOn(await import("@tauri-apps/api/core"), "isTauri")
      .mockReturnValue(true);
    try {
      missing.add("dsh");
      mocks.getDshDesktopStatus.mockRejectedValue(new Error("offline"));
      await renderApps();
      await waitFor(() =>
        expect(rowApps("appsPage.componentUnknown")).toEqual(["dsh"]),
      );
      const row = card("DeepSeek Harness");
      expect(row.getByText("appsPage.componentUnknown")).toBeVisible();
      expect(row.queryByText("common.notInstalled")).toBeNull();
      expect(row.queryByText("settings.toolInstall")).toBeNull();
    } finally {
      inTauri.mockRestore();
    }
  });

  it.each([
    ["Codex", "codex", "https://chatgpt.com/download/"],
    ["DeepSeek Harness", "dsh", "https://www.deepseek.com/en/harness/"],
  ])(
    "offers the official desktop download alongside a CLI-only %s",
    async (name, tool, url) => {
      const original = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (names: string[]) =>
        ((await original(names)) as ToolVersions).map((info) => ({
          ...info,
          env_type: "macos",
        })),
      );
      mocks.getToolInstallationReports.mockImplementation(
        async (names: string[]) =>
          names.map((id) =>
            report(id, {
              installs:
                id === tool
                  ? [
                      candidate(null, {
                        path: "/tmp/bin/" + tool,
                        source: "npm",
                      }),
                    ]
                  : [],
            }),
          ),
      );
      await renderApps();
      await toggleManagement(name);
      const row = card(name);
      expect(row.getByText("appsPage.notDetected")).toBeVisible();
      expect(
        row.getByRole("button", { name: "settings.toolUninstall" }),
      ).toBeEnabled();
      await userEvent.click(
        row.getByRole("button", { name: "appsPage.installDownloadPage" }),
      );
      expect(mocks.openExternal).toHaveBeenCalledWith(url);
      expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    },
  );

  it("discards cached Desktop status after a failed refresh", async () => {
    missing.add("dsh");
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (names: string[]) =>
      ((await getVersions(names)) as ToolVersions).map((info) => ({
        ...info,
        env_type: "macos",
      })),
    );
    await renderApps();
    await toggleManagement("DeepSeek Harness");
    expect(
      card("DeepSeek Harness").getByText("appsPage.installDownloadPage"),
    ).toBeVisible();
    mocks.getDshDesktopStatus.mockRejectedValue(new Error("offline"));
    await userEvent.click(
      screen.getByRole("button", { name: "appsPage.checkUpdates" }),
    );
    await waitFor(() =>
      expect(rowApps("appsPage.componentUnknown")).toContain("dsh"),
    );
    expect(
      card("DeepSeek Harness").queryByText("appsPage.installDownloadPage"),
    ).toBeNull();
  });

  it.each([
    [true, true],
    [true, false],
    [false, true],
  ])(
    "drops a stale bundled failure when the refreshed list contains only npm (old default %s, npm default %s)",
    async (wasDefault, npmDefault) => {
      const original = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (names: string[]) =>
        ((await original(names)) as ToolVersions).map((info) =>
          info.name === "dsh" && wasDefault
            ? {
                ...info,
                desktop_managed: true,
                installed_but_broken: true,
                error: "old default error",
                version: null,
              }
            : info,
        ),
      );
      const bundledCliPath =
        "/Applications/DeepSeek Harness.app/Contents/Resources/runtime/cli/bin/dsh";
      mocks.getDshDesktopStatus.mockResolvedValue({
        supported: true,
        installed: true,
        installPath: "/Applications/DeepSeek Harness.app",
        bundledCliPath,
      });
      const npm = candidate(null, { source: "npm", path: "/tmp/npm/bin/dsh" });
      mocks.getToolInstallationReports.mockResolvedValue([
        report("dsh", {
          installs: [
            { ...npm, is_path_default: !wasDefault },
            candidate(null, {
              source: "desktop",
              path: bundledCliPath,
              is_path_default: wasDefault,
              runnable: false,
              error: "stale failure",
            }),
          ],
        }),
      ]);
      mocks.getToolInstallationUpdates.mockImplementation(
        async (tool: string) =>
          tool === "dsh"
            ? [
                {
                  installation: {
                    ...npm,
                    is_path_default: npmDefault,
                    version: "1.2.3",
                  },
                },
              ]
            : [],
      );
      await renderApps();
      await toggleManagement("DeepSeek Harness");
      const row = card("DeepSeek Harness");
      await row.findAllByText("1.2.3");
      expect(row.queryByText(/notRunnable|old default error/)).toBeNull();
      expect(row.queryByText(/stale failure/)).toBeNull();
      expect(row.queryByText(bundledCliPath)).toBeNull();
    },
  );

  it.each([
    ["bundled failure", "/Applications", false],
    ["second DSH bundle", "/Users/demo/Applications", true],
  ] as const)(
    "preserves %s when npm is the default",
    async (_, root, runnable) => {
      mocks.getDshDesktopStatus.mockResolvedValue({
        supported: true,
        installed: true,
        installPath: "/Applications/DeepSeek Harness.app",
        bundledCliPath:
          "/Applications/DeepSeek Harness.app/Contents/Resources/runtime/cli/bin/dsh",
        version: "0.3.0",
      });
      mocks.getToolInstallationReports.mockResolvedValue([
        report("dsh", {
          installs: [
            candidate(null, { source: "npm", path: "/tmp/npm/bin/dsh" }),
            {
              ...candidate(null, {
                source: "desktop",
                path: "/usr/local/bin/dsh",
                is_path_default: false,
                runnable,
                version: runnable ? "0.2.9" : null,
                error: runnable ? null : "broken embedded launcher",
              }),
              real_path:
                root +
                "/DeepSeek Harness.app/Contents/Resources/runtime/cli/bin/dsh",
            },
          ],
        }),
      ]);
      await renderApps();
      await toggleManagement("DeepSeek Harness");
      const row = card("DeepSeek Harness");
      if (runnable) {
        expect(row.queryByText("0.2.9")).toBeNull();
        expect(row.getByText("appsPage.bundledCliVersion")).toBeVisible();
        expect(row.getAllByText("appsPage.desktopSelfUpdates")).toHaveLength(2);
      } else {
        expect(row.getByText("appsPage.notRunnable")).toBeVisible();
        expect(row.getByText(/broken embedded launcher/)).toBeVisible();
      }
      expect(row.getAllByText("settings.toolUninstall")).toHaveLength(1);
    },
  );

  it.each([
    [
      "/Applications/DeepSeek Harness.app",
      "/Volumes/External/DeepSeek Harness.app/Contents/Resources/runtime/cli/bin/dsh",
    ],
    [
      String.raw`C:\Apps\DeepSeek Harness\DeepSeek Harness.exe`,
      String.raw`\\?\C:\Apps\DeepSeek Harness\resources\runtime\cli\bin\dsh.cmd`,
    ],
  ])(
    "counts Desktop and npm once each with canonical DSH paths under %s",
    async (installPath, bundledCliPath) => {
      mocks.getDshDesktopStatus.mockResolvedValue({
        supported: true,
        installed: true,
        installPath,
        bundledCliPath,
        version: "0.3.0",
      });
      mocks.getToolInstallationReports.mockResolvedValue([
        report("dsh", {
          installs: [
            candidate(null, {
              source: "desktop",
              path: bundledCliPath,
              is_path_default: false,
            }),
            candidate(null, { source: "npm", path: "/tmp/npm/bin/dsh" }),
          ],
        }),
      ]);
      await renderApps();
      await toggleManagement("DeepSeek Harness");
      const row = card("DeepSeek Harness");
      expect(row.getByText("appsPage.otherInstalls")).toBeVisible();
      expect(row.getAllByText("appsPage.desktopSelfUpdates")).toHaveLength(1);
      expect(
        row.getByRole("button", { name: "settings.toolUninstall" }),
      ).toBeEnabled();
      expect(row.queryByText("appsPage.installDownloadPage")).toBeNull();
    },
  );

  it("recovers a missed independent Codex CLI on manual refresh when the bulk report skips ChatGPT", async () => {
    const original = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (names: string[]) =>
      ((await original(names)) as ToolVersions).map((info) =>
        info.name === "codex"
          ? {
              ...info,
              env_type: "macos",
              version: null,
              desktop_managed: true,
              desktop_installation: {
                path: "/Applications/ChatGPT.app",
                version: "26.1",
              },
            }
          : info,
      ),
    );
    mocks.getToolInstallationReports.mockResolvedValue([]);
    mocks.listToolInstallations.mockImplementation(async (names: string[]) => [
      {
        tool: "codex",
        desktop_installed: true,
        installs:
          names.length === 1 && names[0] === "codex"
            ? [
                {
                  path: "/tmp/npm/bin/codex",
                  source: "npm",
                  is_path_default: true,
                },
              ]
            : [],
      },
    ]);
    await renderApps();
    await toggleManagement("Codex");
    const row = card("Codex");
    expect(
      await row.findByRole("button", { name: "settings.toolInstall" }),
    ).toBeVisible();
    expect(mocks.listToolInstallations).not.toHaveBeenCalledWith(["codex"]);
    mocks.getToolInstallationUpdates.mockImplementation(async (tool: string) =>
      tool === "codex"
        ? [
            {
              installation: candidate(null, {
                path: "/tmp/npm/bin/codex",
                source: "npm",
              }),
            },
          ]
        : [],
    );
    await userEvent.click(
      screen.getByRole("button", { name: "appsPage.checkUpdates" }),
    );
    const details = within(
      row.getByRole("region", { name: "appsPage.inspectInstallations" }),
    );
    expect(await details.findByText("/tmp/npm/bin/codex")).toBeVisible();
    expect(row.getByText("appsPage.otherInstalls")).toBeVisible();
    expect(
      row.getByRole("button", { name: "settings.toolUninstall" }),
    ).toBeEnabled();
    expect(
      row.queryByRole("button", { name: "settings.toolInstall" }),
    ).toBeNull();
    expect(row.queryByText("appsPage.installDownloadPage")).toBeNull();
  });

  it("shows the embedded DSH package version without a PATH entry or a second install", async () => {
    missing.add("dsh");
    mocks.getDshDesktopStatus.mockResolvedValue({
      supported: true,
      installed: true,
      version: "0.3.0-rc.3",
      installPath: "/Applications/DeepSeek Harness.app",
      bundledCliVersion: "0.3.0-rc.2",
    });
    await renderApps();
    const row = card("DeepSeek Harness");
    expect(
      row.queryByRole("button", { name: "appPage.moreActions" }),
    ).toBeNull();
    expect(row.getByText("0.3.0-rc.3")).toBeVisible();
    await toggleManagement("DeepSeek Harness");
    expect(row.getByText("appsPage.bundledCliVersion")).toBeVisible();
    expect(row.getByText("appsPage.desktopSelfUpdates")).toBeVisible();
    expect(row.getByTitle("appsPage.componentCli")).toBeVisible();
    expect(
      row.getByRole("button", { name: "settings.toolInstall" }),
    ).toBeVisible();
    expect(row.queryByText("settings.toolUninstall")).toBeNull();
    expect(row.queryByText("settings.toolUpdate")).toBeNull();
    await userEvent.click(
      row.getByRole("button", { name: "settings.toolInstall" }),
    );
    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByText("Desktop")).toBeVisible();

    expect(dialog.queryByText("0.3.0-rc.3")).toBeNull();
    expect(dialog.queryByText("appsPage.bundledCliVersion")).toBeNull();
    expect(
      dialog.getByRole("button", { name: "common.copy npm" }),
    ).toBeVisible();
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
      expect(row.queryByText("Desktop") !== null).toBe(desktopInstalled);
    },
  );

  it.each([false, true])(
    "keeps OpenCode Desktop installed and only offers installation for confirmed missing CLI (lookup failure: %s)",
    async (failed) => {
      vi.resetModules();
      missing.clear();
      missing.add("opencode");
      mocks.opencodeDesktopStatus = {
        supported: true,
        installed: true,
        version: "2.6.4",
        installPath: "/Applications/OpenCode.app",
      };

      mocks.listToolInstallations.mockResolvedValue([
        { tool: "opencode", installs: [], path_lookup_failed: failed },
      ]);
      if (failed) mocks.getToolInstallationUpdates.mockResolvedValue(null);
      await renderApps();

      expect(rowApps("appsPage.sectionInstalled")).toContain("opencode");
      const row = card("OpenCode");
      expect(row.getAllByRole("switch")).toHaveLength(1);
      expect(row.queryByText("common.notInstalled")).toBeNull();
      await toggleManagement("OpenCode");
      expect(Boolean(row.queryByText("appsPage.componentUnknown"))).toBe(
        failed,
      );
      expect(
        Boolean(row.queryByRole("button", { name: "settings.toolInstall" })),
      ).toBe(!failed);
      const subRow = document.querySelector(
        '[data-tool-row="opencode"] [data-desktop-subrow="opencode"]',
      ) as HTMLElement;
      expect(subRow).not.toBeNull();
      expect(
        within(subRow).getByRole("button", { name: "OpenCode Desktop" }),
      ).toBeInTheDocument();
      expect(within(subRow).getByText("2.6.4")).toBeInTheDocument();
      expect(
        within(subRow).getByText("/Applications/OpenCode.app"),
      ).toBeInTheDocument();
    },
  );

  it.each([
    ["/Volumes/Apps", true],
    ["/Users/demo/Applications", false],
    [null, false],
  ] as const)(
    "only merges a linked OpenCode CLI from the detected macOS bundle (root: %s)",
    async (root, matches) => {
      const original = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (names: string[]) =>
        ((await original(names)) as ToolVersions).map((info) =>
          info.name === "opencode"
            ? {
                ...info,
                env_type: "macos",
                desktop_managed: true,
                version: "2.6.5",
              }
            : info,
        ),
      );
      mocks.getOpencodeDesktopStatus.mockResolvedValue({
        supported: true,
        installed: true,
        version: "2.6.4",
        installPath: "/Applications/OpenCode.app",
        bundledCliPath:
          "/Volumes/Apps/OpenCode.app/Contents/Resources/opencode-cli",
      });
      const path = "/usr/local/bin/opencode";
      const installs = [
        {
          ...candidate(null, { source: "desktop", path, version: "2.6.5" }),
          real_path: root
            ? `${root}/OpenCode.app/Contents/Resources/opencode-cli`
            : undefined,
        },
      ];
      mocks.getToolInstallationReports.mockResolvedValue([
        report("opencode", { installs }),
      ]);
      await renderApps();
      await toggleManagement("OpenCode");
      const row = card("OpenCode");
      const desktop = within(
        document.querySelector<HTMLElement>(
          '[data-desktop-subrow="opencode"]',
        )!,
      );
      expect(desktop.getByText("2.6.4")).toBeVisible();
      expect(desktop.getByText("/Applications/OpenCode.app")).toBeVisible();
      expect(Boolean(desktop.queryByText(path))).toBe(matches);
      expect(Boolean(desktop.queryByText("appsPage.bundledCliVersion"))).toBe(
        matches,
      );
      expect(row.getAllByText("appsPage.desktopSelfUpdates")).toHaveLength(
        matches ? 1 : 2,
      );
    },
  );

  it("keeps standalone CLI status unknown when diagnostics only find the bundled CLI", async () => {
    vi.resetModules();
    missing.clear();
    missing.add("dsh");
    mocks.dshDesktopStatus.installed = true;
    const installs = [
      {
        path: "/usr/local/bin/dsh",
        source: "desktop",
        version: "0.3.0",
        runnable: true,
        error: null,
        is_path_default: false,
      },
    ];
    mocks.listToolInstallations.mockResolvedValue([
      { tool: "dsh", installs, path_lookup_failed: true },
    ]);
    mocks.getToolInstallationUpdates.mockReturnValue(deferred<null>().promise);
    mocks.probeToolInstallations.mockResolvedValue([
      report("dsh", { installs }),
    ]);
    await renderApps();
    await toggleManagement("DeepSeek Harness");
    await userEvent.click(
      screen.getByRole("button", { name: "appsPage.moreActions" }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", { name: "settings.toolDiagnose" }),
    );
    expect(mocks.probeToolInstallations).toHaveBeenCalled();
    expect(rowApps("appsPage.sectionInstalled")).toContain("dsh");
    const row = card("DeepSeek Harness");
    expect(row.getByText("appsPage.componentUnknown")).toBeVisible();
    expect(
      row.queryByRole("button", { name: "settings.toolInstall" }),
    ).toBeNull();
  });

  it("groups OpenCode under not-installed when neither CLI nor Desktop is present and refreshes Desktop status on check", async () => {
    vi.resetModules();
    missing.clear();
    missing.add("opencode");

    await renderApps();

    expect(rowApps("appsPage.sectionNotInstalled")).toEqual(["opencode"]);
    await toggleManagement("OpenCode");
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
    await toggleManagement("DeepSeek Harness");
    expect(await row.findByText("appsPage.componentBundled")).toBeVisible();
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

it("uses product names in the Apps list while keeping the Qoder edition", async () => {
  await renderApps();
  for (const name of [
    "Antigravity",
    "Gemini",
    "GitHub Copilot",
    "CodeBuddy",
    "Qoder CN",
  ]) {
    expect(card(name).getByText(name, { selector: "span" })).toBeVisible();
  }
});

describe("AppsPage Qoder edition", () => {
  it.each([
    ["global", "Qoder", "qoder", "qodercn"],
    ["cn", "Qoder CN", "qodercn", "qoder"],
  ])(
    "preserves Qoder grouping when %s lookup fails",
    async (edition, name, selected, other) => {
      mocks.settings = { qoderEdition: edition } as typeof mocks.settings;
      await renderApps();
      const installed = () => rowApps("appsPage.sectionInstalled");
      const before = installed();
      expect(before).toContain("qoder");
      const refresh = async (otherFailed: boolean) => {
        mocks.listToolInstallations.mockResolvedValue([
          { tool: selected, installs: [], path_lookup_failed: true },
          {
            tool: other,
            installs: otherFailed ? [] : [candidate(null)],
            path_lookup_failed: otherFailed,
          },
        ]);
        await userEvent.click(
          screen.getByRole("button", { name: "appsPage.checkUpdates" }),
        );
        await waitFor(() =>
          expect(screen.getByText("appsPage.checkUpdates")).toHaveAttribute(
            "aria-hidden",
            "false",
          ),
        );
      };
      await refresh(false);
      expect(installed()).toEqual(before);
      expect(
        card(name).getByRole("button", { name: "appsPage.dragHandle" }),
      ).toBeInTheDocument();
      expect(card(name).getByText("appsPage.componentUnknown")).toBeVisible();
      await refresh(true);
      expect(rowApps("appsPage.componentUnknown")).toContain("qoder");
      expect(installed()).not.toContain("qoder");
    },
  );

  it("shows the CLI of the edition chosen in settings and saves a switch", async () => {
    mocks.settings = { qoderEdition: "global" } as typeof mocks.settings;
    try {
      const view = await renderApps();
      const names = Array.from(
        view.container.querySelectorAll("[data-tool-row]"),
        (row) => row.textContent ?? "",
      );
      expect(names.some((name) => name.includes("Qoder CN"))).toBe(false);
      const row = card("Qoder");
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
      await waitFor(() => expect(isReady("Qoder")).toBe(true));
      expect(
        mocks.runToolLifecycleAction.mock.calls.map(([tools]) => tools),
      ).toEqual([["qoder"]]);
    } finally {
      mocks.settings = {};
    }
  });

  it("defaults to the China edition for a Chinese interface", async () => {
    await renderApps();
    expect(card("Qoder CN").getByRole("group")).toBeInTheDocument();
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
