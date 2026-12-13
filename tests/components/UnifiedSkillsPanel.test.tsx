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
} from "@/lib/api/skills";
import { waitForOverlayTransition } from "../utils/overlayTransition";

const m = vi.hoisted(() => ({
  discoverableMounted: vi.fn(),
  reposMounted: vi.fn(),
  scanUnmanaged: vi.fn(),
  toggle: vi.fn(),
  bulkToggle: vi.fn(),
  uninstall: vi.fn(),
  importSkills: vi.fn(),
  installFromZip: vi.fn(),
  deleteBackup: vi.fn(),
  restoreBackup: vi.fn(),
  checkUpdates: vi.fn(),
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
  useScanUnmanagedSkills: () => ({
    data: [
      {
        directory: "shared-skill",
        name: "Shared Skill",
        foundIn: ["grokbuild", "claude"],
        path: "/tmp/shared-skill",
      },
    ],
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
    m.backups = [];
    m.updates = [];
    m.repoFailures = [];
    m.checking = false;
    m.visibleApps = ["claude", "codex", "pi"];
    m.scanUnmanaged.mockReset().mockResolvedValue({
      data: [
        {
          directory: "shared-skill",
          name: "Shared Skill",
          foundIn: ["grokbuild", "claude"],
          path: "/tmp/shared-skill",
        },
      ],
    });
    m.toggle.mockReset().mockResolvedValue(true);
    m.bulkToggle
      .mockReset()
      .mockImplementation(async ({ ids }) => ({ succeeded: ids, failed: [] }));
    m.uninstall.mockReset().mockResolvedValue({});
    m.importSkills.mockReset().mockResolvedValue([]);
    m.deleteBackup.mockReset();
    m.restoreBackup.mockReset();
    m.refetchBackups.mockReset().mockResolvedValue({ data: [] });
    m.checkUpdates
      .mockReset()
      .mockResolvedValue({ data: { updates: [], failures: [] } });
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

  describe("app view", () => {
    const enterCodex = async () => {
      m.installed = [
        makeSkill({
          id: "one",
          name: "Translate",
          apps: { codex: true, claude: true },
        }),
        makeSkill({ id: "two", name: "Illustrate", apps: { claude: true } }),
        makeSkill({ id: "three", name: "Compress" }),
      ];
      renderPanel();
      await userEvent.click(
        screen.getAllByRole("button", {
          name: "skillsPage.appView.inspect",
        })[1],
      );
    };
    const button = (name: string | RegExp) =>
      screen.getByRole("button", { name });
    const picker = () =>
      within(
        screen.getByRole("navigation", { name: "skillsPage.appView.byApp" }),
      );
    const selection = () =>
      screen.getAllByRole("checkbox", { name: "skillsPage.selectAria" });

    it("inspects an app without writing and remembers it when returning from the matrix", async () => {
      await enterCodex();
      expect(screen.getByRole("switch")).toBeChecked();
      expect(screen.getByText("Translate")).toBeInTheDocument();
      expect(screen.queryByText("Illustrate")).toBeNull();
      expect(button(/skillsPage.appView.disabled/)).toHaveTextContent("2");
      await userEvent.click(button("skillsPage.appView.overview"));
      expect(columns()).toHaveLength(3);
      await userEvent.click(button("skillsPage.appView.byApp"));
      expect(picker().getByRole("button", { name: /Codex/ })).toHaveAttribute(
        "aria-pressed",
        "true",
      );
      expect(m.toggle).not.toHaveBeenCalled();
      expect(m.bulkToggle).not.toHaveBeenCalled();
    });

    it("finds disabled matches without clearing the search and only enables the chosen app", async () => {
      await enterCodex();
      await userEvent.type(screen.getByRole("textbox"), "Illustrate");
      await userEvent.click(button(/skillsPage.appView.disabled · 1/));
      expect(screen.getByRole("switch")).not.toBeChecked();
      await userEvent.click(screen.getByRole("switch"));
      expect(m.toggle).toHaveBeenCalledTimes(1);
      expect(m.toggle).toHaveBeenCalledWith({
        id: "two",
        app: "codex",
        enabled: true,
      });
    });

    it("drops selection when changing apps and limits bulk changes to the filtered rows", async () => {
      await enterCodex();
      await userEvent.click(selection()[0]);
      await userEvent.click(picker().getByRole("button", { name: /Claude/ }));
      expect(selection()).toHaveLength(2);
      expect(selection()[0]).not.toBeChecked();
      await userEvent.click(
        screen.getByRole("checkbox", { name: "skillsPage.selectAllAria" }),
      );
      await userEvent.type(screen.getByRole("textbox"), "Translate");
      await userEvent.click(button("skillsPage.bulk.disable"));
      expect(m.bulkToggle).toHaveBeenCalledTimes(1);
      expect(m.bulkToggle).toHaveBeenCalledWith({
        ids: ["one"],
        app: "claude",
        enabled: false,
      });
    });

    it("starts grouped app results collapsed and only toggles the matching members", async () => {
      m.installed = [
        makeSkill({ id: "a", name: "A", apps: { codex: true } }),
        makeSkill({ id: "b", name: "B" }),
        makeSkill({
          id: "c",
          name: "C",
          repoName: "other",
          apps: { codex: true },
        }),
      ];
      renderPanel();
      await userEvent.click(
        screen.getAllByRole("button", {
          name: "skillsPage.appView.inspect",
        })[1],
      );
      await userEvent.click(button("skillsPage.groups.toggle"));
      expect(screen.queryByRole("switch")).toBeNull();
      await userEvent.click(button(/^owner\/repo · Codex/));
      expect(m.bulkToggle).toHaveBeenCalledWith({
        ids: ["a"],
        app: "codex",
        enabled: false,
      });
    });

    it("keeps a failed disable scoped to the app and retries the intended action", async () => {
      await enterCodex();
      m.toggle.mockRejectedValueOnce(new Error("permission denied"));
      await userEvent.click(screen.getByRole("switch"));
      expect(
        await screen.findByText(/skillsPage.appView.disableFailed/),
      ).toBeInTheDocument();
      await userEvent.click(picker().getByRole("button", { name: /Claude/ }));
      expect(screen.queryByText(/skillsPage.appView.disableFailed/)).toBeNull();
      await userEvent.click(picker().getByRole("button", { name: /Codex/ }));
      await userEvent.click(button("appMatrix.cell.fail"));
      expect(m.toggle).toHaveBeenLastCalledWith({
        id: "one",
        app: "codex",
        enabled: false,
      });
      expect(await screen.findByRole("switch")).toBeInTheDocument();
    });
  });

  describe("source groups", () => {
    beforeEach(() => {
      m.installed = [
        makeSkill({ id: "a", name: "Translate", apps: { codex: true } }),
        makeSkill({ id: "b", name: "Illustrate" }),
        makeSkill({ id: "c", name: "Private", repoHost: "git.example.org" }),
        makeSkill({
          id: "d",
          name: "Calendar",
          repoOwner: undefined,
          repoName: undefined,
          sourceId: "open.feishu.cn",
        }),
        makeSkill({
          id: "e",
          name: "Local",
          repoOwner: undefined,
          repoName: undefined,
        }),
      ];
    });

    it("opens only matching rows, scopes group actions and restores disclosures after search", async () => {
      renderPanel();
      const search = screen.getByRole("textbox");
      const repo = () =>
        screen.getByRole("button", { name: /^owner\/repo \d/ });
      expect(repo()).toHaveAttribute("aria-expanded", "false");
      expect(screen.queryByText("Translate")).toBeNull();
      await userEvent.click(screen.getByTitle("git.example.org/owner/repo"));
      await userEvent.type(search, "translate");
      expect(screen.getByText("1 / 2")).toBeInTheDocument();
      expect(screen.getByText("Translate")).toBeInTheDocument();
      expect(screen.queryByText("Illustrate")).toBeNull();
      expect(screen.queryByText("Private")).toBeNull();
      await userEvent.click(
        screen.getByRole("button", { name: /^owner\/repo · Codex/ }),
      );
      expect(m.bulkToggle).toHaveBeenCalledWith({
        ids: ["a"],
        app: "codex",
        enabled: false,
      });
      await userEvent.clear(search);
      expect(repo()).toHaveAttribute("aria-expanded", "false");
      expect(screen.getByText("Private")).toBeInTheDocument();
      await userEvent.type(search, "OPEN.FEISHU.CN");
      expect(screen.getByText("Calendar")).toBeInTheDocument();
      expect(screen.queryByText("Local")).toBeNull();
      await userEvent.click(
        screen.getByRole("button", { name: /^open\.feishu\.cn \d/ }),
      );
      expect(screen.queryByText("Calendar")).toBeNull();
    });

    it("separates hosts, offers both mixed-state actions and undoes only changed members", async () => {
      renderPanel();
      const mixed = screen.getByRole("button", {
        name: /^owner\/repo · Codex/,
      });
      expect(mixed).toHaveAttribute("aria-pressed", "mixed");
      await userEvent.click(mixed);
      expect(
        screen.getByRole("menuitem", { name: "appMatrix.pop.disableAll" }),
      ).toBeInTheDocument();
      await userEvent.click(
        screen.getByRole("menuitem", { name: "appMatrix.pop.enableRest" }),
      );
      expect(m.bulkToggle).toHaveBeenCalledWith({
        ids: ["b"],
        app: "codex",
        enabled: true,
      });
      await waitFor(() => expect(m.toastSuccess).toHaveBeenCalled());
      await act(async () => {
        m.toastSuccess.mock.calls[0][1].action.onClick();
      });
      expect(m.bulkToggle).toHaveBeenLastCalledWith({
        ids: ["b"],
        app: "codex",
        enabled: false,
      });
    });

    it("reveals a failed member for retry and keeps local Skills out of source switches", async () => {
      m.bulkToggle.mockResolvedValueOnce({
        succeeded: ["a"],
        failed: [{ item: "b", error: "permission denied" }],
      });
      renderPanel();
      expect(
        screen.queryByRole("button", { name: /^skillsPage.groups.local ·/ }),
      ).toBeNull();
      await userEvent.click(
        screen.getByRole("button", { name: /^owner\/repo · Claude/ }),
      );
      await userEvent.click(
        await screen.findByRole("button", { name: "appMatrix.cell.fail" }),
      );
      expect(m.toggle).toHaveBeenCalledWith({
        id: "b",
        app: "claude",
        enabled: true,
      });
      expect(screen.queryByText("Private")).toBeNull();
    });

    it("isolates a source and can collapse the restored groups together", async () => {
      renderPanel();
      const repo = () =>
        screen.getByRole("button", { name: /^owner\/repo \d/ });
      await userEvent.click(repo());
      await userEvent.click(
        within(repo().closest("li")!).getByRole("button", {
          name: "skillsPage.groups.only",
        }),
      );
      expect(screen.getByText("Translate")).toBeInTheDocument();
      expect(screen.queryByTitle("open.feishu.cn")).toBeNull();
      await userEvent.click(
        within(repo().closest("li")!).getByRole("button", {
          name: "skillsPage.clearFilters",
        }),
      );
      expect(
        screen.getByRole("button", { name: /^open\.feishu\.cn \d/ }),
      ).toBeInTheDocument();
      await userEvent.click(
        screen.getByRole("button", { name: "skillsPage.groups.collapse" }),
      );
      expect(repo()).toHaveAttribute("aria-expanded", "false");
      expect(screen.queryByText("Translate")).toBeNull();
    });

    it("preserves group selections in the flat list without writing any app settings", async () => {
      renderPanel();
      await userEvent.click(
        within(
          screen
            .getByRole("button", { name: /^owner\/repo \d/ })
            .closest("li")!,
        ).getByRole("checkbox"),
      );
      const toggle = screen.getByRole("button", {
        name: "skillsPage.groups.toggle",
      });
      await userEvent.click(toggle);
      const boxes = screen.getAllByRole("checkbox", {
        name: "skillsPage.selectAria",
      });
      expect(boxes.map((box) => (box as HTMLInputElement).checked)).toEqual([
        true,
        true,
        false,
        false,
        false,
      ]);
      expect(m.bulkToggle).not.toHaveBeenCalled();
      expect(m.toggle).not.toHaveBeenCalled();
    });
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
});
