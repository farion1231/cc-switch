import { afterEach, expect, it, vi } from "vitest";
import {
  act,
  fireEvent,
  renderHook,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ToolInstallationOverview } from "@/lib/api/settings";
import { APP_IDS } from "@/config/appSpecs";
import {
  candidate,
  deferred,
  mocks,
  mountApps,
  outdated,
  renderApps,
  report,
  rowApps,
} from "./appsPageTestHelpers";
import type { ToolVersions } from "./appsPageTestHelpers";

const key = "cc-switch:apps-page-hidden";
afterEach(() => localStorage.removeItem(key));

async function manage() {
  const user = userEvent.setup();
  const trigger = screen.getByRole("button", { name: "appsPage.moreActions" });
  await user.click(trigger);
  await user.click(
    await screen.findByRole("menuitem", { name: "appsPage.manageVisibility" }),
  );
  return within(await screen.findByRole("dialog"));
}

it("scopes startup, grouping, installation scans, manual checks and diagnosis to shown apps", async () => {
  localStorage.setItem(
    key,
    JSON.stringify(APP_IDS.filter((id) => id !== "codex")),
  );
  mocks.settings = { visibleApps: { codex: false } };
  const { checkToolUpdatesInBackground } = await import(
    "@/components/apps/useToolManagement"
  );
  await checkToolUpdatesInBackground();
  expect(mocks.getToolVersions.mock.calls.map(([tools]) => tools)).toEqual([
    ["codex"],
  ]);
  await renderApps();
  await waitFor(() =>
    expect(rowApps("appsPage.sectionInstalled")).toEqual(["codex"]),
  );
  fireEvent.click(
    screen.getByRole("button", { name: "appsPage.checkUpdates" }),
  );
  await waitFor(() => expect(mocks.getToolVersions).toHaveBeenCalledTimes(2));
  await userEvent.click(
    screen.getByRole("button", { name: "appsPage.moreActions" }),
  );
  await userEvent.click(
    await screen.findByRole("menuitem", { name: "settings.toolDiagnose" }),
  );
  for (const fn of [
    mocks.getToolVersions,
    mocks.listToolInstallations,
    mocks.getToolInstallationReports,
    mocks.probeToolInstallations,
  ]) {
    expect(fn).toHaveBeenCalled();
    for (const [tools] of fn.mock.calls) expect(tools).toEqual(["codex"]);
  }
  for (const fn of [
    mocks.getDshDesktopStatus,
    mocks.getOpencodeDesktopStatus,
    mocks.getAgyDesktopStatus,
    mocks.getOfficialClaudeDesktopInstallation,
    mocks.getConfigStatus,
    mocks.isDesktopAppInstalled,
  ])
    expect(fn).not.toHaveBeenCalled();
});

it("preserves stored sidebar switches, clears hidden updates and refreshes restored apps within cache TTL", async () => {
  outdated.clear();
  outdated.add("codex");
  const view = await renderApps();
  const { useToolUpdatesAvailable } = await import(
    "@/components/apps/useToolManagement"
  );
  const dot = renderHook(() => useToolUpdatesAvailable());
  expect(dot.result.current).toBe(true);
  const dialog = await manage();
  for (const app of ["Codex", "DeepSeek Harness", "Qoder CLI"])
    fireEvent.click(dialog.getByRole("checkbox", { name: app }));
  await userEvent.click(dialog.getByRole("button", { name: "common.save" }));
  expect(JSON.parse(localStorage.getItem(key)!)).toEqual([
    "codex",
    "dsh",
    "qoder",
  ]);
  expect(screen.queryByText("Codex")).toBeNull();
  expect(dot.result.current).toBe(false);
  expect(
    screen.queryByRole("button", { name: /settings.updateAllTools/ }),
  ).toBeNull();
  expect(mocks.updateSettings).not.toHaveBeenCalled();
  view.unmount();
  await renderApps();
  expect(screen.queryByText("Codex")).toBeNull();
  mocks.getToolVersions.mockClear();
  mocks.getDshDesktopStatus.mockClear();
  mocks.listToolInstallations.mockClear();
  const restore = await manage();
  fireEvent.click(restore.getByRole("button", { name: "appsPage.selectAll" }));
  fireEvent.click(restore.getByRole("button", { name: "common.save" }));
  await waitFor(() =>
    expect(mocks.getDshDesktopStatus).toHaveBeenCalledTimes(1),
  );
  const restored = ["codex", "dsh", "qoder", "qodercn"];
  expect(mocks.getToolVersions.mock.calls.flatMap(([names]) => names)).toEqual(
    restored,
  );
  expect(mocks.listToolInstallations).toHaveBeenCalledWith(restored);
  expect(dot.result.current).toBe(true);
});

