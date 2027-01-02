import { useCallback, useEffect } from "react";
import {
  useIsFetching,
  useIsMutating,
  isCancelledError,
  useMutation,
  useQuery,
  useQueryClient,
  keepPreviousData,
  type QueryClient,
} from "@tanstack/react-query";
import {
  skillsApi,
  type SkillBackupEntry,
  type DiscoverableSkill,
  type SkillRepo,
  type ImportSkillSelection,
  type InstalledSkill,
  type SkillDiscoveryResult,
  type SkillUpdateCheckResult,
  type SkillUpdateInfo,
} from "@/lib/api/skills";
import type { AppId } from "@/lib/api/types";
import {
  mergeImportedSkills,
  replaceRepoDiscovery,
  skillRepoConfigKey,
} from "@/hooks/useSkills.helpers";
import { readLocalCache, writeLocalCache } from "@/lib/localCache";
import { subscribeWindowFocus } from "@/lib/windowActivity";
import { runSequentialBulkAction } from "@/lib/utils/sequentialBulkAction";

/**
 * 查询所有已安装的 Skills
 * 使用 staleTime: Infinity 和 placeholderData: keepPreviousData
 * 实现首次进入使用缓存，只有刷新时才重新获取
 */
export function useInstalledSkills() {
  return useQuery({
    networkMode: "always",
    queryKey: ["skills", "installed"],
    queryFn: () => skillsApi.getInstalled(),
    staleTime: Infinity,
    placeholderData: keepPreviousData,
  });
}

/**
 * 后台刷新本地 Skill 的过期元数据（手动编辑 SSOT 的 SKILL.md 后同步描述与哈希）。
 *
 * 与列表查询分离：列表只读数据库并立即渲染，目录哈希在 Tauri 阻塞线程池里
 * 计算；切换应用开关、安装等导致的列表失效不会重复触发扫描。进入技能页时
 * 自动执行（缓存保持期间不重复扫描），有更新时才刷新列表（issue #7848）。
 */
export function useRefreshLocalSkillMetadata() {
  const queryClient = useQueryClient();
  return useQuery({
    queryKey: ["skills", "localMetadataRefresh"],
    queryFn: async () => {
      const refreshed = await skillsApi.refreshLocalMetadata();
      if (refreshed > 0) {
        await queryClient.invalidateQueries({
          queryKey: ["skills", "installed"],
        });
      }
      return refreshed;
    },
    staleTime: Infinity,
    retry: false,
  });
}

export function useSkillBackups() {
  return useQuery({
    queryKey: ["skills", "backups"],
    queryFn: () => skillsApi.getBackups(),
    enabled: false,
  });
}

export function useDeleteSkillBackup() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (backupId: string) => skillsApi.deleteBackup(backupId),
    onSuccess: (_result, backupId) => {
      queryClient.setQueryData<SkillBackupEntry[]>(
        ["skills", "backups"],
        (oldData) => oldData?.filter((backup) => backup.backupId !== backupId),
      );
    },
    // remove_dir_all can partially change the backup directory before
    // returning an error, so reconcile the authoritative list either way.
    onSettled: () =>
      queryClient.invalidateQueries({ queryKey: ["skills", "backups"] }),
  });
}

/**
 * 发现可安装的 Skills（从仓库获取）
 * 先显示本地缓存；挂载时只比对本地仓库配置，配置未变时不重新访问远端仓库。
 */
const DISCOVER_CACHE_KEY = "skills.discoverable.v1";
const DISCOVERABLE_QUERY_KEY = ["skills", "discoverable"];
const DEFAULT_REPO_HOST = "github.com";
type CachedSkillDiscovery = SkillDiscoveryResult & { repoConfig?: string };
// 导入本地 Skill 或增删仓库令牌后置位：下一次挂载发现列表时拉一次最新结果
let discoverNeedsRefresh = false;
// 下一次发现绕过后端按仓库的缓存（只有手动刷新会置位）
let discoverForceNext = false;
// 按仓库改过缓存或变更令牌就加一：被取消的旧请求晚到时不能再覆盖本地缓存
let discoverGeneration = 0;
// 凭据变更代次：防止令牌删改前发起的单仓发现把旧身份读到的私有结果写回缓存
let discoverTokenEpoch = 0;
let discoverRequestSeq = 0;

