import { renderWithQueryClient as render } from "../utils/testQueryClient";
import { fireEvent, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi, beforeEach, afterEach } from "vitest";
import UnifiedSkillsPanel from "@/components/skills/UnifiedSkillsPanel";
import type { InstalledSkill } from "@/lib/api/skills";

const m = vi.hoisted(() => ({
  installed: [] as InstalledSkill[],
  emptyUpdates: { updates: [], failures: [] },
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
  useMissingSkills: () => ({ data: [] }),
  useRemoveMissingSkills: () => ({ mutateAsync: vi.fn(), isPending: false }),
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
    data: m.emptyUpdates,
    refetch: vi.fn(),
    isFetching: false,
    dataUpdatedAt: 0,
  }),
  useCheckSelectedSkillUpdates: () => ({ mutateAsync: vi.fn(), isPending: false }),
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
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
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
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(600);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(600);
  });

  afterEach(() => vi.restoreAllMocks());

  it("virtualizes 1,000 skills on one page and handles checkbox + cell clicks quickly", async () => {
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
  });

  it("returns to the first result after narrowing and clearing a deep search", () => {
    render(<UnifiedSkillsPanel />);
    const search = screen.getByRole("textbox", {
      name: "skills.installedSearchAriaLabel",
    });
    const matrix = screen.getByTestId("skills-matrix");
    matrix.scrollTop = 46_000;
    fireEvent.scroll(matrix);
    expect(screen.queryByText("Skill 0")).not.toBeInTheDocument();

    fireEvent.change(search, { target: { value: "Skill 872" } });
    expect(matrix.scrollTop).toBe(0);
    fireEvent.scroll(matrix);
    expect(screen.getByText("Skill 872")).toBeInTheDocument();

    fireEvent.change(search, { target: { value: "" } });
    expect(matrix.scrollTop).toBe(0);
    expect(screen.getByText("Skill 0")).toBeInTheDocument();
  });

  it("adds and removes single rows and ranges across the virtual window", () => {
    render(<UnifiedSkillsPanel />);
    const matrix = screen.getByTestId("skills-matrix");
    const checkbox = (index: number) =>
      matrix.querySelector<HTMLInputElement>(
        `input[id="sk-pick-owner/repo:skill-${index}"]`,
      )!;
    fireEvent.click(screen.getByText("Skill 1"));
    fireEvent.click(screen.getByText("Skill 3"), { ctrlKey: true });
    expect(checkbox(1)).toBeChecked();
    expect(checkbox(3)).toBeChecked();

    matrix.scrollTop = 5600;
    fireEvent.scroll(matrix);
    expect(checkbox(3)).toHaveFocus();
    expect(checkbox(1)).toBeNull();
    fireEvent.click(checkbox(100), { shiftKey: true });
    expect(checkbox(94)).toBeChecked();
    expect(checkbox(100)).toBeChecked();
    expect(checkbox(101)).not.toBeChecked();

    fireEvent.click(checkbox(100));
    fireEvent.click(checkbox(94), { shiftKey: true });
    expect(checkbox(99)).not.toBeChecked();
    expect(checkbox(93)).toBeChecked();
    fireEvent.click(screen.getByText("Skill 94"), { metaKey: true });
    expect(checkbox(94)).toBeChecked();
    expect(m.toggle).not.toHaveBeenCalled();
  });

  it("moves checkbox focus to unmounted rows and extends or contracts with Shift", async () => {
    render(<UnifiedSkillsPanel />);
    const user = userEvent.setup();
    const matrix = screen.getByTestId("skills-matrix");
    const checkbox = (index: number) =>
      matrix.querySelector<HTMLInputElement>(
        `input[id="sk-pick-owner/repo:skill-${index}"]`,
      )!;
    await user.click(checkbox(0));
    expect(checkbox(999)).toBeNull();
    await user.keyboard("{Shift>}{End}{/Shift}");
    expect(checkbox(999)).toHaveFocus();
    expect(checkbox(999)).toBeChecked();
    expect(checkbox(8)).toBeChecked();

    await user.keyboard("{Shift>}{ArrowUp}{/Shift}");
    expect(checkbox(998)).toHaveFocus();
    await user.keyboard("{End}");
    expect(checkbox(999)).toHaveFocus();
    expect(checkbox(999)).not.toBeChecked();
    await user.keyboard("{Control>}a{/Control}");
    expect(checkbox(999)).toBeChecked();
    await user.keyboard("{Escape}");
    expect(checkbox(999)).toHaveFocus();
    expect(checkbox(999)).not.toBeChecked();
  });
});
