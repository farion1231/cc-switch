import type { PropsWithChildren } from "react";
import { act, renderHook } from "@testing-library/react";
import {
  onlineManager,
  QueryClient,
  QueryClientProvider,
} from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  replaceRepoDiscovery,
  skillRepoConfigKey,
} from "@/hooks/useSkills.helpers";
import { useBackupManager } from "@/hooks/useBackupManager";
import {
  useAddSkillRepo,
  useDiscoverSkillRepo,
  useDiscoverableSkills,
  useRefreshDiscoverableSkills,
  useRemoveSkillRepo,
  useSkillRepoTokenActions,
  useSkillRepos,
  useInstalledSkills,
  useScanUnmanagedSkills,
} from "@/hooks/useSkills";
import type {
  DiscoverableSkill,
  SkillDiscoveryResult,
  SkillRepo,
} from "@/lib/api/skills";

const apiMocks = vi.hoisted(() => ({
  getRepos: vi.fn(),
  getInstalled: vi.fn(),
  scanUnmanaged: vi.fn(),
  addRepo: vi.fn(),
  removeRepo: vi.fn(),
  discoverRepo: vi.fn(),
  discoverAvailable: vi.fn(),
  listDbBackups: vi.fn(),
  restoreDbBackup: vi.fn(),
  setRepoToken: vi.fn(),
  deleteRepoToken: vi.fn(),
}));

vi.mock("@/lib/api/skills", () => ({
  skillsApi: apiMocks,
}));
vi.mock("@/lib/api", () => ({ backupsApi: apiMocks }));

beforeEach(() => {
  localStorage.clear();
  Object.values(apiMocks).forEach((mock) => mock.mockReset());
  apiMocks.getRepos.mockResolvedValue([]);
  apiMocks.listDbBackups.mockResolvedValue([]);
});

const DISCOVERABLE = ["skills", "discoverable"];

function skill(owner: string, repo: string, name: string): DiscoverableSkill {
  return {
    key: `${owner}/${repo}:${name}`,
    name,
    description: "",
    directory: name,
    repoOwner: owner,
    repoName: repo,
    repoBranch: "main",
  };
}

const repoA: SkillRepo = {
  owner: "a",
  name: "one",
  branch: "main",
  enabled: true,
};

function setup() {
  const queryClient = new QueryClient({
    defaultOptions: {
      mutations: { retry: false },
      queries: { retry: false },
    },
  });
  const wrapper = ({ children }: PropsWithChildren) => (
    <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  );
  return { queryClient, wrapper };
}

it("reads repositories and local Skills even when the webview reports offline", async () => {
  const { wrapper } = setup();
  const online = onlineManager.isOnline();
  onlineManager.setOnline(false);
  try {
    apiMocks.getInstalled.mockResolvedValue([]);
    apiMocks.scanUnmanaged.mockResolvedValue([]);
    const { result } = renderHook(
      () => {
        useInstalledSkills();
        useScanUnmanagedSkills({ enabled: true });
        return useSkillRepos();
      },
      { wrapper },
    );
    expect(apiMocks.getInstalled).toHaveBeenCalled();
    expect(apiMocks.scanUnmanaged).toHaveBeenCalled();
    expect(result.current.fetchStatus).not.toBe("paused");
    expect(apiMocks.getRepos).toHaveBeenCalled();
  } finally {
    onlineManager.setOnline(online);
  }
});

describe("replaceRepoDiscovery", () => {
  it("replaces only the target repo's skills and failures, sorted by name", () => {
    const existing: SkillDiscoveryResult = {
      skills: [skill("a", "one", "old"), skill("b", "two", "zeta")],
      failures: [
        { owner: "a", name: "one", branch: "main", error: "x" },
        { owner: "b", name: "three", branch: "main", error: "y" },
      ],
    };
    const next: SkillDiscoveryResult = {
      skills: [skill("a", "one", "Alpha")],
      failures: [],
    };

    expect(replaceRepoDiscovery(existing, repoA, next)).toEqual({
      skills: [skill("a", "one", "Alpha"), skill("b", "two", "zeta")],
      failures: [{ owner: "b", name: "three", branch: "main", error: "y" }],
    });
    expect(replaceRepoDiscovery(existing, repoA)?.skills).toEqual([
      skill("b", "two", "zeta"),
    ]);
  });

  it("leaves an empty cache alone", () => {
    expect(
      replaceRepoDiscovery(undefined, repoA, { skills: [], failures: [] }),
    ).toBeUndefined();
  });
});

