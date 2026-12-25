import { vi, expect, it, describe } from "vitest";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import type { settingsApi } from "@/lib/api/settings";
import { createTestQueryClient } from "../utils/testQueryClient";
import { waitForOverlayTransition } from "../utils/overlayTransition";
import {
  mocks,
  mockInventoryFrom,
  mockToolInstallations,
  deferred,
  report,
  uninstallPlan,
  candidate,
  upgraded,
  outdated,
  missing,
  card,
  toggleManagement,
  updateButton,
  renderApps,
  mountApps,
  updateAllButton,
} from "./appsPageTestHelpers";
import type { ToolVersions } from "./appsPageTestHelpers";
import userEvent from "@testing-library/user-event";

describe("AppsPage installation channels", () => {
  it("rechecks a retargeted launcher whose path did not change", async () => {
    const old = candidate(null, {
      path: "/bin/kimi",
      real_path: "/v1/kimi",
      source: "npm",
    });
    const current = { ...old, real_path: "/v2/kimi", version: "2.0.0" };
    mockToolInstallations("kimi", [old]);
    mocks.getToolInstallationUpdates.mockResolvedValue([
      { installation: current, real_path: current.real_path },
    ]);
    mocks.listToolInstallations.mockImplementation(async (names) =>
      names.length === 1 ? [{ tool: "kimi", installs: [current] }] : [],
    );
    await renderApps();
    await toggleManagement("Kimi Code");
    await waitFor(() =>
      expect(mocks.listToolInstallations).toHaveBeenCalledWith(["kimi"]),
    );
    expect(card("Kimi Code").queryByText("1.0.0")).toBeNull();
  });

  it("does not duplicate a pending bulk probe for one collapsed CLI", async () => {
    const primary = candidate(null, { path: "/bin/kimi", source: "npm" });
    const pending = deferred<ReturnType<typeof report>[]>();
    mocks.listToolInstallations.mockResolvedValue([
      { tool: "kimi", installs: [primary] },
    ]);
    mocks.getToolInstallationReports.mockReturnValue(pending.promise);
    await renderApps();
    await waitFor(() =>
      expect(card("Kimi Code").getByText(primary.path)).toBeVisible(),
    );
    expect(mocks.getToolInstallationUpdates).not.toHaveBeenCalledWith(
      "kimi",
      undefined,
      false,
    );
    await act(async () =>
      pending.resolve([report("kimi", { installs: [primary] })]),
    );
  });

  it.each([
    [false, false],
    [true, false],
    [true, true],
  ])(
    "keeps PATH lookup failures separate from removals (overview rejected: %s, details rejected: %s)",
    async (overviewRejected, detailsRejected) => {
      outdated.clear();
      outdated.add("kimi");
      const primary = candidate(null, { path: "/custom/kimi", source: "curl" });
      mockToolInstallations("kimi", [primary]);
      await renderApps();
      mocks.getToolVersions.mockClear();
      mocks.getToolInstallationUpdates.mockResolvedValue(null);
      if (detailsRejected) {
        mocks.getToolInstallationUpdates.mockRejectedValue(
          new Error("IPC failed"),
        );
      }
      mocks.listToolInstallations.mockResolvedValue([
        { tool: "kimi", installs: [], path_lookup_failed: true },
      ]);
      if (overviewRejected) {
        mocks.listToolInstallations.mockRejectedValueOnce(
          new Error("IPC failed"),
        );
      }
      await toggleManagement("Kimi Code");
      const row = card("Kimi Code");
      expect(await row.findByText("appsPage.componentUnknown")).toBeVisible();
      expect(row.queryByText(primary.path)).toBeNull();
      expect(
        row.queryByRole("button", { name: "settings.toolInstall" }),
      ).toBeNull();
      expect(mocks.getToolVersions).not.toHaveBeenCalled();
      expect(
        screen.queryByRole("button", { name: /settings\.updateAllTools/ }),
      ).toBeNull();
      await userEvent.click(
        screen.getByRole("button", { name: "appsPage.moreActions" }),
      );
      await userEvent.click(
        await screen.findByRole("menuitem", {
          name: "appsPage.manualCommands",
        }),
      );
      const dialog = within(await screen.findByRole("dialog"));
      await userEvent.click(dialog.getByRole("button", { name: "Kimi Code" }));
      expect(dialog.getByText("appsPage.componentUnknown")).toBeVisible();
      expect(dialog.queryByText("appsPage.installAlreadyInstalled")).toBeNull();
      expect(
        dialog.queryByRole("button", { name: /^settings\.toolInstall / }),
      ).toBeNull();
      expect(
        dialog.getAllByRole("button", { name: /^common\.copy / }).length,
      ).toBeGreaterThan(0);
      await userEvent.click(
        dialog.getByRole("button", { name: "common.close" }),
      );
      await waitForOverlayTransition();

      missing.add("kimi");
      mockToolInstallations("kimi", []);
      const refresh = async () => {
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
      await refresh();
      expect(
        card("Kimi Code").queryByRole("button", {
          name: "settings.toolInstall",
        }),
      ).toBeNull();
      mocks.listToolInstallations.mockResolvedValue([
        { tool: "kimi", installs: [], path_lookup_failed: false },
      ]);
      await refresh();
      expect(
        await card("Kimi Code").findByRole("button", {
          name: "settings.toolInstall",
        }),
      ).toBeVisible();
    },
  );

  it.each([false, true])(
    "clears the previous version after confirmed removal (version refresh rejected: %s)",
    async (versionRejected) => {
      const primary = candidate(null, { path: "/custom/kimi", source: "curl" });
      mockToolInstallations("kimi", [primary]);
      await renderApps();
      mocks.getToolVersions.mockClear();
      if (versionRejected) {
        mocks.getToolVersions.mockRejectedValueOnce(
          new Error("Version IPC failed"),
        );
      }
      missing.add("kimi");
      mockToolInstallations("kimi", []);
      mocks.getToolInstallationUpdates.mockResolvedValue(null);
      mocks.listToolInstallations.mockResolvedValue([
        { tool: "kimi", installs: [], path_lookup_failed: false },
      ]);
      await toggleManagement("Kimi Code");
      expect(
        await card("Kimi Code").findByRole("button", {
          name: "settings.toolInstall",
        }),
      ).toBeVisible();
      expect(
        mocks.getToolVersions.mock.calls.some(([tools]) =>
          tools.includes("kimi"),
        ),
      ).toBe(true);
    },
  );

  it("keeps the upgrade plan when an unmarked scan is confirmed by the overview", async () => {
    outdated.clear();
    const primary = candidate(null, {
      path: "/npm/kimi",
      real_path: "/v1/kimi",
      source: "npm",
    });
    mockToolInstallations("kimi", [primary]);
    mocks.listToolInstallations.mockResolvedValue([
      { tool: "kimi", installs: [primary] },
    ]);
    mocks.getToolInstallationUpdates.mockResolvedValue([
      {
        installation: { ...primary, version: "1.5.0", is_path_default: false },
        real_path: primary.real_path,
        latest_version: "2.0.0",
        plan: {
          tool: "kimi",
          path: primary.path,
          source: "npm",
          command: "upgrade kimi",
        },
      },
    ]);
    await renderApps();
    await toggleManagement("Kimi Code");
    expect(
      await card("Kimi Code").findByRole("button", {
        name: "settings.toolUpdate",
      }),
    ).toBeEnabled();
    expect(card("Kimi Code").queryByText("1.0.0")).toBeNull();
    expect(card("Kimi Code").getAllByText("1.5.0").length).toBeGreaterThan(0);
  });

  it.each([
    [true, false],
    [false, false],
    [true, true],
  ])(
    "offers manual updates for an overview-only PATH default (secondary: %s, broken: %s)",
    async (mixed, broken) => {
      if (broken) {
        const versions = mocks.getToolVersions.getMockImplementation()!;
        mocks.getToolVersions.mockImplementation(async (names) =>
          ((await versions(names)) as ToolVersions).map((info) =>
            info.name === "kimi"
              ? { ...info, installed_but_broken: true, version: null }
              : info,
          ),
        );
      }
      outdated.clear();
      outdated.add("kimi");
      const primary = candidate(null, { path: "/custom/kimi", source: "curl" });
      const secondary = candidate(null, {
        path: "/second/kimi",
        source: "npm",
        is_path_default: false,
      });
      const installs = mixed ? [primary, secondary] : [primary];
      mocks.getToolInstallationReports.mockResolvedValue([
        report("kimi", {
          installs: mixed
            ? [{ ...secondary, runnable: false, version: null }]
            : [],
          package_version: mixed ? "9.9.9" : undefined,
        }),
      ]);
      mocks.listToolInstallations.mockResolvedValue([
        { tool: "kimi", installs },
      ]);
      mocks.getToolInstallationUpdates.mockResolvedValue(
        mixed ? [{ installation: secondary }] : [],
      );
      await renderApps();
      if (broken) {
        await waitFor(() =>
          expect(card("Kimi Code").getByText(primary.path)).toBeVisible(),
        );
        await waitFor(() =>
          expect(
            card("Kimi Code").getByText("appsPage.notRunnable"),
          ).toBeVisible(),
        );
        expect(card("Kimi Code").queryByText("9.9.9")).toBeNull();
        return;
      }
      await waitFor(() =>
        expect(card("Kimi Code").getByText("1.0.0")).toBeVisible(),
      );
      await toggleManagement("Kimi Code");
      await waitFor(() =>
        expect(mocks.listToolInstallations).toHaveBeenCalledWith(["kimi"]),
      );
      await waitFor(() =>
        expect(
          card("Kimi Code").getByRole("button", { name: "Kimi Code" }),
        ).toHaveAttribute("aria-expanded", "true"),
      );
      expect(
        card("Kimi Code").getAllByText(primary.path).length,
      ).toBeGreaterThan(0);
      const guide = await card("Kimi Code").findByRole("button", {
        name: "appsPage.manualUpdateGuide",
      });
      expect(
        screen.queryByRole("button", { name: /settings\.updateAllTools/ }),
      ).toBeNull();
      await userEvent.click(guide);
      expect(await screen.findByRole("dialog")).toHaveTextContent("Kimi Code");
      expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    },
  );

  it.each([true, false])(
    "switches the primary when PATH changes (new launcher scanned: %s)",
    async (scanned) => {
      outdated.clear();
      const first = candidate(null, { path: "/first/kimi", source: "curl" });
      const second = candidate(null, {
        path: "/second/kimi",
        source: "npm",
        is_path_default: false,
      });
      mockToolInstallations("kimi", [first, second]);
      const installs = [
        { ...first, is_path_default: false },
        { ...second, is_path_default: true },
      ];
      mocks.listToolInstallations.mockImplementation(async (names) =>
        names.length === 1 ? [{ tool: "kimi", installs }] : [],
      );
      mocks.getToolInstallationUpdates.mockImplementation(async (tool) =>
        tool === "kimi"
          ? installs
              .slice(0, scanned ? 2 : 1)
              .map((installation) => ({ installation }))
          : [],
      );
      await renderApps();
      await waitFor(() =>
        expect(card("Kimi Code").getByText(second.path)).toBeVisible(),
      );
      expect(card("Kimi Code").queryByText(first.path)).toBeNull();
    },
  );

  it("keeps a collapsed overview-only launcher manual after a single-tool refresh", async () => {
    outdated.clear();
    outdated.add("kimi");
    const custom = candidate(null, { path: "/custom/kimi", source: "curl" });
    mockToolInstallations("kimi", [
      candidate(null, { path: "/old/kimi" }),
      candidate(null, { path: "/other/kimi", is_path_default: false }),
    ]);
    mocks.getToolInstallationUpdates.mockResolvedValue([]);
    mocks.listToolInstallations.mockImplementation(async (names) =>
      names.length === 1 ? [{ tool: "kimi", installs: [custom] }] : [],
    );
    await renderApps();
    await waitFor(() =>
      expect(card("Kimi Code").getByText(custom.path)).toBeVisible(),
    );
    expect(
      await card("Kimi Code").findByRole("button", {
        name: "appsPage.manualUpdateGuide",
      }),
    ).toBeEnabled();
    expect(
      screen.queryByRole("button", { name: /settings\.updateAllTools/ }),
    ).toBeNull();
  });

  it.each([
    [true, true],
    [false, true],
    [true, false],
  ])(
    "drops a removed primary after refresh (secondary remains: %s, marked default: %s)",
    async (keepSecondary, marked) => {
      outdated.clear();
      outdated.add("kimi");
      const primary = candidate(null, {
        path: "/old/kimi",
        source: "curl",
        is_path_default: marked,
      });
      const npm = candidate(null, {
        path: "/npm/kimi",
        source: "npm",
        is_path_default: false,
      });
      mockToolInstallations("kimi", [primary, npm]);
      const refresh = deferred<{ installation: typeof npm }[]>();
      mocks.getToolInstallationUpdates.mockImplementation(async (tool) =>
        tool === "kimi" ? refresh.promise : [],
      );
      await renderApps();
      await waitFor(() =>
        expect(mocks.getToolInstallationUpdates).toHaveBeenCalledWith(
          "kimi",
          undefined,
          true,
        ),
      );
      outdated.clear();
      mocks.getToolVersions.mockClear();
      if (!keepSecondary) missing.add("kimi");
      mocks.listToolInstallations.mockResolvedValue([
        { tool: "kimi", installs: keepSecondary ? [npm] : [] },
      ]);
      refresh.resolve(keepSecondary ? [{ installation: npm }] : []);
      await waitFor(() => {
        expect(
          mocks.getToolVersions.mock.calls.some(
            ([names]) => names.length === 1 && names[0] === "kimi",
          ),
        ).toBe(true);
        const row = card("Kimi Code");
        if (!keepSecondary)
          expect(
            row.getByRole("button", { name: "settings.toolInstall" }),
          ).toBeVisible();
        expect(row.queryAllByText(primary.path)).toHaveLength(0);
        expect(row.queryAllByText(npm.path)).toHaveLength(
          keepSecondary ? 1 : 0,
        );
        expect(
          row.queryByRole("button", { name: "settings.toolUpdate" }),
        ).toBeNull();
        expect(
          screen.queryByRole("button", { name: /settings\.updateAllTools/ }),
        ).toBeNull();
      });
    },
  );

  it.each([true, false])(
    "rechecks the default before update (changed: %s)",
    async (changed) => {
      outdated.clear();
      outdated.add("kimi");
      const native = candidate(null, { path: "/native/kimi", source: "curl" });
      const npm = candidate(null, {
        path: "/npm/kimi",
        source: "npm",
        is_path_default: false,
      });
      mockToolInstallations("kimi", [native, npm]);

      mocks.probeToolInstallations.mockResolvedValue([
        report("kimi", {
          installs: changed
            ? [{ ...npm, is_path_default: true }]
            : [native, npm],
          confirmation_token: "checked-snapshot",
        }),
      ]);
      await renderApps();
      await userEvent.click(updateButton("Kimi Code"));
      await waitFor(() =>
        expect(mocks.probeToolInstallations).toHaveBeenCalled(),
      );
      if (!changed) {
        await waitFor(() =>
          expect(mocks.runToolLifecycleAction).toHaveBeenCalledWith(
            ["kimi"],
            "update",
            {},
            undefined,
            "checked-snapshot",
          ),
        );
        return;
      }
      await waitFor(() => expect(mocks.warning).toHaveBeenCalled());
      expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    },
  );

  it("checks the other Qoder edition on expansion without adding it to batch updates", async () => {
    outdated.clear();
    const cn = candidate(null, { path: "/cn/qoder", source: "npm" });
    const globalCopy = candidate(null, {
      path: "/global/qoder",
      source: "npm",
    });
    mocks.getToolInstallationReports.mockImplementation(
      async (names: string[]) =>
        names.map((name) =>
          report(name, {
            installs:
              name === "qoder" ? [globalCopy] : name === "qodercn" ? [cn] : [],
          }),
        ),
    );
    const plan = {
      tool: "qoder",
      path: globalCopy.path,
      real_path: globalCopy.path,
      source: "npm",
      command: "update global",
    };
    mocks.getToolInstallationUpdates.mockImplementation(
      async (name: string, _path: unknown, includeLatest: boolean) => {
        if (name === "qodercn") return [{ installation: cn }];
        if (name !== "qoder") return [];
        return [
          {
            installation: globalCopy,
            latest_version: includeLatest ? "2.0.0" : null,
            plan,
          },
        ];
      },
    );
    await renderApps();
    expect(mocks.getToolInstallationUpdates).not.toHaveBeenCalledWith(
      "qoder",
      undefined,
      true,
    );
    await toggleManagement("Qoder CN");
    const drawer = within(card("Qoder CN").getByRole("region"));
    const other = within(drawer.getByText(globalCopy.path).closest("li")!);
    const update = await other.findByRole("button", {
      name: "settings.toolUpdate",
    });
    expect(
      screen.queryByRole("button", { name: /settings\.updateAllTools/ }),
    ).toBeNull();
    await userEvent.click(update);
    expect(await screen.findByRole("dialog")).toHaveTextContent(
      "update global",
    );
  });

  it("keeps post-update installation details when the initial bulk probe resolves late", async () => {
    const stale =
      deferred<
        Awaited<ReturnType<typeof settingsApi.getToolInstallationReports>>
      >();
    const getReports =
      mocks.getToolInstallationReports.getMockImplementation()!;
    const oldReports = await getReports(["claude"]);
    mocks.getToolInstallationReports.mockImplementationOnce(
      () => stale.promise,
    );
    await renderApps();
    fireEvent.click(updateButton("Claude Code"));
    await waitFor(() => expect(mocks.success).toHaveBeenCalled());
    const before = card("Claude Code").getByText("2.0.0");
    expect(before).toBeInTheDocument();
    await act(async () => stale.resolve(oldReports));
    expect(card("Claude Code").queryByText("1.0.0")).toBeNull();
    expect(card("Claude Code").getByText("2.0.0")).toBeInTheDocument();
  });

  it.each(["codex", "opencode", "dsh", "agy"] as const)(
    "checks the lone standalone %s when a Windows desktop CLI is default",
    async (tool) => {
      outdated.clear();
      const original = mocks.getToolVersions.getMockImplementation()!;
      mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
        ((await original(tools)) as ToolVersions).map((version) =>
          version.name === tool
            ? {
                ...version,
                desktop_managed: tool === "codex",
                desktop_installation: undefined,
                version: "1.0.0",
                latest_version: null,
                env_type: "windows",
              }
            : version,
        ),
      );
      const desktop = candidate(null, {
        source: "desktop",
        path: `/qa/desktop/${tool}`,
        is_path_default: true,
      });
      const standalone = candidate(null, {
        source: "npm",
        path: `/qa/npm/${tool}`,
        is_path_default: false,
        version: "1.0.0",
      });
      mockToolInstallations(tool, [desktop, standalone]);
      mocks.getToolInstallationUpdates.mockImplementation(
        async (name: string) =>
          name === tool
            ? [
                {
                  installation: standalone,
                  latest_version: "2.0.0",
                  plan: {
                    tool,
                    path: standalone.path,
                    real_path: standalone.path,
                    version: "1.0.0",
                    source: "npm",
                    command: "qa standalone update",
                  },
                },
              ]
            : [],
      );
      await renderApps();
      await waitFor(() =>
        expect(mocks.getToolInstallationUpdates).toHaveBeenCalledWith(
          tool,
          undefined,
          true,
        ),
      );
      await waitFor(() => expect(updateAllButton()).toBeEnabled());
      if (tool === "dsh" || tool === "agy") {
        const name = tool === "agy" ? "Antigravity" : "DeepSeek Harness";
        const row = card(name);
        expect(row.getByText("appsPage.componentUpdates")).toBeVisible();
        await toggleManagement(name);
        expect(row.getByText("appsPage.componentBundled")).toBeVisible();
        expect(row.getByText(standalone.path)).toBeVisible();
        expect(
          row.getAllByRole("button", { name: "settings.toolUpdate" }),
        ).toHaveLength(1);
      }
    },
  );

  it("lets the only remaining CLI clear an unavailable default", async () => {
    outdated.clear();
    const working = candidate(null, {
      source: "homebrew",
      path: "/qa/brew/bin/opencode",
      version: "2.0.0",
    });
    mockToolInstallations("opencode", [working]);
    mocks.getPreferredToolInstallation.mockImplementation(async (tool) => ({
      supported: true,
      path: tool === "opencode" ? "/removed/npm/bin/opencode" : null,
      disabled_paths: [],
      selected_path: tool === "opencode" ? working.path : null,
      selected_real_path: null,
      selection: "automatic",
    }));
    await renderApps();
    const app = card("OpenCode");
    await waitFor(() => expect(app.getByText("Homebrew")).toBeInTheDocument());
    const user = userEvent.setup();
    await user.click(app.getByTitle("appsPage.manageInstallations"));
    const selector = await app.findByRole("combobox");
    expect(selector).toHaveTextContent("appsPage.cliDefaultUnavailable");
    expect(app.getByText("appsPage.cliUsingAutomatic")).toBeInTheDocument();
    await user.click(selector);
    await user.click(
      await screen.findByRole("option", { name: "common.auto" }),
    );
    expect(mocks.setPreferredToolInstallation).toHaveBeenCalledWith(
      "opencode",
      null,
      undefined,
    );
    await waitFor(() => expect(app.queryByRole("combobox")).toBeNull());
  });

  it("confirms and upgrades each independent Codex CLI without touching Official", async () => {
    outdated.clear();
    const original = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await original(tools)) as ToolVersions).map((version) =>
        version.name === "codex"
          ? {
              ...version,
              desktop_installation: {
                path: "/Applications/ChatGPT.app",
                version: "26.1.1",
              },
              desktop_managed: true,
              version: null,
              latest_version: null,
            }
          : version,
      ),
    );
    const npm = candidate(null, {
      source: "npm",
      path: "/qa/npm/bin/codex",
      version: "1.0.0",
    });
    const plan = {
      tool: "codex",
      path: npm.path,
      real_path: npm.path,
      version: npm.version,
      source: "npm",
      command: "qa update command",
    };
    const curl = candidate(null, {
      source: "curl",
      path: "/qa/curl/bin/codex",
      version: "1.0.0",
      is_path_default: false,
    });
    const curlPlan = {
      ...plan,
      path: curl.path,
      real_path: curl.path,
      source: "curl",
      command: "qa curl update command",
    };
    const official = candidate(null, {
      source: "desktop",
      path: "/Applications/ChatGPT.app/Contents/Resources/codex",
      version: "1.0.0",
    });
    const refreshed = new Set<string>();
    const reports = async (tools: string[]) =>
      tools.map((tool) =>
        report(tool, {
          installs:
            tool === "codex"
              ? [
                  official,
                  ...[npm, curl].map((copy) =>
                    refreshed.has(copy.path)
                      ? { ...copy, version: "2.0.0" }
                      : copy,
                  ),
                ]
              : [],
        }),
      );
    mocks.getToolInstallationReports.mockImplementation(reports);
    mocks.probeToolInstallations.mockImplementation(reports);
    mocks.getToolInstallationUpdates.mockImplementation(async (tool) =>
      tool === "codex"
        ? [
            {
              installation: official,
              latest_version: "2.0.0",
              plan: { ...plan, path: official.path },
            },
            ...[plan, curlPlan].map((update) => ({
              installation: {
                ...(update === plan ? npm : curl),
                version: refreshed.has(update.path) ? "2.0.0" : "1.0.0",
              },
              latest_version: "2.0.0",
              plan: update,
            })),
          ]
        : [],
    );
    const first = deferred<void>();
    mocks.runToolLifecycleAction.mockImplementation(async (...args) => {
      const planned = args[6] as typeof plan;
      if (planned.path === npm.path) await first.promise;
      refreshed.add(planned.path);
    });
    await renderApps();
    const user = userEvent.setup();
    await user.click(
      await screen.findByRole("button", { name: /settings.updateAllTools/ }),
    );
    const confirm = () =>
      within(screen.getByRole("dialog")).getByRole("button", {
        name: "settings.toolUpgradeConfirmBtn",
      });
    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByText(plan.command)).toBeInTheDocument();
    expect(dialog.getByText(curlPlan.command)).toBeInTheDocument();
    expect(dialog.getAllByText("appsPage.updateTarget")).toHaveLength(2);
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    await user.click(dialog.getByRole("button", { name: "common.cancel" }));
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    await waitForOverlayTransition();
    await user.click(updateAllButton());
    await user.click(confirm());
    expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(1);
    expect(mocks.runToolLifecycleAction.mock.calls[0]?.[6]).toEqual(plan);
    await act(async () => first.resolve());
    await waitFor(() =>
      expect(
        mocks.runToolLifecycleAction.mock.calls.map((args) => args[6]),
      ).toEqual([plan, curlPlan]),
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: /settings.updateAllTools/ }),
      ).toBeNull(),
    );
  });
  it("shows the primary update once in the multi-copy version column", async () => {
    outdated.clear();
    outdated.add("opencode");
    const brew = candidate(null, {
      source: "homebrew",
      path: "/qa/brew/bin/opencode",
      version: "1.0.0",
    });
    const curl = candidate(null, {
      source: "curl",
      path: "/qa/curl/bin/opencode",
      version: "2.0.0",
      is_path_default: false,
    });
    mockToolInstallations("opencode", [brew, curl]);
    mocks.getToolInstallationUpdates.mockImplementation(async (tool) =>
      tool === "opencode"
        ? [
            { installation: brew, latest_version: "2.0.0" },
            { installation: curl, latest_version: "2.0.0" },
          ]
        : [],
    );
    await renderApps();
    const app = card("OpenCode");
    expect(await app.findByText("1.0.0")).toBeInTheDocument();
    expect(app.getByText("Homebrew")).toBeInTheDocument();
    await waitFor(() => {
      expect(app.getAllByText("appsPage.newVersion")).toHaveLength(1);
    });
    await userEvent.click(app.getByRole("button", { name: "OpenCode" }));
    const details = within(
      app.getByRole("region", { name: "appsPage.inspectInstallations" }),
    );
    expect(
      within(details.getByText(brew.path).closest("li")!).getByText(
        "appsPage.newVersion",
      ),
    ).toBeInTheDocument();
    expect(
      within(details.getByText(curl.path).closest("li")!).queryByText(
        "appsPage.newVersion",
      ),
    ).toBeNull();
  });

  it.each([
    "mixed preview",
    "preflight failure",
    "partial execution",
    "primary Node gap",
  ])("keeps batch upgrade consistent for %s", async (scenario) => {
    outdated.clear();
    if (scenario === "mixed preview" || scenario === "preflight failure")
      outdated.add("gemini");
    if (scenario === "preflight failure") outdated.add("claude");
    const original = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await original(tools)) as ToolVersions).map((version) =>
        version.name === "codex" && scenario === "primary Node gap"
          ? {
              ...version,
              version: "1.0.0",
              latest_version: "2.0.0",
              update_blocked_by_node: { required: ">=24", current: "22" },
            }
          : version.name === "codex"
            ? {
                ...version,
                desktop_installation: {
                  path: "/Applications/ChatGPT.app",
                  version: "26.1.1",
                },
                desktop_managed: true,
                version: null,
                latest_version: null,
              }
            : version,
      ),
    );
    const npm = candidate(null, {
      source: "npm",
      path: "/qa/npm/bin/codex",
      version: "1.0.0",
    });
    const plan = {
      tool: "codex",
      path: npm.path,
      real_path: npm.path,
      version: npm.version,
      source: "npm",
      command: "qa update command",
    };
    const curl = candidate(null, {
      source: "curl",
      path: "/qa/curl/bin/codex",
      version: "1.0.0",
      is_path_default: false,
    });
    const curlPlan = {
      ...plan,
      path: curl.path,
      real_path: curl.path,
      source: "curl",
      command: "qa curl update command",
    };
    const official = candidate(null, {
      source: "desktop",
      path: "/Applications/ChatGPT.app/Contents/Resources/codex",
      version: "1.0.0",
    });
    const refreshed = new Set<string>();
    const reports = async (tools: string[]) =>
      tools.map((tool) =>
        report(tool, {
          installs:
            tool === "codex"
              ? [
                  official,
                  ...[npm, curl].map((copy) =>
                    refreshed.has(copy.path)
                      ? { ...copy, version: "2.0.0" }
                      : copy,
                  ),
                ]
              : [],
        }),
      );
    mocks.getToolInstallationReports.mockImplementation(reports);
    mocks.probeToolInstallations.mockImplementation(reports);
    mocks.getToolInstallationUpdates.mockImplementation(async (tool) =>
      tool === "codex"
        ? [
            {
              installation: official,
              latest_version: "2.0.0",
              plan: { ...plan, path: official.path },
            },
            ...[plan, curlPlan].map((update) => ({
              installation: {
                ...(update === plan ? npm : curl),
                version: refreshed.has(update.path) ? "2.0.0" : "1.0.0",
              },
              latest_version: "2.0.0",
              update_blocked_by_node:
                scenario === "primary Node gap" && update === plan
                  ? { required: ">=24", current: "22" }
                  : null,
              plan: update,
            })),
          ]
        : [],
    );

    const gemini = candidate(null, {
      source: "npm",
      path: "/qa/npm/bin/gemini",
      version: "1.0.0",
    });
    const geminiPlan = {
      ...plan,
      tool: "gemini",
      path: gemini.path,
      real_path: gemini.path,
      command: "qa Gemini upgrade",
    };
    mocks.probeToolInstallations.mockImplementation(async (tools: string[]) => {
      if (scenario === "preflight failure" && tools.includes("gemini")) {
        throw new Error("Gemini preflight unavailable");
      }
      return (await reports(tools)).map((item) =>
        item.tool === "gemini"
          ? {
              ...item,
              installs: [gemini],
              command: geminiPlan.command,
              update_plan: geminiPlan,
            }
          : item,
      );
    });
    mocks.runToolLifecycleAction.mockImplementation(async (...args) => {
      const planned = args[6] as typeof plan | undefined;
      if (!planned) {
        upgraded.add((args[0] as string[])[0]);
        return;
      }
      if (scenario === "partial execution" && planned.path === npm.path) {
        throw new Error("Confirmed installation changed");
      }
      refreshed.add(planned.path);
      upgraded.add(planned.tool);
    });
    await renderApps();
    if (scenario === "primary Node gap") {
      const codex = card("Codex");
      expect(
        await codex.findByText("appsPage.otherInstallsUpdatable"),
      ).toBeVisible();
      await toggleManagement("Codex");
      const details = within(
        codex.getByRole("region", { name: "appsPage.inspectInstallations" }),
      );
      await waitFor(() => {
        const curlRow = within(details.getByText(curl.path).closest("li")!);
        expect(
          curlRow.getByRole("button", { name: "settings.toolUpdate" }),
        ).toBeEnabled();
      });
      const npmRow = within(details.getByText(npm.path).closest("li")!);
      expect(npmRow.getByText("appsPage.updateNeedsNode")).toBeInTheDocument();
      expect(
        npmRow.queryByRole("button", { name: "settings.toolUpdate" }),
      ).toBeNull();
      await userEvent.click(updateAllButton());
      const dialog = within(await screen.findByRole("dialog"));
      expect(dialog.getByText(curlPlan.command)).toBeInTheDocument();
      expect(dialog.queryByText(plan.command)).toBeNull();
      await userEvent.click(
        dialog.getByRole("button", { name: "settings.toolUpgradeConfirmBtn" }),
      );
      await waitFor(() =>
        expect(mocks.runToolLifecycleAction).toHaveBeenCalledTimes(1),
      );
      expect(mocks.runToolLifecycleAction.mock.calls[0]?.[6]).toEqual(curlPlan);
      return;
    }
    await toggleManagement("Codex");
    const codexDetails = within(
      card("Codex").getByRole("region", {
        name: "appsPage.inspectInstallations",
      }),
    );
    await waitFor(() => {
      const update = updateAllButton();
      expect(update).toBeEnabled();
      expect(codexDetails.getAllByText("appsPage.newVersion")).toHaveLength(2);
    });
    await userEvent.click(updateAllButton());
    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByText(plan.command)).toBeInTheDocument();
    expect(dialog.getByText(curlPlan.command)).toBeInTheDocument();
    if (scenario === "mixed preview") {
      expect(dialog.getByText(geminiPlan.command)).toBeInTheDocument();
      expect(dialog.getByText(gemini.path)).toBeInTheDocument();
    } else {
      expect(dialog.queryByText(geminiPlan.command)).toBeNull();
    }
    if (scenario === "preflight failure") {
      expect(dialog.getByText("Claude Code")).toBeInTheDocument();
      expect(mocks.probeToolInstallations).toHaveBeenCalledWith(
        ["claude"],
        false,
        undefined,
        true,
      );
      expect(mocks.probeToolInstallations).toHaveBeenCalledWith(
        ["gemini"],
        false,
        undefined,
        true,
      );
      expect(mocks.warning).toHaveBeenCalledWith(
        "settings.toolDiagnoseFailed",
        {
          description: "Gemini CLI",
          closeButton: true,
        },
      );
    }
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    await userEvent.click(
      dialog.getByRole("button", { name: "settings.toolUpgradeConfirmBtn" }),
    );
    await waitFor(() =>
      expect(mocks.runToolLifecycleAction).toHaveBeenCalledWith(
        ["codex"],
        "update",
        expect.anything(),
        undefined,
        undefined,
        undefined,
        curlPlan,
      ),
    );
    if (scenario === "mixed preview") {
      expect(mocks.runToolLifecycleAction).toHaveBeenCalledWith(
        ["gemini"],
        "update",
        expect.anything(),
        undefined,
        undefined,
        undefined,
        geminiPlan,
      );
    } else if (scenario === "preflight failure") {
      const actions = mocks.runToolLifecycleAction.mock.calls.flatMap(
        ([tools]) => tools,
      );
      expect(actions).toContain("claude");
      expect(actions).not.toContain("gemini");
    } else {
      await waitFor(() =>
        expect(mocks.warning).toHaveBeenCalledWith(
          "settings.toolActionPartial",
          expect.anything(),
        ),
      );
      expect(refreshed.has(curl.path)).toBe(true);
      expect(refreshed.has(npm.path)).toBe(false);
    }
  });

  it("prefers the official Codex desktop package over the independent npm CLI", async () => {
    outdated.clear();
    outdated.add("codex");
    const original = mocks.getToolVersions.getMockImplementation()!;
    const desktop = {
      path: "/Applications/ChatGPT.app",
      version: "26.1117.31558",
      bundled_cli_version: "0.171.0-alpha.13",
    };
    let desktopInstalled = true;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await original(tools)) as ToolVersions).map((version) =>
        version.name === "codex" && desktopInstalled
          ? {
              ...version,
              desktop_installation: desktop,
              desktop_managed: true,
              version: null,
              latest_version: null,
            }
          : version,
      ),
    );
    mocks.probeToolInstallations.mockImplementation(async (tools: string[]) =>
      tools.map((tool) =>
        report(tool, {
          installs:
            tool === "codex"
              ? [
                  {
                    path: "/opt/homebrew/bin/codex",
                    version: null,
                    runnable: false,
                    error: "Missing optional dependency",
                    source: "npm",
                    is_path_default: true,
                  },
                ]
              : [],
        }),
      ),
    );

    mockInventoryFrom(mocks.probeToolInstallations.getMockImplementation()!);
    await renderApps();
    expect(card("Codex").getAllByText("Desktop").length).toBeGreaterThan(0);
    expect(card("Codex").getByText(desktop.version)).toBeInTheDocument();
    expect(card("Codex").getByText(desktop.path)).toBeInTheDocument();
    expect(card("Codex").queryByText("appsPage.notRunnable")).toBeNull();
    expect(
      screen.queryByRole("button", { name: /settings\.updateAllTools/ }),
    ).toBeNull();

    const user = userEvent.setup();
    await user.click(
      screen.getByRole("button", { name: "appsPage.moreActions" }),
    );
    await user.click(
      await screen.findByRole("menuitem", { name: "settings.toolDiagnose" }),
    );
    expect(
      await card("Codex").findByText("Missing optional dependency"),
    ).toBeInTheDocument();
    expect(card("Codex").getAllByText(desktop.path).length).toBeGreaterThan(0);
    expect(
      card("Codex").getAllByText("/opt/homebrew/bin/codex").length,
    ).toBeGreaterThan(0);
    expect(card("Codex").getAllByText("npm").length).toBeGreaterThan(0);

    desktopInstalled = false;
    await user.click(
      screen.getByRole("button", { name: "appsPage.checkUpdates" }),
    );
    await waitFor(() => expect(updateButton("Codex")).toBeEnabled());
    expect(card("Codex").getByText("1.0.0")).toBeInTheDocument();
    expect(card("Codex").queryByText("Desktop")).toBeNull();
  });

  it("shows the desktop and terminal roles and pins repair to the selected npm installation", async () => {
    const original = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await original(tools)) as ToolVersions).map((info) =>
        info.name === "codex"
          ? {
              ...info,
              version: null,
              latest_version: null,
              desktop_managed: true,
              desktop_installation: {
                path: "/Applications/ChatGPT.app",
                version: "26.1117.31558",
                bundled_cli_version: "0.171.0-alpha.13",
              },
            }
          : info,
      ),
    );
    const plan = {
      tool: "codex",
      path: "/opt/homebrew/bin/codex",
      real_path: "/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js",
      version: null,
      source: "npm",
      command:
        "/opt/homebrew/bin/npm install -g --prefix /opt/homebrew @openai/codex@latest",
    };
    mocks.getToolInstallationUpdates.mockResolvedValue([
      {
        installation: {
          path: plan.path,
          version: null,
          runnable: false,
          error: "Missing dependency",
          source: "npm",
          is_path_default: true,
        },
        package_version: "0.170.0",
        latest_version: null,
        plan,
      },
    ]);

    await renderApps();
    const codex = card("Codex");
    const user = userEvent.setup();
    expect(codex.getByRole("button", { name: "Codex" })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    await toggleManagement("Codex");
    expect(
      await codex.findByText("appsPage.desktopSelfUpdates"),
    ).toBeInTheDocument();
    expect(
      within(
        codex.getByRole("region", { name: "appsPage.inspectInstallations" }),
      ).getByText("appsPage.bundledCliVersion"),
    ).toBeInTheDocument();
    expect(codex.queryByText("appsPage.pathDefault")).toBeNull();
    expect(codex.queryByText("appsPage.shownInSummary")).toBeNull();
    expect(
      within(
        codex.getByRole("region", { name: "appsPage.inspectInstallations" }),
      ).getByText("0.170.0"),
    ).toBeInTheDocument();
    expect(codex.getAllByText("Desktop").length).toBeGreaterThan(0);
    expect(codex.getAllByText("npm").length).toBeGreaterThan(0);
    await user.click(
      codex.getByRole("button", { name: "appsPage.repairInstallation" }),
    );

    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByText("appsPage.updateTarget")).toBeInTheDocument();
    expect(dialog.getByText(plan.command)).toBeInTheDocument();
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    await user.click(
      dialog.getByRole("button", { name: "settings.toolUpgradeConfirmBtn" }),
    );
    await waitFor(() =>
      expect(mocks.runToolLifecycleAction).toHaveBeenCalledWith(
        ["codex"],
        "update",
        expect.any(Object),
        undefined,
        undefined,
        undefined,
        plan,
      ),
    );
  });

  it("offers standalone Codex through one disclosure only after a successful check", async ({
    onTestFinished,
  }) => {
    const agent = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Macintosh; Intel Mac OS X");
    const platform = vi
      .spyOn(navigator, "platform", "get")
      .mockReturnValue("MacIntel");
    onTestFinished(() => {
      agent.mockRestore();
      platform.mockRestore();
    });
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await getVersions(tools)) as ToolVersions).map((tool) =>
        tool.name === "codex"
          ? {
              ...tool,
              env_type: "macos",
              version: null,
              desktop_managed: true,
              desktop_installation: {
                path: "/Applications/ChatGPT.app",
                version: "26.1117.41037",
              },
            }
          : tool,
      ),
    );
    mocks.getPreferredToolInstallation.mockResolvedValue({
      supported: true,
      path: null,
      disabled_paths: [],
      selected_path:
        "/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex",
      selected_real_path: null,
      selection: "bundled",
    });
    await renderApps();
    const codex = card("Codex");
    expect(codex.getByText("26.1117.41037")).toBeInTheDocument();
    await waitFor(() =>
      expect(mocks.getPreferredToolInstallation).toHaveBeenCalledWith("codex"),
    );
    expect(codex.queryByRole("status")).toBeNull();
    expect(codex.queryByText("appsPage.cliSelectionUnavailable")).toBeNull();
    expect(
      codex.queryByRole("combobox", { name: "appsPage.cliVersionChoice" }),
    ).toBeNull();
    expect(
      codex.queryByRole("button", { name: "appPage.moreActions" }),
    ).toBeNull();
    const user = userEvent.setup();
    const toggle = codex.getByRole("button", { name: "Codex" });
    mocks.getToolInstallationUpdates.mockRejectedValueOnce(
      new Error("probe failed"),
    );
    toggle.focus();
    await user.keyboard("{Enter}");
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(
      document.getElementById(toggle.getAttribute("aria-controls")!),
    ).toBeVisible();
    expect(codex.getByTitle("appsPage.componentCli")).toBeVisible();
    expect(await codex.findByText("appsPage.componentUnknown")).toBeVisible();
    expect(codex.queryByText("common.notInstalled")).toBeNull();
    expect(
      codex.queryByRole("button", { name: "settings.toolInstall" }),
    ).toBeNull();
    await user.click(codex.getByRole("button", { name: "common.retry" }));
    expect(await codex.findByText("common.notInstalled")).toBeVisible();
    expect(codex.getByRole("button", { name: "Codex Desktop" })).toBeVisible();
    await user.click(
      await codex.findByRole("button", { name: "settings.toolInstall" }),
    );
    const dialog = within(await screen.findByRole("dialog"));
    expect(await dialog.findByText("Desktop")).toBeVisible();
    expect(dialog.queryByText("26.1117.41037")).toBeNull();
    expect(dialog.getByRole("heading", { name: "Codex" })).toBeVisible();
    expect(
      dialog.getByRole("button", { name: "common.copy npm" }),
    ).toBeVisible();
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
  });

  it("lets Codex choose between curl and its bundled CLI, and falls back to Official", async () => {
    const desktop = "/Applications/ChatGPT.app";
    const bundled = `${desktop}/Contents/Resources/codex-cli/bin/codex`;
    const curl = {
      ...candidate(uninstallPlan("codex"), { source: "curl" }),
      path: "/qa/.local/bin/codex",
      version: "0.171.0",
    };
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await getVersions(tools)) as ToolVersions).map((tool) =>
        tool.name === "codex"
          ? {
              ...tool,
              desktop_managed: true,
              desktop_installation: {
                path: desktop,
                version: "26.1117.41037",
                bundled_cli_version: "0.171.0-alpha.13",
              },
            }
          : tool,
      ),
    );
    mockToolInstallations("codex", [curl]);
    const updatePlan = {
      tool: "codex",
      path: curl.path,
      real_path: curl.path,
      version: curl.version,
      source: "curl",
      command: "update the reviewed curl installation",
    };
    mocks.getToolInstallationUpdates.mockImplementation(
      async (tool, _path, includeLatest) =>
        tool === "codex" && includeLatest
          ? [
              {
                installation: curl,
                latest_version: "0.172.0",
                plan: updatePlan,
              },
            ]
          : [],
    );
    let preference: string | null = null;
    let curlDisabled = false;
    const policy = () => ({
      supported: true,
      bundled_available: true,
      path: preference,
      disabled_paths: curlDisabled ? [curl.path] : [],
      selected_path:
        preference === "bundled" || curlDisabled ? bundled : curl.path,
      selected_real_path: null,
      selection: preference
        ? "explicit"
        : curlDisabled
          ? "bundled"
          : "automatic",
    });
    mocks.getPreferredToolInstallation.mockImplementation(async () => policy());
    mocks.setPreferredToolInstallation.mockImplementation(
      async (_tool, path, enabled) => {
        if (enabled === undefined) preference = path;
        else if (path === curl.path) curlDisabled = !enabled;
        return policy();
      },
    );

    await renderApps();
    const codex = card("Codex");
    const user = userEvent.setup();
    await toggleManagement("Codex");
    expect(
      (await codex.findAllByText("appsPage.newVersion")).length,
    ).toBeGreaterThan(0);
    expect(mocks.getToolInstallationUpdates).toHaveBeenCalledWith(
      "codex",
      undefined,
      true,
    );
    const picker = await codex.findByRole("combobox", {
      name: "appsPage.cliVersionChoice",
    });
    expect(
      codex.getByText("appsPage.cliChoiceTerminalNote"),
    ).toBeInTheDocument();
    const choose = async (name: string) => {
      await user.click(picker);
      await user.click(await screen.findByRole("option", { name }));
    };
    await choose("Desktop");
    expect(mocks.setPreferredToolInstallation).toHaveBeenLastCalledWith(
      "codex",
      "bundled",
      undefined,
    );
    expect(picker).toHaveTextContent(/^Desktop$/);
    await choose("curl");
    expect(mocks.setPreferredToolInstallation).toHaveBeenLastCalledWith(
      "codex",
      curl.path,
      undefined,
    );
    expect(picker).toHaveTextContent(/^curl$/);
    await choose("common.auto");
    expect(
      codex.getByRole("button", { name: "settings.toolUpdate" }),
    ).toBeEnabled();
    expect(
      codex.queryByRole("switch", { name: /^appsPage\.cliEnable/ }),
    ).toBeNull();
    curlDisabled = true;
    await user.click(
      screen.getByRole("button", { name: "appsPage.checkUpdates" }),
    );
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "appsPage.checkUpdates" }),
      ).toBeEnabled(),
    );
    const badge = within(
      codex.getByRole("button", { name: "Codex" }).parentElement!,
    );
    expect(await badge.findByText("Desktop")).toBeInTheDocument();
    expect(
      await codex.findByText("appsPage.cliUsingAutomatic"),
    ).toBeInTheDocument();
    expect(codex.queryByText("appsPage.cliSelectionUnavailable")).toBeNull();
    await user.click(
      await codex.findByRole("combobox", {
        name: "appsPage.cliVersionChoice",
      }),
    );
    expect(
      await screen.findByRole("option", { name: "Desktop" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("option", { name: "curl" })).toBeNull();
    await user.keyboard("{Escape}");
    await user.click(
      await codex.findByRole("button", { name: "appsPage.cliEnable" }),
    );
    expect(mocks.setPreferredToolInstallation).toHaveBeenLastCalledWith(
      "codex",
      curl.path,
      true,
    );
    expect(await badge.findByText("curl")).toBeInTheDocument();
  });

  it("shows updates for secondary copies and resolves disabled launcher aliases", async () => {
    const primary = candidate(null, {
      source: "homebrew",
      path: "/qa/brew/bin/opencode",
      version: "2.0.0",
    });
    const secondary = candidate(null, {
      source: "curl",
      path: "/qa/alias/bin/opencode",
      real_path: "/qa/install/opencode",
      version: "1.0.0",
      is_path_default: false,
    });
    const plan = {
      tool: "opencode",
      path: secondary.path,
      real_path: secondary.real_path,
      version: secondary.version,
      source: "curl",
      command: "update reviewed secondary installation",
    };
    mockToolInstallations("opencode", [primary, secondary]);
    mocks.getToolInstallationUpdates.mockImplementation(
      async (tool, _path, includeLatest) =>
        tool === "opencode" && includeLatest
          ? [
              { installation: primary, latest_version: "2.0.0" },
              { installation: secondary, latest_version: "2.0.0", plan },
            ]
          : [],
    );
    mocks.getPreferredToolInstallation.mockResolvedValue({
      supported: true,
      path: null,
      disabled_paths: ["/qa/old/opencode"],
      disabled_real_paths: [secondary.real_path],
      selected_path: primary.path,
      selected_real_path: null,
      selection: "automatic",
    });
    await renderApps();
    const app = card("OpenCode");
    const user = userEvent.setup();
    await user.click(app.getByRole("button", { name: "OpenCode" }));
    expect(await app.findByText("appsPage.newVersion")).toBeInTheDocument();
    const picker = await app.findByRole("combobox", {
      name: "appsPage.cliVersionChoice",
    });
    await user.click(picker);
    expect(
      await screen.findByRole("option", { name: "Homebrew" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("option", { name: "curl" })).toBeNull();
    await user.keyboard("{Escape}");
    const details = app.getByRole("region", {
      name: "appsPage.inspectInstallations",
    });
    expect(
      within(details).getByRole("button", { name: "settings.toolUpdate" }),
    ).toBeEnabled();
    expect(
      within(details).queryByRole("switch", { name: /^appsPage\.cliEnable/ }),
    ).toBeNull();
    expect(within(details).getByText("appsPage.cliDisabled")).toBeVisible();
    await user.click(
      within(details).getByRole("button", { name: "appsPage.cliEnable" }),
    );
    expect(mocks.setPreferredToolInstallation).toHaveBeenCalledWith(
      "opencode",
      secondary.path,
      true,
    );
  });

  it("uninstalls only the path selected in the installation list", async () => {
    const brew = {
      ...uninstallPlan("codex"),
      path: "/opt/homebrew/bin/codex",
      real_path: "/opt/homebrew/Cellar/codex/1.0.0/bin/codex",
      command: "brew uninstall --formula codex",
    };
    const npm = {
      ...uninstallPlan("codex"),
      path: "/usr/local/bin/codex",
      real_path: "/usr/local/lib/node_modules/@openai/codex/bin/codex.js",
    };
    const brewInstall = candidate(brew, { source: "homebrew" });
    const npmInstall = candidate(npm, {
      source: "npm",
      version: "1.1.0",
      is_path_default: false,
    });
    mockToolInstallations("codex", [brewInstall, npmInstall]);
    const updates = [brewInstall, npmInstall].map((installation) => ({
      installation,
      real_path: installation.plan!.real_path,
      package_version: null,
      latest_version: null,
      plan: {
        tool: "codex",
        path: installation.path,
        real_path: installation.plan!.real_path,
        version: installation.version,
        source: installation.source,
        command: "update",
      },
    }));
    mocks.getToolInstallationUpdates.mockImplementation(async (_tool, path) =>
      path
        ? updates
            .filter((entry) => entry.installation.path === path)
            .map((entry) => ({
              ...entry,
              latest_version: "1.2.0",
            }))
        : updates,
    );
    mocks.prepareToolUninstall
      .mockResolvedValueOnce([brewInstall])
      .mockResolvedValueOnce([brewInstall, npmInstall]);

    let preference: string | null = null;
    const disabled = new Set<string>();
    const getPolicy = () => {
      const selection =
        preference ??
        [brew.path, npm.path].find((path) => !disabled.has(path)) ??
        null;
      return {
        supported: true,
        path: preference,
        disabled_paths: [...disabled],
        selected_path: selection,
        selected_real_path: null,
        selection: !selection
          ? "disabled"
          : preference
            ? "explicit"
            : "automatic",
      };
    };
    mocks.getPreferredToolInstallation.mockImplementation(async () =>
      getPolicy(),
    );
    mocks.setPreferredToolInstallation.mockImplementation(
      async (_tool, path, enabled) => {
        if (path && enabled === false) {
          disabled.add(path);
          if (preference === path) preference = null;
        } else if (path && enabled === true) {
          disabled.delete(path);
        } else {
          preference = path;
        }
        return getPolicy();
      },
    );

    await renderApps();
    const codex = card("Codex");
    expect(await codex.findByText("1.0.0")).toBeInTheDocument();
    expect(codex.queryByText(npm.path)).toBeNull();
    const user = userEvent.setup();
    const nameAndBadge = within(
      codex.getByRole("button", { name: "Codex" }).parentElement!,
    );
    expect(nameAndBadge.getByText("Homebrew")).toBeInTheDocument();
    expect(nameAndBadge.queryByText("npm")).toBeNull();
    expect(
      codex.queryByRole("switch", { name: /^appsPage\.cliEnable/ }),
    ).toBeNull();
    expect(
      codex.queryByRole("region", { name: "appsPage.inspectInstallations" }),
    ).toBeNull();

    await user.click(codex.getByRole("button", { name: "Codex" }));
    const details = codex.getByRole("region", {
      name: "appsPage.inspectInstallations",
    });
    expect(
      await within(details).findByText("appsPage.cliUsingAutomatic"),
    ).toBeInTheDocument();
    const chooseCLI = async (name: string) => {
      await user.click(
        within(details).getByRole("combobox", {
          name: "appsPage.cliVersionChoice",
        }),
      );
      await user.click(await screen.findByRole("option", { name }));
    };
    await chooseCLI("npm");
    expect(mocks.setPreferredToolInstallation).toHaveBeenCalledWith(
      "codex",
      npm.path,
      undefined,
    );
    expect(await nameAndBadge.findByText("npm")).toBeInTheDocument();
    expect(nameAndBadge.queryByText("Homebrew")).toBeNull();
    expect(
      within(details).getByRole("combobox", {
        name: "appsPage.cliVersionChoice",
      }),
    ).toHaveTextContent(/^npm$/);

    const npmRow = within(details).getByText(npm.path).closest("li")!;
    const npmActions = within(npmRow);
    expect(
      within(details).queryByRole("switch", { name: /^appsPage\.cliEnable/ }),
    ).toBeNull();
    expect(npmActions.getByText("1.1.0")).toBeInTheDocument();
    expect(npmActions.getByText("appsPage.cliPreferred")).toBeInTheDocument();
    await chooseCLI("Homebrew");
    expect(mocks.setPreferredToolInstallation).toHaveBeenCalledWith(
      "codex",
      brew.path,
      undefined,
    );
    expect(await nameAndBadge.findByText("Homebrew")).toBeInTheDocument();
    expect(nameAndBadge.queryByText("npm")).toBeNull();
    await chooseCLI("npm");
    await chooseCLI("common.auto");
    expect(mocks.setPreferredToolInstallation).toHaveBeenCalledWith(
      "codex",
      null,
      undefined,
    );
    const openSelected = () =>
      user.click(
        npmActions.getByRole("button", { name: "settings.toolUninstall" }),
      );
    await openSelected();
    let dialog = within(await screen.findByRole("dialog"));
    expect(
      await dialog.findByText("settings.toolUninstallManualRequired"),
    ).toBeInTheDocument();
    expect(
      dialog.queryByRole("button", { name: "settings.toolUninstall" }),
    ).toBeNull();
    expect(dialog.queryByText(brew.path)).toBeNull();
    await user.click(dialog.getByRole("button", { name: "common.cancel" }));

    await openSelected();
    dialog = within(await screen.findByRole("dialog"));
    expect(await dialog.findByText(npm.path)).toBeVisible();
    expect(dialog.queryByText(brew.path)).toBeNull();
    expect(dialog.queryByRole("radio")).toBeNull();
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
    await user.click(
      dialog.getByRole("button", { name: "settings.toolUninstall" }),
    );
    expect(mocks.runToolLifecycleAction).toHaveBeenCalledWith(
      ["codex"],
      "uninstall",
      {},
      npm,
    );
  });

  it("keeps a mise copy distinct from npm across the Apps summary and details", async () => {
    const installs = [
      candidate(null, {
        path: "/qa/mise/installs/opencode/2.3.2/bin/opencode",
        source: "mise",
        version: "2.3.2",
      }),
      candidate(null, {
        path: "/qa/npm/bin/opencode",
        source: "npm",
        version: "1.19.6",
        is_path_default: false,
      }),
    ];
    mocks.getToolInstallationReports.mockImplementation(
      async (tools: string[]) =>
        tools.map((tool) =>
          report(tool, { installs: tool === "opencode" ? installs : [] }),
        ),
    );

    const metadata =
      deferred<
        Awaited<ReturnType<typeof settingsApi.getToolInstallationUpdates>>
      >();
    mocks.getToolInstallationUpdates.mockReturnValue(metadata.promise);
    await renderApps();
    const opencode = card("OpenCode");
    expect(await opencode.findByText("2.3.2")).toBeInTheDocument();
    expect(opencode.queryByText("1.19.6")).toBeNull();
    expect(opencode.getAllByText("mise")).toHaveLength(1);
    fireEvent.click(opencode.getByRole("button", { name: "OpenCode" }));
    const details = within(
      await opencode.findByRole("region", {
        name: "appsPage.inspectInstallations",
      }),
    );
    expect(opencode.getByRole("button", { name: "OpenCode" })).toHaveAttribute(
      "aria-busy",
      "true",
    );
    expect(details.queryByText("common.loading")).toBeNull();
    await act(async () =>
      metadata.resolve(
        installs.map((installation) => ({
          installation,
          package_version: null,
          latest_version: null,
          plan: null,
        })),
      ),
    );
    await waitFor(() =>
      expect(
        opencode.getByRole("button", { name: "OpenCode" }),
      ).not.toHaveAttribute("aria-busy", "true"),
    );
    expect(
      within(details.getByText(installs[0].path).closest("li")!).getByText(
        "mise",
      ),
    ).toBeInTheDocument();
    expect(
      within(details.getByText(installs[1].path).closest("li")!).getByText(
        "npm",
      ),
    ).toBeInTheDocument();
  });

  it("never combines a Windows installation source with the WSL version", async () => {
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await getVersions(tools)) as ToolVersions).map((tool) =>
        tool.name === "opencode"
          ? { ...tool, env_type: "wsl", wsl_distro: "Ubuntu", version: "2.3.2" }
          : tool,
      ),
    );
    mocks.getToolInstallationReports.mockImplementation(
      async (tools: string[]) =>
        tools.map((tool) =>
          report(
            tool,
            tool === "opencode"
              ? {
                  unmanaged: true,
                  installs: [
                    candidate(null, {
                      path: "C:/bin/opencode.exe",
                      source: "npm",
                      version: "1.19.6",
                    }),
                  ],
                }
              : {},
          ),
        ),
    );
    mocks.getPreferredToolInstallation.mockResolvedValue({
      supported: true,
      path: "C:/bin/opencode.exe",
      selected_path: "C:/bin/opencode.exe",
      selected_real_path: null,
      disabled_paths: [],
      selection: "explicit",
    });

    await renderApps();
    const opencode = card("OpenCode");
    expect(opencode.getByText("2.3.2")).toBeInTheDocument();
    expect(
      opencode.getByText("settings.envBadge.wsl · Ubuntu"),
    ).toBeInTheDocument();
    expect(opencode.queryByText("npm")).toBeNull();
    expect(
      opencode.queryByRole("combobox", { name: "appsPage.cliVersionChoice" }),
    ).toBeNull();
    expect(opencode.queryByText("1.19.6")).toBeNull();
    await toggleManagement("OpenCode");
    expect(
      opencode.getByRole("button", { name: "settings.toolUninstall" }),
    ).toBeEnabled();
    expect(opencode.queryByText("npm")).toBeNull();
    const wsl = {
      ...uninstallPlan("opencode"),
      path: "/usr/local/bin/opencode",
      real_path: "/usr/local/bin/opencode",
      command: "npm uninstall -g opencode-ai",
      wsl_distro: "Ubuntu",
    };
    mocks.prepareToolUninstall.mockResolvedValueOnce([candidate(wsl)]);
    await userEvent.click(
      opencode.getByRole("button", { name: "settings.toolUninstall" }),
    );
    const dialog = within(screen.getByRole("dialog"));
    expect(await dialog.findByText("WSL: Ubuntu")).toBeVisible();
    expect(dialog.getByText(wsl.path)).toBeVisible();
    expect(dialog.queryByText("C:/bin/opencode.exe")).toBeNull();
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
  });

  const qoderWindowsCount =
    import.meta.env.TAURI_ENV_ARCH === "aarch64" ? 1 : 6;
  const channelCounts = {
    claude: [6, 7, 8],
    codex: [7, 7, 8],
    gemini: [8, 7, 6],
    grok: [5, 5, 6],
    opencode: [12, 14, 13],
    openclaw: [9, 11, 7],
    hermes: [3, 3, 3],
    pi: [5, 5, 5],
    mcode: [2, 2, 2],
    kimi: [5, 5, 5],
    dsh: [6, 6, 6],
    agy: [3, 2, 2],
    omp: [5, 5, 2],
    codebuddy: [6, 6, 5],
    copilot: [7, 7, 7],
    qoder: [6, 6, qoderWindowsCount],
    qodercn: [5, 5, qoderWindowsCount],
    workbuddy: [0, 0, 0],
    "claude-desktop": [1, 0, 1],
    zcode: [1, 1, 1],
  } as const;

  it("lists the expected installation channels for every app", async () => {
    const { TOOL_NAMES } = await import("@/components/apps/useToolManagement");
    expect(Object.keys(channelCounts).sort()).toEqual(
      [...TOOL_NAMES, "zcode", "workbuddy", "claude-desktop"].sort(),
    );
  });

  // One test per app: each renders the dialog for three platforms, and all apps
  // together do not fit in a single test's timeout on a slow runner.
  it.each(Object.keys(channelCounts) as (keyof typeof channelCounts)[])(
    "covers the %s installation channels across macOS, Linux and Windows",
    async (app) => {
      const { getInstallChannels, OFFICIAL_INSTALL_PAGES } = await import(
        "@/components/apps/installCommands"
      );
      const { InstallCommandsDialog } = await import(
        "@/components/apps/InstallCommandsDialog"
      );
      const userAgent = vi.spyOn(navigator, "userAgent", "get");
      const hostPlatform = vi.spyOn(navigator, "platform", "get");
      const browserPlatforms = {
        macos: ["Macintosh; Intel Mac OS X", "MacIntel"],
        linux: ["X11; Linux x86_64", "Linux x86_64"],
        windows: ["Windows NT 10.0", "Win32"],
      } as const;
      try {
        expect(OFFICIAL_INSTALL_PAGES[app]).toBeTruthy();
        for (const [index, platform] of (
          ["macos", "linux", "windows"] as const
        ).entries()) {
          userAgent.mockReturnValue(browserPlatforms[platform][0]);
          hostPlatform.mockReturnValue(browserPlatforms[platform][1]);
          const channels = getInstallChannels(app, platform);
          expect(channels, `${app} on ${platform}`).toHaveLength(
            channelCounts[app][index],
          );
          expect(new Set(channels.map((channel) => channel.name)).size).toBe(
            channels.length,
          );
          for (const channel of channels) {
            if (channel.command === undefined) {
              expect(new URL(channel.guide).protocol).toBe("https:");
              expect(channel.method).toBeUndefined();
            } else {
              expect(channel.command.trim()).not.toBe("");
            }
            if (/^npm\b/.test(channel.name)) {
              expect(channel.method).toMatch(/^npm/);
            }
          }
          const npmCount = channels.filter(
            (channel) =>
              channel.method?.startsWith("npm") || /^npm\b/.test(channel.name),
          ).length;
          if (npmCount > 0) {
            expect(channels[0].method).toMatch(/^npm/);
          }
          const pnpmIndex = channels.findIndex(
            (channel) =>
              channel.method === "pnpm" ||
              channel.method === "pnpm-build" ||
              /^pnpm\b/.test(channel.name),
          );
          if (pnpmIndex !== -1) {
            expect(pnpmIndex).toBe(npmCount);
          }
          if (app === "opencode") {
            expect(channels.flatMap((channel) => channel.method ?? [])).toEqual(
              platform === "windows"
                ? ["npm-legacy", "npm-modern", "pnpm-build", "bun", "yarn"]
                : [
                    "npm-legacy",
                    "npm-modern",
                    "pnpm-build",
                    "curl",
                    "homebrew",
                    "bun",
                    "yarn",
                  ],
            );
          }
          if (app === "codebuddy") {
            expect(channels.flatMap((channel) => channel.method ?? [])).toEqual(
              platform === "windows"
                ? ["npm", "pnpm", "powershell", "yarn", "bun"]
                : ["npm", "pnpm", "curl", "homebrew", "yarn", "bun"],
            );
          }
          if (app === "dsh") {
            expect(channels.flatMap((channel) => channel.method ?? [])).toEqual(
              ["npm", "pnpm", "bun"],
            );
          }
          if (app === "hermes" && platform === "linux") {
            expect(channels).toContainEqual({
              name: "Nix",
              guide:
                "https://hermes-agent.nousresearch.com/docs/getting-started/nix-setup",
            });
          }
          if (platform === "windows")
            expect(
              channels.every(
                (channel) =>
                  channel.method !== "curl" && channel.method !== "homebrew",
              ),
            ).toBe(true);
          const onInstall = vi.fn().mockResolvedValue(undefined);
          const view = render(
            <QueryClientProvider client={createTestQueryClient()}>
              <InstallCommandsDialog
                initialTool={app}
                qoderTool={app === "qodercn" ? "qodercn" : "qoder"}
                onClose={() => {}}
                onInstall={onInstall}
                isInstallBusy={() => false}
                isInstallQueued={() => false}
                toolVersionByName={
                  new Map([
                    [
                      app,
                      {
                        name: app,
                        version: null,
                        latest_version: null,
                        error: null,
                        installed_but_broken: false,
                        wsl_distro: null,
                        update_blocked_by_node: null,
                        env_type: platform,
                      },
                    ],
                  ])
                }
              />
            </QueryClientProvider>,
          );
          try {
            const dialog = within(screen.getByRole("dialog"));
            expect(
              dialog.queryAllByRole("button", { name: /^common.copy / }),
              `${app} on ${platform}`,
            ).toHaveLength(
              channels.filter((channel) => channel.command).length,
            );
            for (const channel of channels) {
              if (!channel.guide) continue;
              const action =
                channel.name === "GitHub Releases"
                  ? "installReleasePage"
                  : [
                        "ChatGPT Desktop",
                        "Antigravity Desktop",
                        "DeepSeek Harness Desktop",
                      ].includes(channel.name)
                    ? "installDownloadPage"
                    : "installDownload";
              const openGuide = dialog.getByRole("button", {
                name: `appsPage.${action} ${channel.name}`,
              });
              fireEvent.click(openGuide);
              expect(mocks.openExternal).toHaveBeenLastCalledWith(
                channel.guide,
              );
            }
            const activeTerminal = "cmd";
            const executableChannels = channels.filter(
              (
                channel,
              ): channel is typeof channel & {
                method: NonNullable<typeof channel.method>;
              } =>
                Boolean(channel.method) &&
                ((channel.method !== "powershell" &&
                  channel.method !== "cmd") ||
                  (platform === "windows" &&
                    channel.method === activeTerminal)),
            );
            expect(
              dialog.queryAllByRole("button", {
                name: /^settings.toolInstall /,
              }),
            ).toHaveLength(executableChannels.length);
            for (const channel of executableChannels) {
              await act(async () => {
                fireEvent.click(
                  dialog.getByRole("button", {
                    name: `settings.toolInstall ${channel.name}`,
                  }),
                );
              });
              expect(onInstall).toHaveBeenLastCalledWith(app, channel.method);
            }
            if (
              typeof OFFICIAL_INSTALL_PAGES[app] === "string" ||
              app === "workbuddy"
            ) {
              expect(
                dialog.getByRole("button", {
                  name: "appsPage.installOfficialSite",
                }),
              ).toBeVisible();
            } else {
              expect(
                dialog.getByRole("button", {
                  name: "appsPage.installDownloadChina",
                }),
              ).toBeVisible();
              expect(
                dialog.getByRole("button", {
                  name: "appsPage.installDownloadGlobal",
                }),
              ).toBeVisible();
            }
          } finally {
            view.unmount();
          }
        }
      } finally {
        userAgent.mockRestore();
        hostPlatform.mockRestore();
      }
    },
  );

  it("checks every app without repeating the automatic choice for single-channel installs", async () => {
    const { TOOL_NAMES, TOOL_APP_IDS } = await import(
      "@/components/apps/useToolManagement"
    );
    const platforms = Object.fromEntries(
      TOOL_NAMES.map((tool) => [
        tool,
        {
          path: `/qa/bin/${tool}`,
          source: "npm",
          version: "2.0.0",
          runnable: true,
          error: null,
          is_path_default: true,
        },
      ]),
    );
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      tools.map((tool) => ({
        name: tool,
        version: "2.0.0",
        env_type: "native",
      })),
    );
    mocks.getOfficialClaudeDesktopInstallation.mockResolvedValue({
      path: "/Applications/Claude.app",
      version: "3.0.0",
    });
    mocks.getToolInstallationReports.mockImplementation(
      async (tools: string[]) =>
        tools.map((tool) => report(tool, { installs: [platforms[tool]] })),
    );
    const RUNTIME_TOOLS = new Set([
      "claude",
      "codex",
      "grok",
      "opencode",
      "openclaw",
      "pi",
      "mcode",
      "agy",
      "qoder",
      "qodercn",
    ]);
    const disabledTools = new Set<string>(["claude"]);
    const policyFor = (tool: string) => {
      const supported = RUNTIME_TOOLS.has(tool);
      const disabled = supported && disabledTools.has(tool);
      return {
        supported,
        path: null,
        disabled_paths: disabled ? [platforms[tool].path] : [],
        selected_path: disabled ? null : platforms[tool].path,
        selected_real_path: null,
        selection: !supported
          ? "unavailable"
          : disabled
            ? "disabled"
            : "automatic",
      };
    };
    mocks.getPreferredToolInstallation.mockImplementation(
      async (tool: string) => policyFor(tool),
    );
    mocks.setPreferredToolInstallation.mockImplementation(
      async (tool: string, _path: string, enabled: boolean) => {
        if (enabled) disabledTools.delete(tool);
        else disabledTools.add(tool);
        return policyFor(tool);
      },
    );
    const view = await renderApps();
    mocks.getToolVersions.mockClear();
    fireEvent.click(
      screen.getByRole("button", { name: "appsPage.checkUpdates" }),
    );
    await waitFor(() => {
      for (const tool of TOOL_NAMES)
        expect(mocks.getToolVersions).toHaveBeenCalledWith(
          [tool],
          expect.anything(),
        );
      expect(
        screen.getByRole("button", { name: "appsPage.checkUpdates" }),
      ).toBeEnabled();
    });
    expect(mocks.getToolInstallationUpdates).not.toHaveBeenCalled();

    const user = userEvent.setup();
    for (const tool of TOOL_NAMES.filter((tool) => tool !== "qoder")) {
      const app = within(
        view.container.querySelector(
          `[data-tool-row="${TOOL_APP_IDS[tool]}"]`,
        )!,
      );
      expect(app.getByText("2.0.0")).toBeInTheDocument();
      expect(
        app.queryByRole("switch", { name: /^appsPage\.cliEnable/ }),
      ).toBeNull();
      if (tool !== "claude") {
        expect(app.getByText(platforms[tool].path)).toBeInTheDocument();
      }

      await user.click(app.getByTitle("appsPage.manageInstallations"));
      const management = within(
        await app.findByRole("region", {
          name: "appsPage.inspectInstallations",
        }),
      );
      const expectedCopies = tool === "qodercn" ? ["qodercn", "qoder"] : [tool];
      expect(
        management.getAllByRole("button", { name: "settings.toolUninstall" }),
      ).toHaveLength(expectedCopies.length);
      for (const owner of expectedCopies) {
        const copy = management.getByText(platforms[owner].path).closest("li");
        expect(copy).not.toBeNull();
        expect(
          within(copy!).getByRole("button", { name: "settings.toolUninstall" }),
        ).toBeEnabled();
      }
      expect(
        management.queryByRole("switch", { name: /^appsPage\.cliEnable/ }),
      ).toBeNull();
      expect(app.queryByRole("combobox")).toBeNull();
      if (tool === "claude") {
        const enableBtn = await management.findByRole("button", {
          name: "appsPage.cliEnable",
        });
        await user.click(enableBtn);
        expect(mocks.setPreferredToolInstallation).toHaveBeenCalledWith(
          "claude",
          platforms.claude.path,
          true,
        );
        await waitFor(() =>
          expect(
            app.queryByText("appsPage.cliInstallationDisabled"),
          ).toBeNull(),
        );
      } else {
        expect(
          management.queryByRole("button", { name: "appsPage.cliEnable" }),
        ).toBeNull();
      }
      expect(app.queryByText("appsPage.cliUsingAutomatic")).toBeNull();

      await waitFor(() =>
        expect(mocks.getToolInstallationUpdates).toHaveBeenCalledWith(
          tool,
          undefined,
          false,
        ),
      );
    }
    for (const desktop of ["claude-desktop", "workbuddy"]) {
      const app = within(
        view.container.querySelector(`[data-tool-row="${desktop}"]`)!,
      );
      expect(
        app.queryByRole("switch", { name: /^appsPage\.cliEnable · / }),
      ).toBeNull();
    }
    expect(mocks.runToolLifecycleAction).not.toHaveBeenCalled();
  }, 20_000);

  it("waits for Codex loading even while the check-updates label is hidden in the DOM", async () => {
    const getVersions = mocks.getToolVersions.getMockImplementation()!;
    const codexReady = deferred<void>();
    mocks.getToolVersions.mockImplementation(async (tools: string[]) => {
      if (tools.includes("codex")) await codexReady.promise;
      return getVersions(tools);
    });
    // Finish the first dynamic import before starting a DOM wait. Under the full
    // suite, transforming AppsPage can take longer than findByText's timeout.
    const { AppsPage } = await import("@/components/apps/AppsPage");
    mountApps(AppsPage);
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
    await waitFor(() => expect(updateButton("Codex")).toBeEnabled());
  });

  it("upgrades the selected non-default pnpm Claude copy from the main-row Update button even when npm is latest", async () => {
    outdated.clear();
    const original = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await original(tools)) as ToolVersions).map((tool) =>
        tool.name === "claude"
          ? { ...tool, version: "2.1.350", latest_version: "2.1.350" }
          : tool,
      ),
    );
    const npm = candidate(null, {
      path: "C:\\npm\\claude.cmd",
      real_path: "C:\\npm\\node_modules\\@anthropic-ai\\claude-code\\cli.js",
      source: "npm",
      version: "2.1.350",
      is_path_default: true,
    });
    const pnpm = candidate(null, {
      path: "C:\\Users\\me\\AppData\\Local\\pnpm\\claude.cmd",
      real_path:
        "C:\\Users\\me\\AppData\\Local\\pnpm\\global\\5\\node_modules\\@anthropic-ai\\claude-code\\cli.js",
      source: "pnpm",
      version: "2.1.341",
      is_path_default: false,
    });
    const pnpmPlan = {
      tool: "claude",
      path: pnpm.path,
      real_path: pnpm.real_path!,
      version: "2.1.341",
      target_version: "2.1.350",
      source: "pnpm",
      command:
        'set "PNPM_HOME=C:\\Users\\me\\AppData\\Local\\pnpm" && call C:\\pnpm\\pnpm.cmd add -g @anthropic-ai/claude-code@2.1.350',
    };
    mockToolInstallations("claude", [npm, pnpm]);
    mocks.getToolInstallationUpdates.mockImplementation(
      async (tool, _path, includeLatest) =>
        tool === "claude" && includeLatest
          ? [
              { installation: npm, latest_version: "2.1.350" },
              {
                installation: pnpm,
                latest_version: "2.1.350",
                plan: pnpmPlan,
              },
            ]
          : [],
    );
    mocks.getPreferredToolInstallation.mockImplementation(async (tool) =>
      tool === "claude"
        ? {
            supported: true,
            path: pnpm.path,
            disabled_paths: [],
            selected_path: pnpm.path,
            selected_real_path: pnpm.real_path,
            selection: "explicit",
          }
        : {
            supported: false,
            path: null,
            disabled_paths: [],
            selected_path: null,
            selected_real_path: null,
            selection: "unknown",
          },
    );

    await renderApps();
    const claude = card("Claude Code");
    expect(await claude.findByText("2.1.341")).toBeInTheDocument();
    expect(claude.getByText("appsPage.newVersion")).toBeInTheDocument();
    const user = userEvent.setup();
    await user.click(updateButton("Claude Code"));

    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByText(pnpm.path)).toBeInTheDocument();
    expect(dialog.getByText(pnpmPlan.command)).toBeInTheDocument();
    await user.click(
      dialog.getByRole("button", { name: "settings.toolUpgradeConfirmBtn" }),
    );
    await waitFor(() =>
      expect(mocks.runToolLifecycleAction).toHaveBeenCalledWith(
        ["claude"],
        "update",
        expect.any(Object),
        undefined,
        undefined,
        undefined,
        pnpmPlan,
      ),
    );
  });

  it("keeps ChatGPT.app Official selectable for Codex even when a standalone npm CLI is installed", async () => {
    outdated.clear();
    const desktop = "/Applications/ChatGPT.app";
    const bundled = `${desktop}/Contents/Resources/codex-cli/bin/codex`;
    const npm = candidate(null, {
      path: "/opt/homebrew/bin/codex",
      real_path: "/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js",
      source: "npm",
      version: "0.171.0",
      is_path_default: true,
    });
    const original = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await original(tools)) as ToolVersions).map((tool) =>
        tool.name === "codex"
          ? {
              ...tool,
              version: "0.171.0",
              latest_version: "0.172.0",
              desktop_managed: false,
              desktop_installation: {
                path: desktop,
                version: "26.1117.41037",
                bundled_cli_version: "0.171.0-alpha.13",
              },
            }
          : tool,
      ),
    );
    mockToolInstallations("codex", [npm]);
    mocks.getToolInstallationUpdates.mockImplementation(async (tool) =>
      tool === "codex"
        ? [
            {
              installation: npm,
              latest_version: "0.172.0",
              plan: {
                tool: "codex",
                path: npm.path,
                real_path: npm.real_path!,
                version: npm.version,
                target_version: "0.172.0",
                source: "npm",
                command: "/opt/homebrew/bin/npm i -g @openai/codex@0.172.0",
              },
            },
          ]
        : [],
    );
    let preference: string | null = null;
    const policy = () => ({
      supported: true,
      bundled_available: true,
      path: preference,
      disabled_paths: [],
      selected_path: preference === "bundled" ? bundled : npm.path,
      selected_real_path: null,
      selection: preference ? "explicit" : "automatic",
    });
    mocks.getPreferredToolInstallation.mockImplementation(async () => policy());
    mocks.setPreferredToolInstallation.mockImplementation(
      async (_tool, path) => {
        preference = path;
        return policy();
      },
    );

    await renderApps();
    const codex = card("Codex");
    expect(await codex.findByText("0.171.0")).toBeInTheDocument();
    expect(updateButton("Codex")).toBeEnabled();

    expect(await codex.findByText("npm")).toBeVisible();
    expect(codex.getByText("Desktop")).toBeVisible();

    const user = userEvent.setup();
    await toggleManagement("Codex");
    const picker = await codex.findByRole("combobox", {
      name: "appsPage.cliVersionChoice",
    });
    await user.click(picker);
    await user.click(await screen.findByRole("option", { name: "Desktop" }));
    expect(mocks.setPreferredToolInstallation).toHaveBeenLastCalledWith(
      "codex",
      "bundled",
      undefined,
    );
    await waitFor(() =>
      expect(codex.getAllByText("26.1117.41037").length).toBeGreaterThan(0),
    );
    expect(
      within(
        codex.getByRole("button", { name: "Codex" }).parentElement!,
      ).getByText("Desktop"),
    ).toBeInTheDocument();
    const details = codex.getByRole("region", {
      name: "appsPage.inspectInstallations",
    });
    expect(
      within(details).getByRole("button", { name: "settings.toolUpdate" }),
    ).toBeEnabled();
    expect(
      codex.getAllByRole("button", { name: "settings.toolUpdate" }),
    ).toHaveLength(1);
  });

  it("retains the Node requirement hint and suppresses Update after expanding a single copy", async () => {
    outdated.clear();
    const npm = candidate(null, {
      path: "/opt/node22/bin/openclaw",
      real_path: "/opt/node22/lib/node_modules/openclaw/openclaw.mjs",
      source: "npm",
      version: "2026.9.2",
      is_path_default: true,
    });
    const original = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await original(tools)) as ToolVersions).map((tool) =>
        tool.name === "openclaw"
          ? {
              ...tool,
              version: "2026.9.2",
              latest_version: "2026.9.5",
              update_blocked_by_node: {
                required: ">=24.16.0",
                current: "22.23.3",
              },
            }
          : tool,
      ),
    );
    mockToolInstallations("openclaw", [npm]);
    mocks.getToolInstallationUpdates.mockImplementation(
      async (tool, _path, includeLatest) =>
        tool === "openclaw"
          ? [
              {
                installation: npm,
                latest_version: includeLatest ? "2026.9.5" : null,
                update_blocked_by_node: null,
              },
            ]
          : [],
    );

    await renderApps();
    const openclaw = card("OpenClaw");
    expect(
      await openclaw.findByText("appsPage.newVersion"),
    ).toBeInTheDocument();
    expect(openclaw.getByText("appsPage.updateNeedsNode")).toBeInTheDocument();
    expect(
      openclaw.queryByRole("button", { name: "settings.toolUpdate" }),
    ).toBeNull();

    await toggleManagement("OpenClaw");
    await openclaw.findByRole("region", {
      name: "appsPage.inspectInstallations",
    });

    expect(openclaw.getByText("appsPage.newVersion")).toBeInTheDocument();
    expect(openclaw.getByText("appsPage.updateNeedsNode")).toBeInTheDocument();
    expect(
      openclaw.queryByRole("button", { name: "settings.toolUpdate" }),
    ).toBeNull();
  });

  it("keeps new-version hint and Update button for a lone copy outside PATH", async () => {
    outdated.clear();
    const lonePnpm = candidate(null, {
      path: "/Users/me/Library/pnpm/bin/claude",
      real_path:
        "/Users/me/Library/pnpm/global/v11/hash/node_modules/@anthropic-ai/claude-code/cli.js",
      source: "pnpm",
      version: "2.1.341",
      is_path_default: false,
    });
    const original = mocks.getToolVersions.getMockImplementation()!;
    mocks.getToolVersions.mockImplementation(async (tools: string[]) =>
      ((await original(tools)) as ToolVersions).map((tool) =>
        tool.name === "claude"
          ? {
              ...tool,
              version: "2.1.341",
              latest_version: "2.1.350",
            }
          : tool,
      ),
    );
    mockToolInstallations("claude", [lonePnpm]);
    mocks.getToolInstallationUpdates.mockImplementation(async (tool) =>
      tool === "claude"
        ? [{ installation: lonePnpm, latest_version: null }]
        : [],
    );
    mocks.getPreferredToolInstallation.mockImplementation(async (tool) =>
      tool === "claude"
        ? {
            supported: true,
            path: lonePnpm.path,
            disabled_paths: [],
            selected_path: lonePnpm.path,
            selected_real_path: lonePnpm.real_path,
            selection: "explicit",
          }
        : {
            supported: false,
            path: null,
            disabled_paths: [],
            selected_path: null,
            selected_real_path: null,
            selection: "unknown",
          },
    );

    await renderApps();
    const claude = card("Claude Code");
    expect(await claude.findByText("2.1.341")).toBeInTheDocument();
    expect(claude.getByText("appsPage.newVersion")).toBeInTheDocument();
    expect(updateButton("Claude Code")).toBeEnabled();
  });
});