it("falls back to the default list for an old all-hidden preference", async () => {
  localStorage.setItem(key, JSON.stringify(APP_IDS));
  const view = await renderApps();
  expect(view.container.querySelectorAll("[data-tool-row]")).toHaveLength(
    APP_IDS.length,
  );
  const dialog = await manage();
  expect(dialog.getAllByRole("checkbox", { checked: true })).toHaveLength(
    APP_IDS.length,
  );
  fireEvent.click(dialog.getByRole("button", { name: "common.cancel" }));
  await waitFor(() =>
    expect(
      screen.getByRole("button", { name: "appsPage.moreActions" }),
    ).toHaveFocus(),
  );
});

it("blocks empty drafts and keeps the last saved app when cancelled", async () => {
  const saved = JSON.stringify(APP_IDS.filter((id) => id !== "codex"));
  localStorage.setItem(key, saved);
  mocks.settings = { visibleApps: { codex: true, claude: true } };
  await renderApps();
  expect(
    screen.getByRole("switch", { name: /appsPage.showInSidebar/ }),
  ).toBeDisabled();
  const dialog = await manage();
  const save = dialog.getByRole("button", { name: "common.save" });
  expect(save).toBeEnabled();
  fireEvent.click(dialog.getByRole("checkbox", { name: "Codex" }));
  expect(save).toBeDisabled();
  expect(dialog.getByRole("status")).toHaveTextContent(
    "appsPage.selectAtLeastOne",
  );
  fireEvent.click(save);
  expect(localStorage.getItem(key)).toBe(saved);
  fireEvent.click(dialog.getByRole("checkbox", { name: "DeepSeek Harness" }));
  expect(save).toBeEnabled();
  fireEvent.click(dialog.getByRole("button", { name: "common.cancel" }));
  expect(localStorage.getItem(key)).toBe(saved);
  expect(rowApps("appsPage.sectionInstalled")).toEqual(["codex"]);
});

it("can keep just two apps and persist the selection across a cold start", async () => {
  const view = await renderApps();
  const dialog = await manage();
  fireEvent.click(
    dialog.getByRole("button", { name: "appsPage.clearSelection" }),
  );
  expect(
    dialog.getByRole("button", { name: "appsPage.clearSelection" }),
  ).toBeDisabled();
  expect(
    dialog.getByRole("button", { name: "appsPage.selectAll" }),
  ).toBeEnabled();
  expect(dialog.getByRole("button", { name: "common.save" })).toBeDisabled();
  for (const name of ["Codex", "DeepSeek Harness"])
    fireEvent.click(dialog.getByRole("checkbox", { name }));
  await userEvent.click(dialog.getByRole("button", { name: "common.save" }));
  view.unmount();
  vi.resetModules();
  mocks.getToolVersions.mockClear();
  mocks.listToolInstallations.mockClear();
  await renderApps();
  expect(mocks.getToolVersions.mock.calls.flatMap(([names]) => names)).toEqual([
    "codex",
    "dsh",
  ]);
  expect(mocks.listToolInstallations).toHaveBeenCalledWith(["codex", "dsh"]);
  expect(rowApps("appsPage.sectionInstalled")).toEqual(["codex", "dsh"]);
});

it("keeps the previous scope when preference storage fails", async () => {
  await renderApps();
  const dialog = await manage();
  fireEvent.click(dialog.getByRole("checkbox", { name: "Codex" }));
  const write = vi
    .spyOn(Storage.prototype, "setItem")
    .mockImplementationOnce(() => {
      throw new Error("quota");
    });
  try {
    await userEvent.click(dialog.getByRole("button", { name: "common.save" }));
    expect(mocks.error).toHaveBeenCalledWith("notifications.saveFailedGeneric");
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    expect(localStorage.getItem(key)).toBeNull();
  } finally {
    write.mockRestore();
  }
});