describe("repo mutations patch discovery instead of refetching every repo", () => {
  beforeEach(() => {
    apiMocks.addRepo.mockResolvedValue(true);
    apiMocks.removeRepo.mockResolvedValue(true);
  });

  it("adding a repo discovers just that repo", async () => {
    const { queryClient, wrapper } = setup();
    queryClient.setQueryData<SkillDiscoveryResult>(DISCOVERABLE, {
      skills: [skill("b", "two", "beta")],
      failures: [],
    });
    const fresh = { skills: [skill("a", "one", "alpha")], failures: [] };
    apiMocks.discoverRepo.mockResolvedValue(fresh);

    const { result } = renderHook(() => useAddSkillRepo(), { wrapper });
    let returned: SkillDiscoveryResult | null = null;
    await act(async () => {
      returned = await result.current.mutateAsync(repoA);
    });

    expect(returned).toEqual(fresh);
    expect(apiMocks.discoverRepo).toHaveBeenCalledWith("a", "one");
    expect(apiMocks.discoverAvailable).not.toHaveBeenCalled();
    expect(
      queryClient
        .getQueryData<SkillDiscoveryResult>(DISCOVERABLE)
        ?.skills.map((s) => s.name),
    ).toEqual(["alpha", "beta"]);
  });

  it("disabling a repo drops its skills without any network call", async () => {
    const { queryClient, wrapper } = setup();
    queryClient.setQueryData<SkillDiscoveryResult>(DISCOVERABLE, {
      skills: [skill("a", "one", "alpha"), skill("b", "two", "beta")],
      failures: [],
    });

    const { result } = renderHook(() => useAddSkillRepo(), { wrapper });
    await act(async () => {
      await result.current.mutateAsync({ ...repoA, enabled: false });
    });

    expect(apiMocks.discoverRepo).not.toHaveBeenCalled();
    expect(apiMocks.discoverAvailable).not.toHaveBeenCalled();
    expect(
      queryClient
        .getQueryData<SkillDiscoveryResult>(DISCOVERABLE)
        ?.skills.map((s) => s.name),
    ).toEqual(["beta"]);
  });

  it("removing a repo drops its skills without any network call", async () => {
    const { queryClient, wrapper } = setup();
    queryClient.setQueryData<SkillDiscoveryResult>(DISCOVERABLE, {
      skills: [skill("a", "one", "alpha"), skill("b", "two", "beta")],
      failures: [],
    });

    const { result } = renderHook(() => useRemoveSkillRepo(), { wrapper });
    await act(async () => {
      await result.current.mutateAsync({ owner: "a", name: "one" });
    });

    expect(apiMocks.discoverAvailable).not.toHaveBeenCalled();
    expect(
      queryClient
        .getQueryData<SkillDiscoveryResult>(DISCOVERABLE)
        ?.skills.map((s) => s.name),
    ).toEqual(["beta"]);
  });
});

