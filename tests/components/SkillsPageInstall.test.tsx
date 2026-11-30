import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { toast } from "sonner";
import { describe, expect, it, vi, beforeEach } from "vitest";

import { SkillsPage } from "@/components/skills/SkillsPage";
import type {
  DiscoverableSkill,
  InstalledSkill,
  SkillRepo,
  SkillRepoFailure,
  SkillsShDiscoverableSkill,
  SkillsShSearchResult,
} from "@/lib/api/skills";
import type { AppId } from "@/lib/api/types";
import { settingsApi } from "@/lib/api";

const m = vi.hoisted(() => ({
  install: vi.fn(),
  addRepo: vi.fn(),
  refetchDiscoverable: vi.fn(),
  discoverable: [] as DiscoverableSkill[],
  failures: [] as SkillRepoFailure[],
  installed: [] as InstalledSkill[],
  repos: [] as SkillRepo[],
  searchCalls: [] as Array<{ query: string; limit: number }>,
}));

// 同一个 query 返回同一个对象，保持引用稳定
const searchCache = new Map<
  string,
  {
    data: SkillsShSearchResult | undefined;
    isLoading: boolean;
    isFetching: boolean;
    isPlaceholderData?: boolean;
    isError?: boolean;
    isPaused?: boolean;
    refetch?: () => Promise<{ isError: boolean }>;
  }
>();

const setSearchResult = (
  query: string,
  result: SkillsShSearchResult | undefined,
  state: Partial<{
    isLoading: boolean;
    isFetching: boolean;
    isPlaceholderData: boolean;
    isError: boolean;
    isPaused: boolean;
    refetch: () => Promise<{ isError: boolean }>;
  }> = {},
) => {
  searchCache.set(query, {
    data: result,
    isLoading: false,
    isFetching: false,
    ...state,
  });
};

// jsdom 没有布局，虚拟列表量不出可视高度：全部渲染
vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count }: { count: number }) => ({
    getTotalSize: () => count * 56,
    getVirtualItems: () =>
      Array.from({ length: count }, (_, index) => ({
        index,
        key: index,
        start: index * 56,
      })),
  }),
}));

vi.mock("sonner", () => ({
  toast: { success: vi.fn(), error: vi.fn(), info: vi.fn(), warning: vi.fn() },
}));

vi.mock("@/hooks/useSkills", () => ({
  useDiscoverableSkills: () => ({
    data: m.discoverable,
    isLoading: false,
    isFetching: false,
    isError: false,
  }),
  useRefreshDiscoverableSkills: () => m.refetchDiscoverable,
  useDiscoverableSkillsFailures: () => ({ data: m.failures }),
  useInstalledSkills: () => ({ data: m.installed, isLoading: false }),
  useInstallSkill: () => ({ mutateAsync: m.install }),
  useSkillRepos: () => ({ data: m.repos, isLoading: false, refetch: vi.fn() }),
  useAddSkillRepo: () => ({ mutateAsync: m.addRepo }),
  useRemoveSkillRepo: () => ({ mutateAsync: vi.fn() }),
  useSearchSkillsSh: (query: string, limit: number) => {
    m.searchCalls.push({ query, limit });
    return (
      searchCache.get(query) ?? {
        data: undefined,
        isLoading: false,
        isFetching: false,
      }
    );
  },
}));

const makeSkillsSh = (
  overrides: Partial<SkillsShDiscoverableSkill> = {},
): SkillsShDiscoverableSkill => ({
  key: "agent-browser:owner-a:repo-a",
  name: "Agent Browser",
  directory: "agent-browser",
  repoOwner: "owner-a",
  repoName: "repo-a",
  repoBranch: "main",
  installs: 12300,
  readmeUrl: "https://example.com/a",
  ...overrides,
});

const makeDiscoverable = (
  overrides: Partial<DiscoverableSkill> = {},
): DiscoverableSkill => ({
  key: "repo-skill:owner-a:repo-a",
  name: "repo-skill",
  description: "Skill from a configured repository",
  directory: "repo-skill",
  repoOwner: "owner-a",
  repoName: "repo-a",
  repoBranch: "main",
  ...overrides,
});

const makeRepo = (overrides: Partial<SkillRepo> = {}): SkillRepo => ({
  owner: "owner-a",
  name: "repo-a",
  branch: "main",
  enabled: true,
  ...overrides,
});

