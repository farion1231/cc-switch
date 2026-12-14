import {
  act,
  cleanup,
  fireEvent,
  renderHook,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ToolInstallationReport } from "@/lib/api/settings";
import type { DndContextProps, DragEndEvent } from "@dnd-kit/core";
import { emitTauriEvent } from "../msw/tauriMocks";
import {
  candidate,
  card,
  createToolState,
  deferred,
  isReady,
  mountApps,
  registerScrollIntoViewStub,
  renderApps,
  report,
  resetAppsPageMocks,
  uninstallPlan,
  updateAllButton,
  updateButton,
  type ToolVersions,
} from "./appsPageTestHelpers";

const mocks = vi.hoisted(() => ({
  getToolVersions: vi.fn(),
  getConfigStatus: vi.fn(async () => ({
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
const { upgraded, missing, outdated } = state;

registerScrollIntoViewStub();

describe("AppsPage concurrent CLI upgrades", () => {
  beforeEach(() => {
    resetAppsPageMocks(mocks, state);
  });

  it("lets different tools preflight and submit together while blocking duplicate clicks", async () => {
    const claudeProbe = deferred<ToolInstallationReport[]>();
    const codexProbe = deferred<ToolInstallationReport[]>();
    const claudeRun = deferred<void>();
    const codexRun = deferred<void>();
    mocks.probeToolInstallations.mockImplementation(([tool]: string[]) =>
      tool === "claude" ? claudeProbe.promise : codexProbe.promise,
    );
    mocks.runToolLifecycleAction.mockImplementation(
      async ([tool]: string[]) => {
        await (tool === "claude" ? claudeRun.promise : codexRun.promise);
        upgraded.add(tool);
      },
    );
    await renderApps();

    fireEvent.click(updateButton("Claude Code"));
    fireEvent.click(updateButton("Claude Code"));
    expect(updateButton("Claude Code")).toBeDisabled();
    expect(updateButton("Codex")).toBeEnabled();
    fireEvent.click(updateButton("Codex"));
    expect(mocks.probeToolInstallations.mock.calls).toEqual([
      [["claude"]],
      [["codex"]],
    ]);

    await act(async () => {
      claudeProbe.resolve([report("claude")]);
      codexProbe.resolve([report("codex")]);
    });
    expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(2);
    expect(updateButton("Claude Code")).toBeDisabled();
    expect(updateButton("Codex")).toBeDisabled();
    expect(updateButton("Gemini CLI")).toBeEnabled();

    await act(async () => codexRun.resolve());
    expect(isReady("Codex")).toBe(true);
    expect(updateButton("Claude Code")).toBeDisabled();
    await act(async () => claudeRun.resolve());
    expect(isReady("Claude Code")).toBe(true);
    expect(mocks.success).toHaveBeenCalledTimes(2);
  });

  it("submits the remaining tools while a single upgrade is already running", async () => {
    const runs = new Map(
      ["claude", "codex", "gemini"].map((name) => [name, deferred<void>()]),
    );
    mocks.runToolLifecycleAction.mockImplementation(
      async ([tool]: string[]) => {
        await runs.get(tool)!.promise;
        upgraded.add(tool);
      },
    );
    await renderApps();
    fireEvent.click(updateButton("Claude Code"));
    await waitFor(() =>
      expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(1),
    );
    const updateAll = updateAllButton();
    expect(updateAll).toBeEnabled();
    fireEvent.click(updateAll);
    await waitFor(() =>
      expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(3),
    );
    expect(mocks.probeToolInstallations).toHaveBeenNthCalledWith(2, [
      "codex",
      "gemini",
    ]);
    expect(
      mocks.runToolLifecycleAction.mock.calls.map(([tools]) => tools),
    ).toEqual([["claude"], ["codex"], ["gemini"]]);

    await act(async () => {
      runs.get("gemini")!.resolve();
      runs.get("codex")!.resolve();
    });
    expect(isReady("Gemini CLI")).toBe(true);
    expect(isReady("Codex")).toBe(true);
    expect(updateButton("Claude Code")).toBeDisabled();
    await act(async () => runs.get("claude")!.resolve());
  });

  it.each(["install", "update"] as const)(
    "restores an ongoing %s after remount and receives its completion",
    async (action) => {
      if (action === "install") missing.add("claude");
      const running = deferred<void>();
      mocks.runToolLifecycleAction.mockImplementationOnce(async () => {
        await running.promise;
        upgraded.add("claude");
        missing.delete("claude");
      });
      const actionButton = () =>
        card("Claude Code").getByRole("button", {
          name:
            action === "install"
              ? "settings.toolInstall"
              : "settings.toolUpdate",
        });
      const view = await renderApps();
      fireEvent.click(actionButton());
      await waitFor(() =>
        expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(1),
      );
      view.unmount();
      await renderApps();
      const versionChecks = mocks.getToolVersions.mock.calls.length;
      expect(actionButton()).toBeDisabled();
      expect(actionButton()).toHaveAttribute("aria-busy", "true");
      expect(updateButton("Codex")).toBeEnabled();
      fireEvent.click(actionButton());
      expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(1);
      expect(mocks.getToolVersions).toHaveBeenCalledTimes(versionChecks);
      expect(mocks.info).not.toHaveBeenCalled();
      expect(mocks.error).not.toHaveBeenCalled();
      expect(mocks.warning).not.toHaveBeenCalled();
      expect(mocks.success).not.toHaveBeenCalled();

      await act(async () => running.resolve());
      expect(isReady("Claude Code")).toBe(true);
      expect(
        screen.getByRole("button", { name: "appsPage.checkUpdates" }),
      ).toBeEnabled();
      expect(mocks.success).toHaveBeenCalledTimes(1);
    },
  );

  it.each(["install", "update"] as const)(
    "shows an informational toast when the backend reports an ongoing %s",
    async (action) => {
      if (action === "install") missing.add("claude");
      mocks.runToolLifecycleAction.mockRejectedValueOnce(
        "TOOL_ACTION_IN_PROGRESS",
      );
      await renderApps();
      const versionChecks = mocks.getToolVersions.mock.calls.length;
      fireEvent.click(
        card("Claude Code").getByRole("button", {
          name:
            action === "install"
              ? "settings.toolInstall"
              : "settings.toolUpdate",
        }),
      );
      await waitFor(() =>
        expect(mocks.info).toHaveBeenCalledWith(
          "settings.toolActionInProgress",
          {
            description: "settings.toolActionInProgressDetail",
            closeButton: true,
          },
        ),
      );
      expect(mocks.getToolVersions).toHaveBeenCalledTimes(versionChecks);
      expect(mocks.error).not.toHaveBeenCalled();
      expect(mocks.warning).not.toHaveBeenCalled();
      expect(mocks.success).not.toHaveBeenCalled();
    },
  );

  it("ignores a late probe from the old page after the remounted page upgrades a tool", async () => {
    const stale = deferred<ToolVersions>();
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    let holdNextClaude = false;
    let oldResult: ToolVersions = [];
    mocks.getToolVersions.mockImplementation(async (tools: string[]) => {
      if (holdNextClaude && tools.includes("claude")) {
        holdNextClaude = false;
        oldResult = await getVersions(tools);
        return stale.promise;
      }
      return getVersions(tools);
    });
    const { TOOL_NAMES } = await import("@/components/apps/useToolManagement");
    const view = await renderApps();
    expect(mocks.getToolVersions).toHaveBeenCalledTimes(TOOL_NAMES.length);

    holdNextClaude = true;
    fireEvent.click(
      within(view.container).getByRole("button", {
        name: "appsPage.checkUpdates",
      }),
    );
    await waitFor(() =>
      expect(mocks.getToolVersions).toHaveBeenCalledTimes(
        TOOL_NAMES.length * 2,
      ),
    );

    view.unmount();
    const remounted = await renderApps();
    fireEvent.click(updateButton("Claude Code"));
    await waitFor(() => expect(isReady("Claude Code")).toBe(true));

    await act(async () => stale.resolve(oldResult));
    expect(isReady("Claude Code")).toBe(true);
    expect(card("Claude Code").queryByText("1.0.0")).not.toBeInTheDocument();
    remounted.unmount();
    await renderApps();
    expect(isReady("Claude Code")).toBe(true);
  });

  it("preserves WSL execution and refresh parameters when confirming a mixed batch after remount", async () => {
    const preflight = deferred<ToolInstallationReport[]>();
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await getVersions(tools)) as ToolVersions).map((tool) =>
        tool.name === "claude"
          ? { ...tool, env_type: "wsl", wsl_distro: "Ubuntu" }
          : tool,
      ),
    );
    mocks.probeToolInstallations.mockImplementationOnce(
      () => preflight.promise,
    );
    const scrollIntoView = Object.getOwnPropertyDescriptor(
      HTMLElement.prototype,
      "scrollIntoView",
    );
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      value: vi.fn(),
    });
    try {
      const user = userEvent.setup();
      const view = await renderApps();
      await user.click(card("Claude Code").getAllByRole("combobox")[0]);
      await user.click(screen.getByRole("option", { name: "bash" }));
      await waitFor(() => expect(updateButton("Claude Code")).toBeEnabled());
      await user.click(card("Claude Code").getAllByRole("combobox")[1]);
      await user.click(screen.getByRole("option", { name: "-lic" }));
      await waitFor(() => expect(updateButton("Claude Code")).toBeEnabled());
      fireEvent.click(updateAllButton());
      view.unmount();
      // WSL tools do not request confirmation themselves; a native tool in
      // the same batch can hold the whole batch pending confirmation.
      await act(async () =>
        preflight.resolve([
          report("claude"),
          report("codex", { needs_confirmation: true }),
          report("gemini"),
        ]),
      );
      await renderApps();
      mocks.getToolVersions.mockClear();
      fireEvent.click(
        screen.getByRole("button", { name: "settings.toolUpgradeConfirmBtn" }),
      );
      await waitFor(() => expect(mocks.success).toHaveBeenCalledTimes(1));
      const preferences = {
        claude: { wslShell: "bash", wslShellFlag: "-lic" },
      };
      expect(mocks.runToolLifecycleAction).toHaveBeenCalledWith(
        ["claude"],
        "update",
        preferences,
      );
      expect(mocks.getToolVersions).toHaveBeenCalledWith(
        ["claude"],
        preferences,
      );
    } finally {
      if (scrollIntoView) {
        Object.defineProperty(
          HTMLElement.prototype,
          "scrollIntoView",
          scrollIntoView,
        );
      } else {
        Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
      }
    }
  });

  it("preserves batch progress across remounts and updates each completed tool", async () => {
    const runs = new Map(
      ["claude", "codex", "gemini"].map((name) => [name, deferred<void>()]),
    );
    mocks.runToolLifecycleAction.mockImplementation(
      async ([tool]: string[]) => {
        await runs.get(tool)!.promise;
        upgraded.add(tool);
      },
    );
    const view = await renderApps();
    fireEvent.click(updateAllButton());
    await waitFor(() =>
      expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(3),
    );
    view.unmount();
    await act(async () => runs.get("codex")!.resolve());
    await renderApps();
    const updateAll = updateAllButton();
    expect(updateAll).toBeDisabled();
    expect(updateAll).toHaveAttribute("aria-busy", "true");
    expect(isReady("Codex")).toBe(true);
    expect(updateButton("Claude Code")).toHaveAttribute("aria-busy", "true");
    expect(updateButton("Gemini CLI")).toBeDisabled();

    await act(async () => runs.get("gemini")!.resolve());
    expect(isReady("Gemini CLI")).toBe(true);
    expect(updateButton("Claude Code")).toBeDisabled();
    expect(updateAll).toHaveAttribute("aria-busy", "true");
    await act(async () => runs.get("claude")!.resolve());
    expect(isReady("Claude Code")).toBe(true);
    // 全部升级完、没有可升级的了：按钮收起
    expect(
      screen.queryByRole("button", { name: /settings\.updateAllTools/ }),
    ).toBeNull();
    expect(
      screen.getByRole("button", { name: "appsPage.checkUpdates" }),
    ).toBeEnabled();
    expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(3);
    expect(mocks.success).toHaveBeenCalledTimes(1);
  });

  it("preserves preflight and its confirmation when navigating away and back", async () => {
    const preflight = deferred<ToolInstallationReport[]>();
    mocks.probeToolInstallations.mockImplementationOnce(
      () => preflight.promise,
    );
    const view = await renderApps();
    fireEvent.click(updateButton("Claude Code"));
    view.unmount();
    const remounted = await renderApps();
    expect(updateButton("Claude Code")).toBeDisabled();
    expect(updateButton("Claude Code")).toHaveAttribute("aria-busy", "true");
    expect(mocks.probeToolInstallations).toHaveBeenCalledTimes(1);
    await act(async () =>
      preflight.resolve([report("claude", { needs_confirmation: true })]),
    );
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    remounted.unmount();
    await renderApps();
    expect(
      within(screen.getByRole("dialog")).getByText("Claude Code"),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "common.cancel" }));
    expect(updateButton("Claude Code")).toBeEnabled();
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    fireEvent.click(updateButton("Claude Code"));
    await waitFor(() => expect(isReady("Claude Code")).toBe(true));
  });

  it("unlocks a failed background task after remount so it can be retried", async () => {
    const running = deferred<void>();
    mocks.runToolLifecycleAction.mockImplementationOnce(() => running.promise);
    const errorLog = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      const view = await renderApps();
      fireEvent.click(updateButton("Claude Code"));
      await waitFor(() =>
        expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(1),
      );
      view.unmount();
      await renderApps();
      expect(updateButton("Claude Code")).toBeDisabled();
      await act(async () => running.reject(new Error("installer failed")));
      expect(updateButton("Claude Code")).toBeEnabled();
      expect(mocks.error).toHaveBeenCalledWith("settings.toolActionFailed", {
        description: "installer failed",
        closeButton: true,
      });
      fireEvent.click(updateButton("Claude Code"));
      await waitFor(() => expect(isReady("Claude Code")).toBe(true));
    } finally {
      errorLog.mockRestore();
    }
  });

  it("does not report success or failure when all requested tools are already running", async () => {
    mocks.runToolLifecycleAction.mockRejectedValue("TOOL_ACTION_IN_PROGRESS");
    await renderApps();
    const versionChecks = mocks.getToolVersions.mock.calls.length;
    fireEvent.click(updateAllButton());
    await waitFor(() => expect(mocks.info).toHaveBeenCalledTimes(3));
    expect(mocks.getToolVersions).toHaveBeenCalledTimes(versionChecks);
    expect(mocks.success).not.toHaveBeenCalled();
    expect(mocks.warning).not.toHaveBeenCalled();
    expect(mocks.error).not.toHaveBeenCalled();
  });

  it("completes other tools without counting an ongoing task as a failure", async () => {
    mocks.runToolLifecycleAction.mockImplementation(
      async ([tool]: string[]) => {
        if (tool === "claude") throw "TOOL_ACTION_IN_PROGRESS";
        upgraded.add(tool);
      },
    );
    await renderApps();
    fireEvent.click(updateAllButton());
    await waitFor(() => expect(mocks.success).toHaveBeenCalledTimes(1));
    expect(mocks.info).toHaveBeenCalledTimes(1);
    expect(isReady("Codex")).toBe(true);
    expect(isReady("Gemini CLI")).toBe(true);
    expect(mocks.warning).not.toHaveBeenCalled();
    expect(mocks.error).not.toHaveBeenCalled();
  });

  it("keeps genuine failures in the batch summary while excluding ongoing tasks", async () => {
    mocks.runToolLifecycleAction.mockImplementation(
      async ([tool]: string[]) => {
        if (tool === "claude") throw "TOOL_ACTION_IN_PROGRESS";
        if (tool === "codex") throw new Error("installer failed");
        upgraded.add(tool);
      },
    );
    const errorLog = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      await renderApps();
      fireEvent.click(updateAllButton());
      await waitFor(() =>
        expect(mocks.warning).toHaveBeenCalledWith(
          "settings.toolActionPartial",
          { description: "Codex: installer failed", closeButton: true },
        ),
      );
      expect(mocks.info).toHaveBeenCalledTimes(1);
      expect(mocks.success).not.toHaveBeenCalled();
      expect(mocks.error).not.toHaveBeenCalled();
      expect(errorLog).toHaveBeenCalledTimes(1);
    } finally {
      errorLog.mockRestore();
    }
  });

  it("releases a failed tool for retry without unlocking another running tool", async () => {
    const firstRun = deferred<void>();
    const retryRun = deferred<void>();
    const codexRun = deferred<void>();
    const geminiRun = deferred<void>();
    let claudeAttempts = 0;
    mocks.runToolLifecycleAction.mockImplementation(
      async ([tool]: string[]) => {
        const run =
          tool === "claude"
            ? ++claudeAttempts === 1
              ? firstRun
              : retryRun
            : tool === "codex"
              ? codexRun
              : geminiRun;
        await run.promise;
        upgraded.add(tool);
      },
    );
    const errorLog = vi.spyOn(console, "error").mockImplementation(() => {});
    await renderApps();
    fireEvent.click(updateAllButton());
    await waitFor(() =>
      expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(3),
    );
    await act(async () => firstRun.reject(new Error("upgrade failed")));
    expect(updateButton("Claude Code")).toBeEnabled();
    expect(updateButton("Codex")).toBeDisabled();
    fireEvent.click(updateButton("Claude Code"));
    await waitFor(() =>
      expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(4),
    );
    await act(async () => {
      codexRun.resolve();
      geminiRun.resolve();
    });
    expect(updateButton("Claude Code")).toBeDisabled();
    expect(mocks.warning).toHaveBeenCalledWith(
      "settings.toolActionPartial",
      expect.objectContaining({ description: "Claude Code: upgrade failed" }),
    );
    await act(async () => retryRun.resolve());
    expect(isReady("Claude Code")).toBe(true);
    errorLog.mockRestore();
  });

  it("queues concurrent confirmation requests and releases only the cancelled tool", async () => {
    const claudeProbe = deferred<ToolInstallationReport[]>();
    const codexProbe = deferred<ToolInstallationReport[]>();
    const claudeRun = deferred<void>();
    mocks.probeToolInstallations.mockImplementation(([tool]: string[]) =>
      tool === "claude" ? claudeProbe.promise : codexProbe.promise,
    );
    mocks.runToolLifecycleAction.mockImplementation(
      async ([tool]: string[]) => {
        await claudeRun.promise;
        upgraded.add(tool);
      },
    );
    await renderApps();
    fireEvent.click(updateButton("Claude Code"));
    fireEvent.click(updateButton("Codex"));
    await act(async () => {
      claudeProbe.resolve([report("claude", { needs_confirmation: true })]);
      codexProbe.resolve([report("codex", { needs_confirmation: true })]);
    });
    expect(
      within(screen.getByRole("dialog")).getByText("Claude Code"),
    ).toBeInTheDocument();
    expect(
      within(screen.getByRole("dialog")).queryByText("Codex"),
    ).not.toBeInTheDocument();
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    fireEvent.click(
      screen.getByRole("button", { name: "settings.toolUpgradeConfirmBtn" }),
    );
    expect(
      within(screen.getByRole("dialog")).getByText("Codex"),
    ).toBeInTheDocument();
    expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(1);
    expect(mocks.runToolLifecycleAction).toHaveBeenCalledWith(
      ["claude"],
      "update",
      {},
    );
    fireEvent.click(screen.getByRole("button", { name: "common.cancel" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(updateButton("Codex")).toBeEnabled();
    expect(updateButton("Claude Code")).toBeDisabled();
    await act(async () => claudeRun.resolve());
  });

  it.each(["double click", "held Enter", "held Space"])(
    "does not confirm the next queued plan with a %s",
    async (gesture) => {
      const claudeProbe = deferred<ToolInstallationReport[]>();
      const codexProbe = deferred<ToolInstallationReport[]>();
      const run = deferred<void>();
      mocks.probeToolInstallations.mockImplementation(([tool]: string[]) =>
        tool === "claude" ? claudeProbe.promise : codexProbe.promise,
      );
      mocks.runToolLifecycleAction.mockImplementation(() => run.promise);
      const user = userEvent.setup();
      await renderApps();
      fireEvent.click(updateButton("Claude Code"));
      fireEvent.click(updateButton("Codex"));
      await act(async () => {
        claudeProbe.resolve([report("claude", { needs_confirmation: true })]);
        codexProbe.resolve([report("codex", { needs_confirmation: true })]);
      });
      const confirm = screen.getByRole("button", {
        name: "settings.toolUpgradeConfirmBtn",
      });
      if (gesture === "double click") {
        await user.dblClick(confirm);
      } else {
        confirm.focus();
        await user.keyboard(
          gesture === "held Enter" ? "{Enter>3/}" : "[Space>3/]",
        );
      }
      expect(mocks.runToolLifecycleAction.mock.calls).toEqual([
        [["claude"], "update", {}],
      ]);
      expect(
        within(screen.getByRole("dialog")).getByText("Codex"),
      ).toBeInTheDocument();
      if (gesture !== "double click") {
        expect(
          screen.getByRole("heading", {
            name: "settings.toolUpgradeConfirmTitle",
          }),
        ).toHaveFocus();
      }
      // 第二项仍可通过一次新的、明确的操作正常确认。
      await user.click(confirm);
      expect(mocks.runToolLifecycleAction.mock.calls).toEqual([
        [["claude"], "update", {}],
        [["codex"], "update", {}],
      ]);
      await act(async () => run.resolve());
    },
  );

  it("does not cancel the next queued plan with a double click", async () => {
    const claudeProbe = deferred<ToolInstallationReport[]>();
    const codexProbe = deferred<ToolInstallationReport[]>();
    mocks.probeToolInstallations.mockImplementation(([tool]: string[]) =>
      tool === "claude" ? claudeProbe.promise : codexProbe.promise,
    );
    const user = userEvent.setup();
    await renderApps();
    fireEvent.click(updateButton("Claude Code"));
    fireEvent.click(updateButton("Codex"));
    await act(async () => {
      claudeProbe.resolve([report("claude", { needs_confirmation: true })]);
      codexProbe.resolve([report("codex", { needs_confirmation: true })]);
    });
    await user.dblClick(screen.getByRole("button", { name: "common.cancel" }));
    expect(
      within(screen.getByRole("dialog")).getByText("Codex"),
    ).toBeInTheDocument();
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "common.cancel" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(updateButton("Claude Code")).toBeEnabled();
    expect(updateButton("Codex")).toBeEnabled();
  });

  it("does not block another installation submission while an upgrade is running", async () => {
    const claudeRun = deferred<void>();
    missing.add("codex");
    mocks.runToolLifecycleAction.mockImplementation(
      async ([tool]: string[]) => {
        if (tool === "claude") await claudeRun.promise;
        upgraded.add(tool);
        missing.delete(tool);
      },
    );
    await renderApps();
    fireEvent.click(updateButton("Claude Code"));
    await waitFor(() =>
      expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(1),
    );
    const install = card("Codex").getByRole("button", {
      name: "settings.toolInstall",
    });
    expect(install).toBeEnabled();
    fireEvent.click(install);
    await waitFor(() => expect(isReady("Codex")).toBe(true));
    expect(mocks.runToolLifecycleAction).toHaveBeenCalledWith(
      ["codex"],
      "install",
      {},
    );
    expect(updateButton("Claude Code")).toBeDisabled();
    await act(async () => claudeRun.resolve());
  });

  it("shows the queue, elapsed time and latest output on the running rows", async () => {
    const claudeRun = deferred<void>();
    const codexRun = deferred<void>();
    mocks.runToolLifecycleAction.mockImplementation(
      async ([tool]: string[]) => {
        await (tool === "claude" ? claudeRun : codexRun).promise;
        upgraded.add(tool);
      },
    );
    await renderApps();
    fireEvent.click(updateButton("Claude Code"));
    fireEvent.click(updateButton("Codex"));
    await waitFor(() =>
      expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(2),
    );

    const progress = (tool: string, stage: string, line?: string) =>
      emitTauriEvent("tool-lifecycle-progress", { tools: [tool], stage, line });
    act(() => {
      progress("claude", "running");
      progress("claude", "output", "==> [4/5] Installing");
      progress("codex", "queued");
      // 没在执行的工具收到迟到的事件，不显示进度
      progress("gemini", "output", "stray line");
    });
    expect(card("Claude Code").getByText("appsPage.toolElapsed")).toBeVisible();
    expect(card("Claude Code").getByText("==> [4/5] Installing")).toBeVisible();
    expect(card("Codex").getByText("appsPage.toolQueued")).toBeVisible();
    expect(card("Gemini CLI").queryByText("stray line")).toBeNull();

    await act(async () => claudeRun.resolve());
    await waitFor(() => expect(isReady("Claude Code")).toBe(true));
    expect(card("Claude Code").queryByText("==> [4/5] Installing")).toBeNull();
    expect(card("Codex").getByText("appsPage.toolQueued")).toBeVisible();

    act(() => progress("codex", "running"));
    expect(card("Codex").queryByText("appsPage.toolQueued")).toBeNull();
    expect(card("Codex").getByText("appsPage.toolElapsed")).toBeVisible();
    await act(async () => codexRun.resolve());
    await waitFor(() => expect(isReady("Codex")).toBe(true));
  });

  it("keeps a tool locked through version refresh and remount with an expired cache", async () => {
    const refreshed =
      deferred<Awaited<ReturnType<typeof mocks.getToolVersions>>>();
    const view = await renderApps();
    mocks.getToolVersions.mockImplementationOnce(() => refreshed.promise);
    fireEvent.click(updateButton("Claude Code"));
    await waitFor(() =>
      expect(
        card("Claude Code").getAllByLabelText("common.loading").length,
      ).toBeGreaterThan(0),
    );
    // 等原任务的版本刷新真正发出（初始探测 + 刷新共 2 次）再卸载，
    // 否则机器慢时刷新可能落在重新挂载之后，计数就会抖
    await waitFor(() =>
      expect(
        mocks.getToolVersions.mock.calls.filter(([tools]) =>
          tools.includes("claude"),
        ),
      ).toHaveLength(2),
    );
    view.unmount();
    const now = vi
      .spyOn(Date, "now")
      .mockReturnValue(Date.now() + 11 * 60 * 1000);
    try {
      await renderApps();
      // Initial probe and the original task's refresh only: remount must not
      // probe a tool again while its installation/version refresh is pending.
      expect(
        mocks.getToolVersions.mock.calls.filter(([tools]) =>
          tools.includes("claude"),
        ),
      ).toHaveLength(2);
    } finally {
      now.mockRestore();
    }
    expect(updateButton("Claude Code")).toBeDisabled();
    expect(updateButton("Claude Code")).toHaveAttribute("aria-busy", "true");
    // 缓存过期，重新挂载时别的工具会重新探测版本；等探测完、按钮出来再点「全部更新」，
    // 不然机器慢时这几行还在加载
    await waitFor(() => {
      expect(updateButton("Codex")).toBeEnabled();
      expect(updateButton("Gemini CLI")).toBeEnabled();
    });
    fireEvent.click(updateAllButton());
    await waitFor(() =>
      expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(3),
    );
    expect(
      mocks.runToolLifecycleAction.mock.calls.filter(([tools]) =>
        tools.includes("claude"),
      ),
    ).toHaveLength(1);
    await act(async () =>
      refreshed.resolve([
        {
          name: "claude",
          version: "2.0.0",
          latest_version: "2.0.0",
          error: null,
          installed_but_broken: false,
          env_type: "windows",
          wsl_distro: null,
        },
      ]),
    );
    expect(isReady("Claude Code")).toBe(true);
  });

  it("releases skipped unmanaged tools and runs the remaining batch", async () => {
    mocks.probeToolInstallations.mockImplementation(async (tools: string[]) =>
      tools.map((tool) => report(tool, { unmanaged: tool === "claude" })),
    );
    await renderApps();
    fireEvent.click(updateAllButton());
    await waitFor(() => expect(isReady("Codex")).toBe(true));
    expect(isReady("Gemini CLI")).toBe(true);
    expect(updateButton("Claude Code")).toBeEnabled();
    expect(
      mocks.runToolLifecycleAction.mock.calls.map(([tools]) => tools),
    ).toEqual([["codex"], ["gemini"]]);
    expect(
      screen.getByRole("button", { name: "appsPage.checkUpdates" }),
    ).toBeEnabled();
    expect(mocks.warning).toHaveBeenCalledWith(
      "settings.toolUpgradeUnmanagedTitle",
      expect.anything(),
    );
  });

  it("recovers a transient missing-tool result automatically without rechecking healthy tools", async () => {
    const { TOOL_NAMES } = await import("@/components/apps/useToolManagement");
    const { AppsPage } = await import("@/components/apps/AppsPage");
    vi.useFakeTimers();
    try {
      missing.add("grok");
      mountApps(AppsPage);
      await act(async () => {});
      expect(mocks.getToolVersions).toHaveBeenCalledTimes(TOOL_NAMES.length);
      missing.delete("grok");
      mocks.listToolInstallations.mockResolvedValueOnce([
        report("grok", {
          installs: [
            {
              path: "C:/tools/grok.exe",
              version: "2.0.0",
              runnable: true,
              error: null,
              source: "system",
              is_path_default: true,
            },
          ],
        }),
      ]);

      await act(async () => vi.advanceTimersByTimeAsync(2000));
      expect(isReady("Grok Build")).toBe(true);
      expect(mocks.getToolVersions).toHaveBeenCalledTimes(
        TOOL_NAMES.length + 1,
      );
      expect(mocks.getToolVersions).toHaveBeenLastCalledWith(["grok"], {});
      expect(card("Grok Build").getByText("C:/tools/grok.exe")).toBeVisible();
      expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    } finally {
      cleanup();
      vi.useRealTimers();
    }
  });

  it("rechecks only expired failures on remount while keeping successful versions cached", async () => {
    const { TOOL_NAMES } = await import("@/components/apps/useToolManagement");
    missing.add("grok");
    const view = await renderApps();
    view.unmount();
    missing.delete("grok");
    const now = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 31_000);
    try {
      await renderApps();
      await waitFor(() => expect(isReady("Grok Build")).toBe(true));
      expect(mocks.getToolVersions).toHaveBeenCalledTimes(
        TOOL_NAMES.length + 1,
      );
      expect(mocks.getToolVersions).toHaveBeenLastCalledWith(["grok"], {});
    } finally {
      now.mockRestore();
    }
  });

  it("offers a targeted detection retry instead of treating a missing version as proof of no installation", async () => {
    const { TOOL_NAMES } = await import("@/components/apps/useToolManagement");
    missing.add("grok");
    await renderApps();
    expect(card("Grok Build").getByText("appsPage.notDetected")).toBeVisible();
    missing.delete("grok");
    fireEvent.click(
      card("Grok Build").getByRole("button", { name: "common.retry" }),
    );
    await waitFor(() => expect(isReady("Grok Build")).toBe(true));
    expect(mocks.getToolVersions).toHaveBeenCalledTimes(TOOL_NAMES.length + 1);
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
  });

  it("does not offer another installation when a failed version probe still has an installation path", async () => {
    missing.add("grok");
    mocks.listToolInstallations.mockResolvedValueOnce([
      report("grok", {
        installs: [
          {
            path: "C:/tools/grok.exe",
            version: null,
            runnable: false,
            error: null,
            source: "system",
            is_path_default: true,
          },
        ],
      }),
    ]);
    await renderApps();
    expect(card("Grok Build").getByText("C:/tools/grok.exe")).toBeVisible();
    expect(
      card("Grok Build").queryByRole("button", {
        name: "settings.toolInstall",
      }),
    ).toBeNull();
    expect(
      card("Grok Build").getByRole("button", { name: "common.retry" }),
    ).toBeEnabled();
  });

  it("keeps WSL installation available when only a Windows installation is found", async () => {
    missing.add("grok");
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await getVersions(tools)) as ToolVersions).map((tool) =>
        tool.name === "grok"
          ? { ...tool, env_type: "wsl", wsl_distro: "Ubuntu-22.04" }
          : tool,
      ),
    );
    mocks.listToolInstallations.mockResolvedValueOnce([
      report("grok", { installs: [candidate(uninstallPlan("grok"))] }),
    ]);
    await renderApps();
    expect(card("Grok Build").getByText(/Ubuntu-22.04/)).toBeVisible();
    expect(
      card("Grok Build").getByRole("button", { name: "settings.toolInstall" }),
    ).toBeEnabled();
  });

  it.each(["focus", "remount"])(
    "restores installation after an external uninstall on %s",
    async (trigger) => {
      mocks.listToolInstallations.mockResolvedValueOnce([
        report("grok", { installs: [candidate(uninstallPlan("grok"))] }),
      ]);
      const view = await renderApps();
      expect(
        card("Grok Build").getByText(uninstallPlan("grok").path),
      ).toBeVisible();
      missing.add("grok");
      mocks.listToolInstallations.mockResolvedValueOnce([report("grok")]);
      const now = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 600_001);
      try {
        if (trigger === "focus") {
          await act(async () => window.dispatchEvent(new Event("focus")));
        } else {
          view.unmount();
          await renderApps();
        }
        await waitFor(() =>
          expect(
            card("Grok Build").getByRole("button", {
              name: "settings.toolInstall",
            }),
          ).toBeEnabled(),
        );
        expect(
          card("Grok Build").queryByText(uninstallPlan("grok").path),
        ).toBeNull();
        expect(mocks.listToolInstallations).toHaveBeenCalledTimes(2);
        expect(mocks.listToolInstallations).toHaveBeenLastCalledWith(["grok"]);
      } finally {
        now.mockRestore();
      }
    },
  );

  it("rechecks a cached path on manual retry when the tool is still not detected", async () => {
    missing.add("grok");
    mocks.listToolInstallations.mockResolvedValueOnce([
      report("grok", { installs: [candidate(uninstallPlan("grok"))] }),
    ]);
    await renderApps();
    mocks.listToolInstallations.mockResolvedValueOnce([report("grok")]);
    fireEvent.click(
      card("Grok Build").getByRole("button", { name: "common.retry" }),
    );
    await waitFor(() =>
      expect(
        card("Grok Build").getByRole("button", {
          name: "settings.toolInstall",
        }),
      ).toBeEnabled(),
    );
    expect(
      card("Grok Build").queryByText(uninstallPlan("grok").path),
    ).toBeNull();
    expect(mocks.listToolInstallations).toHaveBeenCalledTimes(2);
    expect(mocks.listToolInstallations).toHaveBeenLastCalledWith(["grok"]);
    expect(mocks.getToolVersions).toHaveBeenLastCalledWith(["grok"], {});
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
  });
});