describe("repo mutation races", () => {
  beforeEach(() => {
    // 前面的用例会把发现结果写进本地缓存，它会成为 initialData
    localStorage.clear();
    apiMocks.addRepo.mockResolvedValue(true);
    apiMocks.removeRepo.mockResolvedValue(true);
  });

  it("falls back to a full discovery when there is nothing to patch yet", async () => {
    const { queryClient, wrapper } = setup();
    // 第一次整体发现挂着不回来，第二次正常返回
    apiMocks.discoverAvailable
      .mockReturnValueOnce(new Promise(() => {}))
      .mockResolvedValue({
        skills: [skill("a", "one", "alpha")],
        failures: [],
      });
    apiMocks.discoverRepo.mockResolvedValue({
      skills: [skill("a", "one", "alpha")],
      failures: [],
    });
    renderHook(() => useDiscoverableSkills(), { wrapper });
    await vi.waitFor(() =>
      expect(apiMocks.discoverAvailable).toHaveBeenCalledTimes(1),
    );
    const { result } = renderHook(() => useAddSkillRepo(), { wrapper });

    // 首次整体发现还没回来就添加：它会被取消，必须再整体发现一次
    await act(async () => {
      await result.current.mutateAsync(repoA);
    });

    await vi.waitFor(() =>
      expect(
        queryClient.getQueryData<SkillDiscoveryResult>(DISCOVERABLE)?.skills,
      ).toEqual([skill("a", "one", "alpha")]),
    );
    expect(apiMocks.discoverAvailable).toHaveBeenCalledTimes(2);
    queryClient.clear();
  });

  it("refreshes the repo list before the repo's archive finishes downloading", async () => {
    const { queryClient, wrapper } = setup();
    apiMocks.discoverRepo.mockReturnValue(new Promise(() => {}));
    const invalidate = vi.spyOn(queryClient, "invalidateQueries");

    const { result } = renderHook(() => useAddSkillRepo(), { wrapper });
    act(() => {
      void result.current.mutateAsync(repoA);
    });

    await vi.waitFor(() => expect(apiMocks.discoverRepo).toHaveBeenCalled());
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["skills", "repos"] });
  });

  it("a slow discovery does not restore a repo removed meanwhile", async () => {
    const { queryClient, wrapper } = setup();
    queryClient.setQueryData<SkillDiscoveryResult>(DISCOVERABLE, {
      skills: [skill("b", "two", "beta")],
      failures: [],
    });
    let resolveDiscover!: (value: SkillDiscoveryResult) => void;
    apiMocks.discoverRepo.mockReturnValue(
      new Promise<SkillDiscoveryResult>((resolve) => {
        resolveDiscover = resolve;
      }),
    );

    const add = renderHook(() => useAddSkillRepo(), { wrapper });
    const remove = renderHook(() => useRemoveSkillRepo(), { wrapper });
    let adding!: Promise<unknown>;
    act(() => {
      adding = add.result.current.mutateAsync(repoA);
    });
    await vi.waitFor(() => expect(apiMocks.discoverRepo).toHaveBeenCalled());
    await act(async () => {
      await remove.result.current.mutateAsync({ owner: "a", name: "one" });
    });
    await act(async () => {
      resolveDiscover({ skills: [skill("a", "one", "alpha")], failures: [] });
      await adding;
    });

    expect(
      queryClient
        .getQueryData<SkillDiscoveryResult>(DISCOVERABLE)
        ?.skills.map((s) => s.name),
    ).toEqual(["beta"]);
  });
});