function syncSentinelRepoBranches(queryClient: QueryClient) {
  const repos = queryClient.getQueryData<SkillRepo[]>(["skills", "repos"]);
  if (
    repos?.some((repo) => !repo.branch || repo.branch.toUpperCase() === "HEAD")
  ) {
    void queryClient.invalidateQueries({ queryKey: ["skills", "repos"] });
  }
}

function useDiscoverableQuery<T>(select: (result: SkillDiscoveryResult) => T) {
  const queryClient = useQueryClient();
  return useQuery({
    queryKey: DISCOVERABLE_QUERY_KEY,
    queryFn: async ({ signal }) => {
      const requestSeq = ++discoverRequestSeq;
      const force = discoverForceNext;
      discoverForceNext = false;
      const generation = discoverGeneration;
      const repoConfig = skillRepoConfigKey(await skillsApi.getRepos());
      signal.throwIfAborted();
      const cached = readLocalCache<CachedSkillDiscovery>(DISCOVER_CACHE_KEY);
      if (
        !force &&
        !discoverNeedsRefresh &&
        cached?.repoConfig === repoConfig
      ) {
        return cached;
      }
      const result = await skillsApi.discoverAvailable(force);
      if (
        !signal.aborted &&
        generation === discoverGeneration &&
        requestSeq === discoverRequestSeq
      ) {
        discoverNeedsRefresh = false;
        writeLocalCache(DISCOVER_CACHE_KEY, { ...result, repoConfig });
      }
      syncSentinelRepoBranches(queryClient);
      return result;
    },
    staleTime: Infinity,
    initialData: () => readLocalCache<SkillDiscoveryResult>(DISCOVER_CACHE_KEY),
    // 恢复数据库时查询可能尚未创建，invalidateQueries 无法作废 localStorage。
    // 每次挂载都检查本地仓库表，仅配置变化（或显式失效）才执行远端发现。
    refetchOnMount: "always",
    placeholderData: keepPreviousData,
    select,
  });
}

export function useDiscoverableSkills() {
  return useDiscoverableQuery(selectDiscoveredSkills);
}

/**
 * 订阅发现查询的加载态，不挂载查询本身（避免停在「已安装」时触发首次拉仓库）。
 */
export function useIsFetchingDiscoverableSkills() {
  return useIsFetching({ queryKey: DISCOVERABLE_QUERY_KEY, exact: true }) > 0;
}

/**
 * 手动刷新发现列表：绕过缓存 TTL，后端仍按 commit SHA 跳过未变化的归档。
 */
export function useRefreshDiscoverableSkills() {
  const queryClient = useQueryClient();
  return useCallback(() => {
    discoverForceNext = true;
    return queryClient.refetchQueries({
      queryKey: DISCOVERABLE_QUERY_KEY,
      exact: true,
    });
  }, [queryClient]);
}

/**
 * 手动刷新仓库列表缓存，不挂载 useSkillRepos 查询本身。
 */
export function useRefreshSkillRepos() {
  const queryClient = useQueryClient();
  return useCallback(
    () =>
      queryClient.refetchQueries({
        queryKey: ["skills", "repos"],
        exact: true,
      }),
    [queryClient],
  );
}

/**
 * 只改发现缓存里一个仓库的部分（next 不传就是删掉这个仓库）。
 * 先取消进行中的整体发现：它读的是改动前的仓库表，晚到会把这次改动盖掉。
 */
