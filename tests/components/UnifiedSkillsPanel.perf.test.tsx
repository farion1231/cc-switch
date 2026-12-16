import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi, beforeEach } from "vitest";
import UnifiedSkillsPanel from "@/components/skills/UnifiedSkillsPanel";
import type { InstalledSkill } from "@/lib/api/skills";

const m = vi.hoisted(() => ({
  installed: [] as InstalledSkill[],
  toggle: vi.fn(),
  bulkToggle: vi.fn(),
  visibleApps: [
    "claude",
    "codex",
    "gemini",
    "opencode",
    "openclaw",
    "hermes",
    "pi",
    "omp",
    "agy",
    "kimi",
    "copilot",
    "qoder",
  ] as string[],
}));

vi.mock("sonner", () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
    warning: vi.fn(),
    info: vi.fn(),
  },
}));

vi.mock("@/components/mcp/useVisibleAppIds", () => ({
  useVisibleAppIds: (ids: string[]) =>
    ids.filter((id) => m.visibleApps.includes(id)),
}));

vi.mock("@/components/skills/SkillsStorageSheet", () => ({
  SkillsStorageSheet: () => null,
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
    data: [],
    refetch: vi.fn(),
    isFetching: false,
  }),
  useDeleteSkillBackup: () => ({ mutateAsync: vi.fn(), isPending: false }),
  useToggleSkillApp: () => ({ mutateAsync: m.toggle, isPending: false }),
  useBulkToggleSkillApp: () => ({
    mutateAsync: m.bulkToggle,
    isPending: false,
  }),
  useRestoreSkillBackup: () => ({ mutateAsync: vi.fn(), isPending: false }),
  useUninstallSkill: () => ({ mutateAsync: vi.fn(), isPending: false }),
  useScanUnmanagedSkills: () => ({ data: [], refetch: vi.fn() }),
  useImportSkillsFromApps: () => ({ mutateAsync: vi.fn(), isPending: false }),
  useInstallSkillsFromZip: () => ({ mutateAsync: vi.fn(), isPending: false }),
  useCheckSkillUpdates: () => ({
    data: { updates: [], failures: [] },
    refetch: vi.fn(),
    isFetching: false,
    dataUpdatedAt: 0,
  }),
  useUpdateSkill: () => ({ mutateAsync: vi.fn(), isPending: false }),
  useResyncSkillsToApps: () => ({ mutateAsync: vi.fn(), isPending: false }),
  useIsResyncingSkills: () => false,
  useDiscoverableSkills: () => ({ data: [], refetch: vi.fn() }),
  useIsFetchingDiscoverableSkills: () => false,
  useRefreshDiscoverableSkills: () => vi.fn(),
  useRefreshSkillRepos: () => vi.fn(),
  useDiscoverableSkillsFailures: () => ({ data: [] }),
  useSkillRepos: () => ({ data: [], refetch: vi.fn() }),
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

function makeSkills(count: number): InstalledSkill[] {
  return Array.from({ length: count }, (_, index) => ({
    id: `owner/repo:skill-${index}`,
    name: `Skill ${index}`,
    description: `Description for skill ${index}`,
    directory: `skill-${index}`,
    repoOwner: "owner",
    repoName: "repo",
    repoBranch: "main",
    apps: {
      claude: index % 2 === 0,
      codex: index % 3 === 0,
      gemini: false,
      grokbuild: false,
      opencode: false,
      openclaw: false,
      hermes: false,
      pi: false,
    },
    installedAt: index,
    updatedAt: index,
  }));
}

describe("UnifiedSkillsPanel virtualization & large-list performance", () => {
  beforeEach(() => {
    m.installed = makeSkills(1000);
    m.toggle.mockReset().mockResolvedValue(true);
    m.bulkToggle
      .mockReset()
      .mockImplementation(async ({ ids }) => ({ succeeded: ids, failed: [] }));
  });

  it("virtualizes 1,000 skills on one page and handles checkbox + cell clicks quickly", async () => {
    const rectSpy = vi
      .spyOn(HTMLElement.prototype, "getBoundingClientRect")
      .mockReturnValue({
        width: 1000,
        height: 600,
        top: 0,
        left: 0,
        bottom: 600,
        right: 1000,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      });
    const offsetHeightSpy = vi
      .spyOn(HTMLElement.prototype, "offsetHeight", "get")
      .mockReturnValue(600);
    const clientHeightSpy = vi
      .spyOn(HTMLElement.prototype, "clientHeight", "get")
      .mockReturnValue(600);

    try {
      const startRender = performance.now();
      render(<UnifiedSkillsPanel />);
      const renderMs = performance.now() - startRender;

      const list = screen.getByRole("list", { name: "skillsPage.listLabel" });
      const mountedRows = list.querySelectorAll("li");

      // All 1,000 skills are represented in aria-setsize, while only the visible
      // viewport + overscan window is mounted in the DOM.
      expect(mountedRows.length).toBeGreaterThan(0);
      expect(mountedRows.length).toBeLessThan(40);
      expect(mountedRows[0]).toHaveAttribute("aria-setsize", "1000");
      // Initial render of 1,000 skills with 12 app columns should stay fast even in jsdom.
      expect(renderMs).toBeLessThan(1500);

      // Clicking a selection checkbox updates immediately without mounting the full list.
      const firstCheckbox = mountedRows[0].querySelector(
        'input[type="checkbox"]',
      ) as HTMLInputElement;
      const startClick = performance.now();
      await userEvent.click(firstCheckbox);
      const clickMs = performance.now() - startClick;

      expect(firstCheckbox).toBeChecked();
      expect(clickMs).toBeLessThan(500);
      expect(list.querySelectorAll("li").length).toBeLessThan(40);

      // Clicking a matrix cell triggers toggle immediately.
      const firstCell = mountedRows[0].querySelector(
        "button[data-state]",
      ) as HTMLButtonElement;
      await userEvent.click(firstCell);
      expect(m.toggle).toHaveBeenCalledTimes(1);
    } finally {
      rectSpy.mockRestore();
      offsetHeightSpy.mockRestore();
      clientHeightSpy.mockRestore();
    }
  });
});