describe("AppsPage OpenCode Desktop bundled CLI", () => {
  beforeEach(() => {
    resetAppsPageMocks(mocks, state);
    outdated.add("opencode");
  });

  /** 安装概览：OpenCode 命令行默认用的是 Desktop 自带的那份，可选再带一份独立安装。 */
  function listWithDesktopOpenCode(standaloneIsDefault = false) {
    mocks.listToolInstallations.mockImplementation(async (tools: string[]) =>
      tools.map((tool) => ({
        tool,
        installs:
          tool === "opencode"
            ? [
                {
                  path: "C:/Program Files/OpenCode/opencode-cli.exe",
                  source: "desktop",
                  is_path_default: !standaloneIsDefault,
                },
                ...(standaloneIsDefault
                  ? [
                      {
                        path: "C:/npm/opencode.cmd",
                        source: "system",
                        is_path_default: true,
                      },
                    ]
                  : []),
              ]
            : [
                {
                  path: `C:/npm/${tool}.cmd`,
                  source: "system",
                  is_path_default: true,
                },
              ],
        is_wsl: false,
      })),
    );
  }

  it("does not offer a separate upgrade for the CLI bundled with OpenCode Desktop", async () => {
    listWithDesktopOpenCode();
    await renderApps();
    await waitFor(() =>
      expect(
        card("OpenCode").getByText("settings.toolUpgradeDesktopManagedDetail"),
      ).toBeInTheDocument(),
    );
    expect(
      card("OpenCode").queryByRole("button", { name: /settings\.toolUpdate/ }),
    ).toBeNull();
    expect(card("OpenCode").getByText("OpenCode Desktop")).toBeInTheDocument();

    // 「全部更新」只预检其余过期的工具
    fireEvent.click(updateAllButton());
    await waitFor(() =>
      expect(mocks.probeToolInstallations).toHaveBeenCalledWith([
        "claude",
        "codex",
        "gemini",
      ]),
    );
  });

  it("still upgrades a standalone OpenCode that the command line uses", async () => {
    listWithDesktopOpenCode(true);
    await renderApps();
    await waitFor(() => expect(updateButton("OpenCode")).toBeEnabled());
    expect(
      card("OpenCode").queryByText("settings.toolUpgradeDesktopManagedDetail"),
    ).toBeNull();
  });

  it("keeps the sidebar dot off for a Desktop-managed OpenCode after the background check", async () => {
    listWithDesktopOpenCode();
    outdated.clear();
    outdated.add("opencode");
    const { checkToolUpdatesInBackground, useToolUpdatesAvailable } =
      await import("@/components/apps/useToolManagement");
    const { result } = renderHook(() => useToolUpdatesAvailable());

    await act(async () => {
      await checkToolUpdatesInBackground();
    });

    // OpenCode 过期时后台检查顺带拿安装概览，认出是 Desktop 自带的就不亮圆点
    expect(mocks.listToolInstallations).toHaveBeenCalledTimes(1);
    expect(result.current).toBe(false);
  });
});