async function patchRepoDiscovery(
  queryClient: QueryClient,
  repo: { owner: string; name: string },
  next?: SkillDiscoveryResult,
  shouldApply?: () => boolean,
) {
  discoverGeneration += 1;
  await queryClient.cancelQueries({
    queryKey: DISCOVERABLE_QUERY_KEY,
    exact: true,
  });
  if (shouldApply && !shouldApply()) return;
  // 还没有任何发现结果（首次发现被上面取消了，或压根没开始）：没有底可以
  // 打补丁，重新整体发现一次，此时读到的仓库表已包含这次改动
  if (!queryClient.getQueryData(DISCOVERABLE_QUERY_KEY)) {
    discoverNeedsRefresh = true;
    // Remove the persisted configuration marker too, so restarting cannot
    // treat the old list as fresh when Discover has never mounted.
    const stored = readLocalCache<SkillDiscoveryResult>(DISCOVER_CACHE_KEY);
    if (stored)
      writeLocalCache(DISCOVER_CACHE_KEY, {
        skills: stored.skills,
        failures: stored.failures,
      });
    void queryClient.invalidateQueries({
      queryKey: DISCOVERABLE_QUERY_KEY,
      exact: true,
    });
    return;
  }
  const updated = queryClient.setQueryData<SkillDiscoveryResult>(
    DISCOVERABLE_QUERY_KEY,
    (old) => replaceRepoDiscovery(old, repo, next),
  );
  if (updated) writeLocalCache(DISCOVER_CACHE_KEY, updated);
}

// 同一仓库的增删改各记一个序号：单仓库发现要下载归档，期间如果又停用 /
// 删除 / 改了分支或改了令牌，晚到的旧结果不能再写回缓存
const repoMutationSeq = new Map<string, number>();
const nextRepoMutation = (repo: { owner: string; name: string }) => {
  const key = `${repo.owner}/${repo.name}`;
  const seq = (repoMutationSeq.get(key) ?? 0) + 1;
  repoMutationSeq.set(key, seq);
  return { key, seq, tokenEpoch: discoverTokenEpoch };
};
const isLatestRepoMutation = (ctx?: {
  key: string;
  seq: number;
  tokenEpoch: number;
}) =>
  !!ctx &&
  (repoMutationSeq.get(ctx.key) ?? 0) === ctx.seq &&
  ctx.tokenEpoch === discoverTokenEpoch;

const selectDiscoveredSkills = (result: SkillDiscoveryResult) => result.skills;
const selectDiscoveryFailures = (result: SkillDiscoveryResult) =>
  result.failures;

/**
 * 发现时没读到的仓库（和 useDiscoverableSkills 共用一次请求）
 */
export function useDiscoverableSkillsFailures() {
  return useDiscoverableQuery(selectDiscoveryFailures);
}

function refreshSkillLists(client: QueryClient) {
  return Promise.all([
    client.invalidateQueries({ queryKey: ["skills", "installed"] }),
    client.invalidateQueries({ queryKey: ["skills", "unmanaged"] }),
  ]);
}

/**
 * 安装 Skill
 * 成功后先合并缓存，并在结束后刷新权威列表
 */
export function useInstallSkill() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      skill,
      currentApp,
    }: {
      skill: DiscoverableSkill;
      currentApp: AppId;
    }) => skillsApi.installUnified(skill, currentApp),
    onSuccess: (installedSkill) => {
      queryClient.setQueryData<InstalledSkill[]>(
        ["skills", "installed"],
        (oldData) => mergeImportedSkills(oldData, [installedSkill]),
      );
    },
    // The backend can persist the installation before live-config sync fails.
    // Always refresh the authoritative list, including rejected mutations.
    onSettled: () => refreshSkillLists(queryClient),
  });
}

export function useInstallRepoSkills() {
  const client = useQueryClient();
  return useMutation({
    // Let the native command finish or fail instead of pausing a locked dialog offline.
    networkMode: "always",
    mutationFn: ({
      skills,
      currentApp,
    }: {
      skills: DiscoverableSkill[];
      currentApp: AppId;
    }) => skillsApi.installRepoSkills(skills, currentApp),
    onSettled: () => refreshSkillLists(client),
  });
}

/**
 * 卸载 Skill
 * 成功后直接移除已安装缓存，并在结束后收敛备份与未管理列表
 */