function renderPage(
  overrides: Partial<React.ComponentProps<typeof SkillsPage>> = {},
) {
  const installTo = vi.fn(
    async (install: (first: AppId) => Promise<Array<{ id: string }>>) => ({
      installed: await install("codex"),
      failures: [],
    }),
  );
  const onShowInstalled = vi.fn();
  render(
    <SkillsPage
      source={m.repos.length > 0 ? "repos" : "skillssh"}
      visibleAppIds={["claude", "codex", "pi"]}
      installTargets={["codex", "claude"]}
      onInstallTargetsChange={vi.fn()}
      installTo={installTo as never}
      onShowInstalled={onShowInstalled}
      onOpenRepoManager={vi.fn()}
      onEnableFailures={vi.fn()}
      {...overrides}
    />,
  );
  return { installTo, onShowInstalled };
}

describe("SkillsPage (Discover)", () => {
  beforeEach(() => {
    m.install.mockReset().mockImplementation(async ({ skill }) => ({
      id: skill.key,
    }));
    m.addRepo.mockReset().mockResolvedValue(true);
    m.refetchDiscoverable.mockReset();
    m.discoverable = [];
    m.failures = [];
    m.installed = [];
    m.repos = [];
    m.searchCalls = [];
    searchCache.clear();
  });

  it("installs the chosen skills.sh result into the first install-to app", async () => {
    setSearchResult("agent", {
      skills: [
        makeSkillsSh({ key: "a", name: "Agent Browser A" }),
        makeSkillsSh({
          key: "b",
          name: "Agent Browser B",
          repoOwner: "owner-b",
          repoName: "repo-b",
        }),
      ],
      query: "agent",
    });
    const { installTo } = renderPage();
    // 没配置仓库时直接是 skills.sh
    const input = screen.getByRole("textbox", {
      name: "skillsPage.discover.skillsShAria",
    });
    await userEvent.type(input, "agent{Enter}");
    await screen.findByText("Agent Browser B");

    const rows = screen.getAllByRole("listitem");
    await userEvent.click(
      within(rows[1]).getByRole("button", {
        name: "skillsPage.discover.installAria",
      }),
    );
    await waitFor(() => expect(m.install).toHaveBeenCalledTimes(1));
    expect(installTo).toHaveBeenCalledTimes(1);
    const args = m.install.mock.calls[0][0];
    expect(args.currentApp).toBe("codex");
    expect(args.skill.repoOwner).toBe("owner-b");
    expect(args.skill.name).toBe("Agent Browser B");
  });

  it("keeps skills.sh results when the same query is submitted again", async () => {
    setSearchResult("figma", {
      skills: [makeSkillsSh({ key: "f", name: "figma-use" })],
      query: "figma",
    });
    renderPage();
    const input = screen.getByRole("textbox", {
      name: "skillsPage.discover.skillsShAria",
    });
    await userEvent.type(input, "figma{Enter}");
    await screen.findByText("figma-use");
    await userEvent.type(input, "{Enter}");
    expect(screen.getByText("figma-use")).toBeInTheDocument();
  });

  it("recognizes a skills.sh installation whose source is the repository root", async () => {
    const result = makeSkillsSh();
    setSearchResult("agent", {
      skills: [result],
      totalCount: 1,
      query: "agent",
    });
    m.installed = [
      {
        id: result.key,
        name: result.name,
        directory: result.directory,
        repoOwner: result.repoOwner,
        repoName: result.repoName,
        repoBranch: "main",
        readmeUrl: "https://github.com/owner-a/repo-a/blob/main/SKILL.md",
        apps: {
          claude: true,
          codex: false,
          gemini: false,
          opencode: false,
          openclaw: false,
          hermes: false,
          pi: false,
        },
        installedAt: 1,
        updatedAt: 0,
      },
    ];
    const { onShowInstalled } = renderPage();
    await userEvent.type(
      screen.getByRole("textbox", { name: "skillsPage.discover.skillsShAria" }),
      "agent{Enter}",
    );
    await userEvent.click(
      await screen.findByRole("button", {
        name: "skillsPage.discover.installedAria",
      }),
    );
    expect(onShowInstalled).toHaveBeenCalledWith(result.key);
  });

  it("recognizes a skills.sh alias when its resolved source folder has a different name", async () => {
    const weread = makeSkillsSh({
      key: "tencent/WeChatReading/weread-skills",
      name: "weread-skills",
      directory: "weread-skills",
      repoOwner: "tencent",
      repoName: "WeChatReading",
    });
    setSearchResult("weread", {
      skills: [
        weread,
        makeSkillsSh({
          ...weread,
          key: "tencent/WeChatReading/skills",
          name: "another skill from the same repository",
          directory: "skills",
        }),
      ],
      totalCount: 2,
      query: "weread",
    });
    const installedId = `alias:skills.sh:${weread.key}`;
    m.installed = [
      {
        id: installedId,
        name: "my-weread",
        directory: "my-weread",
        repoOwner: weread.repoOwner,
        repoName: weread.repoName,
        repoBranch: "main",
        readmeUrl:
          "https://github.com/tencent/WeChatReading/blob/main/skills/SKILL.md",
        apps: {
          claude: true,
          codex: false,
          gemini: false,
          opencode: false,
          openclaw: false,
          hermes: false,
          pi: false,
        },
        installedAt: 1,
        updatedAt: 0,
      },
    ];
    const { onShowInstalled } = renderPage();
    await userEvent.type(
      screen.getByRole("textbox", { name: "skillsPage.discover.skillsShAria" }),
      "weread{Enter}",
    );
    const [registered, other] = await screen.findAllByRole("listitem");
    await userEvent.click(
      within(registered).getByRole("button", {
        name: "skillsPage.discover.installedAria",
      }),
    );
    expect(onShowInstalled).toHaveBeenCalledWith(installedId);
    expect(
      within(other).getByRole("button", {
        name: "skillsPage.discover.installAria",
      }),
    ).toBeInTheDocument();
  });

  it("recognizes a configured-repository alias in skills.sh by its resolved manifest", async () => {
    const repo = makeRepo({ owner: "tencent", name: "WeChatReading" });
    const row = makeDiscoverable({
      key: "tencent/WeChatReading:skills",
      repoOwner: repo.owner,
      repoName: repo.name,
      directory: "skills",
      name: "weread-skills",
      readmeUrl:
        "https://github.com/tencent/WeChatReading/blob/main/skills/SKILL.md",
    });
    const other = makeDiscoverable({
      ...row,
      key: "tencent/WeChatReading:tools/unrelated",
      name: "unrelated",
      directory: "tools/unrelated",
      readmeUrl:
        "https://github.com/tencent/WeChatReading/blob/main/tools/unrelated/SKILL.md",
    });
    m.repos = [repo];
    m.discoverable = [row, other];
    m.installed = [
      {
        id: "alias:github.com/tencent/WeChatReading:skills/SKILL.md",
        name: "my-weread",
        directory: "my-weread",
        repoHost: "github.com",
        repoOwner: repo.owner,
        repoName: repo.name,
        repoBranch: "main",
        readmeUrl: row.readmeUrl,
        apps: {
          claude: true,
          codex: false,
          gemini: false,
          opencode: false,
          openclaw: false,
          hermes: false,
          pi: false,
        },
        installedAt: 1,
        updatedAt: 0,
      },
    ];
    setSearchResult("weread", {
      skills: [row, other].map((skill) =>
        makeSkillsSh({
          key: `${repo.owner}/${repo.name}/${skill.name}`,
          name: skill.name,
          directory: skill.name,
          repoOwner: repo.owner,
          repoName: repo.name,
        }),
      ),
      totalCount: 2,
      query: "weread",
    });
    const { onShowInstalled } = renderPage();
    await userEvent.click(screen.getByRole("button", { name: "skills.sh" }));
    await userEvent.type(
      screen.getByRole("textbox", { name: "skillsPage.discover.skillsShAria" }),
      "weread{Enter}",
    );
    const [registered, unrelated] = await screen.findAllByRole("listitem");
    await userEvent.click(
      within(registered).getByRole("button", {
        name: "skillsPage.discover.installedAria",
      }),
    );
    expect(onShowInstalled).toHaveBeenCalledWith(m.installed[0].id);
    expect(
      within(unrelated).getByRole("button", {
        name: "skillsPage.discover.installAria",
      }),
    ).toBeInTheDocument();
    expect(m.install).not.toHaveBeenCalled();
  });

  it("refetches skills.sh search when retrying after a failure", async () => {
    const refetch = vi.fn().mockResolvedValue({ isError: false });
    setSearchResult("boom", undefined, { isError: true, refetch });
    renderPage();
    await userEvent.type(
      screen.getByRole("textbox", { name: "skillsPage.discover.skillsShAria" }),
      "boom{Enter}",
    );
    expect(screen.getByText("skills.skillssh.error")).toBeInTheDocument();
    // 同查询再按回车也重试
    await userEvent.type(
      screen.getByRole("textbox", { name: "skillsPage.discover.skillsShAria" }),
      "{Enter}",
    );
    expect(refetch).toHaveBeenCalledTimes(1);
    await userEvent.click(screen.getByRole("button", { name: "common.retry" }));
    expect(refetch).toHaveBeenCalledTimes(2);
  });

  it("does not toast again when retrying a failed search that shows the inline error", async () => {
    const refetch = vi.fn().mockResolvedValue({ isError: true });
    setSearchResult("boom", undefined, { isError: true, refetch });
    renderPage();
    await userEvent.type(
      screen.getByRole("textbox", { name: "skillsPage.discover.skillsShAria" }),
      "boom{Enter}",
    );
    await userEvent.type(
      screen.getByRole("textbox", { name: "skillsPage.discover.skillsShAria" }),
      "{Enter}",
    );
    await waitFor(() => expect(refetch).toHaveBeenCalledTimes(1));
    expect(toast.warning).not.toHaveBeenCalled();
  });

  it("shows the loading state while a skills.sh query is fetching", async () => {
    setSearchResult("x1", undefined, { isLoading: true, isFetching: true });
    renderPage();
    await userEvent.type(
      screen.getByRole("textbox", { name: "skillsPage.discover.skillsShAria" }),
      "x1{Enter}",
    );
    expect(screen.getByText("skills.skillssh.loading")).toBeInTheDocument();
  });

  it("shows loading instead of no results while a skills.sh request is paused offline", async () => {
    setSearchResult("pause", undefined, { isPaused: true });
    renderPage();
    await userEvent.type(
      screen.getByRole("textbox", { name: "skillsPage.discover.skillsShAria" }),
      "pause{Enter}",
    );
    expect(screen.getByText("skills.skillssh.loading")).toBeInTheDocument();
    expect(
      screen.queryByText("skillsPage.discover.skillsShNone"),
    ).not.toBeInTheDocument();
  });

  it("keeps no-results state and reports refreshing while paused offline", async () => {
    setSearchResult("zzzz", { skills: [], query: "zzzz" }, { isPaused: true });
    let handle: {
      canRefresh: boolean;
      refreshing: boolean;
      refresh: () => void;
    } = { canRefresh: false, refreshing: false, refresh: () => undefined };
    renderPage({
      source: "skillssh",
      onSkillsShRefreshChange: (next) => {
        handle = next;
      },
    });
    await userEvent.type(
      screen.getByRole("textbox", { name: "skillsPage.discover.skillsShAria" }),
      "zzzz{Enter}",
    );
    expect(
      screen.getByText("skillsPage.discover.skillsShNone"),
    ).toBeInTheDocument();
    expect(handle.refreshing).toBe(true);
  });

  it("stays on repositories when they return no skills, so a retry is possible", () => {
    m.repos = [makeRepo()];
    renderPage({ source: "repos" });
    expect(
      screen.getByText("skillsPage.discover.noneRead"),
    ).toBeInTheDocument();
  });

  it("shows the in-repo path for same-named skills from one repository", () => {
    m.repos = [makeRepo()];
    m.discoverable = [
      makeDiscoverable({
        key: "owner-a/repo-a:skills/security-audit",
        name: "security-audit",
        directory: "skills/security-audit",
      }),
      makeDiscoverable({
        key: "owner-a/repo-a:bench/audit-variants/lean",
        name: "security-audit",
        directory: "bench/audit-variants/lean",
      }),
      makeDiscoverable({
        key: "owner-a/repo-a:skills/other",
        name: "other",
        directory: "skills/other",
      }),
      // 别的仓库里同名：仓库名已经能区分，不加路径
      makeDiscoverable({
        key: "owner-b/repo-b:skills/other",
        name: "other",
        directory: "skills/other",
        repoOwner: "owner-b",
        repoName: "repo-b",
      }),
    ];
    renderPage({ source: "repos" });
    expect(screen.getByText("skills/security-audit")).toBeInTheDocument();
    expect(screen.getByText("bench/audit-variants/lean")).toBeInTheDocument();
    expect(screen.queryByText("skills/other")).not.toBeInTheDocument();
  });

  it("says which repositories could not be read when only some failed", async () => {
    m.repos = [makeRepo(), makeRepo({ owner: "composio", name: "awesome" })];
    m.discoverable = [makeDiscoverable()];
    m.failures = [
      {
        owner: "composio",
        name: "awesome",
        branch: "main",
        error: JSON.stringify({
          code: "DOWNLOAD_FAILED",
          context: { status: "403" },
          suggestion: "http403",
        }),
      },
    ];
    renderPage({ source: "repos" });

    // 读到的照常列出，横幅说哪些没读到
    expect(screen.getByText("repo-skill")).toBeInTheDocument();
    expect(screen.getByText("skillsPage.repoFail.title")).toBeInTheDocument();
    expect(
      screen.getByText("skillsPage.repoFail.discoverBody"),
    ).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "common.retry" }));
    expect(m.refetchDiscoverable).toHaveBeenCalled();

    // 筛选弹层里的仓库行写「读取失败」
    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.filter.button" }),
    );
    expect(
      await screen.findByText("skillsPage.repos.readFailed"),
    ).toBeInTheDocument();
  });

  it("calls it a read failure, not an empty repository, when every repository failed", () => {
    m.repos = [makeRepo()];
    m.failures = [
      { owner: "owner-a", name: "repo-a", branch: "main", error: "timeout" },
    ];
    renderPage();
    expect(
      screen.getByText("skillsPage.discover.loadFailed"),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("skillsPage.discover.noneRead"),
    ).not.toBeInTheDocument();
    // 全部没读到时由空状态说明，不再叠一条横幅
    expect(
      screen.queryByText("skillsPage.repoFail.discoverBody"),
    ).not.toBeInTheDocument();
  });

  it("links an installed result to its row instead of offering uninstall", async () => {
    m.repos = [makeRepo()];
    m.discoverable = [
      makeDiscoverable(),
      makeDiscoverable({
        key: "other",
        name: "other-skill",
        directory: "other-skill",
      }),
    ];
    m.installed = [
      {
        id: "owner-a/repo-a:repo-skill",
        name: "repo-skill",
        directory: "repo-skill",
        repoOwner: "owner-a",
        repoName: "repo-a",
        repoHost: "github.com",
        repoBranch: "main",
        readmeUrl:
          "https://github.com/owner-a/repo-a/blob/main/repo-skill/SKILL.md",
        apps: {
          claude: true,
          codex: true,
          gemini: false,
          opencode: false,
          openclaw: false,
          hermes: false,
          pi: false,
        },
        installedAt: 1,
        updatedAt: 1,
      },
    ];
    const { onShowInstalled } = renderPage();
    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.discover.installedAria" }),
    );
    expect(onShowInstalled).toHaveBeenCalledWith("owner-a/repo-a:repo-skill");
    expect(screen.queryByText("skills.uninstall")).not.toBeInTheDocument();

    // 「只看未安装」收在统一筛选弹层里
    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.filter.button" }),
    );
    await userEvent.click(
      await screen.findByRole("checkbox", {
        name: "skillsPage.discover.onlyUninstalled",
      }),
    );
    expect(screen.getAllByRole("listitem")).toHaveLength(1);
    expect(screen.getByText("other-skill")).toBeInTheDocument();
  });

  it("installs a skill from another host under a custom alias", async () => {
    m.repos = [makeRepo({ host: "gitlab.example.com" })];
    m.discoverable = [makeDiscoverable({ repoHost: "gitlab.example.com" })];
    m.installed = [
      {
        id: "owner-a/repo-a:repo-skill",
        name: "repo-skill",
        directory: "repo-skill",
        repoOwner: "owner-a",
        repoName: "repo-a",
        apps: {
          claude: true,
          codex: true,
          gemini: false,
          opencode: false,
          openclaw: false,
          hermes: false,
          pi: false,
        },
        installedAt: 1,
        updatedAt: 1,
      },
    ];
    renderPage();
    expect(
      screen.queryByRole("button", {
        name: "skillsPage.discover.installedAria",
      }),
    ).not.toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("checkbox", {
        name: "skillsPage.discover.onlyUninstalled",
      }),
    );
    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.alias.title" }),
    );
    const dialog = screen.getByRole("dialog", {
      name: "skillsPage.alias.title",
    });
    expect(
      within(dialog).getByText("skillsPage.discover.dirTaken"),
    ).toBeInTheDocument();
    const input = within(dialog).getByRole("textbox", {
      name: "skillsPage.alias.label",
    });
    m.install.mockRejectedValueOnce(
      JSON.stringify({
        code: "SKILL_ALIAS_TAKEN",
        context: { alias: "repo-skill" },
      }),
    );
    await userEvent.type(input, "repo-skill");
    await userEvent.click(
      within(dialog).getByRole("button", { name: "skills.install" }),
    );
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "skills.error.aliasTaken",
    );
    await userEvent.clear(input);
    await userEvent.type(input, "custom-skill");
    await userEvent.click(
      within(dialog).getByRole("button", { name: "skills.install" }),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(m.install).toHaveBeenLastCalledWith({
      skill: m.discoverable[0],
      currentApp: "codex",
      alias: "custom-skill",
    });
  });

  it("asks for alias confirmation before installing over an unmanaged folder", async () => {
    m.repos = [makeRepo()];
    m.discoverable = [makeDiscoverable()];
    m.install.mockRejectedValueOnce(
      JSON.stringify({
        code: "SKILL_ALIAS_REQUIRED",
        context: { directory: "repo-skill", alias: "repo-a-repo-skill" },
      }),
    );
    renderPage();
    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.discover.installAria" }),
    );
    const dialog = await screen.findByRole("dialog", {
      name: "skillsPage.alias.title",
    });
    expect(
      within(dialog).getByText("skillsPage.alias.directoryTaken"),
    ).toBeInTheDocument();
    expect(
      within(dialog).getByText("skillsPage.alias.references"),
    ).toBeInTheDocument();
    expect(
      within(dialog).getByPlaceholderText("repo-a-repo-skill"),
    ).toHaveValue("");
    expect(m.install).toHaveBeenCalledTimes(1);

    await userEvent.click(
      within(dialog).getByRole("button", { name: "skills.install" }),
    );
    await waitFor(() =>
      expect(m.install).toHaveBeenLastCalledWith({
        skill: m.discoverable[0],
        currentApp: "codex",
        alias: "",
      }),
    );
    await waitFor(() => expect(dialog).not.toBeInTheDocument());
  });

  it("recognizes a configured repository skill installed under an alias", async () => {
    m.repos = [makeRepo()];
    m.discoverable = [
      makeDiscoverable({ directory: "docs/repo-skill" }),
      makeDiscoverable({ key: "other", directory: "tools/repo-skill" }),
    ];
    m.installed = [
      {
        id: "alias:github.com/owner-a/repo-a:docs/repo-skill/SKILL.md",
        name: "my-repo-skill",
        directory: "my-repo-skill",
        repoOwner: "owner-a",
        repoName: "repo-a",
        repoBranch: "releases/current",
        readmeUrl:
          "https://github.com/owner-a/repo-a/blob/releases/current/docs/repo-skill/SKILL.md",
        apps: {
          claude: true,
          codex: true,
          gemini: false,
          opencode: false,
          openclaw: false,
          hermes: false,
          pi: false,
        },
        installedAt: 1,
        updatedAt: 0,
      },
    ];
    const { onShowInstalled } = renderPage();
    const [first, second] = screen.getAllByRole("listitem");
    await userEvent.click(
      within(first).getByRole("button", {
        name: "skillsPage.discover.installedAria",
      }),
    );
    expect(onShowInstalled).toHaveBeenCalledWith(m.installed[0].id);
    expect(
      within(second).getByRole("button", {
        name: "skillsPage.discover.installAria",
      }),
    ).toBeInTheDocument();
  });

  it("uses the resolved identity of a provisional lock import in Discover", async () => {
    const id = "owner-a/repo-a:brainstorming";
    const baseUrl = "https://github.com/owner-a/repo-a/blob/main";
    m.repos = [makeRepo()];
    m.discoverable = [
      makeDiscoverable({
        key: id,
        name: "Top-level skill",
        directory: "brainstorming",
        readmeUrl: `${baseUrl}/brainstorming/SKILL.md`,
      }),
      makeDiscoverable({
        key: "owner-a/repo-a:library/brainstorming",
        name: "Nested skill",
        directory: "library/brainstorming",
        readmeUrl: `${baseUrl}/library/brainstorming/SKILL.md`,
        installedId: id,
      }),
    ];
    m.installed = [
      {
        id,
        name: "Nested skill",
        directory: "brainstorming",
        repoOwner: "owner-a",
        repoName: "repo-a",
        repoBranch: "main",
        readmeUrl: m.discoverable[0].readmeUrl,
        apps: {
          claude: true,
          codex: false,
          gemini: false,
          opencode: false,
          openclaw: false,
          hermes: false,
          pi: false,
        },
        installedAt: 1,
        updatedAt: 0,
      },
    ];
    const { onShowInstalled } = renderPage();
    const [top, nested] = screen.getAllByRole("listitem");
    expect(
      within(top).getByRole("button", { name: "skillsPage.alias.title" }),
    ).toBeInTheDocument();
    await userEvent.click(
      within(nested).getByRole("button", {
        name: "skillsPage.discover.installedAria",
      }),
    );
    expect(onShowInstalled).toHaveBeenCalledWith(id);
  });

  it("shows an install failure on the row and lets the user retry", async () => {
    m.repos = [makeRepo()];
    m.discoverable = [makeDiscoverable()];
    m.install.mockRejectedValueOnce(new Error("timeout"));
    renderPage();
    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.discover.installAria" }),
    );
    await waitFor(() =>
      expect(
        screen.getByText("skillsPage.discover.installFailed"),
      ).toBeInTheDocument(),
    );
    expect(
      screen.getByRole("button", { name: "skillsPage.discover.retryAria" }),
    ).toBeInTheDocument();
  });

  it("opens a discovered skill's docs in the browser", async () => {
    const open = vi
      .spyOn(settingsApi, "openExternal")
      .mockResolvedValue(undefined as never);
    m.repos = [makeRepo()];
    m.discoverable = [
      makeDiscoverable({
        readmeUrl: "https://github.com/owner-a/repo-a/tree/main/repo-skill",
      }),
    ];
    renderPage();
    await userEvent.click(
      screen.getByRole("button", { name: "mcpPage.openDocs" }),
    );
    expect(open).toHaveBeenLastCalledWith(
      "https://github.com/owner-a/repo-a/tree/main/repo-skill",
    );
    open.mockRestore();
  });

  it("turns a repository off through add_skill_repo with enabled=false", async () => {
    m.repos = [makeRepo(), makeRepo({ owner: "b", name: "c" })];
    m.discoverable = [makeDiscoverable()];
    renderPage();
    await userEvent.click(
      screen.getByRole("button", { name: "skillsPage.filter.button" }),
    );
    const boxes = await screen.findAllByRole("checkbox", {
      name: "skillsPage.repos.enableAria",
    });
    await userEvent.click(boxes[1]);
    await waitFor(() =>
      expect(m.addRepo).toHaveBeenCalledWith({
        owner: "b",
        name: "c",
        branch: "main",
        enabled: false,
      }),
    );
  });

  it("shows empty repositories state with skills.sh shortcut when zero repos are configured", async () => {
    const onOpenSkillsSh = vi.fn();
    renderPage({ source: "repos", onOpenSkillsSh });
    expect(screen.getByText("skills.repo.empty")).toBeInTheDocument();
    expect(
      screen.queryByText("skillsPage.discover.noneRead"),
    ).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "skills.sh" }));
    expect(onOpenSkillsSh).toHaveBeenCalledTimes(1);
  });

  it("keeps skills.sh results when Refresh returns identical data", async () => {
    const refetch = vi.fn().mockResolvedValue({ isError: false });
    setSearchResult(
      "react",
      {
        skills: [makeSkillsSh({ key: "p0", name: "Page 0 Skill" })],
        query: "react",
      },
      { refetch },
    );

    let handle: {
      canRefresh: boolean;
      refreshing: boolean;
      refresh: () => void;
    } = { canRefresh: false, refreshing: false, refresh: () => undefined };
    renderPage({
      source: "skillssh",
      onSkillsShRefreshChange: (next) => {
        handle = next;
      },
    });

    await userEvent.type(
      screen.getByRole("textbox", { name: "skillsPage.discover.skillsShAria" }),
      "react{Enter}",
    );
    await screen.findByText("Page 0 Skill");
    expect(handle.canRefresh).toBe(true);
    expect(m.searchCalls.at(-1)).toEqual({ query: "react", limit: 200 });

    handle.refresh();
    expect(refetch).toHaveBeenCalledTimes(1);
    expect(screen.getByText("Page 0 Skill")).toBeInTheDocument();
  });

  it("warns when refreshing skills.sh results fails", async () => {
    const refetch = vi.fn().mockResolvedValue({ isError: true });
    setSearchResult(
      "react",
      {
        skills: [makeSkillsSh({ key: "p0", name: "Page 0 Skill" })],
        query: "react",
      },
      { refetch },
    );
    let handle: {
      canRefresh: boolean;
      refreshing: boolean;
      refresh: () => void;
    } = { canRefresh: false, refreshing: false, refresh: () => undefined };
    renderPage({
      source: "skillssh",
      onSkillsShRefreshChange: (next) => {
        handle = next;
      },
    });

    await userEvent.type(
      screen.getByRole("textbox", { name: "skillsPage.discover.skillsShAria" }),
      "react{Enter}",
    );
    await screen.findByText("Page 0 Skill");

    handle.refresh();
    await waitFor(() =>
      expect(toast.warning).toHaveBeenCalledWith("skills.skillssh.error"),
    );
    expect(screen.getByText("Page 0 Skill")).toBeInTheDocument();
  });

  it("shows loading instead of stale results while a new query is loading", async () => {
    setSearchResult("react", {
      skills: [makeSkillsSh({ key: "r", name: "React Skill" })],
      query: "react",
    });
    setSearchResult(
      "vue",
      {
        skills: [makeSkillsSh({ key: "r", name: "React Skill" })],
        query: "react",
      },
      { isFetching: true, isPlaceholderData: true },
    );
    renderPage();
    const input = screen.getByRole("textbox", {
      name: "skillsPage.discover.skillsShAria",
    });

    await userEvent.type(input, "react{Enter}");
    await screen.findByText("React Skill");

    await userEvent.clear(input);
    await userEvent.type(input, "vue{Enter}");

    expect(screen.queryByText("React Skill")).not.toBeInTheDocument();
    expect(screen.getByText("skills.skillssh.loading")).toBeInTheDocument();
  });

  it("keeps no-results state while a background refetch is running", async () => {
    setSearchResult(
      "zzzz",
      { skills: [], query: "zzzz" },
      { isFetching: true },
    );
    renderPage();
    await userEvent.type(
      screen.getByRole("textbox", { name: "skillsPage.discover.skillsShAria" }),
      "zzzz{Enter}",
    );
    expect(
      screen.getByText("skillsPage.discover.skillsShNone"),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("skills.skillssh.loading"),
    ).not.toBeInTheDocument();
  });

  it("shows loading while retrying after a failed refresh of an empty result", async () => {
    setSearchResult(
      "zzzz",
      { skills: [], query: "zzzz" },
      { isError: true, isFetching: true },
    );
    renderPage();
    await userEvent.type(
      screen.getByRole("textbox", { name: "skillsPage.discover.skillsShAria" }),
      "zzzz{Enter}",
    );
    expect(screen.getByText("skills.skillssh.loading")).toBeInTheDocument();
  });

  it("deduplicates skills.sh results that share the same key", async () => {
    setSearchResult("dup", {
      skills: [
        makeSkillsSh({ key: "same", name: "Same Skill" }),
        makeSkillsSh({ key: "same", name: "Same Skill" }),
      ],
      query: "dup",
    });
    renderPage();
    await userEvent.type(
      screen.getByRole("textbox", { name: "skillsPage.discover.skillsShAria" }),
      "dup{Enter}",
    );
    await screen.findByText("Same Skill");
    expect(screen.getAllByText("Same Skill")).toHaveLength(1);
    expect(screen.getByText("skillsPage.countOne")).toBeInTheDocument();
  });
});