describe("useRefreshDiscoverableSkills", () => {
  it("shows cached discovery without auto-refetching on mount, and refreshes on demand", async () => {
    const repos = [{ ...repoA, owner: "b", name: "two" }];
    apiMocks.getRepos.mockResolvedValue(repos);
    const cached: SkillDiscoveryResult = {
      skills: [skill("b", "two", "beta")],
      failures: [],
    };
    localStorage.setItem(
      "cc-switch-cache:skills.discoverable.v1",
      JSON.stringify({ ...cached, repoConfig: skillRepoConfigKey(repos) }),
    );
    apiMocks.discoverAvailable.mockResolvedValue({
      skills: [skill("a", "one", "alpha")],
      failures: [],
    });

    const { queryClient, wrapper } = setup();
    const discover = renderHook(() => useDiscoverableSkills(), { wrapper });

    expect(discover.result.current.data).toEqual(cached.skills);
    await vi.waitFor(() =>
      expect(discover.result.current.isFetching).toBe(false),
    );
    expect(apiMocks.getRepos).toHaveBeenCalledTimes(1);
    expect(apiMocks.discoverAvailable).not.toHaveBeenCalled();

    const { result: refresh } = renderHook(
      () => useRefreshDiscoverableSkills(),
      { wrapper },
    );
    await act(async () => {
      await refresh.current();
    });

    expect(apiMocks.discoverAvailable).toHaveBeenCalledTimes(1);
    expect(apiMocks.discoverAvailable).toHaveBeenLastCalledWith(true);
    queryClient.clear();
  });

  it("checks restored repository configuration before reusing a cache on first mount", async () => {
    localStorage.setItem(
      "cc-switch-cache:skills.discoverable.v1",
      JSON.stringify({
        skills: [skill("a", "one", "removed")],
        failures: [],
        repoConfig: skillRepoConfigKey([repoA]),
      }),
    );
    apiMocks.restoreDbBackup.mockResolvedValue({
      backupId: "restored",
      warning: null,
    });
    apiMocks.discoverAvailable.mockResolvedValue({ skills: [], failures: [] });
    const { queryClient, wrapper } = setup();
    const backup = renderHook(() => useBackupManager(), { wrapper });
    await act(async () => {
      await backup.result.current.restore("without-repo-a.db");
    });
    expect(queryClient.getQueryData(DISCOVERABLE)).toBeUndefined();

    const discovery = renderHook(() => useDiscoverableSkills(), { wrapper });
    await vi.waitFor(() => expect(discovery.result.current.data).toEqual([]));
    expect(apiMocks.discoverAvailable).toHaveBeenCalledWith(false);
    queryClient.clear();
  });

  it.each([
    { ...repoA, enabled: false },
    { ...repoA, branch: "develop" },
    { ...repoA, host: "git.example.com" },
  ])(
    "refreshes when a synced repository configuration changes: %j",
    async (repo) => {
      localStorage.setItem(
        "cc-switch-cache:skills.discoverable.v1",
        JSON.stringify({
          skills: [skill("a", "one", "old")],
          failures: [],
          repoConfig: skillRepoConfigKey([repoA]),
        }),
      );
      apiMocks.getRepos.mockResolvedValue([repo]);
      apiMocks.discoverAvailable.mockResolvedValue({
        skills: [],
        failures: [],
      });
      const { queryClient, wrapper } = setup();
      await queryClient.invalidateQueries();
      const discovery = renderHook(() => useDiscoverableSkills(), { wrapper });
      await vi.waitFor(() => expect(discovery.result.current.data).toEqual([]));
      expect(apiMocks.discoverAvailable).toHaveBeenCalledTimes(1);
      queryClient.clear();
    },
  );

  it("revalidates legacy caches without a repository configuration", async () => {
    localStorage.setItem(
      "cc-switch-cache:skills.discoverable.v1",
      JSON.stringify({ skills: [skill("a", "one", "old")], failures: [] }),
    );
    apiMocks.discoverAvailable.mockResolvedValue({ skills: [], failures: [] });
    const { queryClient, wrapper } = setup();
    const discovery = renderHook(() => useDiscoverableSkills(), { wrapper });
    await vi.waitFor(() => expect(discovery.result.current.data).toEqual([]));
    expect(apiMocks.discoverAvailable).toHaveBeenCalledTimes(1);
    queryClient.clear();
  });

  it("invalidates repos when a HEAD repo is resolved during discovery", async () => {
    apiMocks.discoverAvailable.mockResolvedValue({
      skills: [skill("alibaba", "open-code-review", "review")],
      failures: [],
    });
    const { queryClient, wrapper } = setup();
    queryClient.setQueryData<SkillRepo[]>(
      ["skills", "repos"],
      [
        {
          owner: "alibaba",
          name: "open-code-review",
          branch: "HEAD",
          enabled: true,
        },
      ],
    );
    const invalidate = vi.spyOn(queryClient, "invalidateQueries");

    renderHook(() => useDiscoverableSkills(), { wrapper });

    await vi.waitFor(() =>
      expect(invalidate).toHaveBeenCalledWith({
        queryKey: ["skills", "repos"],
      }),
    );
    queryClient.clear();
  });

  it("drops stale in-flight discovery and scrubs localStorage when a token is deleted", async () => {
    let resolveStale!: (value: SkillDiscoveryResult) => void;
    apiMocks.discoverAvailable
      .mockReturnValueOnce(
        new Promise<SkillDiscoveryResult>((resolve) => {
          resolveStale = resolve;
        }),
      )
      .mockResolvedValue({
        skills: [skill("pub", "repo", "public-skill")],
        failures: [],
      });
    apiMocks.deleteRepoToken.mockResolvedValue("git.example.com");

    const { queryClient, wrapper } = setup();
    renderHook(() => useDiscoverableSkills(), { wrapper });
    await vi.waitFor(() =>
      expect(apiMocks.discoverAvailable).toHaveBeenCalledTimes(1),
    );

    const { result: tokenActions } = renderHook(
      () => useSkillRepoTokenActions(),
      { wrapper },
    );
    await act(async () => {
      await tokenActions.current.deleteToken("git.example.com");
    });

    // 删令牌前发出的旧请求晚到：不得写回 localStorage
    await act(async () => {
      resolveStale({
        skills: [
          {
            ...skill("priv", "repo", "secret-skill"),
            repoHost: "git.example.com",
          },
        ],
        failures: [],
      });
    });

    await vi.waitFor(() =>
      expect(apiMocks.discoverAvailable).toHaveBeenCalledTimes(2),
    );
    const persisted = JSON.parse(
      localStorage.getItem("cc-switch-cache:skills.discoverable.v1") ?? "{}",
    ) as SkillDiscoveryResult;
    expect(persisted.skills?.map((s) => s.name)).toEqual(["public-skill"]);
    queryClient.clear();
  });
});