export function useUninstallSkill() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => skillsApi.uninstallUnified(id),
    onSuccess: (_result, id) => {
      // 直接更新 installed 缓存，移除该 skill
      queryClient.setQueryData<InstalledSkill[]>(
        ["skills", "installed"],
        (oldData) => {
          if (!oldData) return oldData;
          return oldData.filter((s) => s.id !== id);
        },
      );

      // A completed update check may still contain this Skill. Remove it so
      // Update All cannot target an ID that was just uninstalled.
      queryClient.setQueryData<SkillUpdateCheckResult>(
        ["skills", "updates"],
        (oldData) =>
          oldData && {
            ...oldData,
            updates: oldData.updates.filter((update) => update.id !== id),
          },
      );
    },
    // Uninstall creates a backup before removing SSOT/DB state. It may reject
    // after that backup exists, and best-effort app cleanup can also leave an
    // unmanaged copy after a successful uninstall.
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: ["skills", "backups"] }),
        queryClient.invalidateQueries({ queryKey: ["skills", "unmanaged"] }),
      ]),
  });
}

/**
 * 主副本已经不在的 Skill（ID）。key 挂在 installed 下面：安装、恢复、导入等让列表失效时，
 * 这里跟着重查。Query 自带的回焦刷新只在窗口隐藏过才触发，所以另外订阅窗口焦点：
 * 在文件管理器里删完文件切回来就能看到。
 */
export function useMissingSkills() {
  const queryClient = useQueryClient();
  useEffect(
    () =>
      subscribeWindowFocus(
        () =>
          void queryClient.invalidateQueries({
            queryKey: ["skills", "installed", "missing"],
          }),
      ),
    [queryClient],
  );
  return useQuery({
    queryKey: ["skills", "installed", "missing"],
    queryFn: () => skillsApi.getMissing(),
  });
}

export function useRemoveMissingSkills() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (ids: string[]) => skillsApi.removeMissing(ids),
    onSuccess: (removed) => {
      // 检查更新会把缺文件的也列为可更新；不清掉的话，重新安装后会显示假的更新
      queryClient.setQueryData<SkillUpdateCheckResult>(
        ["skills", "updates"],
        (oldData) =>
          oldData && {
            ...oldData,
            updates: oldData.updates.filter(
              (update) => !removed.includes(update.id),
            ),
          },
      );
    },
    // 中途失败也可能已经移除了一部分；应用目录里留下的副本会变成「未管理」
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: ["skills", "installed"] }),
        queryClient.invalidateQueries({ queryKey: ["skills", "unmanaged"] }),
      ]),
  });
}

export function useRestoreSkillBackup() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      backupId,
      currentApp,
    }: {
      backupId: string;
      currentApp: AppId;
    }) => skillsApi.restoreBackup(backupId, currentApp),
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: ["skills", "installed"] }),
        queryClient.invalidateQueries({ queryKey: ["skills", "backups"] }),
      ]),
  });
}

/**
 * 切换 Skill 在特定应用的启用状态
 */
export function useToggleSkillApp() {
  const queryClient = useQueryClient();
  return useMutation({
    networkMode: "always",
    mutationFn: ({
      id,
      app,
      enabled,
    }: {
      id: string;
      app: AppId;
      enabled: boolean;
    }) => skillsApi.toggleApp(id, app, enabled),
    // 乐观更新：点了格子立刻翻过来，不等写完再刷新；失败时只回滚这一格。
    // 不能整份还原发起前的列表：几次开关可能同时在途（如发现页并发安装到多个应用），
    // 整份还原会把别人已成功的格子也翻回去。
    onMutate: async ({ id, app, enabled }) => {
      await queryClient.cancelQueries({ queryKey: ["skills", "installed"] });
      const skill = queryClient
        .getQueryData<InstalledSkill[]>(["skills", "installed"])
        ?.find((item) => item.id === id);
      const previous = skill
        ? Boolean((skill.apps as Partial<Record<AppId, boolean>>)[app])
        : undefined;
      setInstalledSkillApp(queryClient, id, app, enabled);
      return { previous };
    },
    onError: (_error, { id, app }, context) => {
      if (context?.previous !== undefined) {
        setInstalledSkillApp(queryClient, id, app, context.previous);
      }
    },
    // 失败也重新拉一次：后端已按自己的状态回滚，以它为准
    onSettled: () =>
      queryClient.invalidateQueries({ queryKey: ["skills", "installed"] }),
  });
}

