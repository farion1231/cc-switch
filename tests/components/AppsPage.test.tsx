import {
  act,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { DndContextProps, DragEndEvent } from "@dnd-kit/core";
import { APP_IDS } from "@/config/appSpecs";
import {
  card,
  createToolState,
  deferred,
  isReady,
  mountApps,
  registerScrollIntoViewStub,
  renderApps,
  report,
  resetAppsPageMocks,
  updateAllButton,
  updateButton,
} from "./appsPageTestHelpers";

const mocks = vi.hoisted(() => ({
  getToolVersions: vi.fn(),
  getConfigStatus: vi.fn(async (_app?: string) => ({
    exists: true,
    path: "/home/me/.workbuddy",
  })),
  isDesktopAppInstalled: vi.fn(async () => true),
  getAgyDesktopStatus: vi.fn(async () => ({
    supported: true,
    installed: false,
    version: null as string | null,
    installPath: null as string | null,
    dataDirExists: false,
  })),
  getOmoDesktopStatus: vi.fn(async () => ({
    supported: true,
    installed: false,
    version: null as string | null,
    installPath: null as string | null,
  })),
  openExternal: vi.fn(),
  probeToolInstallations: vi.fn(),
  listToolInstallations: vi.fn(),
  runToolLifecycleAction: vi.fn(),
  prepareToolUninstall: vi.fn(),
  copyText: vi.fn(),
  info: vi.fn(),
  success: vi.fn(),
  warning: vi.fn(),
  error: vi.fn(),
  settings: {} as {
    visibleApps?: Record<string, boolean>;
    appOrder?: string[];
  },
  updateSettings: vi.fn(),
  autoSaveSettings: vi.fn(async () => null),
  dragEndHandlers: [] as ((event: DragEndEvent) => void)[],
  desktopStatus: { supported: true, installed: true, configured: true },
  agyDesktopStatus: {
    supported: true,
    installed: false,
    version: null as string | null,
    installPath: null as string | null,
    dataDirExists: false,
  },
  omoDesktopStatus: {
    supported: true,
    installed: false,
    version: null as string | null,
    installPath: null as string | null,
  },
}));

vi.mock("@/lib/api", () => ({ settingsApi: mocks }));
vi.mock("@/lib/api/providers", () => ({
  providersApi: {
    getClaudeDesktopStatus: async () => mocks.desktopStatus,
  },
}));
vi.mock("@/hooks/useSettings", () => ({
  useSettings: () => ({
    settings: mocks.settings,
    updateSettings: mocks.updateSettings,
    autoSaveSettings: mocks.autoSaveSettings,
  }),
}));
vi.mock("@dnd-kit/core", async () => {
  const actual =
    await vi.importActual<typeof import("@dnd-kit/core")>("@dnd-kit/core");
  return {
    ...actual,
    DndContext: (props: DndContextProps) => {
      if (props.onDragEnd) mocks.dragEndHandlers.push(props.onDragEnd);
      return <actual.DndContext {...props} />;
    },
  };
});
vi.mock("sonner", () => ({ toast: mocks }));
vi.mock("@/lib/clipboard", () => ({ copyText: mocks.copyText }));

const state = createToolState();
const { outdated, missing } = state;

/** 某一组里各行的应用 ID，按显示顺序。 */
function rowApps(region: string) {
  return Array.from(
    screen
      .getByRole("region", { name: region })
      .querySelectorAll<HTMLElement>("[data-tool-row]"),
    (row) => row.dataset.toolRow,
  );
}

registerScrollIntoViewStub();

beforeEach(() => {
  resetAppsPageMocks(mocks, state);
});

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
      ...APP_IDS.filter(
        (app) => !["claude", "claude-desktop", "codex"].includes(app),
      ),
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

  it("lists CodeBuddy after WorkBuddy, like the sidebar, and upgrades it on its own", async () => {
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
    await waitFor(() =>
      expect(
        mocks.runToolLifecycleAction.mock.calls.map(([tools]) => tools),
      ).toEqual([["codebuddy"]]),
    );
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

    // 冲突列表直接在行里展开，入口「另有 1 处安装」也刷新出来，并有一条提示
    expect(
      await card("Claude Code").findByText("/opt/homebrew/bin/claude"),
    ).toBeInTheDocument();
    expect(
      card("Claude Code").getByRole("button", {
        name: /appsPage\.otherInstalls/,
      }),
    ).toHaveAttribute("aria-expanded", "true");
    expect(mocks.warning).toHaveBeenCalledWith(
      "settings.toolDiagnoseConflicts",
      expect.anything(),
    );
    expect(mocks.info).not.toHaveBeenCalled();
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
    expect(card("Codex").queryByText("appsPage.notDetected")).toBeNull();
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
    expect(
      await card("Gemini CLI").findByText("appsPage.wslFlag"),
    ).toBeInTheDocument();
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

  it("gives WorkBuddy only the sidebar switch, like Claude Desktop", async () => {
    vi.resetModules();
    await renderApps();
    const row = screen
      .getByText("WorkBuddy", { selector: "span" })
      .closest("[data-tool-row]") as HTMLElement;
    expect(row).not.toBeNull();
    expect(within(row).getByRole("switch")).toBeInTheDocument();
    // 和 Claude Desktop 一样：接入状态 + 说明，没有操作按钮
    expect(
      await within(row).findByText("appsPage.desktopConnected"),
    ).toBeInTheDocument();
    expect(mocks.getConfigStatus).toHaveBeenCalledWith("workbuddy");
    // 除了「已安装」组的拖动把手，行内按钮是说明问号和版本切换两个选项
    expect(
      within(row)
        .getAllByRole("button")
        .filter(
          (button) =>
            button.getAttribute("aria-label") !== "appsPage.dragHandle",
        ),
    ).toEqual([
      within(row).getByRole("button", { name: "WorkBuddy" }),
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
          "omo-native",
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
      dataDirExists: true,
    };
    mocks.settings = { visibleApps: { claude: true, agy: true } };

    await renderApps();

    // 仅安装桌面版时：Antigravity 共用行归入「已安装」，不拆成独立行
    expect(rowApps("appsPage.sectionInstalled")).toContain("agy");
    expect(
      screen.queryByRole("region", { name: "appsPage.sectionNotInstalled" }),
    ).toBeNull();

    const agyRow = card("Antigravity CLI");
    // 整行只有一个侧栏显示开关，控制 visibleApps.agy
    const switches = agyRow.getAllByRole("switch");
    expect(switches).toHaveLength(1);
    // CLI 未安装仍保留安装入口，下方挂载 Antigravity Desktop 本机探测结果
    expect(
      agyRow.getByRole("button", { name: "settings.toolInstall" }),
    ).toBeInTheDocument();
    const subRow = document.querySelector(
      '[data-tool-row="agy"] [data-agy-desktop-subrow]',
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
      dataDirExists: false,
    };

    await renderApps();

    expect(rowApps("appsPage.sectionNotInstalled")).toEqual(["agy"]);
    const subRow = document.querySelector(
      '[data-tool-row="agy"] [data-agy-desktop-subrow]',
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

  it("installs the missing OmO Native CLI through the shared lifecycle action", async () => {
    missing.add("omo-native");
    await renderApps();

    const row = card("OmO Native CLI");
    expect(rowApps("appsPage.sectionNotInstalled")).toContain("omo-native");
    expect(
      row.getByRole("button", { name: "settings.toolInstall" }),
    ).toBeEnabled();
    await userEvent.click(
      row.getByRole("button", { name: "settings.toolInstall" }),
    );
    await waitFor(() =>
      expect(
        mocks.runToolLifecycleAction.mock.calls.map(([names]) => names),
      ).toContainEqual(["omo-native"]),
    );
  });

  it("shows a separate Desktop download action when OmO Desktop is absent", async () => {
    missing.add("omo-native");
    await renderApps();

    const subRow = document.querySelector(
      '[data-tool-row="omo-native"] [data-omo-desktop-subrow]',
    ) as HTMLElement;
    expect(within(subRow).getByText("common.notInstalled")).toBeInTheDocument();
    await userEvent.click(
      within(subRow).getByRole("button", {
        name: "appsPage.desktopInstall",
      }),
    );
    expect(mocks.openExternal).toHaveBeenCalledWith(
      "https://get.omo.dev/desktop/stable/",
    );
  });

  it("shows OmO Desktop version and path independently from CLI state", async () => {
    missing.add("omo-native");
    mocks.omoDesktopStatus = {
      supported: true,
      installed: true,
      version: "1.2.3",
      installPath: "/Applications/OmO Desktop.app",
    };
    await renderApps();

    expect(rowApps("appsPage.sectionInstalled")).toContain("omo-native");
    const subRow = document.querySelector(
      '[data-tool-row="omo-native"] [data-omo-desktop-subrow]',
    ) as HTMLElement;
    expect(within(subRow).getByText("1.2.3")).toBeInTheDocument();
    expect(
      within(subRow).getByText("/Applications/OmO Desktop.app"),
    ).toBeInTheDocument();
    expect(
      card("OmO Native CLI").getByRole("button", {
        name: "settings.toolInstall",
      }),
    ).toBeInTheDocument();
  });

  it("keeps OmO grouping unknown until CLI and Desktop status settle", async () => {
    missing.add("omo-native");
    const desktop = deferred<{
      supported: boolean;
      installed: boolean;
      version: string | null;
      installPath: string | null;
    }>();
    mocks.getOmoDesktopStatus.mockReturnValue(desktop.promise);
    const { AppsPage } = await import("@/components/apps/AppsPage");
    const view = mountApps(AppsPage);

    expect(rowApps("appsPage.columnApp")).toContain("omo-native");
    expect(
      screen.queryByRole("region", {
        name: "appsPage.sectionNotInstalled",
      }),
    ).toBeNull();
    await act(async () => desktop.resolve(mocks.omoDesktopStatus));
    await waitFor(() =>
      expect(rowApps("appsPage.sectionNotInstalled")).toContain("omo-native"),
    );
    view.unmount();
  });

  it("keeps OmO group unknown and offers retry when Desktop status fails", async () => {
    missing.add("omo-native");
    mocks.getOmoDesktopStatus.mockRejectedValue(new Error("IPC failed"));
    await renderApps();

    expect(
      screen.queryByRole("region", {
        name: "appsPage.sectionNotInstalled",
      }),
    ).toBeNull();
    const subRow = document.querySelector(
      '[data-tool-row="omo-native"] [data-omo-desktop-subrow]',
    ) as HTMLElement;
    expect(
      within(subRow).getByRole("button", {
        name: "appsPage.desktopStatusRetry",
      }),
    ).toBeInTheDocument();
    expect(within(subRow).queryByText("common.notInstalled")).toBeNull();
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

  it("defaults to the China edition for a Chinese interface", async () => {
    await renderApps();
    expect(card("Qoder CLI CN").getByRole("group")).toBeInTheDocument();
  });
});

describe("AppsPage WorkBuddy edition", () => {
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
