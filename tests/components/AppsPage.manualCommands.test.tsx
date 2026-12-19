import {
  afterEach,
  beforeEach,
  describe,
  expect,
  it,
  onTestFinished,
  vi,
} from "vitest";
import { act, screen, within, waitFor } from "@testing-library/react";
import { waitForOverlayTransition } from "../utils/overlayTransition";
import {
  mocks,
  openInstallCommands,
  mockToolInstallations,
  report,
  deferred,
  candidate,
  missing,
  card,
  mountApps,
  renderApps,
} from "./appsPageTestHelpers";
import type { ToolVersions } from "./appsPageTestHelpers";
import userEvent from "@testing-library/user-event";

describe("AppsPage install commands", () => {
  it.each([false, true])(
    "orders command lists by name unless a drag order is saved (saved: %s)",
    async (saved) => {
      if (saved)
        mocks.settings.appOrder = [
          "qoder",
          "codex",
          "codebuddy",
          "claude-desktop",
          "claude",
          "agy",
        ];
      const user = userEvent.setup();
      await renderApps();
      for (const name of [
        "appsPage.manualCommands",
        "settings.manualUninstallCommands",
      ]) {
        await user.click(
          screen.getByRole("button", { name: "appsPage.moreActions" }),
        );
        await user.click(await screen.findByRole("menuitem", { name }));
        const dialog = within(screen.getByRole("dialog"));
        const list = within(dialog.getByRole("list", { name }));
        const names = () =>
          list
            .getAllByRole("button")
            .map((button) => button.lastElementChild?.textContent ?? "");
        const initial = names();
        if (saved) {
          expect(initial.indexOf("Qoder CLI")).toBeGreaterThanOrEqual(0);
          expect(initial.indexOf("Qoder CLI")).toBeLessThan(
            initial.indexOf("Codex"),
          );
          expect(initial.indexOf("Codex")).toBeLessThan(
            initial.indexOf("Claude Code"),
          );
        } else {
          expect(initial).toEqual(
            [...initial].sort((a, b) => a.localeCompare(b, "en")),
          );
        }
        await user.type(dialog.getByRole("searchbox"), "code");
        expect(names()).toEqual(
          initial.filter((label) => label.toLowerCase().includes("code")),
        );
        await user.click(dialog.getByRole("button", { name: "common.close" }));
        await waitForOverlayTransition();
      }
      expect(mocks.autoSaveSettings).not.toHaveBeenCalled();
    },
  );

  it.each(["Macintosh", "Windows NT 10.0", "X11; Linux x86_64"])(
    "offers ZCode desktop downloads without a CLI environment picker on %s",
    async (userAgent) => {
      const platform = vi
        .spyOn(navigator, "userAgent", "get")
        .mockReturnValue(userAgent);
      try {
        mocks.isDesktopAppInstalled.mockImplementation(
          async (app?: string) => app !== "zcode",
        );
        mocks.getConfigStatus.mockImplementation(async (app?: string) => ({
          exists: app !== "zcode",
          path: `/home/me/.${app}`,
        }));
        const user = userEvent.setup();
        await renderApps();
        await user.click(
          card("ZCode").getByRole("button", { name: "settings.toolInstall" }),
        );
        const dialog = within(screen.getByRole("dialog"));
        expect(dialog.getByRole("heading", { name: "ZCode" })).toBeVisible();
        expect(
          dialog.getByText(
            userAgent.includes("Windows")
              ? "Windows"
              : userAgent.includes("Linux")
                ? "Linux"
                : "macOS",
          ),
        ).toBeVisible();
        expect(dialog.queryByRole("button", { name: "WSL" })).toBeNull();
        expect(
          dialog.queryByRole("button", { name: /^common.copy/ }),
        ).toBeNull();
        expect(
          dialog.queryByRole("button", { name: "settings.toolInstall" }),
        ).toBeNull();
        await user.click(
          dialog.getByRole("button", { name: "appsPage.installOfficialSite" }),
        );
        expect(mocks.openExternal).toHaveBeenLastCalledWith(
          "https://zcode.z.ai/#all-downloads",
        );
        await user.click(
          dialog.getByRole("button", {
            name: "appsPage.installDownload Desktop downloads",
          }),
        );
        expect(mocks.openExternal).toHaveBeenLastCalledWith(
          "https://zcode.z.ai/docs/install",
        );
        expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
        expect(mocks.getInstallManagerAvailability).not.toHaveBeenCalled();
      } finally {
        platform.mockRestore();
      }
    },
    15000,
  );

  it("keeps ZCode downloads available without treating configuration as an installation", async () => {
    const user = userEvent.setup();
    await renderApps();
    expect(
      card("ZCode").getByText("appsPage.desktopConnected"),
    ).toBeInTheDocument();
    expect(
      card("ZCode").queryByRole("button", { name: "settings.toolInstall" }),
    ).toBeNull();
    await openInstallCommands(user);
    const dialog = within(screen.getByRole("dialog"));
    await user.type(dialog.getByRole("searchbox"), "zCoDe");
    await user.click(dialog.getByRole("button", { name: "ZCode" }));
    expect(dialog.queryByText("appsPage.installAlreadyInstalled")).toBeNull();
    expect(
      dialog.queryByText("appsPage.installedFromOfficialClient"),
    ).toBeNull();
    expect(
      dialog.getByRole("button", {
        name: "appsPage.installDownload Desktop downloads",
      }),
    ).toBeVisible();
    for (const [tools] of mocks.probeToolInstallations.mock.calls) {
      expect(tools).not.toContain("zcode");
    }
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
  });

  it("does not show installSourceUnknown badge in InstallCommandsDialog for system installs", async () => {
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Windows NT 10.0");
    try {
      mockToolInstallations("claude", [
        candidate(null, { source: "system", path: "C:/custom/claude.exe" }),
      ]);
      const user = userEvent.setup();
      await renderApps();
      await openInstallCommands(user);
      const dialog = within(screen.getByRole("dialog"));
      expect(
        dialog.getByText("appsPage.installAlreadyInstalled"),
      ).toBeVisible();
      expect(dialog.queryByText("appsPage.installSourceUnknown")).toBeNull();
    } finally {
      platform.mockRestore();
    }
  });

  it("scrolls the left app menu to the target app when opening from an app row", async () => {
    const originalDescriptor = Object.getOwnPropertyDescriptor(
      HTMLElement.prototype,
      "scrollIntoView",
    );
    const scrollIntoView = vi.fn();
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      writable: true,
      value: scrollIntoView,
    });
    try {
      mocks.isDesktopAppInstalled.mockImplementation(
        async (app?: string) => app !== "zcode",
      );
      mocks.getConfigStatus.mockImplementation(async (app?: string) => ({
        exists: app !== "zcode",
        path: `/home/me/.${app}`,
      }));
      const user = userEvent.setup();
      await renderApps();
      await user.click(
        card("ZCode").getByRole("button", { name: "settings.toolInstall" }),
      );
      const dialog = within(screen.getByRole("dialog"));
      const appList = within(
        dialog.getByRole("list", { name: "appsPage.manualCommands" }),
      );
      const zcodeButton = appList.getByRole("button", { name: "ZCode" });
      expect(zcodeButton).toHaveAttribute("aria-pressed", "true");
      expect(scrollIntoView).toHaveBeenCalledWith({ block: "center" });
      expect(scrollIntoView.mock.instances).toContain(zcodeButton);
    } finally {
      if (originalDescriptor) {
        Object.defineProperty(
          HTMLElement.prototype,
          "scrollIntoView",
          originalDescriptor,
        );
      } else {
        delete (HTMLElement.prototype as { scrollIntoView?: unknown })
          .scrollIntoView;
      }
    }
  });

  it("links Antigravity CLI to Antigravity Desktop and shows OpenCode v2 migration only when v2 is absent", async () => {
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Macintosh; Intel Mac OS X");
    try {
      const getVersions = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
        (await getVersions(tools)).map((result: ToolVersions[number]) =>
          result.name === "opencode"
            ? {
                ...result,
                env_type: "macos",
                version: "1.19.6",
                latest_version: "1.20.0",
              }
            : {
                ...result,
                env_type: "macos",
              },
        ),
      );
      const user = userEvent.setup();
      await renderApps();
      await openInstallCommands(user);
      const dialog = within(screen.getByRole("dialog"));

      await user.click(dialog.getByRole("button", { name: "Antigravity CLI" }));
      await user.click(
        dialog.getByRole("button", {
          name: "appsPage.installDownloadPage Antigravity Desktop",
        }),
      );
      expect(mocks.openExternal).toHaveBeenLastCalledWith(
        "https://antigravity.google/download",
      );

      await user.click(dialog.getByRole("button", { name: "OpenCode" }));
      expect(dialog.getByText("appsPage.opencodeV2Notice")).toBeVisible();
      await user.click(
        dialog.getByRole("button", {
          name: "appsPage.opencodeV2MigrationGuide",
        }),
      );
      expect(mocks.openExternal).toHaveBeenLastCalledWith(
        "https://opencode.ai/docs/migrate-v1/",
      );
      await user.click(dialog.getByRole("button", { name: "common.close" }));
      await waitForOverlayTransition();

      mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
        (await getVersions(tools)).map((result: ToolVersions[number]) =>
          result.name === "opencode"
            ? {
                ...result,
                env_type: "macos",
                version: "2.3.2",
                latest_version: "2.3.2",
              }
            : {
                ...result,
                env_type: "macos",
              },
        ),
      );
      await user.click(
        screen.getByRole("button", { name: "appsPage.checkUpdates" }),
      );
      await openInstallCommands(user);
      const reopened = within(screen.getByRole("dialog"));
      await user.click(reopened.getByRole("button", { name: "OpenCode" }));
      expect(reopened.queryByText("appsPage.opencodeV2Notice")).toBeNull();
      expect(
        reopened.queryByRole("button", {
          name: "appsPage.opencodeV2MigrationGuide",
        }),
      ).toBeNull();
    } finally {
      platform.mockRestore();
    }
  });

  it.each(["x86_64", "aarch64"])(
    "switches Qoder editions on Windows %s and WSL",
    async (arch) => {
      const platform = vi
        .spyOn(navigator, "userAgent", "get")
        .mockReturnValue("Windows NT 10.0");
      try {
        vi.stubEnv("TAURI_ENV_ARCH", arch);
        missing.add("qoder");
        const user = userEvent.setup();
        await renderApps();
        await openInstallCommands(user);
        const dialog = within(screen.getByRole("dialog"));

        expect(
          dialog.queryByRole("button", { name: "Qoder CLI CN" }),
        ).toBeNull();
        await user.click(dialog.getByRole("button", { name: "Qoder CLI" }));
        expect(
          dialog.getByText("appsPage.installAlreadyInstalled"),
        ).toBeVisible();
        if (arch === "aarch64") {
          await user.click(
            dialog.getByRole("button", {
              name: "appsPage.installDownload Windows ARM64",
            }),
          );
          expect(mocks.openExternal).toHaveBeenLastCalledWith(
            "https://docs.qoder.cn/cli/installation",
          );
        } else {
          expect(
            dialog.getByText("irm https://qoder.cn/install.ps1 | iex"),
          ).toBeVisible();
          expect(
            dialog.getByText(
              "curl -fsSL https://qoder.cn/install.cmd -o install.cmd && install.cmd",
            ),
          ).toBeVisible();
        }

        await user.click(
          dialog.getByRole("button", { name: "qoder.globalEdition" }),
        );
        expect(
          dialog.queryByText("appsPage.installEnvironmentPending"),
        ).toBeNull();
        if (arch === "aarch64") {
          await user.click(
            dialog.getByRole("button", {
              name: "appsPage.installDownload Windows ARM64",
            }),
          );
          expect(mocks.openExternal).toHaveBeenLastCalledWith(
            "https://docs.qoder.com/cli/installation",
          );
        } else {
          expect(
            dialog.getByText("irm https://qoder.com/install.ps1 | iex"),
          ).toBeVisible();
          expect(
            dialog.getByText(
              "curl -fsSL https://qoder.com/install.cmd -o install.cmd && install.cmd",
            ),
          ).toBeVisible();
        }

        expect(
          dialog.queryByText("appsPage.installAlreadyInstalled"),
        ).toBeNull();
        expect(mocks.autoSaveSettings).not.toHaveBeenCalled();
        await user.click(dialog.getByRole("button", { name: "WSL" }));
        expect(
          dialog.getByText((text) =>
            text.includes("https://qoder.com/install"),
          ),
        ).toBeVisible();

        await user.click(
          dialog.getByRole("button", { name: "qoder.chinaEdition" }),
        );
        expect(
          dialog.getByText((text) => text.includes("https://qoder.cn/install")),
        ).toBeVisible();
      } finally {
        vi.unstubAllEnvs();
        platform.mockRestore();
      }
    },
  );

  it("copies only the selected application's manual command and switches installation methods", async () => {
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Macintosh");
    onTestFinished(() => platform.mockRestore());
    mocks.listToolInstallations.mockResolvedValue([
      { tool: "codex", installs: [], desktop_installed: true },
    ]);
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await getVersions(tools)) as ToolVersions).map((tool) => ({
        ...tool,
        env_type: "macos",
      })),
    );
    const user = userEvent.setup();
    await renderApps();
    await user.click(
      screen.getByRole("button", { name: "appsPage.moreActions" }),
    );
    await user.click(
      await screen.findByRole("menuitem", {
        name: "settings.manualUninstallCommands",
      }),
    );
    const dialog = within(screen.getByRole("dialog"));
    const header = () =>
      within(dialog.getByRole("heading", { level: 3 }).parentElement!);
    const envGroup = within(
      dialog.getByRole("group", {
        name: "settings.manualUninstallEnvironment",
      }),
    );
    expect(header().getByText("macOS")).toBeInTheDocument();
    expect(envGroup.getByRole("button", { name: "macOS" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );

    await user.click(dialog.getByRole("button", { name: "Codex" }));
    expect(
      dialog.getByText("appsPage.installedFromOfficialClient"),
    ).toBeInTheDocument();
    const npmRow = within(
      dialog.getByText("npm uninstall -g @openai/codex").closest("li")!,
    );
    expect(
      dialog.queryByText("hermes uninstall --yes"),
    ).not.toBeInTheDocument();
    await user.click(npmRow.getByRole("button"));
    expect(mocks.copyText).toHaveBeenLastCalledWith(
      "npm uninstall -g @openai/codex",
    );

    const brewCaskRow = within(
      dialog.getByText("brew uninstall --cask codex").closest("li")!,
    );
    await user.click(brewCaskRow.getByRole("button"));
    expect(mocks.copyText).toHaveBeenLastCalledWith(
      "brew uninstall --cask codex",
    );
    expect(mocks.success).toHaveBeenCalledWith(
      "settings.uninstallCommandCopied",
      { closeButton: true },
    );

    await user.click(dialog.getByRole("button", { name: "Claude Code" }));
    expect(
      dialog.getByText("brew uninstall --cask claude-code"),
    ).toBeInTheDocument();
    expect(
      dialog.getByText("brew uninstall --cask claude-code@latest"),
    ).toBeInTheDocument();

    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    await user.click(dialog.getByRole("button", { name: "common.close" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

    await waitForOverlayTransition();
    await openInstallCommands(user);
    expect(
      within(screen.getByRole("dialog")).getByRole("heading", {
        name: "appsPage.manualCommands",
      }),
    ).toBeInTheDocument();
    const installDialog = within(screen.getByRole("dialog"));
    await user.click(
      installDialog.getByRole("button", {
        name: "appsPage.installOfficialSite",
      }),
    );
    expect(mocks.openExternal).toHaveBeenLastCalledWith(
      "https://claude.com/product/claude-code",
    );
    await user.click(
      installDialog.getByRole("button", { name: "Antigravity CLI" }),
    );
    await user.click(
      installDialog.getByRole("button", {
        name: "appsPage.installOfficialSite",
      }),
    );
    expect(mocks.openExternal).toHaveBeenLastCalledWith(
      "https://antigravity.google/download#antigravity-cli",
    );
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
  });

  it("switches WorkBuddy download edition locally and keeps MiniMax's two official sites", async () => {
    const user = userEvent.setup();
    mocks.isDesktopAppInstalled.mockImplementation(
      async (app?: string, edition?: string) =>
        app !== "workbuddy" || edition === "global",
    );
    mocks.getConfigStatus.mockImplementation(async (app?: string) => ({
      exists: app !== "workbuddy",
      path: "/home/me/.workbuddy",
    }));
    await renderApps();
    const workbuddy = card("WorkBuddy");
    const managedChina = workbuddy.getByRole("button", {
      name: "workbuddy.chinaEdition",
    });
    await user.click(
      workbuddy.getByRole("button", { name: "settings.toolInstall" }),
    );
    const dialog = within(screen.getByRole("dialog"));
    const edition = within(
      dialog.getByRole("group", { name: "workbuddy.edition" }),
    );
    expect(
      edition.getByRole("button", { name: "workbuddy.chinaEdition" }),
    ).toHaveAttribute("aria-pressed", "true");
    mocks.autoSaveSettings.mockClear();
    expect(dialog.getByRole("heading", { name: "WorkBuddy" })).toBeVisible();
    expect(dialog.getByText("appsPage.installDownloadRequired")).toBeVisible();
    expect(dialog.queryByText("appsPage.installAlreadyInstalled")).toBeNull();
    expect(dialog.queryByRole("button", { name: /^common.copy/ })).toBeNull();
    await user.click(
      dialog.getByRole("button", { name: "appsPage.installOfficialSite" }),
    );
    expect(mocks.openExternal).toHaveBeenLastCalledWith(
      "https://www.workbuddy.cn/",
    );
    await user.click(
      edition.getByRole("button", { name: "workbuddy.globalEdition" }),
    );
    expect(dialog.getByRole("heading", { name: "WorkBuddy AI" })).toBeVisible();
    expect(
      await dialog.findByText("appsPage.installAlreadyInstalled"),
    ).toBeVisible();
    expect(
      dialog.queryByText("appsPage.installedFromOfficialClient"),
    ).toBeNull();
    expect(
      edition.getByRole("button", { name: "workbuddy.globalEdition" }),
    ).toHaveAttribute("aria-pressed", "true");
    await user.click(
      dialog.getByRole("button", { name: "appsPage.installOfficialSite" }),
    );
    expect(mocks.openExternal).toHaveBeenLastCalledWith(
      "https://www.workbuddy.ai/",
    );
    expect(mocks.autoSaveSettings).not.toHaveBeenCalled();
    expect(managedChina).toHaveAttribute("aria-pressed", "true");
    await user.click(dialog.getByRole("button", { name: "MiniMax Code" }));
    await user.click(
      dialog.getByRole("button", { name: "appsPage.installDownloadChina" }),
    );
    expect(mocks.openExternal).toHaveBeenLastCalledWith(
      "https://code.minimax.cn/about",
    );
    await user.click(
      dialog.getByRole("button", { name: "appsPage.installDownloadGlobal" }),
    );
    expect(mocks.openExternal).toHaveBeenLastCalledWith(
      "https://code.minimax.io/about",
    );
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
  });

  it("starts with the managed WorkBuddy edition and does not carry its installed badge to another download edition", async () => {
    mocks.settings = { workbuddyEdition: "global" } as typeof mocks.settings;
    mocks.isDesktopAppInstalled.mockImplementation(
      async (app?: string, edition?: string) =>
        app !== "workbuddy" || edition === "global",
    );
    mocks.getOfficialWorkbuddyInstallation.mockImplementation(
      async (edition) =>
        edition === "global"
          ? { path: "/Applications/WorkBuddy AI.app", version: "1.2.3" }
          : null,
    );
    const user = userEvent.setup();
    await renderApps();
    mocks.autoSaveSettings.mockClear();
    mocks.updateSettings.mockClear();
    await openInstallCommands(user);
    let dialog = within(screen.getByRole("dialog"));
    await user.click(dialog.getByRole("button", { name: "WorkBuddy AI" }));
    expect(dialog.getByRole("heading", { name: "WorkBuddy AI" })).toBeVisible();
    expect(dialog.getByText("appsPage.installAlreadyInstalled")).toBeVisible();
    await user.click(
      dialog.getByRole("button", { name: "workbuddy.chinaEdition" }),
    );
    expect(dialog.getByRole("heading", { name: "WorkBuddy" })).toBeVisible();
    expect(mocks.isDesktopAppInstalled).toHaveBeenCalledWith("workbuddy", "cn");
    expect(mocks.getOfficialWorkbuddyInstallation).toHaveBeenCalledWith("cn");
    expect(dialog.queryByText("appsPage.installAlreadyInstalled")).toBeNull();
    await user.click(
      dialog.getByRole("button", { name: "appsPage.installOfficialSite" }),
    );
    expect(mocks.openExternal).toHaveBeenLastCalledWith(
      "https://www.workbuddy.cn/",
    );
    expect(mocks.autoSaveSettings).not.toHaveBeenCalled();
    expect(mocks.updateSettings).not.toHaveBeenCalled();
    await user.click(dialog.getByRole("button", { name: "common.close" }));
    await waitForOverlayTransition();
    await openInstallCommands(user);
    dialog = within(screen.getByRole("dialog"));
    await user.click(dialog.getByRole("button", { name: "WorkBuddy AI" }));
    expect(dialog.getByRole("heading", { name: "WorkBuddy AI" })).toBeVisible();
    expect(dialog.getByText("appsPage.installAlreadyInstalled")).toBeVisible();
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
  });

  it("keeps stable commands out of the WSL OpenCode prerelease update guide", async () => {
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Windows NT 10.0");
    try {
      const original = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
        (await original(tools)).map((result: ToolVersions[number]) =>
          result.name === "opencode"
            ? {
                ...result,
                env_type: "wsl",
                wsl_distro: "Ubuntu",
                version: "2.3.2-next.1",
                latest_version: null,
                manual_update_only: true,
              }
            : result,
        ),
      );
      await renderApps();
      await userEvent.click(
        card("OpenCode").getByRole("button", {
          name: "appsPage.manualUpdateGuide",
        }),
      );
      const dialog = within(screen.getByRole("dialog"));
      expect(
        dialog.getByText("appsPage.installPrereleaseUpdate"),
      ).toBeVisible();
      expect(
        dialog.queryAllByRole("button", { name: /^common.copy / }),
      ).toHaveLength(0);
      expect(
        dialog.queryAllByRole("button", { name: /^settings.toolInstall / }),
      ).toHaveLength(0);
      expect(
        dialog.getByRole("button", { name: "appsPage.installOfficialSite" }),
      ).toBeVisible();
      expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    } finally {
      platform.mockRestore();
    }
  });

  it("shows an update guide when a detected Windows OpenCode update is available", async () => {
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Windows NT 10.0");
    try {
      const getVersions = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
        (await getVersions(tools)).map((result: ToolVersions[number]) =>
          result.name === "opencode"
            ? {
                ...result,
                env_type: "windows",
                version: "2.3.1",
                latest_version: "2.3.2",
                manual_update_only: true,
              }
            : result,
        ),
      );
      await renderApps();
      const row = card("OpenCode");
      expect(row.getByText("appsPage.newVersion")).toBeVisible();
      expect(
        row.queryByRole("button", { name: "settings.toolUpdate" }),
      ).toBeNull();
      await userEvent.click(
        row.getByRole("button", { name: "appsPage.manualUpdateGuide" }),
      );
      const dialog = within(screen.getByRole("dialog"));
      expect(dialog.getByRole("heading", { name: "OpenCode" })).toBeVisible();
      expect(dialog.getByText("appsPage.installManualUpdate")).toBeVisible();
      expect(
        dialog.getAllByRole("button", { name: /^common.copy / }).length,
      ).toBeGreaterThan(0);
      expect(
        dialog.queryByRole("button", { name: /^settings.toolInstall / }),
      ).toBeNull();
      await userEvent.click(dialog.getByRole("button", { name: "WSL" }));
      expect(
        dialog.getByRole("button", { name: "common.copy npm ≤ 11.15" }),
      ).toBeEnabled();
      expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    } finally {
      platform.mockRestore();
    }
  });

  it("hides the update guide when Windows OpenCode is already on the latest version", async () => {
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Windows NT 10.0");
    try {
      const getVersions = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
        (await getVersions(tools)).map((result: ToolVersions[number]) =>
          result.name === "opencode"
            ? {
                ...result,
                env_type: "windows",
                version: "2.3.2",
                latest_version: "2.3.2",
                manual_update_only: true,
              }
            : result,
        ),
      );
      await renderApps();
      const row = card("OpenCode");
      expect(
        row.queryByRole("button", { name: "appsPage.manualUpdateGuide" }),
      ).toBeNull();
      expect(
        row.queryByRole("button", { name: "settings.toolUpdate" }),
      ).toBeNull();
    } finally {
      platform.mockRestore();
    }
  });

  it("keeps the OpenCode catalog visible while directing manual WSL updates to the original installer", async () => {
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Windows NT 10.0");
    try {
      const getVersions = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
        (await getVersions(tools)).map((result: ToolVersions[number]) =>
          result.name === "opencode"
            ? {
                ...result,
                version: "1.19.6",
                latest_version: "1.20.0",
                env_type: "wsl",
                wsl_distro: "Ubuntu",
                manual_update_only: true,
              }
            : result,
        ),
      );
      await renderApps();
      const row = card("OpenCode");
      expect(
        row.queryByRole("button", { name: "settings.toolUpdate" }),
      ).toBeNull();
      await userEvent.click(
        row.getByRole("button", { name: "appsPage.manualUpdateGuide" }),
      );
      const dialog = within(screen.getByRole("dialog"));
      expect(dialog.getByText("WSL · Ubuntu")).toBeVisible();
      expect(
        dialog.getByRole("button", { name: "appsPage.installOfficialSite" }),
      ).toBeEnabled();
      expect(
        dialog.getAllByRole("button", { name: /^common.copy / }).length,
      ).toBeGreaterThan(0);
      expect(
        dialog.queryByRole("button", { name: /^settings.toolInstall / }),
      ).toBeNull();
      expect(dialog.getByText("appsPage.installManualUpdate")).toBeVisible();
      await userEvent.click(dialog.getByRole("button", { name: "Windows" }));
      expect(
        dialog.getByRole("button", { name: "common.copy npm ≤ 11.15" }),
      ).toBeEnabled();
      expect(
        dialog.getByRole("button", { name: "common.copy npm 11.16+" }),
      ).toBeEnabled();
      expect(
        dialog.queryByRole("button", { name: "common.copy npm (OpenCode 1)" }),
      ).toBeNull();
      expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    } finally {
      platform.mockRestore();
    }
  });

  it("keeps DSH commands in the catalog and shows the detected npm channel", async () => {
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Macintosh; Intel Mac OS X");
    try {
      const getVersions = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
        (await getVersions(tools)).map((result: ToolVersions[number]) =>
          result.name === "dsh"
            ? {
                ...result,
                env_type: "macos",
                version: "0.2.2-rc.5",
                latest_version: "0.2.2-rc.5",
                manual_update_only: true,
              }
            : result,
        ),
      );
      mockToolInstallations("dsh", [
        candidate(null, {
          source: "npm",
          path: "/qa/bin/dsh",
          version: "0.2.2-rc.5",
        }),
        candidate(null, {
          source: "npm",
          path: "/qa/alternate/bin/dsh",
          version: "0.2.1",
        }),
      ]);
      await renderApps();
      const user = userEvent.setup();
      const row = card("DeepSeek Harness");
      expect(await row.findByText("0.2.2-rc.5")).toBeVisible();
      await user.click(
        row.getByRole("button", { name: "appsPage.otherInstalls" }),
      );
      const details = within(
        await row.findByRole("region", {
          name: "appsPage.inspectInstallations",
        }),
      );
      expect(details.getByText("0.2.2-rc.5")).toBeVisible();
      expect(details.getByText("0.2.1")).toBeVisible();
      expect(
        row.queryByRole("button", { name: "appsPage.manualCommands" }),
      ).toBeNull();
      expect(
        row.queryByRole("button", { name: "settings.toolInstall" }),
      ).toBeNull();
      expect(
        row.queryByRole("button", { name: "appsPage.manualUpdateGuide" }),
      ).toBeNull();
      await openInstallCommands(user);
      const dialog = within(screen.getByRole("dialog"));
      await user.click(
        dialog.getByRole("button", { name: "DeepSeek Harness" }),
      );
      const installed = (
        await dialog.findAllByText("appsPage.installAlreadyInstalled")
      )[0];
      expect(within(installed.parentElement!).getByText("npm")).toBeVisible();
      expect(
        dialog.getByRole("button", { name: "common.copy npm" }),
      ).toBeEnabled();
      await user.click(
        dialog.getByRole("button", { name: "common.copy npx (Web UI)" }),
      );
      expect(mocks.copyText).toHaveBeenCalledWith("npx @deepseek-ai/dsh web");
      expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    } finally {
      platform.mockRestore();
    }
  });

  it.each([
    {
      envType: "macos",
      platformLabel: "macOS",
      userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X)",
      navigatorPlatform: "MacIntel",
    },
    {
      envType: "linux",
      platformLabel: "Linux",
      userAgent: "Mozilla/5.0 (X11; Linux x86_64)",
      navigatorPlatform: "Linux x86_64",
    },
    {
      envType: "windows",
      platformLabel: "Windows",
      userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
      navigatorPlatform: "Win32",
    },
  ])(
    "keeps npm installation available for another global prefix on $envType",
    async ({ envType, platformLabel, userAgent, navigatorPlatform }) => {
      const agent = vi
        .spyOn(navigator, "userAgent", "get")
        .mockReturnValue(userAgent);
      const platform = vi
        .spyOn(navigator, "platform", "get")
        .mockReturnValue(navigatorPlatform);
      try {
        const getVersions = mocks.getToolVersions.getMockImplementation()!;
        mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
          (await getVersions(tools)).map((result: ToolVersions[number]) => ({
            ...result,
            env_type: envType,
          })),
        );
        mockToolInstallations("codebuddy", [
          candidate(null, {
            source: "npm",
            path:
              envType === "windows"
                ? "C:/qa/old-prefix/codebuddy.cmd"
                : "/qa/old-prefix/bin/codebuddy",
            version: "1.0.0",
          }),
        ]);
        await renderApps();
        const user = userEvent.setup();
        await openInstallCommands(user);
        const dialog = within(screen.getByRole("dialog"));
        await user.click(dialog.getByRole("button", { name: "CodeBuddy CLI" }));
        expect(
          dialog.getByRole("button", { name: "settings.toolInstall npm" }),
        ).toBeEnabled();
        expect(
          dialog.getByText(platformLabel, { selector: "p" }),
        ).toBeVisible();
        await waitFor(() =>
          expect(
            dialog.getAllByText("appsPage.installAlreadyInstalled").length,
          ).toBeGreaterThan(1),
        );
      } finally {
        agent.mockRestore();
        platform.mockRestore();
      }
    },
  );

  it("disables npm installation when its runtime is missing and retains copy", async () => {
    mocks.getInstallManagerAvailability.mockResolvedValue({
      npm: true,
      node: false,
    });
    await renderApps();
    const user = userEvent.setup();
    await openInstallCommands(user);
    const dialog = within(screen.getByRole("dialog"));
    await user.click(dialog.getByRole("button", { name: "CodeBuddy CLI" }));
    await waitFor(() =>
      expect(
        dialog.getByRole("button", { name: "settings.toolInstall npm" }),
      ).toBeDisabled(),
    );
    expect(
      dialog.getByRole("button", { name: "common.copy npm" }),
    ).toBeEnabled();
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
  });

  it("offers the original package manager for a manual-only Linux OpenCode update", async () => {
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("X11; Linux x86_64");
    const platformName = vi
      .spyOn(navigator, "platform", "get")
      .mockReturnValue("Linux x86_64");
    try {
      const getVersions = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
        (await getVersions(tools)).map((result: ToolVersions[number]) =>
          result.name === "opencode"
            ? {
                ...result,
                env_type: "linux",
                version: "2.3.1",
                latest_version: null,
                manual_update_only: true,
              }
            : result,
        ),
      );
      await renderApps();
      const row = card("OpenCode");
      expect(
        row.queryByRole("button", { name: "settings.toolUpdate" }),
      ).toBeNull();
      await userEvent.click(
        row.getByRole("button", { name: "appsPage.manualUpdateGuide" }),
      );
      const dialog = within(screen.getByRole("dialog"));
      expect(dialog.getByText("appsPage.installManualUpdate")).toBeVisible();
      expect(
        dialog.getAllByRole("button", { name: /^common.copy / }).length,
      ).toBeGreaterThan(0);
      expect(
        dialog.queryByRole("button", { name: /^settings.toolInstall / }),
      ).toBeNull();
      expect(
        dialog.queryByRole("button", { name: /^settings.toolInstall / }),
      ).toBeNull();
    } finally {
      platform.mockRestore();
      platformName.mockRestore();
    }
  });

  it("waits for WSL detection before offering copyable install commands", async () => {
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Windows NT 10.0");
    const detection = deferred<ToolVersions>();
    mocks.getToolVersions.mockImplementation(() => detection.promise);
    try {
      const user = userEvent.setup();
      const { AppsPage } = await import("@/components/apps/AppsPage");
      mountApps(AppsPage);
      await openInstallCommands(user);
      const dialog = within(screen.getByRole("dialog"));
      expect(dialog.getByRole("status")).toHaveTextContent(
        "appsPage.installEnvironmentPending",
      );
      expect(dialog.queryByRole("button", { name: /^common.copy/ })).toBeNull();
      await user.click(dialog.getByRole("button", { name: "Windows" }));
      expect(
        dialog.getByRole("button", { name: "common.copy PowerShell" }),
      ).toBeEnabled();
      await user.click(dialog.getByRole("button", { name: "WSL" }));
      expect(
        dialog.getByRole("button", { name: "common.copy curl" }),
      ).toBeEnabled();
      expect(
        dialog.getByText("appsPage.installWslDetectionHint"),
      ).toBeVisible();
      await act(async () =>
        detection.resolve([
          {
            name: "claude",
            version: null,
            latest_version: null,
            error: null,
            installed_but_broken: false,
            env_type: "wsl",
            wsl_distro: "Ubuntu",
            update_blocked_by_node: null,
          },
        ]),
      );
      expect(
        dialog.queryByRole("button", { name: /^settings.toolInstall / }),
      ).toBeNull();
      expect(dialog.getByText("WSL · Ubuntu")).toBeVisible();
      expect(
        dialog.getByRole("button", { name: "common.copy curl" }),
      ).toBeEnabled();
      expect(
        dialog.queryByRole("button", { name: "common.copy PowerShell" }),
      ).toBeNull();
    } finally {
      platform.mockRestore();
    }
  });

  it.each([
    ["Macintosh", false, true],
    ["X11; Linux x86_64", true, true],
    ["Windows NT 10.0", false, false],
    ["Windows NT 10.0 (WSL)", true, true],
  ])(
    "filters OpenCode install channels for %s",
    async (userAgent, hasAur, hasUnixInstallers) => {
      const platform = vi
        .spyOn(navigator, "userAgent", "get")
        .mockReturnValue(userAgent);
      try {
        missing.add("claude");
        missing.add("opencode");
        missing.add("copilot");
        const wsl = userAgent.endsWith("(WSL)");
        if (wsl) {
          const getVersions = mocks.getToolVersions.getMockImplementation()!;
          mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
            (await getVersions(tools)).map((result: ToolVersions[number]) =>
              result.name === "opencode"
                ? { ...result, env_type: "wsl", wsl_distro: "Ubuntu" }
                : result,
            ),
          );
        }
        const user = userEvent.setup();
        await renderApps();
        await openInstallCommands(user);
        const dialog = within(screen.getByRole("dialog"));
        if (userAgent.startsWith("Windows")) {
          expect(
            dialog.getByText(
              "winget install --id Anthropic.ClaudeCode --exact",
            ),
          ).toBeVisible();
          expect(
            dialog.queryByText("brew install --cask claude-code"),
          ).toBeNull();
        }
        const search = dialog.getByRole("searchbox", {
          name: "appsPage.installCommandApp",
        });
        const appList = within(
          dialog.getByRole("list", { name: "appsPage.manualCommands" }),
        );
        const names = appList
          .getAllByRole("button")
          .map((button) => button.lastElementChild?.textContent ?? "");
        expect(names).toEqual(
          [...names].sort((a, b) => a.localeCompare(b, "en")),
        );
        await user.type(search, "NO-SUCH-APP");
        expect(appList.getByRole("status")).toHaveTextContent(
          "appsPage.installAppNotFound",
        );
        await user.clear(search);
        await user.type(search, "OPENCODE");
        expect(appList.getAllByRole("button")).toHaveLength(1);
        await user.click(appList.getByRole("button", { name: "OpenCode" }));
        if (wsl) expect(dialog.getByText("WSL · Ubuntu")).toBeVisible();
        expect(dialog.queryByText("paru -S opencode-beta") !== null).toBe(
          hasAur,
        );
        expect(
          dialog.queryByText("brew install anomalyco/tap/opencode-v2") !== null,
        ).toBe(hasUnixInstallers);
        expect(
          dialog.queryByText(/https:\/\/opencode\.ai\/v2\/install/) !== null,
        ).toBe(hasUnixInstallers);
        expect(
          dialog.queryByRole("button", {
            name: "common.copy npm (OpenCode 1)",
          }),
        ).toBeNull();
        await user.click(
          dialog.getByRole("button", { name: "appsPage.installOfficialSite" }),
        );
        expect(mocks.openExternal).toHaveBeenLastCalledWith(
          "https://opencode.ai/docs/#cli",
        );
        expect(dialog.queryByText(/claude-code@latest/)).toBeNull();
        await user.click(
          dialog.getByRole("button", { name: "common.copy npm ≤ 11.15" }),
        );
        expect(mocks.copyText).toHaveBeenLastCalledWith(
          "npm install -g --ignore-scripts=false @opencode/cli",
        );
        await user.clear(search);
        await user.type(search, "GitHub Copilot CLI");
        await user.click(
          appList.getByRole("button", { name: "GitHub Copilot CLI" }),
        );
        expect(
          dialog.queryByText("brew install --cask copilot-cli") !== null,
        ).toBe(userAgent === "Macintosh" || userAgent.startsWith("X11"));
        expect(
          dialog.queryByRole("button", {
            name: "settings.toolInstall Homebrew",
          }) !== null,
        ).toBe(userAgent === "Macintosh");
        expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
      } finally {
        platform.mockRestore();
      }
    },
  );

  it.each([["Windows NT 10.0"], ["X11; Linux x86_64"]])(
    "shows the official Hermes uninstall command for %s",
    async (userAgent) => {
      const platform = vi
        .spyOn(navigator, "userAgent", "get")
        .mockReturnValue(userAgent);
      try {
        const user = userEvent.setup();
        await renderApps();
        await user.click(
          screen.getByRole("button", { name: "appsPage.moreActions" }),
        );
        await user.click(
          await screen.findByRole("menuitem", {
            name: "settings.manualUninstallCommands",
          }),
        );
        const dialog = within(screen.getByRole("dialog"));
        await user.click(dialog.getByRole("button", { name: "Hermes" }));
        expect(
          dialog.getByRole("heading", { level: 3, name: "Hermes" }),
        ).toBeInTheDocument();
        expect(dialog.getByText("hermes uninstall --yes")).toBeInTheDocument();
        expect(
          dialog.queryByText("npm uninstall -g @openai/codex"),
        ).not.toBeInTheDocument();
        await user.click(
          dialog.getByRole("button", {
            name: "settings.copyToolUninstallCommand",
          }),
        );
        expect(mocks.copyText).toHaveBeenCalledWith("hermes uninstall --yes");
        expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
      } finally {
        platform.mockRestore();
      }
    },
  );

  it("keeps manual commands visible when copying fails", async () => {
    mocks.copyText.mockRejectedValueOnce(new Error("clipboard unavailable"));
    const user = userEvent.setup();
    await renderApps();
    await user.click(
      screen.getByRole("button", { name: "appsPage.moreActions" }),
    );
    await user.click(
      await screen.findByRole("menuitem", {
        name: "settings.manualUninstallCommands",
      }),
    );
    const dialog = within(screen.getByRole("dialog"));
    await user.click(dialog.getByRole("button", { name: "Codex" }));
    const codexRow = within(
      dialog.getByText("npm uninstall -g @openai/codex").closest("li")!,
    );
    await user.click(codexRow.getByRole("button"));
    expect(mocks.error).toHaveBeenCalledWith(
      "settings.uninstallCommandCopyFailed",
    );
    expect(
      codexRow.getByText("npm uninstall -g @openai/codex"),
    ).toBeInTheDocument();
    expect(mocks.success).not.toHaveBeenCalled();
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
  });

  it("automatically detects Windows and filters methods and search results per app", async () => {
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Windows NT 10.0");
    try {
      const user = userEvent.setup();
      await renderApps();
      await user.click(
        screen.getByRole("button", { name: "appsPage.moreActions" }),
      );
      await user.click(
        await screen.findByRole("menuitem", {
          name: "settings.manualUninstallCommands",
        }),
      );
      const dialog = within(screen.getByRole("dialog"));
      const header = () =>
        within(dialog.getByRole("heading", { level: 3 }).parentElement!);
      const envGroup = within(
        dialog.getByRole("group", {
          name: "settings.manualUninstallEnvironment",
        }),
      );
      expect(header().getByText("Windows")).toBeInTheDocument();
      expect(envGroup.getByRole("button", { name: "Windows" })).toHaveAttribute(
        "aria-pressed",
        "true",
      );

      // OpenCode on Windows shows npm, pnpm (v1 & v2), yarn, and bun v2, but not bun v1/vite/Homebrew.
      await user.click(dialog.getByRole("button", { name: "OpenCode" }));
      expect(
        dialog.getByText("pnpm remove -g opencode-ai"),
      ).toBeInTheDocument();
      // OpenCode 2 is a separate package.
      expect(
        dialog.getByText("pnpm remove -g @opencode/cli"),
      ).toBeInTheDocument();
      expect(
        dialog.getByText("yarn global remove @opencode/cli"),
      ).toBeInTheDocument();
      expect(
        dialog.queryByText("bun remove -g opencode-ai"),
      ).not.toBeInTheDocument();
      expect(
        dialog.getByText("bun remove -g @opencode/cli"),
      ).toBeInTheDocument();
      expect(
        dialog.queryByText("vp remove -g @opencode/cli"),
      ).not.toBeInTheDocument();
      expect(dialog.queryByText(/brew uninstall/)).not.toBeInTheDocument();

      // OpenClaw on Windows shows npm, pnpm, and bun with its Gateway and Bun launcher hints.
      await user.click(dialog.getByRole("button", { name: "OpenClaw" }));
      expect(dialog.getByText("npm uninstall -g openclaw")).toBeInTheDocument();
      expect(dialog.getByText("pnpm remove -g openclaw")).toBeInTheDocument();
      expect(dialog.getByText("bun remove -g openclaw")).toBeInTheDocument();
      expect(
        dialog.getByText("settings.manualUninstallOpenClawHint"),
      ).toBeInTheDocument();
      expect(
        dialog.getByText("settings.manualUninstallBunLauncherHint"),
      ).toBeInTheDocument();

      // Oh My Pi shows bun removal.
      await user.click(dialog.getByRole("button", { name: "Oh My Pi" }));
      expect(
        dialog.getByText("bun remove -g @oh-my-pi/pi-coding-agent"),
      ).toBeInTheDocument();

      // Antigravity CLI has no Windows package-manager uninstall command, only guidance.
      await user.click(dialog.getByRole("button", { name: "Antigravity CLI" }));
      expect(
        dialog.getByText("settings.manualUninstallOtherMethods"),
      ).toBeInTheDocument();
      expect(
        dialog.queryByRole("button", {
          name: "settings.copyToolUninstallCommand",
        }),
      ).toBeNull();

      // Sidebar search filters apps and handles no-match state.
      const searchBox = dialog.getByRole("searchbox", {
        name: "appsPage.installCommandApp",
      });
      await user.type(searchBox, "no-such-app");
      expect(
        dialog.getByText("appsPage.installAppNotFound"),
      ).toBeInTheDocument();

      expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    } finally {
      platform.mockRestore();
    }
  });

  it.each([
    { before: ["npm"], after: ["npm", "pnpm"] },
    { before: ["npm", "pnpm"], after: ["npm"] },
    { before: ["npm", "pnpm"], after: [] },
  ])(
    "refreshes native uninstall channels from $before to $after after diagnosis",
    async ({ before, after }) => {
      const platform = vi
        .spyOn(navigator, "userAgent", "get")
        .mockReturnValue("Windows NT 10.0");
      onTestFinished(() => platform.mockRestore());
      const copies = (sources: string[]) =>
        sources.map((source, index) =>
          candidate(null, {
            source,
            path: `C:/${source}/claude.exe`,
            is_path_default: index === 0,
          }),
        );
      mocks.listToolInstallations.mockResolvedValue([
        { tool: "claude", installs: copies(before) },
      ]);
      mockToolInstallations("claude", copies(before));
      mocks.probeToolInstallations.mockResolvedValue([
        report("claude", { installs: copies(after) }),
      ]);
      const user = userEvent.setup();
      await renderApps();
      const openAction = async (name: string) => {
        await user.click(
          screen.getByRole("button", { name: "appsPage.moreActions" }),
        );
        await user.click(await screen.findByRole("menuitem", { name }));
      };
      await openAction("settings.toolDiagnose");
      await waitForOverlayTransition();
      await openAction("settings.manualUninstallCommands");
      const dialog = within(screen.getByRole("dialog"));
      // The version probe still reports Claude Code, even when no channel remains.
      const badges = within(
        dialog.getByText("appsPage.installAlreadyInstalled").parentElement!,
      );
      for (const source of ["npm", "pnpm"]) {
        expect(Boolean(badges.queryByText(source))).toBe(
          after.includes(source),
        );
      }
    },
  );

  it.each([
    ["updates the detected environments and per-client WSL commands", false],
    ["preserves a manual environment selection during detection", true],
  ] as const)("%s", async (_name, manualOverride) => {
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Windows NT 10.0");
    try {
      // WSL tools retain native paths only in the host overview.
      mocks.listToolInstallations.mockResolvedValue([
        {
          tool: "opencode",
          is_wsl: true,
          installs: ["npm", "npm", "pnpm"].map((source, index) => ({
            source,
            path: `C:/tools/${index}/opencode.exe`,
            is_path_default: index === 0,
          })),
        },
      ]);
      mockToolInstallations("opencode", []);
      const pending = deferred<ToolVersions>();
      const getVersions = mocks.getToolVersions.getMockImplementation()!;
      const opencode = (await getVersions(["opencode"])) as ToolVersions;
      mocks.getToolVersions.mockImplementation((tools: string[]) =>
        tools.includes("opencode") ? pending.promise : getVersions(tools),
      );
      const user = userEvent.setup();
      const { AppsPage } = await import("@/components/apps/AppsPage");
      mountApps(AppsPage);
      await user.click(
        screen.getByRole("button", { name: "appsPage.moreActions" }),
      );
      await user.click(
        await screen.findByRole("menuitem", {
          name: "settings.manualUninstallCommands",
        }),
      );
      const dialog = within(screen.getByRole("dialog"));
      const header = () =>
        within(dialog.getByRole("heading", { level: 3 }).parentElement!);
      const envGroup = within(
        dialog.getByRole("group", {
          name: "settings.manualUninstallEnvironment",
        }),
      );
      await user.click(dialog.getByRole("button", { name: "OpenCode" }));
      expect(header().getByText("Windows")).toBeInTheDocument();
      expect(envGroup.getByRole("button", { name: "Windows" })).toHaveAttribute(
        "aria-pressed",
        "true",
      );
      expect(
        dialog.queryByText("bun remove -g opencode-ai"),
      ).not.toBeInTheDocument();

      const chooseEnvironment = async (
        name: "Windows" | "macOS" | "Linux / WSL",
      ) => {
        await user.click(envGroup.getByRole("button", { name }));
        await waitFor(() =>
          expect(envGroup.getByRole("button", { name })).toHaveAttribute(
            "aria-pressed",
            "true",
          ),
        );
      };
      const installed = () =>
        within(
          dialog.getByText("appsPage.installAlreadyInstalled").parentElement!,
        );
      expect(installed().getByText("npm")).toBeInTheDocument();
      expect(installed().getByText("pnpm")).toBeInTheDocument();

      // Selecting the currently detected Windows environment explicitly makes
      // it an override; the pending WSL detection must not replace that choice.
      if (manualOverride) await chooseEnvironment("Windows");
      await act(async () =>
        pending.resolve(
          opencode.map((tool) => ({
            ...tool,
            env_type: "wsl",
            wsl_distro: "Ubuntu",
          })),
        ),
      );
      if (manualOverride) {
        expect(header().getByText("Windows")).toBeInTheDocument();
        expect(
          dialog.queryByText("bun remove -g opencode-ai"),
        ).not.toBeInTheDocument();
      } else {
        expect(installed().queryByText("npm")).not.toBeInTheDocument();
        expect(header().getByText("WSL · Ubuntu")).toBeInTheDocument();
        expect(
          envGroup.getByRole("button", { name: "Linux / WSL" }),
        ).toHaveAttribute("aria-pressed", "true");
        expect(
          dialog.getByText("bun remove -g @opencode/cli"),
        ).toBeInTheDocument();
        expect(
          dialog.getByText("brew uninstall --formula opencode"),
        ).toBeInTheDocument();
        expect(
          dialog.getByText("brew uninstall --formula anomalyco/tap/opencode"),
        ).toBeInTheDocument();
        expect(
          dialog.queryByText("brew uninstall --cask codex"),
        ).not.toBeInTheDocument();

        // Switching to OpenClaw still shows its own auto-detected Windows environment.
        await user.click(dialog.getByRole("button", { name: "OpenClaw" }));
        expect(header().getByText("Windows")).toBeInTheDocument();
        expect(dialog.getByText("bun remove -g openclaw")).toBeInTheDocument();

        await user.click(dialog.getByRole("button", { name: "OpenCode" }));
        expect(header().getByText("WSL · Ubuntu")).toBeInTheDocument();
        await chooseEnvironment("Windows");
      }
      expect(installed().getByText("npm")).toBeInTheDocument();
      expect(installed().getByText("pnpm")).toBeInTheDocument();

      await chooseEnvironment("macOS");
      expect(
        dialog.queryByText("appsPage.installAlreadyInstalled"),
      ).not.toBeInTheDocument();
      expect(header().getByText("macOS")).toBeInTheDocument();
      await user.click(dialog.getByRole("button", { name: "Codex" }));
      expect(
        dialog.getByText("brew uninstall --cask codex"),
      ).toBeInTheDocument();
      expect(dialog.queryByText("WSL · Ubuntu")).not.toBeInTheDocument();

      // A manual switch also drops commands unsupported in the new environment.
      await chooseEnvironment("Windows");
      expect(installed().queryByText("npm")).not.toBeInTheDocument();
      expect(header().getByText("Windows")).toBeInTheDocument();
      expect(
        dialog.queryByText("brew uninstall --cask codex"),
      ).not.toBeInTheDocument();
      await chooseEnvironment("Linux / WSL");
      expect(header().getByText("Linux / WSL")).toBeInTheDocument();
      await user.click(dialog.getByRole("button", { name: "OpenCode" }));
      expect(dialog.getByText("bun remove -g opencode-ai")).toBeInTheDocument();
      expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    } finally {
      platform.mockRestore();
    }
  });

  describe("Windows direct install button", () => {
    let spies: { mockRestore: () => void }[] = [];
    beforeEach(() => {
      spies = [
        vi
          .spyOn(navigator, "userAgent", "get")
          .mockReturnValue("Windows NT 10.0"),
        vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32"),
      ];
    });
    afterEach(() => spies.forEach((spy) => spy.mockRestore()));

    const openDialog = async (preferredTerminal?: string) => {
      if (preferredTerminal) mocks.settings = { preferredTerminal };
      const user = userEvent.setup();
      await renderApps();
      await openInstallCommands(user);
      return { user, dialog: within(screen.getByRole("dialog")) };
    };

    it("is only on the CMD entry by default", async () => {
      const { user, dialog } = await openDialog();
      expect(
        dialog.getByRole("button", {
          name: "settings.toolInstall Command Prompt (CMD)",
        }),
      ).toBeEnabled();
      expect(
        dialog.getByRole("button", { name: "settings.toolInstall npm" }),
      ).toBeEnabled();
      expect(
        dialog.queryByRole("button", {
          name: "settings.toolInstall PowerShell",
        }),
      ).toBeNull();
      expect(
        dialog.queryByRole("button", { name: "settings.toolInstall WinGet" }),
      ).toBeNull();
      await user.click(
        dialog.getByRole("button", {
          name: "settings.toolInstall Command Prompt (CMD)",
        }),
      );
      expect(mocks.runToolLifecycleAction).toHaveBeenLastCalledWith(
        ["claude"],
        "install",
        {},
        undefined,
        undefined,
        "cmd",
      );
    });

    it("is only on the PowerShell entry when PowerShell is preferred", async () => {
      const { user, dialog } = await openDialog("powershell");
      expect(
        dialog.getByRole("button", { name: "settings.toolInstall PowerShell" }),
      ).toBeEnabled();
      expect(
        dialog.getByRole("button", { name: "settings.toolInstall npm" }),
      ).toBeEnabled();
      expect(
        dialog.queryByRole("button", {
          name: "settings.toolInstall Command Prompt (CMD)",
        }),
      ).toBeNull();
      expect(
        dialog.queryByRole("button", { name: "settings.toolInstall WinGet" }),
      ).toBeNull();
      await user.click(
        dialog.getByRole("button", { name: "settings.toolInstall PowerShell" }),
      );
      expect(mocks.runToolLifecycleAction).toHaveBeenLastCalledWith(
        ["claude"],
        "install",
        {},
        undefined,
        undefined,
        "powershell",
      );
      await user.click(dialog.getByRole("button", { name: "Antigravity CLI" }));
      expect(
        dialog.getByRole("button", { name: "settings.toolInstall PowerShell" }),
      ).toBeEnabled();
      await user.click(dialog.getByRole("button", { name: "Hermes" }));
      expect(
        dialog.getByRole("button", { name: "settings.toolInstall PowerShell" }),
      ).toBeEnabled();
    });

    it("is on both shell entries when Windows Terminal is preferred", async () => {
      const { user, dialog } = await openDialog("wt");
      expect(
        dialog.getByRole("button", {
          name: "settings.toolInstall PowerShell",
        }),
      ).toBeEnabled();
      expect(
        dialog.getByRole("button", {
          name: "settings.toolInstall Command Prompt (CMD)",
        }),
      ).toBeEnabled();
      expect(
        dialog.getByRole("button", { name: "settings.toolInstall npm" }),
      ).toBeEnabled();
      await user.click(
        dialog.getByRole("button", { name: "settings.toolInstall PowerShell" }),
      );
      expect(mocks.runToolLifecycleAction).toHaveBeenLastCalledWith(
        ["claude"],
        "install",
        {},
        undefined,
        undefined,
        "powershell",
      );
      expect(
        dialog.getByRole("button", { name: "common.copy PowerShell" }),
      ).toBeEnabled();
      expect(
        dialog.getByRole("button", {
          name: "common.copy Command Prompt (CMD)",
        }),
      ).toBeEnabled();
    });
  });

  it("keeps Windows terminal install button available to retry when native install exists", async () => {
    const agent = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Windows NT 10.0");
    const platform = vi
      .spyOn(navigator, "platform", "get")
      .mockReturnValue("Win32");
    try {
      const psCopy = candidate(null, {
        source: "powershell",
        path: "C:/Users/me/.local/bin/claude.exe",
        version: "2.0.0",
      });
      mockToolInstallations("claude", [psCopy]);
      mocks.probeToolInstallations.mockImplementation(async (tools: string[]) =>
        tools.map((name) =>
          report(name, { installs: name === "claude" ? [psCopy] : [] }),
        ),
      );
      const user = userEvent.setup();
      let view = await renderApps();
      await openInstallCommands(user);
      let dialog = within(screen.getByRole("dialog"));
      await waitFor(() =>
        expect(
          dialog.getAllByText("appsPage.installAlreadyInstalled").length,
        ).toBeGreaterThan(1),
      );
      const cmdRetry = dialog.getByRole("button", {
        name: "settings.toolInstall Command Prompt (CMD)",
      });
      expect(cmdRetry).toBeEnabled();
      mocks.runToolLifecycleAction.mockRejectedValueOnce(
        new Error("install failed"),
      );
      await user.click(cmdRetry);
      expect(mocks.runToolLifecycleAction).toHaveBeenLastCalledWith(
        ["claude"],
        "install",
        {},
        undefined,
        undefined,
        "cmd",
      );
      await waitFor(() => expect(cmdRetry).toBeEnabled());
      await user.click(dialog.getByRole("button", { name: "common.close" }));
      await waitForOverlayTransition();
      view.unmount();

      mocks.settings = { preferredTerminal: "powershell" };
      view = await renderApps();
      await openInstallCommands(user);
      dialog = within(screen.getByRole("dialog"));
      await waitFor(() =>
        expect(
          dialog.getAllByText("appsPage.installAlreadyInstalled").length,
        ).toBeGreaterThan(1),
      );
      const psRetry = dialog.getByRole("button", {
        name: "settings.toolInstall PowerShell",
      });
      expect(psRetry).toBeEnabled();
      await user.click(psRetry);
      expect(mocks.runToolLifecycleAction).toHaveBeenLastCalledWith(
        ["claude"],
        "install",
        {},
        undefined,
        undefined,
        "powershell",
      );
      await waitFor(() => expect(psRetry).toBeEnabled());
      view.unmount();
    } finally {
      agent.mockRestore();
      platform.mockRestore();
    }
  });

  it("disables Windows terminal install button when unavailable and keeps copy enabled", async () => {
    const agent = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Windows NT 10.0");
    const platform = vi
      .spyOn(navigator, "platform", "get")
      .mockReturnValue("Win32");
    try {
      mocks.getInstallManagerAvailability.mockResolvedValue({
        cmd: false,
        powershell: false,
      });
      mocks.settings = { preferredTerminal: "cmd" };
      const user = userEvent.setup();
      let view = await renderApps();
      await openInstallCommands(user);
      let dialog = within(screen.getByRole("dialog"));
      await waitFor(() =>
        expect(
          dialog.getByRole("button", {
            name: "settings.toolInstall Command Prompt (CMD)",
          }),
        ).toBeDisabled(),
      );
      expect(
        dialog.getByRole("button", {
          name: "common.copy Command Prompt (CMD)",
        }),
      ).toBeEnabled();
      await user.click(dialog.getByRole("button", { name: "common.close" }));
      await waitForOverlayTransition();
      view.unmount();

      mocks.settings = { preferredTerminal: "powershell" };
      view = await renderApps();
      await openInstallCommands(user);
      dialog = within(screen.getByRole("dialog"));
      await waitFor(() =>
        expect(
          dialog.getByRole("button", {
            name: "settings.toolInstall PowerShell",
          }),
        ).toBeDisabled(),
      );
      expect(
        dialog.getByRole("button", { name: "common.copy PowerShell" }),
      ).toBeEnabled();
      view.unmount();
    } finally {
      agent.mockRestore();
      platform.mockRestore();
    }
  });

  it("isolates inner scroll containers from dialog wheel-lock near top and resets scroll on app switch", async () => {
    const user = userEvent.setup();
    await renderApps();

    const verifyScrollBehavior = async (
      leftListName: string,
      sampleCommandPattern: RegExp,
      switchAppName: string,
      expectDecoupledBorder: boolean,
    ) => {
      const dialog = within(screen.getByRole("dialog"));
      const leftList = dialog.getByRole("list", { name: leftListName });
      expect(leftList).toHaveClass("overscroll-contain");

      const sampleCode = dialog.getByText(sampleCommandPattern);
      const commandList = sampleCode.closest("ul")!;
      const scrollContainer = commandList.parentElement!;
      expect(scrollContainer).toHaveClass("overflow-y-auto");
      expect(scrollContainer).toHaveClass("overscroll-contain");
      if (expectDecoupledBorder) {
        expect(scrollContainer).not.toHaveClass("rounded-panel");
        expect(commandList).toHaveClass("rounded-panel");
      }

      scrollContainer.style.overflowY = "auto";
      Object.defineProperty(scrollContainer, "scrollHeight", {
        configurable: true,
        value: 600,
      });
      Object.defineProperty(scrollContainer, "clientHeight", {
        configurable: true,
        value: 200,
      });
      scrollContainer.scrollTop = 0.5;

      const wheelEvent = new WheelEvent("wheel", {
        deltaY: -100,
        bubbles: true,
        cancelable: true,
      });
      sampleCode.dispatchEvent(wheelEvent);
      expect(wheelEvent.defaultPrevented).toBe(false);

      scrollContainer.scrollTop = 120;
      await user.click(dialog.getByRole("button", { name: switchAppName }));
      expect(scrollContainer.scrollTop).toBe(0);

      await user.click(dialog.getByRole("button", { name: "common.close" }));
      await waitForOverlayTransition();
    };

    await openInstallCommands(user);
    await verifyScrollBehavior(
      "appsPage.manualCommands",
      /npm install -g/,
      "Codex",
      true,
    );

    await user.click(
      screen.getByRole("button", { name: "appsPage.moreActions" }),
    );
    await user.click(
      await screen.findByRole("menuitem", {
        name: "settings.manualUninstallCommands",
      }),
    );
    await verifyScrollBehavior(
      "settings.manualUninstallCommands",
      /npm uninstall -g/,
      "Codex",
      false,
    );
  });

  it("shows update guide instead of update when any app detects a new version without a managed updater", async () => {
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Windows NT 10.0");
    try {
      const getVersions = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
        (await getVersions(tools)).map((result: ToolVersions[number]) => {
          if (result.name === "copilot") {
            return {
              ...result,
              env_type: "windows",
              version: "1.0.128-2",
              latest_version: "1.0.129-1",
              manual_update_only: true,
            };
          }
          if (result.name === "claude") {
            return {
              ...result,
              env_type: "windows",
              version: "2.1.0",
              latest_version: "2.1.5",
              manual_update_only: false,
            };
          }
          return result;
        }),
      );
      mockToolInstallations("copilot", [
        candidate(null, {
          path: "C:/Users/me/AppData/Local/GitHubCopilotCLI/copilot.exe",
          source: "msi",
          version: "1.0.128-2",
        }),
      ]);
      mockToolInstallations("claude", [
        candidate(null, {
          path: "C:/Users/me/AppData/Local/Microsoft/WinGet/Links/claude.exe",
          source: "winget",
          version: "2.1.0",
        }),
      ]);
      mocks.getToolInstallationReports.mockImplementation(
        async (tools: string[]) =>
          tools.map((tool) =>
            report(tool, {
              unmanaged: tool === "copilot" || tool === "claude",
            }),
          ),
      );

      await renderApps();

      const claudeRow = card("Claude Code");
      expect(claudeRow.getByText("appsPage.newVersion")).toBeVisible();
      expect(
        claudeRow.queryByRole("button", { name: "settings.toolUpdate" }),
      ).toBeNull();
      expect(
        claudeRow.getByRole("button", { name: "appsPage.manualUpdateGuide" }),
      ).toBeEnabled();

      const copilotRow = card("GitHub Copilot CLI");
      expect(copilotRow.getByText("appsPage.newVersion")).toBeVisible();
      expect(
        copilotRow.queryByRole("button", { name: "settings.toolUpdate" }),
      ).toBeNull();
      await userEvent.click(
        copilotRow.getByRole("button", { name: "appsPage.manualUpdateGuide" }),
      );

      const dialog = within(screen.getByRole("dialog"));
      expect(
        dialog.getByRole("heading", { name: "GitHub Copilot CLI" }),
      ).toBeVisible();
      expect(dialog.getByText("appsPage.installManualUpdate")).toBeVisible();
      expect(
        dialog.getByRole("button", { name: "common.copy WinGet" }),
      ).toBeEnabled();
      expect(
        dialog.getByRole("button", {
          name: "common.copy WinGet (Prerelease)",
        }),
      ).toBeEnabled();
      expect(
        dialog.getByRole("button", {
          name: "appsPage.installReleasePage GitHub Releases",
        }),
      ).toBeEnabled();
      expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    } finally {
      platform.mockRestore();
    }
  });

  it("keeps update on managed tools and shows update guide for secondary unmanaged copies", async () => {
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Windows NT 10.0");
    try {
      const getVersions = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
        (await getVersions(tools)).map((result: ToolVersions[number]) => {
          if (result.name === "codex") {
            return {
              ...result,
              env_type: "windows",
              version: "0.110.0",
              latest_version: "0.111.0",
              manual_update_only: false,
            };
          }
          if (result.name === "copilot") {
            return {
              ...result,
              env_type: "windows",
              version: "1.0.128",
              latest_version: "1.0.129",
              manual_update_only: false,
            };
          }
          return result;
        }),
      );
      mockToolInstallations("codex", [
        candidate(null, {
          path: "C:/npm/codex.cmd",
          source: "npm",
          version: "0.110.0",
        }),
      ]);
      mockToolInstallations("copilot", [
        candidate(null, {
          path: "C:/npm/copilot.cmd",
          source: "npm",
          version: "1.0.129",
        }),
        candidate(null, {
          path: "C:/Users/me/AppData/Local/GitHubCopilotCLI/copilot.exe",
          source: "msi",
          version: "1.0.128",
          is_path_default: false,
        }),
      ]);
      mocks.getToolInstallationUpdates.mockImplementation(
        async (tool: string) => {
          if (tool === "codex") {
            return [
              {
                installation: {
                  path: "C:/npm/codex.cmd",
                  real_path: "C:/npm/codex.cmd",
                  source: "npm",
                  version: "0.110.0",
                  runnable: true,
                  error: null,
                  exited_with_error: false,
                  is_path_default: true,
                },
                real_path: "C:/npm/codex.cmd",
                package_version: "0.110.0",
                latest_version: null,
                update_blocked_by_node: null,
                plan: null,
              },
            ];
          }
          if (tool === "copilot") {
            return [
              {
                installation: {
                  path: "C:/npm/copilot.cmd",
                  real_path: "C:/npm/copilot.cmd",
                  source: "npm",
                  version: "1.0.129",
                  runnable: true,
                  error: null,
                  exited_with_error: false,
                  is_path_default: true,
                },
                real_path: "C:/npm/copilot.cmd",
                package_version: "1.0.129",
                latest_version: "1.0.129",
                update_blocked_by_node: null,
                plan: {
                  tool: "copilot",
                  source: "npm",
                  command: "npm i -g @github/copilot@latest",
                  path: "C:/npm/copilot.cmd",
                  real_path: "C:/npm/copilot.cmd",
                },
              },
              {
                installation: {
                  path: "C:/Users/me/AppData/Local/GitHubCopilotCLI/copilot.exe",
                  real_path:
                    "C:/Users/me/AppData/Local/GitHubCopilotCLI/copilot.exe",
                  source: "msi",
                  version: "1.0.128",
                  runnable: true,
                  error: null,
                  exited_with_error: false,
                  is_path_default: false,
                },
                real_path:
                  "C:/Users/me/AppData/Local/GitHubCopilotCLI/copilot.exe",
                package_version: null,
                latest_version: "1.0.129",
                update_blocked_by_node: null,
                plan: null,
              },
            ];
          }
          return [];
        },
      );

      await renderApps();

      const codexRow = card("Codex");
      expect(
        codexRow.getByRole("button", { name: "settings.toolUpdate" }),
      ).toBeEnabled();
      expect(
        codexRow.queryByRole("button", { name: "appsPage.manualUpdateGuide" }),
      ).toBeNull();

      const copilotRow = card("GitHub Copilot CLI");
      await userEvent.click(
        copilotRow.getByRole("button", { name: "appsPage.otherInstalls" }),
      );
      const drawer = within(
        copilotRow.getByRole("region", {
          name: "appsPage.inspectInstallations",
        }),
      );
      await userEvent.click(
        drawer.getByRole("button", { name: "appsPage.manualUpdateGuide" }),
      );
      const dialog = within(screen.getByRole("dialog"));
      expect(dialog.getByText("appsPage.installManualUpdate")).toBeVisible();
    } finally {
      platform.mockRestore();
    }
  });

  it("keeps update for a selected npm copy when only the PATH default is manual", async () => {
    const platform = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Windows NT 10.0");
    try {
      const winget = {
        path: "C:/Users/me/AppData/Local/Microsoft/WinGet/Links/claude.exe",
        source: "winget",
        version: "2.1.0",
      };
      const npm = {
        path: "C:/npm/claude.cmd",
        source: "npm",
        version: "2.1.0",
        is_path_default: false,
      };
      const getVersions = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
        (await getVersions(tools)).map((result: ToolVersions[number]) =>
          result.name === "claude"
            ? {
                ...result,
                env_type: "windows",
                version: "2.1.0",
                latest_version: "2.1.5",
                manual_update_only: true,
              }
            : result,
        ),
      );
      mocks.getToolInstallationReports.mockImplementation(
        async (tools: string[]) =>
          tools.map((tool) =>
            report(
              tool,
              tool === "claude"
                ? {
                    unmanaged: true,
                    installs: [candidate(null, winget), candidate(null, npm)],
                  }
                : {},
            ),
          ),
      );
      mocks.getToolInstallationUpdates.mockImplementation(
        async (tool: string) =>
          tool === "claude"
            ? [winget, npm].map((install) => ({
                installation: {
                  is_path_default: true,
                  ...install,
                  real_path: install.path,
                  runnable: true,
                  error: null,
                  exited_with_error: false,
                },
                real_path: install.path,
                package_version: null,
                latest_version: "2.1.5",
                update_blocked_by_node: null,
                plan:
                  install === npm
                    ? {
                        tool: "claude",
                        source: "npm",
                        command: "npm i -g @anthropic-ai/claude-code@latest",
                        path: npm.path,
                        real_path: npm.path,
                      }
                    : null,
              }))
            : [],
      );
      mocks.getPreferredToolInstallation.mockResolvedValue({
        supported: true,
        path: npm.path,
        selected_path: npm.path,
        selected_real_path: npm.path,
        disabled_paths: [],
        selection: "explicit",
      });

      await renderApps();

      const row = card("Claude Code");
      expect(
        await row.findByRole("button", { name: "settings.toolUpdate" }),
      ).toBeEnabled();
      expect(
        row.queryByRole("button", { name: "appsPage.manualUpdateGuide" }),
      ).toBeNull();
    } finally {
      platform.mockRestore();
    }
  });
});