it("does not start a follow-up scan when a background OpenCode response arrives after hiding it", async () => {
  const gate = deferred<void>();
  outdated.add("opencode");
  const original = mocks.getToolVersions.getMockImplementation()!;
  mocks.getToolVersions.mockImplementation(async (tools: string[]) => {
    if (tools.includes("opencode")) await gate.promise;
    return original(tools);
  });
  const { checkToolUpdatesInBackground } = await import(
    "@/components/apps/useToolManagement"
  );
  const pending = checkToolUpdatesInBackground();
  const { AppsPage } = await import("@/components/apps/AppsPage");

  const view = mountApps(AppsPage);
  const dialog = await manage();
  fireEvent.click(dialog.getByRole("checkbox", { name: "OpenCode" }));
  await userEvent.click(dialog.getByRole("button", { name: "common.save" }));
  view.unmount();
  mocks.listToolInstallations.mockClear();
  gate.resolve();
  await pending;
  expect(mocks.listToolInstallations).not.toHaveBeenCalled();
});

it("retries only the restored tool after its installation scans fail", async () => {
  const initial = deferred<ReturnType<typeof report>[]>();
  mocks.listToolInstallations.mockReturnValueOnce(initial.promise);
  mocks.getToolInstallationReports.mockReturnValueOnce(initial.promise);
  const view = await renderApps();
  const hide = await manage();
  fireEvent.click(hide.getByRole("checkbox", { name: "Codex" }));
  await userEvent.click(hide.getByRole("button", { name: "common.save" }));
  await waitFor(() =>
    expect(
      screen.getByRole("button", { name: "appsPage.moreActions" }),
    ).toHaveFocus(),
  );
  view.unmount();
  const second = await renderApps();
  const dialog = await manage();
  fireEvent.click(dialog.getByRole("button", { name: "appsPage.selectAll" }));
  mocks.listToolInstallations.mockRejectedValueOnce(new Error("offline"));
  mocks.getToolInstallationReports.mockRejectedValueOnce(new Error("offline"));
  await userEvent.click(dialog.getByRole("button", { name: "common.save" }));
  await waitFor(() =>
    expect(
      screen.getByRole("button", { name: "appsPage.moreActions" }),
    ).toHaveFocus(),
  );
  const [requested] = mocks.getToolInstallationReports.mock.calls[0];
  initial.resolve(requested.map((name: string) => report(name)));
  await initial.promise;
  second.unmount();
  mocks.listToolInstallations.mockClear();
  mocks.getToolInstallationReports.mockClear();
  await renderApps();
  expect(mocks.listToolInstallations).toHaveBeenCalledWith(["codex"]);
  expect(mocks.getToolInstallationReports).toHaveBeenCalledWith(["codex"]);
});

it("tracks manual checks and disables CLI diagnosis for desktop-only selections", async () => {
  localStorage.setItem(
    key,
    JSON.stringify(APP_IDS.filter((id) => id !== "zcode")),
  );
  const view = await renderApps();
  await userEvent.click(
    screen.getByRole("button", { name: "appsPage.moreActions" }),
  );
  const diagnose = await screen.findByRole("menuitem", {
    name: "settings.toolDiagnose",
  });
  expect.soft(diagnose).toHaveAttribute("aria-disabled", "true");
  await userEvent.keyboard("{Escape}");
  mocks.isDesktopAppInstalled.mockRejectedValueOnce(new Error("offline"));
  fireEvent.click(
    screen.getByRole("button", { name: "appsPage.checkUpdates" }),
  );
  await waitFor(() =>
    expect(
      screen.getByRole("button", { name: "appsPage.checkUpdates" }),
    ).toBeEnabled(),
  );
  expect(screen.getByText("appsPage.neverChecked")).toBeVisible();
  const status = deferred<boolean>();
  mocks.isDesktopAppInstalled.mockReturnValueOnce(status.promise);
  fireEvent.click(
    screen.getByRole("button", { name: "appsPage.checkUpdates" }),
  );
  expect
    .soft(screen.queryByRole("button", { name: "appsPage.checking" }))
    .toBeDisabled();
  view.unmount();
  const { AppsPage } = await import("@/components/apps/AppsPage");
  mountApps(AppsPage);
  expect(
    screen.getByRole("button", { name: "appsPage.checking" }),
  ).toBeDisabled();
  status.resolve(true);
  await waitFor(() =>
    expect(screen.getByText(/^appsPage.lastChecked/)).toBeVisible(),
  );
  expect(mocks.getToolVersions).not.toHaveBeenCalled();
});

