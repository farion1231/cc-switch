import { render, screen, waitFor, within, act } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi, beforeEach, afterEach } from "vitest";
import i18n from "i18next";
import en from "@/i18n/locales/en.json";

import UnifiedSkillsPanel from "@/components/skills/UnifiedSkillsPanel";
import { settingsApi, skillsApi } from "@/lib/api";
import type {
  InstalledSkill,
  SkillBackupEntry,
  SkillRepoFailure,
  SkillUpdateInfo,
  UnmanagedSkill,
} from "@/lib/api/skills";
import { waitForOverlayTransition } from "../utils/overlayTransition";

const m = vi.hoisted(() => ({
  unmanaged: [] as UnmanagedSkill[],
  pluginScanIncomplete: false,
  discoverableMounted: vi.fn(),
  reposMounted: vi.fn(),
  scanUnmanaged: vi.fn(),
  toggle: vi.fn(),
  bulkToggle: vi.fn(),
  uninstall: vi.fn(),
  removeMissing: vi.fn(),
  missing: [] as string[],
  importSkills: vi.fn(),
  installFromZip: vi.fn(),
  deleteBackup: vi.fn(),
  restoreBackup: vi.fn(),
  checkUpdates: vi.fn(),
  checkSelectedUpdates: vi.fn(),
  updateSkill: vi.fn(),
  resync: vi.fn(),
  refetchBackups: vi.fn(),
  toastError: vi.fn(),
  toastSuccess: vi.fn(),
  toastWarning: vi.fn(),
  toastInfo: vi.fn(),
  installed: [] as InstalledSkill[],
  backups: [] as SkillBackupEntry[],
  updates: [] as SkillUpdateInfo[],
  repoFailures: [] as SkillRepoFailure[],
  checking: false,
  visibleApps: ["claude", "codex", "pi"] as string[],
}));

vi.mock("sonner", () => ({
  toast: {
    success: m.toastSuccess,
    error: m.toastError,
    warning: m.toastWarning,
    info: m.toastInfo,
  },
}));

vi.mock("@/components/mcp/useVisibleAppIds", () => ({
  useVisibleAppIds: (ids: string[]) =>
    ids.filter((id) => m.visibleApps.includes(id)),
}));

vi.mock("@/components/skills/SkillsStorageSheet", () => ({
  SkillsStorageSheet: ({ open }: { open: boolean }) =>
    open ? <div data-testid="storage-sheet" /> : null,
}));

vi.mock("@/hooks/useSkills", () => ({
  useInstalledSkills: () => ({
    data: m.installed,
    isLoading: false,
    isError: false,
    refetch: vi.fn(),
  }),
  useRefreshLocalSkillMetadata: () => ({}),
  useSkillBackups: () => ({
    data: m.backups,
    refetch: m.refetchBackups,
    isFetching: false,
  }),
  useDeleteSkillBackup: () => ({
    mutateAsync: m.deleteBackup,
    isPending: false,
  }),
  useToggleSkillApp: () => ({ mutateAsync: m.toggle, isPending: false }),
  useBulkToggleSkillApp: () => ({
    mutateAsync: m.bulkToggle,
    isPending: false,
  }),
  useRestoreSkillBackup: () => ({
    mutateAsync: m.restoreBackup,
    isPending: false,
  }),
  useUninstallSkill: () => ({ mutateAsync: m.uninstall, isPending: false }),
  useMissingSkills: () => ({ data: m.missing }),
  useRemoveMissingSkills: () => ({
    mutateAsync: m.removeMissing,
    isPending: false,
  }),
  useScanUnmanagedSkills: () => ({
    data: { skills: m.unmanaged, pluginScanIncomplete: m.pluginScanIncomplete },
    refetch: m.scanUnmanaged,
  }),
  useImportSkillsFromApps: () => ({
    mutateAsync: m.importSkills,
    isPending: false,
  }),
  useInstallSkillsFromZip: () => ({
    mutateAsync: m.installFromZip,
    isPending: false,
  }),
  useCheckSkillUpdates: () => ({
    data: { updates: m.updates, failures: m.repoFailures },
    refetch: m.checkUpdates,
    isFetching: m.checking,
    dataUpdatedAt: 0,
  }),
  useCheckSelectedSkillUpdates: () => ({
    mutateAsync: m.checkSelectedUpdates,
    isPending: false,
  }),
  useUpdateSkill: () => ({
    mutateAsync: m.updateSkill,
    isPending: false,
  }),
  useResyncSkillsToApps: () => ({ mutateAsync: m.resync, isPending: false }),
  useIsResyncingSkills: () => false,
  useDiscoverableSkills: () => {
    m.discoverableMounted();
    return { data: [], refetch: vi.fn() };
  },
  useIsFetchingDiscoverableSkills: () => false,
  useRefreshDiscoverableSkills: () => vi.fn(),
  useRefreshSkillRepos: () => vi.fn(),
  useDiscoverableSkillsFailures: () => ({ data: [] }),
  useSkillRepos: () => {
    m.reposMounted();
    return { data: [], refetch: vi.fn() };
  },
  useSkillRepoTokens: () => ({ data: { hosts: [], secureStorage: true } }),
  useSkillRepoTokenActions: () => ({
    setToken: vi.fn(),
    deleteToken: vi.fn(),
  }),
  useAddSkillRepo: () => ({ mutateAsync: vi.fn() }),
  useRemoveSkillRepo: () => ({ mutateAsync: vi.fn() }),
  useSearchSkillsSh: () => ({ data: undefined, isLoading: false }),
  useInstallSkill: () => ({ mutateAsync: vi.fn() }),
}));

type Overrides = Omit<Partial<InstalledSkill>, "apps"> & {
  apps?: Partial<InstalledSkill["apps"]>;
};

const makeSkill = (overrides: Overrides = {}): InstalledSkill => {
  const { apps, ...rest } = overrides;
  return {
    id: "owner/repo:alpha-skill",
    name: "Alpha Skill",
    description: "Alpha description",
    directory: "alpha-skill",
    repoOwner: "owner",
    repoName: "repo",
    repoBranch: "main",
    apps: {
      claude: false,
      codex: false,
      gemini: false,
      grokbuild: false,
      opencode: false,
      openclaw: false,
      hermes: false,
      pi: false,
      ...apps,
    },
    installedAt: 1,
    updatedAt: 1,
    ...rest,
  };
};

const SHARED_SKILL: UnmanagedSkill = {
  directory: "shared-skill",
  name: "Shared Skill",
  foundIn: ["grokbuild", "claude"],
  path: "/tmp/shared-skill",
};

const PLUGIN_A = "alpha-skills@market";
const PLUGIN_B = "beta-skills@market";

const pluginSkill = (name: string, pluginId: string): UnmanagedSkill => ({
  directory: `${pluginId}/skills/${name}`,
  name,
  description: `${name} description`,
  foundIn: ["claude-plugin"],
  path: `/home/.claude/plugins/cache/market/${pluginId}/skills/${name}`,
  readOnly: true,
  pluginId,
});