function setInstalledSkillApp(
  queryClient: QueryClient,
  id: string,
  app: AppId,
  enabled: boolean,
) {
  queryClient.setQueryData<InstalledSkill[]>(["skills", "installed"], (list) =>
    list?.map((skill) =>
      skill.id === id
        ? { ...skill, apps: { ...skill.apps, [app]: enabled } }
        : skill,
    ),
  );
}

/** Toggle multiple Skills serially because each operation writes app files. */
export function useBulkToggleSkillApp() {
  const queryClient = useQueryClient();
  return useMutation({
    networkMode: "always",
    mutationFn: ({
      ids,
      app,
      enabled,
    }: {
      ids: string[];
      app: AppId;
      enabled: boolean;
    }) =>
      runSequentialBulkAction(ids, (id) =>
        skillsApi.toggleApp(id, app, enabled),
      ),
    onSettled: () =>
      queryClient.invalidateQueries({ queryKey: ["skills", "installed"] }),
  });
}

/**
 * 扫描未管理的 Skills
 *
 * - 传 { enabled: true }（Skill 面板挂载时）会在进入页面时自动静默扫描一次，
 *   30s 内复用结果，避免来回切页时重复磁盘 IO。
 * - 默认 enabled: false：仅订阅共享缓存（如顶栏「导入」按钮的绿点提示），
 *   不主动触发扫描。两者共用同一 queryKey，面板扫描完成后绿点会自动亮起。
 */
export function useScanUnmanagedSkills(options?: { enabled?: boolean }) {
  return useQuery({
    networkMode: "always",
    queryKey: ["skills", "unmanaged"],
    queryFn: () => skillsApi.scanUnmanaged(),
    enabled: options?.enabled ?? false,
    staleTime: 30 * 1000,
    placeholderData: keepPreviousData,
  });
}

/**
 * 从应用目录导入 Skills
 * 成功后先合并缓存，并在结束后刷新所有可能受影响的列表
 */
export function useImportSkillsFromApps() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (imports: ImportSkillSelection[]) =>
      skillsApi.importFromApps(imports),
    onSuccess: (importedSkills) => {
      queryClient.setQueryData<InstalledSkill[]>(
        ["skills", "installed"],
        (oldData) => mergeImportedSkills(oldData, importedSkills),
      );
    },
    // Import may persist Skills or auto-discovered repositories before a
    // later item fails, so refresh every affected authoritative collection.
    // 只等导入弹窗关心的两个列表：mutation 要等 onSettled 返回的 Promise
    // 才结束，「发现」重拉要从 GitHub 下载仓库，等它会让弹窗一直锁着（#7994）
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ["skills", "repos"] });
      // 导入可能新增了来源仓库。没人在看发现列表时 invalidate 不会马上重拉，
      // 置位标记让下次挂载时重新发现一次（新仓库不再显示 0 个，#9273）。
      // 代次加一：导入前开始的整体发现读的是旧仓库表，晚到不能写回本地缓存
      discoverNeedsRefresh = true;
      discoverGeneration += 1;
      void queryClient.invalidateQueries({
        queryKey: ["skills", "discoverable"],
      });
      return Promise.all([
        queryClient.invalidateQueries({ queryKey: ["skills", "installed"] }),
        queryClient.invalidateQueries({ queryKey: ["skills", "unmanaged"] }),
      ]);
    },
  });
}

/**
 * 获取仓库列表
 */
export function useSkillRepos() {
  return useQuery({
    networkMode: "always",
    queryKey: ["skills", "repos"],
    queryFn: () => skillsApi.getRepos(),
  });
}

export function useDiscoverAndAddSkillRepo() {
  const queryClient = useQueryClient();
  return useMutation({
    networkMode: "always",
    mutationFn: skillsApi.discoverAndAddRepo,
    onMutate: nextRepoMutation,
    onSuccess: async ([, discovery], repo, ctx) => {
      void queryClient.invalidateQueries({ queryKey: ["skills", "repos"] });
      if (isLatestRepoMutation(ctx)) {
        await patchRepoDiscovery(queryClient, repo, discovery, () =>
          isLatestRepoMutation(ctx),
        );
      }
    },
  });
}