describe("AppsPage DeepSeek Harness Desktop bundled CLI", () => {
  beforeEach(() => {
    resetAppsPageMocks(mocks, state);
    outdated.add("dsh");
  });

  function listWithDesktopDsh(standaloneIsDefault = false) {
    mocks.listToolInstallations.mockImplementation(async (tools: string[]) =>
      tools.map((tool) => ({
        tool,
        installs:
          tool === "dsh"
            ? [
                {
                  path: "/usr/local/bin/dsh",
                  source: "desktop",
                  is_path_default: !standaloneIsDefault,
                },
                ...(standaloneIsDefault
                  ? [
                      {
                        path: "/opt/homebrew/bin/dsh",
                        source: "homebrew",
                        is_path_default: true,
                      },
                    ]
                  : []),
              ]
            : [
                {
                  path: `/usr/local/bin/${tool}`,
                  source: "system",
                  is_path_default: true,
                },
              ],
        is_wsl: false,
      })),
    );
  }

  it("does not offer a separate upgrade for the CLI bundled with DeepSeek Harness Desktop", async () => {
    listWithDesktopDsh();
    await renderApps();
    await waitFor(() =>
      expect(
        card("DeepSeek Harness").getByText(
          "settings.toolUpgradeDesktopManagedDetail",
        ),
      ).toBeInTheDocument(),
    );
    expect(
      card("DeepSeek Harness").queryByRole("button", {
        name: /settings\.toolUpdate/,
      }),
    ).toBeNull();
    expect(
      card("DeepSeek Harness").getByText("DeepSeek Harness Desktop"),
    ).toBeInTheDocument();

    // 「全部更新」只预检其余过期的工具
    fireEvent.click(updateAllButton());
    await waitFor(() =>
      expect(mocks.probeToolInstallations).toHaveBeenCalledWith([
        "claude",
        "codex",
        "gemini",
      ]),
    );
  });

  it("still upgrades a standalone DeepSeek Harness that the command line uses", async () => {
    listWithDesktopDsh(true);
    await renderApps();
    await waitFor(() => expect(updateButton("DeepSeek Harness")).toBeEnabled());
    expect(
      card("DeepSeek Harness").queryByText(
        "settings.toolUpgradeDesktopManagedDetail",
      ),
    ).toBeNull();
  });

  it("keeps the sidebar dot off for a Desktop-managed DeepSeek Harness after the background check", async () => {
    listWithDesktopDsh();
    outdated.clear();
    outdated.add("dsh");
    const { checkToolUpdatesInBackground, useToolUpdatesAvailable } =
      await import("@/components/apps/useToolManagement");
    const { result } = renderHook(() => useToolUpdatesAvailable());

    await act(async () => {
      await checkToolUpdatesInBackground();
    });

    expect(mocks.listToolInstallations).toHaveBeenCalledTimes(1);
    expect(mocks.listToolInstallations).toHaveBeenCalledWith(["dsh"]);
    expect(result.current).toBe(false);
  });
});