const PLUGIN_SKILLS = [
  pluginSkill("tdd", PLUGIN_A),
  pluginSkill("code-review", PLUGIN_A),
  pluginSkill("review", PLUGIN_B),
];

const renderPanel = (
  props: React.ComponentProps<typeof UnifiedSkillsPanel> = {},
) => render(<UnifiedSkillsPanel {...props} />);

const columns = () =>
  screen.getAllByRole("button", { name: /appMatrix.columnAria/ });

async function openMenu(trigger: string, item: string) {
  await waitForOverlayTransition();
  await userEvent.click(screen.getByRole("button", { name: trigger }));
  await userEvent.click(await screen.findByRole("menuitem", { name: item }));
}

describe("UnifiedSkillsPanel", () => {
  beforeEach(() => {
    m.discoverableMounted.mockReset();
    m.reposMounted.mockReset();
    m.installed = [];
    m.missing = [];
    m.backups = [];
    m.updates = [];
    m.repoFailures = [];
    m.checking = false;
    m.visibleApps = ["claude", "codex", "pi"];
    m.unmanaged = [SHARED_SKILL];
    m.pluginScanIncomplete = false;
    m.scanUnmanaged.mockReset().mockImplementation(async () => ({
      data: {
        skills: m.unmanaged,
        pluginScanIncomplete: m.pluginScanIncomplete,
      },
    }));
    m.toggle.mockReset().mockResolvedValue(true);
    m.bulkToggle
      .mockReset()
      .mockImplementation(async ({ ids }) => ({ succeeded: ids, failed: [] }));
    m.uninstall.mockReset().mockResolvedValue({});
    m.removeMissing
      .mockReset()
      .mockImplementation(async (ids: string[]) => ids);
    m.importSkills.mockReset().mockResolvedValue([]);
    m.deleteBackup.mockReset();
    m.restoreBackup.mockReset();
    m.refetchBackups.mockReset().mockResolvedValue({ data: [] });
    m.checkUpdates
      .mockReset()
      .mockResolvedValue({ data: { updates: [], failures: [] } });
    m.checkSelectedUpdates
      .mockReset()
      .mockResolvedValue({ updates: [], failures: [] });
    m.installFromZip.mockReset();
    m.resync.mockReset().mockResolvedValue([]);
    m.updateSkill
      .mockReset()
      .mockImplementation(async (id: string) => makeSkill({ id }));
    for (const fn of [
      m.toastError,
      m.toastSuccess,
      m.toastWarning,
      m.toastInfo,
    ]) {
      fn.mockReset();
    }
  });

  it("does not mount discoverable or repo queries while staying on Installed", () => {
    m.installed = [makeSkill()];
    renderPanel();
    expect(m.discoverableMounted).not.toHaveBeenCalled();
    expect(m.reposMounted).not.toHaveBeenCalled();
  });

  it("always shows the Pi column and toggles it like the other apps", async () => {
    m.installed = [makeSkill({ apps: { claude: true, pi: true } })];
    renderPanel();
    expect(columns()).toHaveLength(3);
    // Pi 列头的说明走 HoverTip（悬停即显），不再用原生 title
    expect(columns()[2]).not.toHaveAttribute("title");
    await userEvent.hover(columns()[2]);
    expect(
      (await screen.findAllByText("skillsPage.piColumnTitle")).length,
    ).toBeGreaterThan(0);
    await userEvent.unhover(columns()[2]);

    const cells = screen.getAllByRole("button", { name: /appMatrix.cell/ });
    expect(cells[2]).toHaveAttribute("aria-pressed", "true");
    await userEvent.click(cells[2]);
    await waitFor(() =>
      expect(m.toggle).toHaveBeenCalledWith({
        id: "owner/repo:alpha-skill",
        app: "pi",
        enabled: false,
      }),
    );
  });

  it("hides the Pi column only when Pi is hidden on the Apps page", () => {
    m.visibleApps = ["claude", "codex"];
    m.installed = [makeSkill()];
    renderPanel();
    expect(columns()).toHaveLength(2);
  });

  it("distinguishes an empty list from a search miss", async () => {
    renderPanel();
    expect(screen.getByText("skillsPage.emptyTitle")).toBeInTheDocument();
  });

  it("shows a search miss with a way into Discover", async () => {
    m.installed = [makeSkill()];
    renderPanel();
    await userEvent.type(
      screen.getByRole("textbox", { name: "skills.installedSearchAriaLabel" }),
      "zzz",
    );
    expect(screen.getByText("skillsPage.noMatch")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "skillsPage.searchInDiscover" }),
    ).toBeInTheDocument();
  });

  it("bulk-enables only the disabled Skills in a column and offers undo", async () => {
    m.installed = [
      makeSkill({ id: "a", name: "A", apps: { codex: true } }),
      makeSkill({ id: "b", name: "B" }),
      makeSkill({ id: "c", name: "C" }),
    ];
    renderPanel();
    await userEvent.click(columns()[1]);
    await userEvent.click(
      screen.getByRole("button", { name: "appMatrix.pop.enableRest" }),
    );
    await waitFor(() =>
      expect(m.bulkToggle).toHaveBeenCalledWith({
        ids: ["b", "c"],
        app: "codex",
        enabled: true,
      }),
    );
    await waitFor(() => expect(m.toastSuccess).toHaveBeenCalled());
    const [, options] = m.toastSuccess.mock.calls[0];
    act(() => options.action.onClick());
    await waitFor(() =>
      expect(m.bulkToggle).toHaveBeenLastCalledWith({
        ids: ["b", "c"],
        app: "codex",
        enabled: false,
      }),
    );
  });

  it.each([true, false])(
    "shows an error toast when every bulk toggle fails (enabled=%s)",
    async (enabled) => {
      m.visibleApps = ["hermes"];
      m.installed = [
        makeSkill({ id: "a", name: "A", apps: { hermes: !enabled } }),
        makeSkill({ id: "b", name: "B", apps: { hermes: !enabled } }),
      ];
      m.bulkToggle.mockResolvedValueOnce({
        succeeded: [],
        failed: ["a", "b"].map((item) => ({
          item,
          error: new Error("Invalid skill directory"),
        })),
      });
      renderPanel();
      await userEvent.click(columns()[0]);
      await userEvent.click(
        screen.getByRole("button", {
          name: enabled
            ? "appMatrix.pop.enableRest"
            : "appMatrix.pop.disableAll",
        }),
      );
      await waitFor(() =>
        expect(m.toastError).toHaveBeenCalledWith(
          expect.stringContaining("appMatrix.toast.partialFail"),
          { closeButton: true },
        ),
      );
      expect(m.bulkToggle).toHaveBeenCalledWith({
        ids: ["a", "b"],
        app: "hermes",
        enabled,
      });
      expect(
        screen.getAllByRole("button", { name: "appMatrix.cell.fail" }),
      ).toHaveLength(2);
      expect(m.toastSuccess).not.toHaveBeenCalled();
      expect(m.toastWarning).not.toHaveBeenCalled();
    },
  );

  it("marks partial bulk failures in the matrix", async () => {
    m.installed = [
      makeSkill({ id: "a", name: "A" }),
      makeSkill({ id: "b", name: "B" }),
    ];
    m.bulkToggle.mockResolvedValueOnce({
      succeeded: ["a"],
      failed: [{ item: "b", error: new Error("symlink failed") }],
    });
    renderPanel();
    await userEvent.click(columns()[0]);
    await userEvent.click(
      screen.getByRole("button", { name: "appMatrix.pop.enableRest" }),
    );
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "appMatrix.cell.fail" }),
      ).toBeInTheDocument(),
    );
    expect(screen.getByText(/skillsPage.rowFail/)).toBeInTheDocument();
    // 失败原因换掉那一行的描述，不接在描述后面被截掉；没失败的行照常显示描述
    expect(screen.getAllByText("Alpha description")).toHaveLength(1);
    expect(m.toastWarning).toHaveBeenCalledWith(
      expect.stringContaining("appMatrix.toast.partialFail"),
      expect.objectContaining({
        closeButton: true,
        duration: 8000,
        action: expect.anything(),
      }),
    );
    expect(m.toastSuccess).not.toHaveBeenCalled();
    expect(m.toastError).not.toHaveBeenCalled();
    const [, options] = m.toastWarning.mock.calls[0];
    act(() => options.action.onClick());
    await waitFor(() =>
      expect(m.bulkToggle).toHaveBeenLastCalledWith({
        ids: ["a"],
        app: "claude",
        enabled: false,
      }),
    );
    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.fixSync" }),
    );
    expect(screen.getByTestId("storage-sheet")).toBeInTheDocument();
  });

  describe.each([true, false])("bulk undo feedback (enabled=%s)", (enabled) => {
    beforeEach(() => {
      m.visibleApps = ["hermes"];
      m.installed = ["a", "b"].map((id) =>
        makeSkill({ id, name: id, apps: { hermes: !enabled } }),
      );
      // Check the actual outcome text and count without changing panel labels.
      i18n.addResourceBundle("zh", "translation", {
        common: { bulkToggleFailed: en.common.bulkToggleFailed },
        appMatrix: { toast: { undone: en.appMatrix.toast.undone } },
      });
    });

    afterEach(() => {
      i18n.removeResourceBundle("zh", "translation");
    });

    it.each(["success", "partial", "total", "rejected"] as const)(
      "reports %s undo results and preserves failed-cell retries",
      async (outcome) => {
        renderPanel();
        await userEvent.click(columns()[0]);
        await userEvent.click(
          screen.getByRole("button", {
            name: enabled
              ? "appMatrix.pop.enableRest"
              : "appMatrix.pop.disableAll",
          }),
        );
        await waitFor(() => expect(m.toastSuccess).toHaveBeenCalledTimes(1));
        const [, options] = m.toastSuccess.mock.calls[0];
        m.toastSuccess.mockClear();

        const failedIds =
          outcome === "success"
            ? []
            : outcome === "partial"
              ? ["b"]
              : ["a", "b"];
        if (outcome === "rejected") {
          m.bulkToggle.mockRejectedValueOnce(new Error("undo failed"));
        } else {
          m.bulkToggle.mockResolvedValueOnce({
            succeeded: ["a", "b"].filter((id) => !failedIds.includes(id)),
            failed: failedIds.map((item) => ({
              item,
              error: new Error("undo failed"),
            })),
          });
        }
        act(() => options.action.onClick());

        const expectedToast =
          outcome === "success"
            ? m.toastSuccess
            : outcome === "partial"
              ? m.toastWarning
              : m.toastError;
        await waitFor(() =>
          expect(expectedToast).toHaveBeenCalledWith(
            outcome === "success"
              ? "Undone"
              : `Failed to update ${failedIds.length} item(s)`,
            { closeButton: true },
          ),
        );
        for (const other of [m.toastSuccess, m.toastWarning, m.toastError]) {
          if (other !== expectedToast) expect(other).not.toHaveBeenCalled();
        }
        expect(m.bulkToggle).toHaveBeenLastCalledWith({
          ids: ["a", "b"],
          app: "hermes",
          enabled: !enabled,
        });
        const failedCells = screen.queryAllByRole("button", {
          name: "appMatrix.cell.fail",
        });
        expect(failedCells).toHaveLength(failedIds.length);

        if (failedIds.length > 0) {
          // Undo releases the write lock and retry keeps the inverse target.
          await userEvent.click(failedCells[0]);
          await waitFor(() =>
            expect(m.toggle).toHaveBeenCalledWith({
              id: failedIds[0],
              app: "hermes",
              enabled: !enabled,
            }),
          );
          await waitFor(() =>
            expect(
              screen.queryAllByRole("button", { name: "appMatrix.cell.fail" }),
            ).toHaveLength(failedIds.length - 1),
          );
        }
      },
    );
  });

  it("enables the selected Skills in one app from the selection bar", async () => {
    m.installed = [
      makeSkill({ id: "a", name: "A" }),
      makeSkill({ id: "b", name: "B" }),
      makeSkill({ id: "c", name: "C" }),
    ];
    renderPanel();
    const picks = screen.getAllByRole("checkbox", {
      name: "skillsPage.selectAria",
    });
    await userEvent.click(picks[0]);
    await userEvent.click(picks[2]);
    expect(screen.getByText("skillsPage.bulk.selected")).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: /skillsPage.bulk.enableTo/ }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", { name: /Codex/ }),
    );
    await waitFor(() =>
      expect(m.bulkToggle).toHaveBeenCalledWith({
        ids: ["a", "c"],
        app: "codex",
        enabled: true,
      }),
    );
  });

  it("turns off only the selected Skills in one app from the selection bar", async () => {
    m.installed = [
      makeSkill({ id: "a", name: "A", apps: { codex: true } }),
      makeSkill({ id: "b", name: "B", apps: { codex: true } }),
    ];
    renderPanel();
    await userEvent.click(
      screen.getAllByRole("checkbox", { name: "skillsPage.selectAria" })[1],
    );
    await userEvent.click(
      screen.getByRole("button", { name: /skillsPage.bulk.disable/ }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", { name: /Codex/ }),
    );
    await waitFor(() =>
      expect(m.bulkToggle).toHaveBeenCalledWith({
        ids: ["b"],
        app: "codex",
        enabled: false,
      }),
    );
  });

  it("selects every listed Skill from the header checkbox", async () => {
    m.installed = [
      makeSkill({ id: "a", name: "A" }),
      makeSkill({ id: "b", name: "B" }),
    ];
    renderPanel();
    const all = screen.getByRole("checkbox", {
      name: "skillsPage.selectAllAria",
    }) as HTMLInputElement;
    const picks = screen.getAllByRole("checkbox", {
      name: "skillsPage.selectAria",
    });

    await userEvent.click(picks[0]);
    expect(all.indeterminate).toBe(true);

    await userEvent.click(all);
    expect(all.checked).toBe(true);
    for (const pick of picks) expect(pick).toBeChecked();

    await userEvent.click(all);
    expect(all.checked).toBe(false);
    for (const pick of picks) expect(pick).not.toBeChecked();
  });

  it("uninstalls through the row menu after confirming", async () => {
    m.installed = [makeSkill()];
    m.uninstall.mockResolvedValueOnce({
      preservedPiPath: "/tmp/.pi/agent/skills/alpha-skill",
    });
    renderPanel();
    await openMenu("skillsPage.rowMoreAria", "skillsPage.uninstallEllipsis");
    expect(
      screen.getByText("skillsPage.confirm.uninstallBody"),
    ).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "skills.uninstall" }),
    );
    await waitFor(() =>
      expect(m.uninstall).toHaveBeenCalledWith("owner/repo:alpha-skill"),
    );
    await waitFor(() =>
      expect(m.toastWarning).toHaveBeenCalledWith(
        "skills.uninstallSuccess",
        expect.objectContaining({ description: "skills.uninstallPiPreserved" }),
      ),
    );
  });

  it("offers to remove only the records whose files are gone", async () => {
    m.installed = [
      makeSkill(),
      makeSkill({ id: "owner/repo:beta", name: "Beta", directory: "beta" }),
    ];
    // 查询结果可能比列表旧：已经不在列表里的 ID 不算
    m.missing = ["owner/repo:beta", "owner/repo:already-removed"];
    renderPanel();

    expect(screen.getAllByText("skillsPage.missing.badge")).toHaveLength(1);
    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.missing.review" }),
    );
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText("Beta")).toBeInTheDocument();
    expect(within(dialog).queryByText("Alpha Skill")).toBeNull();
    expect(m.removeMissing).not.toHaveBeenCalled();

    await userEvent.click(
      within(dialog).getByRole("button", {
        name: "skillsPage.missing.confirmButton",
      }),
    );
    await waitFor(() =>
      expect(m.removeMissing).toHaveBeenCalledWith(["owner/repo:beta"]),
    );
    expect(m.uninstall).not.toHaveBeenCalled();
    await waitFor(() => expect(m.toastSuccess).toHaveBeenCalled());
  });

  it("keeps Skills without files out of the normal uninstall in a mixed selection", async () => {
    m.installed = [
      makeSkill(),
      makeSkill({ id: "owner/repo:beta", name: "Beta", directory: "beta" }),
    ];
    m.missing = ["owner/repo:beta"];
    renderPanel();

    for (const box of screen.getAllByRole("checkbox", {
      name: "skillsPage.selectAria",
    })) {
      await userEvent.click(box);
    }
    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.bulk.uninstall" }),
    );
    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveTextContent("skillsPage.missing.uninstallNote");
    await userEvent.click(
      within(dialog).getByRole("button", {
        name: "skillsPage.confirm.uninstallManyButton",
      }),
    );

    await waitFor(() =>
      expect(m.uninstall).toHaveBeenCalledWith("owner/repo:alpha-skill"),
    );
    expect(m.uninstall).toHaveBeenCalledTimes(1);
    expect(m.removeMissing).toHaveBeenCalledWith(["owner/repo:beta"]);
  });

  it("removes only the record when uninstalling a row whose files are gone", async () => {
    m.installed = [makeSkill()];
    m.missing = ["owner/repo:alpha-skill"];
    renderPanel();

    await openMenu("skillsPage.rowMoreAria", "skillsPage.uninstallEllipsis");
    await userEvent.click(
      await screen.findByRole("button", {
        name: "skillsPage.missing.confirmButton",
      }),
    );
    await waitFor(() =>
      expect(m.removeMissing).toHaveBeenCalledWith(["owner/repo:alpha-skill"]),
    );
    expect(m.uninstall).not.toHaveBeenCalled();
  });

  it("filters to Skills with updates from the status filter and updates them after confirming", async () => {
    m.installed = [
      makeSkill({ id: "a", name: "A" }),
      makeSkill({ id: "b", name: "B" }),
    ];
    m.updates = [
      { id: "b", name: "B", remoteHash: "x" },
      { id: "gone", name: "Gone", remoteHash: "y" },
    ];
    renderPanel();
    // 可更新的数量只说一次（工具栏按钮）；行上的「可更新」就是这一行的更新按钮
    expect(screen.getAllByText("skills.updateAvailable")).toHaveLength(1);
    expect(screen.getAllByRole("listitem")).toHaveLength(2);
    // 已知有更新时工具栏出现「全部更新」，页头仍保留统一的「检查更新」
    expect(
      screen.getAllByRole("button", { name: "skillsPage.updateAllCount" }),
    ).toHaveLength(1);
    expect(
      screen.getByRole("button", { name: "skills.checkUpdates" }),
    ).toBeInTheDocument();

    await openMenu("skillsPage.filter.button", "skillsPage.filter.updates");
    expect(screen.getAllByRole("listitem")).toHaveLength(1);
    // 搜索框、筛选按钮与激活标签在多选时都保持可见，支持连续搜索勾选
    await userEvent.click(
      screen.getByRole("checkbox", { name: "skillsPage.selectAria" }),
    );
    expect(screen.getByText("skillsPage.bulk.selected")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "skillsPage.filter.button" }),
    ).toBeInTheDocument();
    expect(screen.getByText("skillsPage.filter.updates")).toBeInTheDocument();
    expect(
      screen.getByRole("textbox", { name: "skills.installedSearchAriaLabel" }),
    ).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "common.cancel" }),
    );
    expect(screen.getByText("skillsPage.filter.updates")).toBeInTheDocument();

    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.clearFilters" }),
    );
    expect(screen.getAllByRole("listitem")).toHaveLength(2);

    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.updateAllCount" }),
    );
    // 确认框列出要更新哪些；已经不在本机的「Gone」不列
    const list = screen.getByRole("list", {
      name: "skillsPage.confirm.updateListAria",
    });
    const rows = within(list).getAllByRole("listitem");
    expect(rows).toHaveLength(1);
    expect(within(rows[0]).getByText("B")).toBeInTheDocument();
    // 仓库名可点，打开的地址和列表行的来源链接一致
    const openExternal = vi
      .spyOn(settingsApi, "openExternal")
      .mockResolvedValue(undefined);
    await userEvent.click(
      within(rows[0]).getByRole("button", { name: "owner/repo" }),
    );
    expect(openExternal).toHaveBeenCalledWith("https://github.com/owner/repo");
    openExternal.mockRestore();
    expect(within(list).queryByText("Gone")).not.toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", {
        name: "skillsPage.confirm.updateAllButton",
      }),
    );
    await waitFor(() => expect(m.updateSkill).toHaveBeenCalledTimes(1));
    expect(m.updateSkill).toHaveBeenCalledWith("b");
  });

  it("updates one Skill from its row badge and opens its folder from the row menu", async () => {
    m.installed = [
      makeSkill({ id: "a", name: "A" }),
      makeSkill({ id: "b", name: "B", directory: "b-dir" }),
    ];
    m.updates = [{ id: "b", name: "B", remoteHash: "x" }];
    renderPanel();
    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.rowUpdateAria" }),
    );
    await waitFor(() => expect(m.updateSkill).toHaveBeenCalledWith("b"));
    expect(m.updateSkill).toHaveBeenCalledTimes(1);

    // 更新已经在徽标上，行尾「⋯」里不再重复
    const openDir = vi.spyOn(skillsApi, "openSkillDir").mockResolvedValue();
    await userEvent.click(
      screen.getAllByRole("button", { name: "skillsPage.rowMoreAria" })[1],
    );
    expect(
      screen.queryByRole("menuitem", { name: "skills.update" }),
    ).not.toBeInTheDocument();
    await userEvent.click(
      await screen.findByRole("menuitem", { name: "skillsPage.openDir" }),
    );
    expect(openDir).toHaveBeenCalledWith("b-dir");
    openDir.mockRestore();
  });

  it("switches Installed / Discover with page tabs", async () => {
    m.installed = [makeSkill()];
    renderPanel();
    const tabs = screen.getByRole("tablist", { name: "skillsPage.viewAria" });
    const [installed, discover] = within(tabs).getAllByRole("tab");
    expect(installed).toHaveAttribute("aria-selected", "true");
    await userEvent.click(discover);
    expect(
      within(
        screen.getByRole("tablist", { name: "skillsPage.viewAria" }),
      ).getAllByRole("tab")[1],
    ).toHaveAttribute("aria-selected", "true");
  });

  it("lets the unmanaged notice be ignored with one control", async () => {
    m.installed = [makeSkill()];
    renderPanel();
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "skillsPage.banner.ignore" }),
      ).toBeInTheDocument(),
    );
    expect(
      screen.queryByRole("button", { name: "skillsPage.banner.close" }),
    ).not.toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.banner.ignore" }),
    );
    expect(
      screen.queryByText("skillsPage.banner.unmanaged"),
    ).not.toBeInTheDocument();
  });

  it("highlights a column for its cells but shows the app name only when hovering the header", async () => {
    const user = userEvent.setup();
    m.installed = [makeSkill({ apps: { claude: true } })];
    renderPanel();
    const cells = screen.getAllByRole("button", { name: /appMatrix.cell/ });
    // 开 / 关是同一个方框，只换填充
    expect(cells[0]).toHaveAttribute("data-state", "on");
    expect(cells[1]).toHaveAttribute("data-state", "off");
    expect(cells[0].className).toBe(cells[1].className);

    expect(screen.queryByTestId("matrix-column-name")).not.toBeInTheDocument();
    await user.hover(cells[1]);
    expect(columns()[1]).toHaveAttribute("data-highlighted");
    expect(columns()[0]).not.toHaveAttribute("data-highlighted");
    expect(screen.queryByTestId("matrix-column-name")).not.toBeInTheDocument();
    expect(await screen.findByRole("tooltip")).toHaveTextContent(
      "appMatrix.cell.off",
    );
    await user.click(cells[1]);
    expect(screen.queryByTestId("matrix-column-name")).not.toBeInTheDocument();
    await user.unhover(cells[1]);
    expect(columns()[1]).not.toHaveAttribute("data-highlighted");
    expect(screen.queryByTestId("matrix-column-name")).not.toBeInTheDocument();

    await user.hover(columns()[1]);
    expect(screen.getByTestId("matrix-column-name")).toHaveTextContent("Codex");
    await user.unhover(columns()[1]);
    expect(screen.queryByTestId("matrix-column-name")).not.toBeInTheDocument();

    await user.hover(columns()[1]);
    await user.hover(cells[1]);
    expect(columns()[1]).toHaveAttribute("data-highlighted");
    expect(screen.queryByTestId("matrix-column-name")).not.toBeInTheDocument();
  });

  it("ignores a second check-update click while one is running", async () => {
    m.installed = [makeSkill()];
    let resolve!: (value: {
      data: { updates: never[]; failures: never[] };
    }) => void;
    m.checkUpdates.mockReturnValue(
      new Promise((r) => {
        resolve = r;
      }),
    );
    renderPanel();
    const button = screen.getByRole("button", { name: "skills.checkUpdates" });
    await userEvent.click(button);
    await userEvent.click(button);
    expect(m.checkUpdates).toHaveBeenCalledTimes(1);
    await act(async () => {
      resolve({ data: { updates: [], failures: [] } });
    });
  });

  it("closes the confirm dialog right away and shows progress while updating", async () => {
    m.installed = [
      makeSkill({ id: "a", name: "A" }),
      makeSkill({ id: "b", name: "B" }),
    ];
    m.updates = [
      { id: "a", name: "A", remoteHash: "x" },
      { id: "b", name: "B", remoteHash: "y" },
    ];
    const pending: Array<(value: InstalledSkill) => void> = [];
    m.updateSkill.mockImplementation(
      (id: string) =>
        new Promise<InstalledSkill>((resolve) => {
          pending.push(() => resolve(makeSkill({ id, name: id })));
        }),
    );
    renderPanel();

    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.updateAllCount" }),
    );
    await userEvent.click(
      screen.getByRole("button", {
        name: "skillsPage.confirm.updateAllButton",
      }),
    );
    // 第一个还没更新完，确认框已经关了，进度在按钮上
    await waitFor(() => expect(m.updateSkill).toHaveBeenCalledTimes(1));
    expect(
      screen.queryByRole("button", {
        name: "skillsPage.confirm.updateAllButton",
      }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "skillsPage.updatingProgress" }),
    ).toBeDisabled();

    await act(async () => pending[0]?.(makeSkill()));
    await waitFor(() => expect(m.updateSkill).toHaveBeenCalledTimes(2));
    await act(async () => pending[1]?.(makeSkill()));
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "skillsPage.updatingProgress" }),
      ).not.toBeInTheDocument(),
    );
    expect(m.toastSuccess).toHaveBeenCalledWith(
      "skills.updateAllSuccess",
      expect.anything(),
    );
  });

  it("asks to update everything right after a check finds updates", async () => {
    m.installed = [makeSkill({ id: "a", name: "A" })];
    const updates = [
      { id: "a", name: "A", remoteHash: "x" },
      { id: "gone", name: "Gone", remoteHash: "y" },
    ];
    m.checkUpdates.mockImplementationOnce(async () => {
      // 真实的 refetch 会把结果写进查询缓存
      m.updates = updates;
      return { data: { updates, failures: [] } };
    });
    renderPanel();

    await userEvent.click(
      screen.getByRole("button", { name: "skills.checkUpdates" }),
    );
    await userEvent.click(
      await screen.findByRole("button", {
        name: "skillsPage.confirm.updateAllButton",
      }),
    );
    await waitFor(() => expect(m.updateSkill).toHaveBeenCalledTimes(1));
    expect(m.updateSkill).toHaveBeenCalledWith("a");
  });

  describe("updating the selected Skills", () => {
    const updateSelected = async (pickIndexes: number[]) => {
      const picks = screen.getAllByRole("checkbox", {
        name: "skillsPage.selectAria",
      });
      for (const pickIndex of pickIndexes) {
        await userEvent.click(picks[pickIndex]);
      }
      const selectionBar = screen.getByText("skillsPage.bulk.selected")
        .parentElement as HTMLElement;
      await userEvent.click(
        within(selectionBar).getByRole("button", { name: "skills.update" }),
      );
    };

    beforeEach(() => {
      m.installed = [
        makeSkill({ id: "a", name: "A" }),
        makeSkill({ id: "b", name: "B" }),
      ];
    });

    it("checks Skills that have no known update, then updates the outdated ones", async () => {
      m.updates = [{ id: "a", name: "A", remoteHash: "x" }];
      m.checkSelectedUpdates.mockResolvedValueOnce({
        updates: [{ id: "b", name: "B", remoteHash: "y" }],
        failures: [],
      });
      renderPanel();

      await updateSelected([0, 1]);

      await waitFor(() => expect(m.updateSkill).toHaveBeenCalledTimes(2));
      expect(m.checkSelectedUpdates).toHaveBeenCalledWith(["b"]);
      expect(m.updateSkill.mock.calls).toEqual([["a"], ["b"]]);
      expect(m.toastInfo).not.toHaveBeenCalled();
    });

    it("updates without another check when every selected Skill has a known update", async () => {
      m.updates = [{ id: "a", name: "A", remoteHash: "x" }];
      renderPanel();

      await updateSelected([0]);

      await waitFor(() => expect(m.updateSkill).toHaveBeenCalledWith("a"));
      expect(m.checkSelectedUpdates).not.toHaveBeenCalled();
    });

    it("says there are no updates only after checking", async () => {
      renderPanel();

      await updateSelected([0]);

      await waitFor(() =>
        expect(m.toastInfo).toHaveBeenCalledWith(
          "skillsPage.toast.noUpdatesInSelection",
          expect.anything(),
        ),
      );
      expect(m.checkSelectedUpdates).toHaveBeenCalledWith(["a"]);
      expect(m.updateSkill).not.toHaveBeenCalled();
    });

    it("warns instead of saying there are no updates when the repository could not be read", async () => {
      m.checkSelectedUpdates.mockResolvedValueOnce({
        updates: [],
        failures: [
          {
            owner: "owner",
            name: "repo",
            branch: "main",
            error: "network down",
          },
        ],
      });
      renderPanel();

      await updateSelected([0]);

      await waitFor(() =>
        expect(m.toastWarning).toHaveBeenCalledWith(
          "skills.updatesIncomplete",
          expect.anything(),
        ),
      );
      expect(m.toastInfo).not.toHaveBeenCalled();
    });
  });

  it("does not call everything up to date when a repository could not be read", async () => {
    m.installed = [makeSkill()];
    const failure = {
      owner: "owner",
      name: "repo",
      branch: "main",
      error: "network down",
    };
    m.checkUpdates.mockResolvedValueOnce({
      data: { updates: [], failures: [failure] },
    });
    renderPanel();

    await userEvent.click(
      screen.getByRole("button", { name: "skills.checkUpdates" }),
    );

    await waitFor(() =>
      expect(m.toastWarning).toHaveBeenCalledWith(
        "skills.updatesIncomplete",
        expect.anything(),
      ),
    );
    expect(m.toastSuccess).not.toHaveBeenCalledWith(
      "skills.noUpdates",
      expect.anything(),
    );
  });

  it("shows which repositories the update check could not read", () => {
    m.installed = [makeSkill()];
    m.repoFailures = [
      { owner: "owner", name: "repo", branch: "main", error: "network down" },
    ];
    renderPanel();
    expect(screen.getByText("skillsPage.repoFail.title")).toBeInTheDocument();
    expect(
      screen.getByText("skillsPage.repoFail.updatesBody"),
    ).toBeInTheDocument();
  });

  it("says which ZIP Skills were skipped because the folder name is taken", async () => {
    m.installed = [makeSkill()];
    const dialog = vi
      .spyOn(skillsApi, "openZipFileDialog")
      .mockResolvedValue("/tmp/team.zip");
    m.installFromZip.mockResolvedValueOnce({
      installed: [],
      skipped: [
        {
          directory: "my-helper",
          existingId: "local:my-helper",
          existingName: "My Helper",
        },
      ],
    });
    renderPanel();

    await userEvent.click(
      screen.getByRole("button", { name: /skillsPage.add/ }),
    );
    await userEvent.click(
      await screen.findByRole("menuitem", { name: "skillsPage.addMenu.zip" }),
    );

    await waitFor(() =>
      expect(m.toastWarning).toHaveBeenCalledWith(
        "skills.installFromZip.allSkipped",
        expect.objectContaining({
          description: "skills.installFromZip.skippedBody",
        }),
      ),
    );
    expect(m.toastInfo).not.toHaveBeenCalledWith(
      "skills.installFromZip.noSkillsFound",
      expect.anything(),
    );
    dialog.mockRestore();
  });

  it("blocks actions but not navigation while checking updates", async () => {
    m.installed = [makeSkill()];
    m.checking = true;
    const onInteraction = vi.fn();
    const onNavigation = vi.fn();
    renderPanel({
      onInteractionBlockedChange: onInteraction,
      onNavigationBlockedChange: onNavigation,
    });
    await waitFor(() => {
      expect(onInteraction).toHaveBeenLastCalledWith(true);
      expect(onNavigation).toHaveBeenLastCalledWith(false);
    });
    // 外观上的禁用晚 300ms 出现（useDelayedFlag），拦截本身是立即的
    await waitFor(() =>
      expect(
        screen.getAllByRole("button", { name: /appMatrix.cell/ })[0],
      ).toBeDisabled(),
    );
  });

  it("imports with apps chosen from where each Skill was found", async () => {
    m.installed = [makeSkill()];
    m.visibleApps = ["claude", "codex", "grokbuild", "zcode", "pi"];

    m.importSkills.mockResolvedValueOnce([makeSkill({ id: "shared" })]);
    renderPanel();
    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.banner.reviewImport" }),
    );
    await waitFor(() =>
      expect(screen.getByText("skillsPage.import.title")).toBeInTheDocument(),
    );
    // Pi 按目录判断，导入时不提供勾选
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).queryByText("Pi")).not.toBeInTheDocument();
    // 手动加勾的应用也要带进去（ZCode 曾被漏写，勾了不生效）
    await userEvent.click(
      within(dialog).getByRole("checkbox", { name: "ZCode" }),
    );
    await userEvent.click(
      within(dialog).getByRole("button", { name: "skillsPage.import.submit" }),
    );
    await waitFor(() => expect(m.importSkills).toHaveBeenCalled());
    expect(m.importSkills.mock.calls[0][0]).toEqual([
      {
        directory: "shared-skill",
        apps: {
          claude: true,
          codex: false,
          gemini: false,
          grokbuild: true,
          opencode: false,
          openclaw: false,
          hermes: false,
          pi: false,
          mcode: false,
          kimi: false,
          codebuddy: false,
          dsh: false,
          workbuddy: false,
          agy: false,
          copilot: false,
          zcode: true,
          qoder: false,
        },
      },
    ]);
  });

  it("resyncs Skills to the apps straight from the more menu", async () => {
    m.installed = [makeSkill({ apps: { claude: true } })];
    m.resync.mockResolvedValue([{ app: "claude", ok: true, failedSkills: [] }]);
    renderPanel();
    await openMenu("skills.moreActions", "skills.storageSheet.resync");
    await waitFor(() => expect(m.resync).toHaveBeenCalledTimes(1));
    expect(m.toastSuccess).toHaveBeenCalledWith(
      "skills.storageSheet.resyncDone",
      { closeButton: true },
    );
    expect(screen.queryByTestId("storage-sheet")).not.toBeInTheDocument();
  });

  it("closes the backup dialog and reports an explicit refresh failure", async () => {
    m.refetchBackups.mockRejectedValueOnce(new Error("refresh failed"));
    renderPanel();
    await openMenu("skills.moreActions", "skillsPage.moreMenu.restore");
    await waitFor(() =>
      expect(m.toastError).toHaveBeenCalledWith("common.error", {
        description: "Error: refresh failed",
      }),
    );
    expect(
      screen.queryByText("skills.restoreFromBackup.title"),
    ).not.toBeInTheDocument();
  });

  it("does not report a completed backup deletion as failed when refresh rejects", async () => {
    const consoleErrorSpy = vi
      .spyOn(console, "error")
      .mockImplementation(() => undefined);
    m.backups = [
      {
        backupId: "backup-1",
        backupPath: "/backups/backup-1",
        createdAt: 1,
        skill: makeSkill({ name: "Backup Skill" }),
      },
    ];
    m.deleteBackup.mockResolvedValueOnce(true);
    m.refetchBackups
      .mockResolvedValueOnce({ data: m.backups })
      .mockRejectedValueOnce(new Error("refresh failed"));
    renderPanel();
    await openMenu("skills.moreActions", "skillsPage.moreMenu.restore");
    await userEvent.click(
      await screen.findByRole("button", {
        name: "skills.restoreFromBackup.delete",
      }),
    );
    const confirmDialog = screen
      .getByText("skills.restoreFromBackup.deleteConfirmTitle")
      .closest<HTMLElement>('[role="dialog"]');
    await userEvent.click(
      within(confirmDialog!).getByRole("button", {
        name: "skills.restoreFromBackup.delete",
      }),
    );
    await waitFor(() =>
      expect(m.toastSuccess).toHaveBeenCalledWith(
        "skills.restoreFromBackup.deleteSuccess",
        { closeButton: true },
      ),
    );
    expect(m.toastError).not.toHaveBeenCalled();
    consoleErrorSpy.mockRestore();
  });
  describe("Skills provided by Claude Code plugins", () => {
    it("lists them read-only, grouped by plugin, with no actions", async () => {
      m.installed = [makeSkill()];
      m.unmanaged = PLUGIN_SKILLS;
      renderPanel();

      const section = await screen.findByTestId("claude-plugin-skills");
      expect(
        within(section).getByRole("heading", {
          name: "skillsPage.pluginSkills.title",
        }),
      ).toBeInTheDocument();

      // 按插件分组、插件按 id 排序，组内 skill 按名字排序
      const groups = within(section).getAllByRole("listitem");
      expect(groups).toHaveLength(2);
      expect(groups[0]).toHaveTextContent(PLUGIN_A);
      expect(groups[1]).toHaveTextContent(PLUGIN_B);
      expect(within(groups[0]).getByText("code-review")).toBeInTheDocument();
      expect(within(groups[0]).getByText("tdd")).toBeInTheDocument();
      expect(within(groups[1]).getByText("review")).toBeInTheDocument();
      expect(within(groups[0]).getByText("2")).toBeInTheDocument();
      expect(within(groups[1]).getByText("1")).toBeInTheDocument();

      // 只读：没有勾选框，唯一的按钮是解释原因的「?」
      expect(within(section).queryAllByRole("checkbox")).toHaveLength(0);
      expect(
        within(section)
          .getAllByRole("button")
          .map((button) => button.getAttribute("aria-label")),
      ).toEqual(["skillsPage.pluginSkills.helpTitle"]);
    });

    it("keeps them out of every unmanaged count", async () => {
      m.installed = [makeSkill()];
      m.unmanaged = PLUGIN_SKILLS;
      renderPanel();
      await screen.findByTestId("claude-plugin-skills");

      // 顶部「N 个 Skill 不在 CC Switch 管理中」不出现
      expect(
        screen.queryByText("skillsPage.banner.unmanaged"),
      ).not.toBeInTheDocument();
      // 「添加」菜单里的导入项没有数量徽标
      await userEvent.click(
        screen.getByRole("button", { name: "skillsPage.add" }),
      );
      const importItem = await screen.findByRole("menuitem", {
        name: /skillsPage\.addMenu\.import/,
      });
      expect(within(importItem).queryByText(/^\d+$/)).not.toBeInTheDocument();
    });

    it("counts only the importable entries when both kinds are found", async () => {
      m.installed = [makeSkill()];
      m.unmanaged = [SHARED_SKILL, ...PLUGIN_SKILLS];
      renderPanel();

      expect(
        await screen.findByText("skillsPage.banner.unmanaged"),
      ).toBeInTheDocument();
      await userEvent.click(
        screen.getByRole("button", { name: "skillsPage.add" }),
      );
      const importItem = await screen.findByRole("menuitem", {
        name: /skillsPage\.addMenu\.import/,
      });
      expect(within(importItem).getByText("1")).toBeInTheDocument();
    });

    it("opens the import dialog with importable Skills only", async () => {
      m.installed = [makeSkill()];
      m.unmanaged = [SHARED_SKILL, ...PLUGIN_SKILLS];
      renderPanel();

      await userEvent.click(
        await screen.findByRole("button", {
          name: "skillsPage.banner.reviewImport",
        }),
      );
      const dialog = await screen.findByRole("dialog");
      expect(within(dialog).getByText("Shared Skill")).toBeInTheDocument();
      for (const skill of PLUGIN_SKILLS) {
        expect(within(dialog).queryByText(skill.name)).not.toBeInTheDocument();
      }

      await userEvent.click(
        within(dialog).getByRole("button", {
          name: "skillsPage.import.submit",
        }),
      );
      await waitFor(() => expect(m.importSkills).toHaveBeenCalled());
      expect(
        m.importSkills.mock.calls[0][0].map(
          (selection: { directory: string }) => selection.directory,
        ),
      ).toEqual(["shared-skill"]);
    });

    it("still lists them when nothing is installed, and reports nothing to import", async () => {
      // 只装了插件、没有任何托管 skill 的机器：页面走空状态，只读段仍要出现
      m.installed = [];
      m.unmanaged = PLUGIN_SKILLS;
      renderPanel();

      expect(screen.getByText("skillsPage.emptyTitle")).toBeInTheDocument();
      expect(
        await screen.findByTestId("claude-plugin-skills"),
      ).toBeInTheDocument();

      // 空状态的导入按钮不带数量，点了只提示「没有可导入的」，不打开对话框；
      // 提示不能说「都已由 CC Switch 管理」，这些归 Claude Code 管
      await userEvent.click(
        screen.getByRole("button", { name: "skillsPage.addMenu.import" }),
      );
      await waitFor(() =>
        expect(m.toastSuccess).toHaveBeenCalledWith(
          "skillsPage.pluginSkills.noImportable",
          expect.anything(),
        ),
      );
      expect(m.toastSuccess).not.toHaveBeenCalledWith(
        "skills.noUnmanagedFound",
        expect.anything(),
      );
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    });

    it.each([
      { label: "plugin-only", data: PLUGIN_SKILLS },
      { label: "importable", data: [SHARED_SKILL] },
    ])(
      "reports a scan error instead of using stale $label data",
      async ({ data }) => {
        m.installed = [];
        m.unmanaged = data;
        m.scanUnmanaged.mockResolvedValue({
          isError: true,
          error: new Error("Scan unavailable"),
          data: { skills: data, pluginScanIncomplete: false },
        });
        renderPanel();
        await userEvent.click(
          screen.getByRole("button", {
            name: data[0].readOnly
              ? "skillsPage.addMenu.import"
              : /skillsPage.importCount/,
          }),
        );
        await waitFor(() =>
          expect(m.toastError).toHaveBeenCalledWith(
            "common.error",
            expect.objectContaining({
              description: expect.stringContaining("Scan unavailable"),
            }),
          ),
        );
        expect(m.toastSuccess).not.toHaveBeenCalled();
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
        expect(m.importSkills).not.toHaveBeenCalled();
      },
    );

    it.each([[], PLUGIN_SKILLS].map((skills) => ({ skills })))(
      "warns on an incomplete plugin scan with $skills.length known skills",
      async ({ skills }) => {
        m.installed = [];
        m.unmanaged = skills;
        m.pluginScanIncomplete = true;
        renderPanel();
        expect(
          screen.getByText("skillsPage.pluginSkills.scanIncomplete"),
        ).toBeInTheDocument();
        if (skills.length)
          expect(screen.getByTestId("claude-plugin-skills")).toHaveTextContent(
            skills[0].name,
          );
        await userEvent.click(
          screen.getByRole("button", { name: "skillsPage.addMenu.import" }),
        );
        await waitFor(() =>
          expect(m.toastWarning).toHaveBeenCalledWith(
            "skillsPage.pluginSkills.scanIncomplete",
            expect.anything(),
          ),
        );
        expect(m.toastSuccess).not.toHaveBeenCalled();
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
      },
    );

    it("still imports ordinary skills when the plugin list is incomplete", async () => {
      m.installed = [makeSkill()];
      m.unmanaged = [SHARED_SKILL, ...PLUGIN_SKILLS];
      m.pluginScanIncomplete = true;
      renderPanel();
      await userEvent.click(
        await screen.findByRole("button", {
          name: "skillsPage.banner.reviewImport",
        }),
      );
      const dialog = await screen.findByRole("dialog");
      expect(within(dialog).getByText("Shared Skill")).toBeInTheDocument();
      expect(
        within(dialog).queryByText(PLUGIN_SKILLS[0].name),
      ).not.toBeInTheDocument();
      await userEvent.click(
        within(dialog).getByRole("button", {
          name: "skillsPage.import.submit",
        }),
      );
      await waitFor(() =>
        expect(m.importSkills).toHaveBeenCalledWith([
          expect.objectContaining({ directory: "shared-skill" }),
        ]),
      );
    });

    it("keeps the original message when the scan finds nothing at all", async () => {
      m.installed = [];
      m.unmanaged = [];
      renderPanel();

      expect(
        screen.queryByTestId("claude-plugin-skills"),
      ).not.toBeInTheDocument();
      await userEvent.click(
        screen.getByRole("button", { name: "skillsPage.addMenu.import" }),
      );
      await waitFor(() =>
        expect(m.toastSuccess).toHaveBeenCalledWith(
          "skills.noUnmanagedFound",
          expect.anything(),
        ),
      );
    });

    it("renders the section with the real English strings", async () => {
      // 测试环境的 i18n 默认没有资源、直接回显键名，键路径写错也照样通过；
      // 这里装上真实的 en 文案，确认组件用的键在语言文件里确实存在
      i18n.addResourceBundle(
        "zh",
        "translation",
        { skillsPage: { pluginSkills: en.skillsPage.pluginSkills } },
        true,
        true,
      );
      try {
        m.installed = [makeSkill()];
        m.unmanaged = PLUGIN_SKILLS;
        renderPanel();
        const section = await screen.findByTestId("claude-plugin-skills");
        expect(
          within(section).getByRole("heading", {
            name: en.skillsPage.pluginSkills.title,
          }),
        ).toBeInTheDocument();
        expect(
          within(section).getByText(en.skillsPage.pluginSkills.lead),
        ).toBeInTheDocument();
        expect(section).not.toHaveTextContent("skillsPage.pluginSkills");
      } finally {
        i18n.removeResourceBundle("zh", "translation");
      }
    });

    it("words the nothing-to-import message with the real plugin count", async () => {
      i18n.addResourceBundle(
        "zh",
        "translation",
        { skillsPage: { pluginSkills: en.skillsPage.pluginSkills } },
        true,
        true,
      );
      try {
        m.installed = [];
        m.unmanaged = PLUGIN_SKILLS;
        renderPanel();
        await screen.findByTestId("claude-plugin-skills");
        await userEvent.click(
          screen.getByRole("button", { name: "skillsPage.addMenu.import" }),
        );
        await waitFor(() => expect(m.toastSuccess).toHaveBeenCalled());
        const message = m.toastSuccess.mock.calls[0][0] as string;
        expect(message).toBe(
          en.skillsPage.pluginSkills.noImportable.replace(
            "{{count}}",
            String(PLUGIN_SKILLS.length),
          ),
        );
        expect(message).not.toContain("{{count}}");
        expect(message).not.toMatch(/managed by CC Switch/);
      } finally {
        i18n.removeResourceBundle("zh", "translation");
      }
    });
  });
});