const latestPreview = new Map<string, symbol>();

/** Refresh a saved source; temporary branches and disabled sources stay out of Discover. */
export function useDiscoverSkillRepo() {
  const queryClient = useQueryClient();
  return useMutation({
    networkMode: "always",
    mutationFn: async ({
      repo,
      branch,
    }: {
      repo: SkillRepo;
      branch: string;
    }) => {
      const requestSeq = discoverRequestSeq;
      const discovery = await skillsApi.discoverRepo(
        repo.owner,
        repo.name,
        true,
        branch,
        true,
      );
      return { discovery, requestSeq };
    },
    onMutate: ({ repo, branch }) => {
      const key = `${repo.owner}/${repo.name}`;
      const preview = Symbol();
      if (repo.enabled && (repo.branch.trim() || "HEAD") === branch)
        latestPreview.set(key, preview);
      return {
        key,
        seq: repoMutationSeq.get(key) ?? 0,
        tokenEpoch: discoverTokenEpoch,
        preview,
      };
    },
    onSuccess: ({ discovery, requestSeq }, { repo, branch }, ctx) => {
      const isCurrent = () =>
        isLatestRepoMutation(ctx) &&
        latestPreview.get(ctx.key) === ctx.preview &&
        requestSeq === discoverRequestSeq;
      if (discovery.failures.length || !isCurrent()) return;
      const reconcile = async () => {
        const registry = await queryClient.fetchQuery({
          queryKey: ["skills", "repos"],
          queryFn: () => skillsApi.getRepos(),
          staleTime: Infinity,
        });
        const current = registry.find(
          (item) => item.owner === repo.owner && item.name === repo.name,
        );
        if (
          !isCurrent() ||
          !current?.enabled ||
          current.branch !== repo.branch ||
          (current.branch.trim() || "HEAD") !== branch ||
          (current.host || "github.com").toLowerCase() !==
            (repo.host || "github.com").toLowerCase()
        )
          return;

        const query = queryClient.getQueryCache().find({
          queryKey: DISCOVERABLE_QUERY_KEY,
          exact: true,
        });
        if (query && query.state.fetchStatus !== "idle") {
          if (!query.promise) return;
          try {
            await query.promise;
          } catch (error) {
            if (!isCancelledError(error)) throw error;
          }
        }
        if (!isCurrent()) return;
        await patchRepoDiscovery(queryClient, current, discovery, isCurrent);
      };
      // Cache maintenance must not delay or invalidate a successful fetch.
      void reconcile().catch((error) => {
        console.warn(
          "[useDiscoverSkillRepo] Could not reconcile discovery cache",
          error,
        );
      });
    },
  });
}

/**
 * 添加仓库（也用来改启用状态：add_skill_repo 是 INSERT OR REPLACE）
 *
 * 只发现这一个仓库并合并进发现缓存，不重拉其它仓库（#1426）；停用的仓库
 * 直接从缓存里去掉。返回这个仓库的发现结果，读取单仓库失败时为 null。
 */
export function useAddSkillRepo() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (repo: SkillRepo) => {
      await skillsApi.addRepo(repo);
      // 写库后马上刷新仓库列表：勾选框读的是它，不能等下面的归档下载完
      void queryClient.invalidateQueries({ queryKey: ["skills", "repos"] });
      if (!repo.enabled) return { skills: [], failures: [] };
      try {
        const result = await skillsApi.discoverRepo(repo.owner, repo.name);
        if (!repo.branch || repo.branch.toUpperCase() === "HEAD") {
          void queryClient.invalidateQueries({ queryKey: ["skills", "repos"] });
        }
        return result;
      } catch (error) {
        console.error("[useAddSkillRepo] discover repo failed", error);
        return null;
      }
    },
    onMutate: nextRepoMutation,
    onSuccess: async (discovery, repo, ctx) => {
      if (!isLatestRepoMutation(ctx)) return;
      if (discovery) {
        await patchRepoDiscovery(queryClient, repo, discovery);
      } else {
        void queryClient.invalidateQueries({
          queryKey: DISCOVERABLE_QUERY_KEY,
        });
      }
    },
  });
}