it("keeps ownership checks pending when a restored app finishes first", async () => {
  localStorage.setItem(
    key,
    JSON.stringify(APP_IDS.filter((id) => id !== "claude")),
  );
  const original = mocks.getToolVersions.getMockImplementation()!;
  mocks.getToolVersions.mockImplementation(async (names: string[]) =>
    (await original(names)).map((tool: ToolVersions[number]) =>
      tool.name === "claude"
        ? { ...tool, latest_version: "2.2.0-next.1" }
        : tool,
    ),
  );
  const pending = deferred<ReturnType<typeof report>[]>();
  mocks.getToolInstallationReports.mockReturnValueOnce(pending.promise);
  const { useToolManagement } = await import(
    "@/components/apps/useToolManagement"
  );
  let tools!: ReturnType<typeof useToolManagement>;
  mountApps(function TestTools() {
    tools = useToolManagement();
    return <></>;
  });
  await waitFor(() => expect(tools.checkingIndependentUpdates).toBe(true));

  await act(async () => {
    tools.saveHiddenApps(
      new Set(APP_IDS.filter((id) => id !== "claude" && id !== "codex")),
    );
  });
  expect(mocks.getToolInstallationReports).toHaveBeenCalledWith(["codex"]);
  expect(tools.installReports?.codex).toBeDefined();
  expect(tools.checkingIndependentUpdates).toBe(true);

  await act(async () => pending.resolve([report("claude")]));
  await waitFor(() => expect(tools.checkingIndependentUpdates).toBe(false));
});

it.each([false, true])(
  "waits for secondary copies before enabling stable batch updates (refresh=%s)",
  async (refresh) => {
    localStorage.setItem(
      key,
      JSON.stringify(APP_IDS.filter((id) => id !== "codex")),
    );
    const installs = [
      candidate(null, { path: "/bin/codex", source: "npm" }),
      candidate(null, {
        path: "/other/codex",
        source: "pnpm",
        is_path_default: false,
      }),
    ];
    const details = deferred<ReturnType<typeof report>[]>();
    const overview = deferred<{ tool: string; installs: typeof installs }[]>();
    if (refresh) {
      const previous = report("codex", { installs: installs.slice(0, 1) });
      mocks.listToolInstallations.mockResolvedValueOnce([previous]);
      mocks.getToolInstallationReports.mockResolvedValueOnce([previous]);
    }
    mocks.listToolInstallations.mockReturnValue(overview.promise);
    mocks.getToolInstallationReports.mockReturnValue(details.promise);
    const { useToolManagement } = await import(
      "@/components/apps/useToolManagement"
    );
    let tools!: ReturnType<typeof useToolManagement>;
    mountApps(function TestTools() {
      tools = useToolManagement();
      return <></>;
    });
    let checking: Promise<void> | undefined;
    if (refresh) {
      await waitFor(() =>
        expect(tools.installReports?.codex?.installs).toHaveLength(1),
      );
      act(() => {
        checking = tools.checkForUpdates();
      });
      expect(tools.checkingIndependentUpdates).toBe(true);
    }
    await act(async () => overview.resolve([{ tool: "codex", installs }]));
    expect(tools.overviews?.codex?.installs).toHaveLength(2);
    expect(tools.checkingIndependentUpdates).toBe(true);
    expect(mocks.getToolInstallationUpdates).not.toHaveBeenCalled();
    await act(async () => {
      details.resolve([report("codex", { installs })]);
      await checking;
    });
    await waitFor(() => expect(tools.checkingIndependentUpdates).toBe(false));
    expect(mocks.getToolInstallationUpdates).toHaveBeenCalledTimes(1);
    expect(mocks.getToolInstallationUpdates).toHaveBeenCalledWith(
      "codex",
      undefined,
      true,
    );
  },
);