describe("single repository preview", () => {
  it("passes an explicit main branch through for a source using the default-branch sentinel", async () => {
    const { wrapper } = setup();
    apiMocks.discoverRepo.mockResolvedValue({ skills: [], failures: [] });
    const preview = renderHook(() => useDiscoverSkillRepo(), { wrapper });
    await act(async () => {
      await preview.result.current.mutateAsync({
        repo: { ...repoA, branch: "" },
        branch: "main",
      });
    });
    expect(apiMocks.discoverRepo).toHaveBeenCalledWith(
      "a",
      "one",
      true,
      "main",
      true,
    );
  });

  it("invalidates persisted discovery when the query has not mounted", async () => {
    const { wrapper } = setup();
    const stored = {
      skills: [skill("a", "one", "old")],
      failures: [],
      repoConfig: skillRepoConfigKey([repoA]),
    };
    localStorage.setItem(
      "cc-switch-cache:skills.discoverable.v1",
      JSON.stringify(stored),
    );
    apiMocks.discoverRepo.mockResolvedValue({
      skills: [skill("a", "one", "new")],
      failures: [],
    });
    apiMocks.getRepos.mockResolvedValue([repoA]);
    const preview = renderHook(() => useDiscoverSkillRepo(), { wrapper });
    await act(async () => {
      await preview.result.current.mutateAsync({ repo: repoA, branch: "main" });
    });
    await vi.waitFor(() =>
      expect(
        JSON.parse(
          localStorage.getItem("cc-switch-cache:skills.discoverable.v1")!,
        ).repoConfig,
      ).toBeUndefined(),
    );
  });

  it.each([
    [{ ...repoA, enabled: false }, "main"],
    [repoA, "feature"],
  ] as const)(
    "keeps a disabled source or temporary branch out of Discover",
    async (repo, branch) => {
      const { wrapper, queryClient } = setup();
      const old = { skills: [], failures: [] };
      const fresh = { skills: [skill("a", "one", "alpha")], failures: [] };
      queryClient.setQueryData(DISCOVERABLE, old);
      apiMocks.getRepos.mockResolvedValue([repo]);
      apiMocks.discoverRepo.mockReset().mockResolvedValue(fresh);
      const { result } = renderHook(() => useDiscoverSkillRepo(), { wrapper });
      await act(async () => {
        expect(
          (await result.current.mutateAsync({ repo, branch })).discovery,
        ).toEqual(fresh);
      });
      expect(apiMocks.discoverRepo).toHaveBeenCalledTimes(1);
      expect(queryClient.getQueryData(DISCOVERABLE)).toEqual(old);
    },
  );

  it("merges the first response without a second repository fetch", async () => {
    const { wrapper, queryClient } = setup();
    const fresh = { skills: [skill("a", "one", "demo")], failures: [] };
    queryClient.setQueryData(DISCOVERABLE, { skills: [], failures: [] });
    queryClient.setQueryData(["skills", "repos"], [repoA]);
    apiMocks.getRepos.mockClear();
    apiMocks.discoverRepo.mockReset().mockResolvedValue(fresh);
    const preview = renderHook(() => useDiscoverSkillRepo(), { wrapper });
    await act(async () => {
      await preview.result.current.mutateAsync({ repo: repoA, branch: "main" });
    });
    expect(queryClient.getQueryData(DISCOVERABLE)).toEqual(fresh);
    expect(apiMocks.discoverRepo).toHaveBeenCalledTimes(1);
    expect(apiMocks.getRepos).not.toHaveBeenCalled();
  });
  it("lets a full refresh started during reconciliation win", async () => {
    const { wrapper, queryClient } = setup();
    let release!: (repos: SkillRepo[]) => void;
    apiMocks.getRepos
      .mockReturnValueOnce(
        new Promise<SkillRepo[]>((resolve) => {
          release = resolve;
        }),
      )
      .mockResolvedValue([repoA]);
    apiMocks.discoverRepo
      .mockReset()
      .mockResolvedValue({ skills: [skill("a", "one", "old")], failures: [] });
    const newer = { skills: [skill("a", "one", "new")], failures: [] };
    apiMocks.discoverAvailable.mockResolvedValue(newer);
    const preview = renderHook(() => useDiscoverSkillRepo(), { wrapper });
    await act(async () => {
      await preview.result.current.mutateAsync({ repo: repoA, branch: "main" });
    });
    renderHook(() => useDiscoverableSkills(), { wrapper });
    await vi.waitFor(() =>
      expect(queryClient.getQueryData(DISCOVERABLE)).toEqual(newer),
    );
    await act(async () => {
      release([repoA]);
    });
    expect(queryClient.getQueryData(DISCOVERABLE)).toEqual(newer);
  });
});