const REPO_TOKENS_QUERY_KEY = ["skills", "repoTokens"];

/**
 * 设置了访问令牌的主机（#9666）
 */
export function useSkillRepoTokens() {
  return useQuery({
    queryKey: REPO_TOKENS_QUERY_KEY,
    queryFn: () => skillsApi.getRepoTokens(),
  });
}

/**
 * 保存或删除一台主机的访问令牌。
 *
 * 成功后重新发现一次：后端只缓存读成功的仓库，之前因为没令牌读不到的会重新下载，
 * 读成功过的仍走缓存，不会把所有仓库再下一遍。
 */
export function useSkillRepoTokenActions() {
  const queryClient = useQueryClient();
  const onSuccess = async (host: string) => {
    discoverNeedsRefresh = true;
    discoverGeneration += 1;
    discoverTokenEpoch += 1;
    await queryClient.cancelQueries({
      queryKey: DISCOVERABLE_QUERY_KEY,
      exact: true,
    });
    const dropHost = (result: SkillDiscoveryResult): SkillDiscoveryResult => ({
      skills: result.skills.filter(
        (skill) => (skill.repoHost || DEFAULT_REPO_HOST) !== host,
      ),
      failures: result.failures,
    });
    const scrubbed = queryClient.setQueryData<SkillDiscoveryResult>(
      DISCOVERABLE_QUERY_KEY,
      (old) => (old ? dropHost(old) : old),
    );
    if (scrubbed) {
      writeLocalCache(DISCOVER_CACHE_KEY, scrubbed);
    } else {
      const stored = readLocalCache<SkillDiscoveryResult>(DISCOVER_CACHE_KEY);
      if (stored) writeLocalCache(DISCOVER_CACHE_KEY, dropHost(stored));
    }
    void queryClient.invalidateQueries({ queryKey: REPO_TOKENS_QUERY_KEY });
    void queryClient.invalidateQueries({
      queryKey: DISCOVERABLE_QUERY_KEY,
      exact: true,
    });
  };
  const setToken = useMutation({
    mutationFn: ({ host, token }: { host: string; token: string }) =>
      skillsApi.setRepoToken(host, token),
    onSuccess,
  });
  const deleteToken = useMutation({
    mutationFn: (host: string) => skillsApi.deleteRepoToken(host),
    onSuccess,
  });
  return {
    setToken: (host: string, token: string) =>
      setToken.mutateAsync({ host, token }),
    deleteToken: (host: string) => deleteToken.mutateAsync(host),
  };
}

/**
 * 删除仓库
 */
export function useRemoveSkillRepo() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ owner, name }: { owner: string; name: string }) =>
      skillsApi.removeRepo(owner, name),
    onMutate: nextRepoMutation,
    onSuccess: async (_result, repo, ctx) => {
      void queryClient.invalidateQueries({ queryKey: ["skills", "repos"] });
      if (!isLatestRepoMutation(ctx)) return;
      await patchRepoDiscovery(queryClient, repo);
    },
  });
}

/**
 * 从 ZIP 文件安装 Skills
 * 成功后先合并缓存，并在结束后刷新权威列表
 */
export function useInstallSkillsFromZip() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      filePath,
      currentApp,
    }: {
      filePath: string;
      currentApp: AppId;
    }) => skillsApi.installFromZip(filePath, currentApp),
    onSuccess: (result) => {
      queryClient.setQueryData<InstalledSkill[]>(
        ["skills", "installed"],
        (oldData) => mergeImportedSkills(oldData, result.installed),
      );
    },
    // A ZIP can install multiple Skills before a later item or config sync
    // fails, so refresh even when the mutation rejects.
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: ["skills", "installed"] }),
        queryClient.invalidateQueries({ queryKey: ["skills", "unmanaged"] }),
      ]),
  });
}

// ========== 更新检测 ==========

/**
 * 检查 Skills 更新（手动触发）；结果里带着没读到的仓库
 */
export function useCheckSkillUpdates() {
  return useQuery({
    queryKey: ["skills", "updates"],
    queryFn: () => skillsApi.checkUpdates(),
    enabled: false,
    staleTime: 5 * 60 * 1000,
  });
}