it.each([
  [false, "rejected"],
  [true, "rejected"],
  [false, "omitted"],
  [true, "omitted"],
  [false, "desktop"],
  [true, "desktop"],
] as const)(
  "handles incomplete detail scans (overview last: %s, result: %s)",
  async (overviewLast, result) => {
    const desktop = result === "desktop";
    localStorage.setItem(
      key,
      JSON.stringify(APP_IDS.filter((id) => id !== "codex" && id !== "claude")),
    );
    const install = {
      path: "/test/bin/codex",
      source: "npm",
      is_path_default: true,
    };
    const details = deferred<ReturnType<typeof report>[]>();
    const overview = deferred<ToolInstallationOverview[]>();
    mocks.listToolInstallations
      .mockResolvedValueOnce([])
      .mockReturnValueOnce(overview.promise);
    mocks.getToolInstallationReports
      .mockResolvedValueOnce([report("codex"), report("claude")])
      .mockReturnValueOnce(details.promise);
    const { useToolManagement } = await import(
      "@/components/apps/useToolManagement"
    );
    let tools!: ReturnType<typeof useToolManagement>;
    const view = mountApps(function TestTools() {
      tools = useToolManagement();
      return <></>;
    });
    await waitFor(() => expect(tools.installReports?.codex).toBeDefined());
    let refresh!: Promise<void>;
    act(() => {
      refresh = tools.checkForUpdates();
    });
    const deliverOverview = () =>
      act(async () =>
        overview.resolve([
          { tool: "codex", installs: [install], desktop_installed: desktop },
        ]),
      );
    if (!overviewLast) await deliverOverview();
    await act(async () => {
      if (result !== "rejected") details.resolve([report("claude")]);
      else details.reject(new Error("details unavailable"));
    });
    if (overviewLast) await deliverOverview();
    await act(async () => refresh);
    if (desktop) expect(tools.installReports?.codex).toBeUndefined();
    else
      expect(tools.installReports?.codex?.installs[0]).toMatchObject(install);
    if (result !== "rejected") {
      view.unmount();
      mocks.getToolInstallationReports.mockClear();
      await renderApps();
      expect(mocks.getToolInstallationReports.mock.calls).toEqual(
        desktop ? [] : [[["codex"]]],
      );
    }
  },
);

it.each([false, true])(
  "excludes apps hidden during diagnosis (batch failure: %s)",
  async (failed) => {
    localStorage.setItem(
      key,
      JSON.stringify(APP_IDS.filter((id) => id !== "codex" && id !== "claude")),
    );
    const result = deferred<ReturnType<typeof report>[]>();
    mocks.probeToolInstallations.mockReturnValueOnce(result.promise);
    const { useToolManagement } = await import(
      "@/components/apps/useToolManagement"
    );
    let tools!: ReturnType<typeof useToolManagement>;
    mountApps(function TestTools() {
      tools = useToolManagement();
      return <></>;
    });
    let diagnosis!: Promise<void>;
    act(() => {
      diagnosis = tools.handleDiagnoseAll();
    });
    expect(mocks.probeToolInstallations).toHaveBeenCalledOnce();
    await act(async () => {
      tools.saveHiddenApps(new Set(APP_IDS.filter((id) => id !== "claude")));
      if (failed) result.reject(new Error("batch failed"));
      else
        result.resolve([
          report("codex", { is_conflict: true }),
          report("claude"),
        ]);
      await diagnosis;
    });
    if (failed)
      expect(mocks.probeToolInstallations.mock.calls.slice(1)).toEqual([
        [["claude"]],
      ]);
    expect(mocks.info).toHaveBeenCalledWith(
      "settings.toolDiagnoseNoConflict",
      expect.anything(),
    );
    expect(mocks.warning).not.toHaveBeenCalled();
  },
);

it("does not show an all-clear when an unscanned app becomes visible", async () => {
  localStorage.setItem(
    key,
    JSON.stringify(APP_IDS.filter((id) => id !== "claude")),
  );
  const result = deferred<ReturnType<typeof report>[]>();
  mocks.probeToolInstallations.mockReturnValueOnce(result.promise);
  const { useToolManagement } = await import(
    "@/components/apps/useToolManagement"
  );
  let tools!: ReturnType<typeof useToolManagement>;
  mountApps(function TestTools() {
    tools = useToolManagement();
    return <></>;
  });
  let diagnosis!: Promise<void>;
  act(() => {
    diagnosis = tools.handleDiagnoseAll();
  });
  expect(mocks.probeToolInstallations).toHaveBeenCalledWith(["claude"]);
  await act(async () => {
    tools.saveHiddenApps(
      new Set(APP_IDS.filter((id) => id !== "claude" && id !== "codex")),
    );
    result.resolve([report("claude")]);
    await diagnosis;
  });
  expect(mocks.info).not.toHaveBeenCalled();
  expect(mocks.warning).not.toHaveBeenCalled();
});
