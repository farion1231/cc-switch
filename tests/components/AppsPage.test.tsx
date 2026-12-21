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
        expect(pendingIds.slice(0, 3)).toEqual(["codex", "qoder", "claude"]);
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
    expect(codebuddy + 2).toBe(names.length - 1);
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

    // 冲突诊断结果直接平铺为树状子行，不重复显示路径也不再提供折叠按钮
    const claudeRow = card("Claude Code");
    expect(claudeRow.getAllByText("/usr/local/bin/claude")).toHaveLength(1);
    expect(claudeRow.getAllByText("/opt/homebrew/bin/claude")).toHaveLength(1);
    expect(
      claudeRow.queryByRole("button", { name: "appsPage.otherInstalls" }),
    ).toBeNull();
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
    const toggle = card("CodeBuddy CLI").getByRole("switch", {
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
      const toggle = card("CodeBuddy CLI").getByRole("switch", {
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
    "shows CLI and Desktop tree sub-rows under an installed Antigravity only when Desktop is installed (%s)",
    async (desktopInstalled) => {
      missing.clear();
      mocks.agyDesktopStatus.installed = desktopInstalled;
      mocks.agyDesktopStatus.version = desktopInstalled ? "2.34.0" : null;

      await renderApps();

      expect(rowApps("appsPage.sectionInstalled")).toContain("agy");
      const row = card("Antigravity");
      expect(row.getAllByRole("switch")).toHaveLength(1);
      expect(row.queryByText("common.notInstalled")).toBeNull();
      const glyphs = document.querySelectorAll(
        '[data-tool-row="agy"] [data-app-glyph="agy"]',
      );
      expect(glyphs).toHaveLength(1);
      expect(glyphs[0]).not.toHaveAttribute("data-app-glyph-badge");
      expect(
        row.getByRole("button", { name: "Antigravity Desktop" }),
      ).toBeInTheDocument();
      const cliSubRow = document.querySelector(
        '[data-tool-row="agy"] [data-cli-subrow="agy"]',
      ) as HTMLElement | null;
      const desktopSubRow = document.querySelector(
        '[data-tool-row="agy"] [data-desktop-subrow="agy"]',
      ) as HTMLElement | null;
      if (desktopInstalled) {
        expect(cliSubRow).not.toBeNull();
        expect(within(cliSubRow!).getByText("CLI")).toBeInTheDocument();
        expect(desktopSubRow).not.toBeNull();
        expect(within(desktopSubRow!).getByText("Desktop")).toBeInTheDocument();
        expect(within(desktopSubRow!).getByText("2.34.0")).toBeInTheDocument();
      } else {
        expect(cliSubRow).toBeNull();
        expect(desktopSubRow).toBeNull();
      }
    },
  );

  it("renders Antigravity CLI and Desktop tree sub-rows when only Desktop is installed and shares the single sidebar switch", async () => {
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
    const glyphs = document.querySelectorAll(
      '[data-tool-row="agy"] [data-app-glyph="agy"]',
    );
    expect(glyphs).toHaveLength(1);
    expect(glyphs[0]).not.toHaveAttribute("data-app-glyph-badge");
    // CLI 未安装保留安装入口，状态只在 CLI 子行显示
    const cliSubRow = document.querySelector(
      '[data-tool-row="agy"] [data-cli-subrow="agy"]',
    ) as HTMLElement;
    expect(cliSubRow).not.toBeNull();
    expect(within(cliSubRow).getByText("CLI")).toBeInTheDocument();
    expect(
      within(cliSubRow).getByText("common.notInstalled"),
    ).toBeInTheDocument();
    expect(
      within(cliSubRow).getByRole("button", { name: "settings.toolInstall" }),
    ).toBeInTheDocument();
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
    const agyRow = card("Antigravity");
    expect(agyRow.getByText("common.notInstalled")).toBeInTheDocument();
    expect(
      agyRow.getByRole("button", { name: "settings.toolInstall" }),
    ).toBeInTheDocument();
    expect(
      agyRow.getByRole("button", { name: "Antigravity Desktop" }),
    ).toBeInTheDocument();
    expect(
      document.querySelector('[data-tool-row="agy"] [data-desktop-subrow]'),
    ).toBeNull();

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

  it("merges Antigravity Desktop-bundled CLI into the Desktop sub-row while keeping standalone CLI separate", async () => {
    missing.clear();
    mocks.agyDesktopStatus = {
      supported: true,
      installed: true,
      version: "2.42.0",
      installPath:
        "C:\\Users\\me\\AppData\\Local\\Programs\\antigravity\\Antigravity.exe",
    };
    const psPath = "C:\\Users\\me\\AppData\\Local\\agy\\bin\\agy.exe";
    const desktopCliPath = "C:\\Users\\me\\.gemini\\bin\\agy.exe";
    mockToolInstallations("agy", [
      candidate(null, {
        source: "powershell",
        path: psPath,
        version: "1.6.1",
        is_path_default: true,
      }),
      candidate(null, {
        source: "desktop",
        path: desktopCliPath,
        version: "1.6.1",
        is_path_default: false,
      }),
    ]);

    await renderApps();

    const agyRow = card("Antigravity");
    expect(
      agyRow.queryByRole("button", { name: "appsPage.otherInstalls" }),
    ).toBeNull();
    expect(agyRow.getAllByText(psPath)).toHaveLength(1);
    expect(agyRow.getAllByText(desktopCliPath)).toHaveLength(1);
    expect(
      agyRow.getAllByText(mocks.agyDesktopStatus.installPath!),
    ).toHaveLength(1);

    const cliBranches = document.querySelectorAll(
      '[data-tool-row="agy"] [data-cli-subrow="agy"]',
    );
    expect(cliBranches).toHaveLength(1);
    const psBranch = cliBranches[0] as HTMLElement;
    const desktopBranch = document.querySelector(
      '[data-tool-row="agy"] [data-desktop-subrow="agy"]',
    ) as HTMLElement;
    expect(desktopBranch).not.toBeNull();
    expect(within(psBranch).getByText("PowerShell")).toBeInTheDocument();
    expect(within(psBranch).getByText(psPath)).toBeInTheDocument();
    expect(
      within(psBranch).getByRole("button", { name: "appPage.moreActions" }),
    ).toBeInTheDocument();
    expect(within(desktopBranch).getByText("Desktop")).toBeInTheDocument();
    expect(within(desktopBranch).getByText("2.42.0")).toBeInTheDocument();
    expect(
      within(desktopBranch).getByText("appsPage.bundledCliVersion"),
    ).toBeInTheDocument();
    expect(within(desktopBranch).getByText(desktopCliPath)).toBeInTheDocument();
    expect(
      within(desktopBranch).getByText("appsPage.desktopSelfUpdates"),
    ).toBeInTheDocument();
    expect(
      within(desktopBranch).queryByRole("button", {
        name: "appPage.moreActions",
      }),
    ).toBeNull();
  });

  it.each([false, true])(
    "shows CLI and Desktop tree sub-rows under an installed DeepSeek Harness only when Desktop is installed (%s)",
    async (desktopInstalled) => {
      missing.clear();
      mocks.dshDesktopStatus.installed = desktopInstalled;
      mocks.dshDesktopStatus.version = desktopInstalled ? "0.3.0-rc.2" : null;

      await renderApps();

      expect(rowApps("appsPage.sectionInstalled")).toContain("dsh");
      const row = card("DeepSeek Harness");
      expect(row.getAllByRole("switch")).toHaveLength(1);
      expect(row.queryByText("common.notInstalled")).toBeNull();
      const glyphs = document.querySelectorAll(
        '[data-tool-row="dsh"] [data-app-glyph="dsh"]',
      );
      expect(glyphs).toHaveLength(1);
      expect(glyphs[0]).not.toHaveAttribute("data-app-glyph-badge");
      expect(
        row.getByRole("button", { name: "DeepSeek Harness Desktop" }),
      ).toBeInTheDocument();
      const cliSubRow = document.querySelector(
        '[data-tool-row="dsh"] [data-cli-subrow="dsh"]',
      ) as HTMLElement | null;
      const desktopSubRow = document.querySelector(
        '[data-tool-row="dsh"] [data-desktop-subrow="dsh"]',
      ) as HTMLElement | null;
      if (desktopInstalled) {
        expect(cliSubRow).not.toBeNull();
        expect(within(cliSubRow!).getByText("CLI")).toBeInTheDocument();
        expect(desktopSubRow).not.toBeNull();
        expect(within(desktopSubRow!).getByText("Desktop")).toBeInTheDocument();
        expect(
          within(desktopSubRow!).getByText("0.3.0-rc.2"),
        ).toBeInTheDocument();
      } else {
        expect(cliSubRow).toBeNull();
        expect(desktopSubRow).toBeNull();
      }
    },
  );

  it("renders DeepSeek Harness CLI and Desktop tree sub-rows when only Desktop is installed and shares the single sidebar switch", async () => {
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
    const glyphs = document.querySelectorAll(
      '[data-tool-row="dsh"] [data-app-glyph="dsh"]',
    );
    expect(glyphs).toHaveLength(1);
    expect(glyphs[0]).not.toHaveAttribute("data-app-glyph-badge");
    const cliSubRow = document.querySelector(
      '[data-tool-row="dsh"] [data-cli-subrow="dsh"]',
    ) as HTMLElement;
    expect(cliSubRow).not.toBeNull();
    expect(within(cliSubRow).getByText("CLI")).toBeInTheDocument();
    expect(
      within(cliSubRow).getByText("common.notInstalled"),
    ).toBeInTheDocument();
    expect(
      within(cliSubRow).getByRole("button", { name: "settings.toolInstall" }),
    ).toBeInTheDocument();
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
    const dshRow = card("DeepSeek Harness");
    expect(dshRow.getByText("common.notInstalled")).toBeInTheDocument();
    expect(
      dshRow.getByRole("button", { name: "settings.toolInstall" }),
    ).toBeInTheDocument();
    expect(
      dshRow.getByRole("button", { name: "DeepSeek Harness Desktop" }),
    ).toBeInTheDocument();
    expect(
      document.querySelector('[data-tool-row="dsh"] [data-desktop-subrow]'),
    ).toBeNull();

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
    expect(await row.findByText("appsPage.notRunnable")).toBeVisible();
    expect(
      document.querySelector('[data-tool-row="dsh"] [data-cli-subrow="dsh"]'),
    ).toBeNull();
    const desktopSubRow = document.querySelector(
      '[data-tool-row="dsh"] [data-desktop-subrow="dsh"]',
    ) as HTMLElement;
    expect(desktopSubRow).not.toBeNull();
    expect(
      within(desktopSubRow).getByRole("button", {
        name: "DeepSeek Harness Desktop",
      }),
    ).toBeVisible();
    expect(within(desktopSubRow).getByText("/usr/local/bin/dsh")).toBeVisible();
    expect(
      within(desktopSubRow).getByText("appsPage.desktopSelfUpdates"),
    ).toBeVisible();
    expect(
      within(desktopSubRow).getByText(/dsh exited with code 1/),
    ).toBeVisible();
    expect(
      row.queryByRole("button", {
        name: /settings\.tool(Install|Update|Uninstall)/,
      }),
    ).toBeNull();
  });

  it.each([
    ["agy", "Antigravity CLI", "windows"],
    ["agy", "Antigravity CLI", "wsl"],
    ["dsh", "DeepSeek Harness", "windows"],
    ["dsh", "DeepSeek Harness", "wsl"],
    ["opencode", "OpenCode", "windows"],
    ["opencode", "OpenCode", "wsl"],
  ] as const)(
    "does not mark %s CLI as already installed in the install dialog when only Desktop is installed on %s",
    async (tool, buttonName, env_type) => {
      const platform = vi
        .spyOn(navigator, "userAgent", "get")
        .mockReturnValue("Windows NT 10.0");
      missing.clear();
      missing.add(tool);
      if (tool === "agy") mocks.agyDesktopStatus.installed = true;
      if (tool === "dsh") mocks.dshDesktopStatus.installed = true;
      if (tool === "opencode") mocks.opencodeDesktopStatus.installed = true;
      const getVersions = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
        ((await getVersions(tools)) as ToolVersions).map((item) =>
          item.name === tool
            ? {
                ...item,
                env_type,
                wsl_distro: env_type === "wsl" ? "Ubuntu" : null,
              }
            : item,
        ),
      );
      try {
        const user = userEvent.setup();
        await renderApps();
        const dialog = await openInstallCommands(user);
        await user.click(dialog.getByRole("button", { name: buttonName }));
        if (env_type === "wsl")
          await user.click(dialog.getByRole("button", { name: "WSL" }));
        expect(
          dialog.queryByText("appsPage.installAlreadyInstalled"),
        ).toBeNull();
      } finally {
        platform.mockRestore();
      }
    },
  );

  it.each([false, true])(
    "shows CLI and Desktop tree sub-rows under an installed OpenCode only when Desktop is installed (%s)",
    async (desktopInstalled) => {
      missing.clear();
      mocks.opencodeDesktopStatus.installed = desktopInstalled;
      mocks.opencodeDesktopStatus.version = desktopInstalled ? "2.6.4" : null;

      await renderApps();

      expect(rowApps("appsPage.sectionInstalled")).toContain("opencode");
      const row = card("OpenCode");
      expect(row.getAllByRole("switch")).toHaveLength(1);
      expect(row.queryByText("common.notInstalled")).toBeNull();
      const glyphs = document.querySelectorAll(
        '[data-tool-row="opencode"] [data-app-glyph="opencode"]',
      );
      expect(glyphs).toHaveLength(1);
      expect(glyphs[0]).not.toHaveAttribute("data-app-glyph-badge");
      expect(
        row.getByRole("button", { name: "OpenCode Desktop" }),
      ).toBeInTheDocument();
      const cliSubRow = document.querySelector(
        '[data-tool-row="opencode"] [data-cli-subrow="opencode"]',
      ) as HTMLElement | null;
      const desktopSubRow = document.querySelector(
        '[data-tool-row="opencode"] [data-desktop-subrow="opencode"]',
      ) as HTMLElement | null;
      if (desktopInstalled) {
        expect(cliSubRow).not.toBeNull();
        expect(within(cliSubRow!).getByText("CLI")).toBeInTheDocument();
        expect(desktopSubRow).not.toBeNull();
        expect(within(desktopSubRow!).getByText("Desktop")).toBeInTheDocument();
        expect(within(desktopSubRow!).getByText("2.6.4")).toBeInTheDocument();
      } else {
        expect(cliSubRow).toBeNull();
        expect(desktopSubRow).toBeNull();
      }
    },
  );

  it("renders OpenCode CLI and Desktop tree sub-rows when only Desktop is installed and shares the single sidebar switch", async () => {
    vi.resetModules();
    missing.clear();
    missing.add("opencode");
    mocks.opencodeDesktopStatus = {
      supported: true,
      installed: true,
      version: "2.6.4",
      installPath:
        "C:\\Users\\me\\AppData\\Local\\Programs\\ai.opencode.desktop\\opencode-desktop.exe",
    };
    mocks.settings = { visibleApps: { claude: true, opencode: true } };

    await renderApps();

    expect(rowApps("appsPage.sectionInstalled")).toContain("opencode");
    expect(
      screen.queryByRole("region", { name: "appsPage.sectionNotInstalled" }),
    ).toBeNull();

    const opencodeRow = card("OpenCode");
    const switches = opencodeRow.getAllByRole("switch");
    expect(switches).toHaveLength(1);
    const glyphs = document.querySelectorAll(
      '[data-tool-row="opencode"] [data-app-glyph="opencode"]',
    );
    expect(glyphs).toHaveLength(1);
    expect(glyphs[0]).not.toHaveAttribute("data-app-glyph-badge");
    const cliSubRow = document.querySelector(
      '[data-tool-row="opencode"] [data-cli-subrow="opencode"]',
    ) as HTMLElement;
    expect(cliSubRow).not.toBeNull();
    expect(within(cliSubRow).getByText("CLI")).toBeInTheDocument();
    expect(
      within(cliSubRow).getByText("common.notInstalled"),
    ).toBeInTheDocument();
    expect(
      within(cliSubRow).getByRole("button", { name: "settings.toolInstall" }),
    ).toBeInTheDocument();
    const subRow = document.querySelector(
      '[data-tool-row="opencode"] [data-desktop-subrow="opencode"]',
    ) as HTMLElement;
    expect(subRow).not.toBeNull();
    expect(within(subRow).getByText("Desktop")).toBeInTheDocument();
    expect(within(subRow).getByText("2.6.4")).toBeInTheDocument();
    expect(
      within(subRow).getByText(
        "C:\\Users\\me\\AppData\\Local\\Programs\\ai.opencode.desktop\\opencode-desktop.exe",
      ),
    ).toBeInTheDocument();
    expect(
      within(subRow).getByRole("button", { name: "OpenCode Desktop" }),
    ).toBeInTheDocument();

    const user = userEvent.setup();
    await user.click(switches[0]);
    expect(mocks.updateSettings).toHaveBeenCalledWith(
      expect.objectContaining({
        visibleApps: expect.objectContaining({ opencode: false }),
      }),
    );
  });

  it("groups OpenCode under not-installed when neither CLI nor Desktop is present and refreshes Desktop status on check", async () => {
    vi.resetModules();
    missing.clear();
    missing.add("opencode");
    mocks.opencodeDesktopStatus = {
      supported: true,
      installed: false,
      version: null,
      installPath: null,
    };

    await renderApps();

    expect(rowApps("appsPage.sectionNotInstalled")).toEqual(["opencode"]);
    const opencodeRow = card("OpenCode");
    expect(opencodeRow.getByText("common.notInstalled")).toBeInTheDocument();
    expect(
      opencodeRow.getByRole("button", { name: "settings.toolInstall" }),
    ).toBeInTheDocument();
    expect(
      opencodeRow.getByRole("button", { name: "OpenCode Desktop" }),
    ).toBeInTheDocument();
    expect(
      document.querySelector(
        '[data-tool-row="opencode"] [data-desktop-subrow]',
      ),
    ).toBeNull();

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

  it("reports a broken CLI bundled with OpenCode Desktop without offering to change it", async () => {
    missing.clear();
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await getVersions(tools)) as ToolVersions).map((tool) =>
        tool.name === "opencode"
          ? {
              ...tool,
              version: null,
              latest_version: null,
              installed_but_broken: true,
              error: "opencode-cli exited with code 1",
            }
          : tool,
      ),
    );
    mocks.getToolInstallationReports.mockImplementation(
      async (tools: string[]) =>
        tools.map((tool) =>
          tool === "opencode"
            ? {
                ...report(tool),
                unmanaged: true,
                update_plan: null,
                installs: [
                  {
                    path: "/usr/share/opencode/opencode-cli",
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

    const row = card("OpenCode");
    expect(await row.findByText("appsPage.notRunnable")).toBeVisible();
    expect(
      document.querySelector(
        '[data-tool-row="opencode"] [data-cli-subrow="opencode"]',
      ),
    ).toBeNull();
    const desktopSubRow = document.querySelector(
      '[data-tool-row="opencode"] [data-desktop-subrow="opencode"]',
    ) as HTMLElement;
    expect(desktopSubRow).not.toBeNull();
    expect(
      within(desktopSubRow).getByRole("button", {
        name: "OpenCode Desktop",
      }),
    ).toBeVisible();
    expect(
      within(desktopSubRow).getByText("/usr/share/opencode/opencode-cli"),
    ).toBeVisible();
    expect(
      within(desktopSubRow).getByText("appsPage.desktopSelfUpdates"),
    ).toBeVisible();
    expect(
      within(desktopSubRow).getByText(/opencode-cli exited with code 1/),
    ).toBeVisible();
    expect(
      row.queryByRole("button", {
        name: /settings\.tool(Install|Update|Uninstall)/,
      }),
    ).toBeNull();
  });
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