export function useCheckSelectedSkillUpdates() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (ids: string[]) => skillsApi.checkUpdates(ids),
    onSuccess: (checked, ids) => {
      const updatesKey = ["skills", "updates"];
      const checkedRepos = new Set(
        queryClient
          .getQueryData<InstalledSkill[]>(["skills", "installed"])
          ?.filter(({ id }) => ids.includes(id))
          .map(({ repoOwner, repoName }) => `${repoOwner}/${repoName}`),
      );
      queryClient.setQueryData<SkillUpdateCheckResult>(
        updatesKey,
        (known) => ({
          updates: [
            ...(known?.updates ?? []).filter(({ id }) => !ids.includes(id)),
            ...checked.updates,
          ],
          failures: [
            ...(known?.failures ?? []).filter(
              ({ owner, name }) => !checkedRepos.has(`${owner}/${name}`),
            ),
            ...checked.failures,
          ],
        }),
        {
          updatedAt: queryClient.getQueryState(updatesKey)?.dataUpdatedAt ?? 0,
        },
      );
    },
  });
}

/**
 * 更新单个 Skill
 */
export function useUpdateSkill() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => skillsApi.updateSkill(id),
    onSuccess: (updatedSkill) => {
      queryClient.setQueryData<InstalledSkill[]>(
        ["skills", "installed"],
        (oldData) => {
          if (!oldData) return [updatedSkill];
          return oldData.map((s) =>
            s.id === updatedSkill.id ? updatedSkill : s,
          );
        },
      );
      queryClient.setQueryData<SkillUpdateCheckResult>(
        ["skills", "updates"],
        (oldData) => {
          if (!oldData) return oldData;
          return {
            ...oldData,
            updates: oldData.updates.filter((u) => u.id !== updatedSkill.id),
          };
        },
      );
    },
    // Updating creates an uninstall-style backup before replacing SSOT files;
    // refresh even when replacement or persistence fails later.
    // 更新会重新下载文件，原来缺文件的不再缺。
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: ["skills", "backups"] }),
        queryClient.invalidateQueries({
          queryKey: ["skills", "installed", "missing"],
        }),
      ]),
  });
}

// ========== skills.sh 搜索 ==========

/**
 * 搜索 skills.sh 公共目录
 * 同一查询 5 分钟内直接复用缓存，换查询时先保留上一次结果直到新结果返回
 */
export function useSearchSkillsSh(query: string, limit: number) {
  return useQuery({
    queryKey: ["skills", "skillssh", query, limit],
    queryFn: () => skillsApi.searchSkillsSh(query, limit),
    enabled: query.length >= 2,
    staleTime: 5 * 60 * 1000,
    placeholderData: keepPreviousData,
  });
}

// ========== 辅助类型 ==========

export type {
  InstalledSkill,
  DiscoverableSkill,
  ImportSkillSelection,
  SkillBackupEntry,
  SkillUpdateInfo,
  AppId,
};

const SKILLS_RESYNC_MUTATION_KEY = ["skills", "resyncToApps"] as const;

/**
 * 立即重新同步：按开关和当前同步方式把 Skill 重新投影到各应用目录
 */
export function useResyncSkillsToApps() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationKey: SKILLS_RESYNC_MUTATION_KEY,
    mutationFn: () => skillsApi.resyncToApps(),
    onSettled: () =>
      queryClient.invalidateQueries({ queryKey: ["skills", "installed"] }),
  });
}

/** 任一入口（⋯ 菜单或「存储与同步」对话框）的重新同步是否在进行：两处共用，避免并发重建同一目录 */
export function useIsResyncingSkills() {
  return useIsMutating({ mutationKey: SKILLS_RESYNC_MUTATION_KEY }) > 0;
}

/**
 * CC Switch 目录下放 Skill 主副本的真实路径（改过配置目录就是改后的）
 */
export function useCcSwitchSkillsDir(enabled = true) {
  return useQuery({
    queryKey: ["skills", "ccSwitchDir"],
    queryFn: () => skillsApi.getCcSwitchSkillsDir(),
    enabled,
    staleTime: Infinity,
  });
}
