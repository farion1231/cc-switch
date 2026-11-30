import React, { useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useTranslation } from "react-i18next";
import {
  ChevronDown,
  ChevronRight,
  Download,
  ExternalLink,
  Loader2,
  RefreshCw,
} from "lucide-react";
import { toast } from "@/lib/toast";
import { settingsApi } from "@/lib/api";
import { Button } from "@/components/ui/button";
import { HelpTip } from "@/components/ui/help-tip";
import { Notice } from "@/components/ui/notice";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { HoverTip } from "@/components/ui/hover-tip";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import {
  useAddSkillRepo,
  useDiscoverableSkills,
  useDiscoverableSkillsFailures,
  useInstallSkill,
  useInstalledSkills,
  useRefreshDiscoverableSkills,
  useRemoveSkillRepo,
  useSearchSkillsSh,
  useSkillRepos,
} from "@/hooks/useSkills";
import type { AppId } from "@/lib/api/types";
import type {
  DiscoverableSkill,
  InstalledSkill,
  SkillRepo,
  SkillRepoFailure,
  SkillsShDiscoverableSkill,
} from "@/lib/api/skills";
import {
  formatSkillError,
  parseSkillError,
  skillErrorReason,
} from "@/lib/errors/skillErrorParser";
import { cn } from "@/lib/utils";
import { MatrixSearch } from "@/components/mcp/AppMatrix";
import { CHECKBOX_CLASS, V7Dialog } from "@/components/mcp/formBits";
import { DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { countRepoSkills, displayRepoBranch } from "./RepoManagerPanel";
import { describeRepoFailures, repoFailureKey } from "./repoFailures";
import { GITHUB_HOST, repoWebUrl } from "./repoUrl";
import { APP_IDS_WITH } from "@/config/appSpecs";

/** 发现列表每行高度（h-14），虚拟化按这个算 */
const ROW_HEIGHT = 56;
export type SkillsPageSource = "repos" | "skillssh";

type InstallRunner = <T extends { id: string }>(
  install: (firstApp: AppId) => Promise<T[]>,
  apps?: AppId[],
) => Promise<{
  installed: T[];
  failures: Array<{ id: string; app: AppId; error: unknown }>;
}>;

const SKILLSSH_PAGE_SIZE = 20;
const REGISTRY_ALIAS_ID_PREFIX = "alias:skills.sh:";
const POPOVER_CLASS =
  "z-[110] rounded-panel border border-border bg-surface p-1 text-fg-1 shadow-v7-md outline-none";

/** 仓库的增删和停用（发现段的「仓库」弹层和仓库管理抽屉共用） */
export function useSkillRepoActions() {
  const { t } = useTranslation();
  const addRepoMutation = useAddSkillRepo();
  const removeRepoMutation = useRemoveSkillRepo();

  const addRepo = async (repo: SkillRepo) => {
    const discovery = await addRepoMutation.mutateAsync(repo);
    // 已入库但没读到（下载失败、不是压缩包…）：别报「识别到 0 个」，把原因说出来（#9812）
    const failures = discovery?.failures ?? [];
    if (failures.length > 0) {
      toast.warning(
        t("skillsPage.repoFail.title", {
          count: failures.length,
          repos: describeRepoFailures(failures, t),
        }),
        { closeButton: true },
      );
      return;
    }
    toast.success(
      t("skills.repo.addSuccess", {
        owner: repo.owner,
        name: repo.name,
        count: discovery?.skills.length ?? 0,
      }),
      { closeButton: true },
    );
  };

  const removeRepo = async (owner: string, name: string) => {
    try {
      await removeRepoMutation.mutateAsync({ owner, name });
      toast.success(t("skills.repo.removeSuccess", { owner, name }), {
        closeButton: true,
      });
    } catch (error) {
      toast.error(t("common.error"), { description: String(error) });
    }
  };

  /** 勾掉 = 停用：add_skill_repo 是 INSERT OR REPLACE，带 enabled=false 写回即可 */
  const setRepoEnabled = async (repo: SkillRepo, enabled: boolean) => {
    try {
      await addRepoMutation.mutateAsync({ ...repo, enabled });
    } catch (error) {
      toast.error(t("common.error"), { description: String(error) });
    }
  };

  return { addRepo, removeRepo, setRepoEnabled };
}

interface SkillsPageProps {
  /**
   * 「已安装 / 发现」页签（由外层渲染，两段共用一条页签行）；
   * 传入的内容放在页签行右侧（安装到、搜索）。
   */
  renderViewTabs: (trailing: React.ReactNode) => React.ReactNode;
  visibleAppIds: AppId[];
  installTargets: AppId[];
  onInstallTargetsChange: (apps: AppId[]) => void;
  installTo: InstallRunner;
  /** 「已安装 · 3 个应用 ›」：切到已安装段并定位到那一行 */
  onShowInstalled: (skillId: string) => void;
  onOpenRepoManager: () => void;
  /** 安装后有应用没能启用：交给已安装段标 ⚠ */
  onEnableFailures: (
    failures: Array<{ id: string; app: AppId; error: unknown }>,
  ) => void;
  initialQuery?: string;
}

interface DiscoverRow {
  key: string;
  name: string;
  directory: string;
  description: string;
  repoOwner: string;
  repoName: string;
  installs?: number;
  skill: DiscoverableSkill;
}

/** 发现行的文档地址：优先 SKILL.md 所在目录，缺省回落到仓库首页 */
function discoverDocsUrl(row: DiscoverRow): string | undefined {
  if (row.skill.readmeUrl) return row.skill.readmeUrl;
  if (row.repoOwner && row.repoName) {
    return repoWebUrl({
      host: row.skill.repoHost,
      owner: row.repoOwner,
      name: row.repoName,
    });
  }
  return undefined;
}

function directoryLeaf(directory: string) {
  return directory.split(/[/\\]/).pop() ?? "";
}

function installedKey(
  directory: string,
  owner?: string,
  name?: string,
  host?: string,
) {
  const repo = owner && name ? `${host || GITHUB_HOST}/${owner}/${name}` : "";
  return `${directoryLeaf(directory).toLowerCase()}:${repo.toLowerCase()}`;
}

function repoSourceKey({
  repoHost,
  repoOwner,
  repoName,
}: InstalledSkill | DiscoverableSkill) {
  return repoOwner && repoName
    ? `${repoHost || GITHUB_HOST}/${repoOwner}/${repoName}`.toLowerCase()
    : "";
}

function provisionalLockImport(skill: InstalledSkill, path?: string) {
  return (
    !skill.repoHost &&
    skill.id.toLowerCase() ===
      `${skill.repoOwner}/${skill.repoName}:${skill.directory}`.toLowerCase() &&
    (!path || path === `${skill.directory}/SKILL.md`)
  );
}

function sourceManifestPath({
  readmeUrl,
  repoOwner,
  repoName,
  repoBranch,
  repoHost,
}: InstalledSkill | DiscoverableSkill): string | undefined {
  if (!readmeUrl || !repoOwner || !repoName) return undefined;
  const repo = repoWebUrl({ host: repoHost, owner: repoOwner, name: repoName });
  for (const marker of ["blob", "tree", "-/blob", "-/tree", "src/branch"]) {
    const prefix = `${repo}/${marker}/${repoBranch ?? "HEAD"}/`;
    if (!readmeUrl.startsWith(prefix)) continue;
    const path = readmeUrl.slice(prefix.length);
    if (path === "SKILL.md" || path.endsWith("/SKILL.md")) return path;
  }
  return undefined;
}

function discoveryManifestPath(skill: DiscoverableSkill) {
  return (
    sourceManifestPath(skill) ??
    `${skill.directory.replace(/\\/g, "/")}/SKILL.md`
  );
}

function registryManifestPath(
  row: DiscoverableSkill,
  repoSkills: DiscoverableSkill[],
) {
  const explicit = sourceManifestPath(row);
  if (explicit) return explicit;
  const direct = `${row.directory}/SKILL.md`;
  const paths = repoSkills.map(discoveryManifestPath);
  if (paths.includes(direct)) return direct;
  const directory = row.directory.toLowerCase();
  const leafPaths = paths.filter(
    (path) =>
      path !== "SKILL.md" &&
      directoryLeaf(path.slice(0, -"/SKILL.md".length)).toLowerCase() ===
        directory,
  );
  if (leafPaths.length > 0)
    return leafPaths.length === 1 ? leafPaths[0] : undefined;
  const metadataPaths = repoSkills
    .filter((skill) => skill.name.trim().toLowerCase() === directory)
    .map(discoveryManifestPath);
  if (metadataPaths.length > 0) {
    return metadataPaths.length === 1 ? metadataPaths[0] : undefined;
  }
  return paths.includes("SKILL.md") ? "SKILL.md" : undefined;
}

function formatInstalls(count: number, locale: string): string {
  try {
    return new Intl.NumberFormat(locale, {
      notation: "compact",
      maximumFractionDigits: 1,
    }).format(count);
  } catch {
    return String(count);
  }
}

/**
 * Skills 的「发现」段：仓库 / skills.sh 两个来源，结果是行列表；显式「安装到」哪些应用。
 */
export function SkillsPage({
  renderViewTabs,
  visibleAppIds,
  installTargets,
  onInstallTargetsChange,
  installTo,
  onShowInstalled,
  onOpenRepoManager,
  onEnableFailures,
  initialQuery = "",
}: SkillsPageProps) {
  const { t, i18n } = useTranslation();
  const [source, setSource] = useState<SkillsPageSource>("repos");
  const [query, setQuery] = useState(initialQuery);
  const [statusFilter, setStatusFilter] = useState<"all" | "uninstalled">(
    "all",
  );
  const [skillsShQuery, setSkillsShQuery] = useState("");
  const [skillsShOffset, setSkillsShOffset] = useState(0);
  const [accumulated, setAccumulated] = useState<SkillsShDiscoverableSkill[]>(
    [],
  );
  const [installing, setInstalling] = useState<Set<string>>(new Set());
  const [aliasDialog, setAliasDialog] = useState<{
    row: DiscoverRow;
    directory: string;
    owner?: InstalledSkill;
    suggestedAlias?: string;
    value: string;
  } | null>(null);
  const [failed, setFailed] = useState<Record<string, string>>({});

  const {
    data: discoverable,
    isLoading: loadingDiscoverable,
    isFetching: fetchingDiscoverable,
    isError: discoverError,
    error: discoverErrorValue,
  } = useDiscoverableSkills();
  const refreshDiscoverable = useRefreshDiscoverableSkills();
  const { data: repoFailures = [] } = useDiscoverableSkillsFailures();
  const { data: installedSkills = [] } = useInstalledSkills();
  const {
    data: repos = [],
    isLoading: loadingRepos,
    refetch: refetchRepos,
  } = useSkillRepos();
  const {
    data: skillsShResult,
    isLoading: loadingSkillsSh,
    isFetching: fetchingSkillsSh,
    isPlaceholderData: placeholderSkillsSh,
    isError: skillsShError,
    refetch: refetchSkillsSh,
  } = useSearchSkillsSh(skillsShQuery, SKILLSSH_PAGE_SIZE, skillsShOffset);
  const installMutation = useInstallSkill();
  const { setRepoEnabled } = useSkillRepoActions();

  useEffect(() => {
    if (skillsShResult && !placeholderSkillsSh) {
      setAccumulated((prev) =>
        skillsShOffset === 0
          ? skillsShResult.skills
          : [...prev, ...skillsShResult.skills],
      );
    }
  }, [skillsShResult, skillsShOffset, placeholderSkillsSh]);

  // 没配置任何仓库时直接看 skills.sh；仓库读出来是空的仍留在仓库，方便重试
  const effectiveSource: SkillsPageSource =
    source === "repos" && !loadingRepos && repos.length === 0
      ? "skillssh"
      : source;
  const isSkillsSh = effectiveSource === "skillssh";
  const enabledRepos = repos.filter((repo) => repo.enabled);

  const submitSkillsSh = () => {
    const trimmed = query.trim();
    if (trimmed.length < 2) return;
    if (trimmed === skillsShQuery && skillsShOffset === 0) return;
    setSkillsShOffset(0);
    setAccumulated([]);
    setSkillsShQuery(trimmed);
  };

  // 第一页失败时 query key 没变，光把 offset 设回 0 什么都不会发生，要显式重新请求
  const retrySkillsSh = () => {
    setAccumulated([]);
    if (skillsShOffset === 0) {
      void refetchSkillsSh();
    } else {
      setSkillsShOffset(0);
    }
  };

  // ─── 已安装 / 目录名占用 ────────────────────────────────────────────
  const installedByKey = useMemo(() => {
    const map = new Map<string, { skill: InstalledSkill; source?: string }[]>();
    for (const skill of installedSkills) {
      const source = sourceManifestPath(skill);
      const sourceDirectory =
        source === "SKILL.md"
          ? skill.repoName
          : source?.slice(0, -"/SKILL.md".length);
      const key = installedKey(
        sourceDirectory ?? skill.directory,
        skill.repoOwner,
        skill.repoName,
        skill.repoHost,
      );
      const matches = map.get(key);
      if (matches) matches.push({ skill, source });
      else map.set(key, [{ skill, source }]);
    }
    return map;
  }, [installedSkills]);

  const installedByDir = useMemo(() => {
    const map = new Map<string, InstalledSkill>();
    for (const skill of installedSkills) {
      map.set(skill.directory.toLowerCase(), skill);
    }
    return map;
  }, [installedSkills]);

  const enabledAppCount = (skill: InstalledSkill) =>
    APP_IDS_WITH.skills.filter((app) => skill.apps[app]).length;

  const sourceLabel = (skill: InstalledSkill) =>
    skill.repoOwner && skill.repoName
      ? `${skill.repoOwner}/${skill.repoName}`
      : t("skillsPage.source.local");

  // ─── 行数据 ─────────────────────────────────────────────────────────
  const repoRows: DiscoverRow[] = useMemo(
    () =>
      (discoverable ?? []).map((skill) => ({
        key: skill.key,
        name: skill.name,
        directory: skill.directory,
        description: skill.description,
        repoOwner: skill.repoOwner,
        repoName: skill.repoName,
        skill,
      })),
    [discoverable],
  );

  const skillsShRows: DiscoverRow[] = useMemo(
    () =>
      accumulated.map((item) => ({
        key: item.key,
        name: item.name,
        directory: item.directory,
        description: "",
        repoOwner: item.repoOwner,
        repoName: item.repoName,
        installs: item.installs,
        skill: {
          key: item.key,
          name: item.name,
          description: "",
          directory: item.directory,
          repoOwner: item.repoOwner,
          repoName: item.repoName,
          repoBranch: item.repoBranch,
          readmeUrl: item.readmeUrl,
        },
      })),
    [accumulated],
  );

  const discoverableByRepo = useMemo(() => {
    const map = new Map<string, DiscoverableSkill[]>();
    for (const skill of discoverable ?? []) {
      const key = repoSourceKey(skill);
      const matches = map.get(key);
      if (matches) matches.push(skill);
      else map.set(key, [skill]);
    }
    return map;
  }, [discoverable]);

  const statusOf = (row: DiscoverRow) => {
    const key = installedKey(
      row.directory,
      row.repoOwner,
      row.repoName,
      row.skill.repoHost,
    );
    const candidates = installedByKey.get(key);
    const repoKey = repoSourceKey(row.skill);
    const repoSkills = discoverableByRepo.get(repoKey) ?? [];
    const path = isSkillsSh
      ? registryManifestPath(row.skill, repoSkills)
      : discoveryManifestPath(row.skill);
    const matchingRegistryEntry = isSkillsSh
      ? installedSkills.find(
          (skill) =>
            (skill.id === row.key ||
              skill.id === `${REGISTRY_ALIAS_ID_PREFIX}${row.key}`) &&
            repoSourceKey(skill) === repoKey,
        )
      : undefined;
    const discoveredId = isSkillsSh
      ? repoSkills.find((skill) => discoveryManifestPath(skill) === path)
          ?.installedId
      : row.skill.installedId;
    const matchingDiscoveryEntry = discoveredId
      ? installedSkills.find(
          (skill) =>
            skill.id === discoveredId &&
            repoSourceKey(skill) === repoKey &&
            provisionalLockImport(skill, sourceManifestPath(skill)),
        )
      : undefined;
    const matchingPath = path
      ? installedSkills.find(
          (skill) =>
            repoSourceKey(skill) === repoKey &&
            !provisionalLockImport(skill, path) &&
            sourceManifestPath(skill) === path,
        )
      : undefined;
    const installed =
      matchingRegistryEntry ??
      matchingDiscoveryEntry ??
      matchingPath ??
      (isSkillsSh &&
      repoSkills.length === 0 &&
      candidates?.length === 1 &&
      !candidates[0].skill.id.startsWith(REGISTRY_ALIAS_ID_PREFIX) &&
      !provisionalLockImport(candidates[0].skill, candidates[0].source)
        ? candidates[0].skill
        : undefined);
    if (installed) return { kind: "installed" as const, skill: installed };
    const dir = directoryLeaf(row.directory).toLowerCase();
    const owner = installedByDir.get(dir);
    if (owner) return { kind: "conflict" as const, skill: owner };
    return { kind: "available" as const };
  };

  const normalizedQuery = query.trim().toLowerCase();
  const visibleRows = isSkillsSh
    ? skillsShRows
    : repoRows.filter((row) => {
        if (
          statusFilter === "uninstalled" &&
          statusOf(row).kind === "installed"
        )
          return false;
        if (!normalizedQuery) return true;
        return [
          row.name,
          row.directory,
          row.description,
          `${row.repoOwner}/${row.repoName}`,
        ].some((value) => value?.toLowerCase().includes(normalizedQuery));
      });

  // 列表虚拟化：几个仓库加起来上千行，只渲染可视区域和前后各几行（每行固定 56）
  const listScrollRef = useRef<HTMLDivElement>(null);
  const rowVirtualizer = useVirtualizer({
    count: visibleRows.length,
    getScrollElement: () => listScrollRef.current,
    estimateSize: () => ROW_HEIGHT,
    getItemKey: (index) => visibleRows[index]?.key ?? index,
    overscan: 8,
  });

  // ─── 安装 ───────────────────────────────────────────────────────────
  const names = (apps: AppId[]) =>
    apps.map((app) => APP_DISPLAY_NAME[app]).join(t("mcpPage.listSeparator"));

  const handleInstall = async (row: DiscoverRow, alias?: string) => {
    if (installing.has(row.key)) return;
    setInstalling((prev) => new Set(prev).add(row.key));
    setFailed((prev) => {
      const next = { ...prev };
      delete next[row.key];
      return next;
    });
    try {
      const { installed, failures } = await installTo(async (firstApp) => [
        await installMutation.mutateAsync({
          skill: row.skill,
          currentApp: firstApp,
          ...(alias !== undefined ? { alias } : {}),
        }),
      ]);
      setAliasDialog((dialog) => (dialog?.row.key === row.key ? null : dialog));
      toast.success(
        t("skillsPage.toast.installed", {
          name: installed[0].name,
          apps: names(installTargets),
        }),
        { closeButton: true },
      );
      if (failures.length) {
        onEnableFailures(failures);
        toast.warning(
          t("skillsPage.toast.enableFailed", {
            apps: names(failures.map((failure) => failure.app)),
          }),
          { closeButton: true },
        );
      }
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      const parsed = parseSkillError(message);
      if (parsed?.code === "SKILL_ALIAS_REQUIRED") {
        setAliasDialog({
          row,
          directory: parsed.context.directory,
          suggestedAlias: parsed.context.alias,
          value: "",
        });
        return;
      }
      const { title, description } = formatSkillError(
        message,
        t,
        "skills.installFailed",
      );
      setFailed((prev) => ({ ...prev, [row.key]: description || title }));
    } finally {
      setInstalling((prev) => {
        const next = new Set(prev);
        next.delete(row.key);
        return next;
      });
    }
  };

  const reload = () => {
    void refreshDiscoverable();
    void refetchRepos();
  };

  // ─── 渲染 ───────────────────────────────────────────────────────────
  const installToLabel =
    installTargets.length <= 2
      ? names(installTargets)
      : t("skillsPage.installTo.many", {
          first: APP_DISPLAY_NAME[installTargets[0]],
          count: installTargets.length,
        });

  const loadingList = isSkillsSh
    ? (loadingSkillsSh || fetchingSkillsSh) && accumulated.length === 0
    : loadingDiscoverable || (fetchingDiscoverable && !discoverable?.length);

  const hasMoreSkillsSh =
    isSkillsSh &&
    skillsShResult &&
    accumulated.length < skillsShResult.totalCount;

  const renderEmpty = () => {
    let title = "";
    let body = "";
    let buttons: Array<{ label: string; onClick: () => void }> = [];
    if (isSkillsSh) {
      if (skillsShQuery.length < 2) {
        body = t("skillsPage.discover.skillsShHint");
      } else if (skillsShError) {
        title = t("skills.skillssh.error");
        buttons = [{ label: t("common.retry"), onClick: retrySkillsSh }];
      } else {
        title = t("skillsPage.discover.skillsShNone", { query: skillsShQuery });
      }
    } else if (discoverError) {
      title = t("skillsPage.discover.loadFailed");
      body = String(discoverErrorValue ?? "");
      buttons = [
        { label: t("common.retry"), onClick: reload },
        {
          label: t("skillsPage.discover.manageRepos"),
          onClick: onOpenRepoManager,
        },
      ];
    } else if (repoRows.length === 0) {
      // 后端逐仓库报告了失败：如实写哪些没读到、为什么；否则是读到了但里面没有 Skill
      title =
        repoFailures.length > 0
          ? t("skillsPage.discover.loadFailed")
          : t("skillsPage.discover.noneRead");
      body =
        repoFailures.length > 0
          ? t("skillsPage.repoFail.title", {
              count: repoFailures.length,
              repos: describeRepoFailures(repoFailures, t),
            })
          : t("skillsPage.discover.noneReadBody", {
              count: enabledRepos.length,
            });
      buttons = [
        { label: t("common.retry"), onClick: reload },
        {
          label: t("skillsPage.discover.manageRepos"),
          onClick: onOpenRepoManager,
        },
      ];
    } else if (statusFilter === "uninstalled" && !normalizedQuery) {
      title = t("skillsPage.discover.allInstalled");
      buttons = [
        {
          label: t("skillsPage.discover.showAll"),
          onClick: () => setStatusFilter("all"),
        },
      ];
    } else {
      title = t("skillsPage.noMatch", { query: query.trim() });
      buttons = [
        {
          label: t("mcpPage.clearSearch"),
          onClick: () => {
            setQuery("");
            setStatusFilter("all");
          },
        },
      ];
    }
    return (
      <div className="flex flex-col items-center gap-2 px-6 py-10 text-center">
        {title && <h2 className="m-0 text-section">{title}</h2>}
        {body && (
          <p className="m-0 max-w-[460px] text-body text-fg-2">{body}</p>
        )}
        {buttons.length > 0 && (
          <div className="flex flex-wrap justify-center gap-2 pt-1">
            {buttons.map((button) => (
              <Button
                key={button.label}
                type="button"
                variant="neutral"
                size="regular"
                onClick={button.onClick}
              >
                {button.label}
              </Button>
            ))}
          </div>
        )}
      </div>
    );
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {/* 页签行在外层（UnifiedSkillsPanel），这里只把右侧控件交出去 */}
      {renderViewTabs(
        // 和「已安装」同一套：搜索框 + 去远端拉最新的文字按钮
        <div className="flex min-w-0 items-center gap-2">
          <MatrixSearch
            className="w-[280px] min-w-[160px] shrink"
            inputId="sk-discover-search"
            value={query}
            onValueChange={setQuery}
            onEnter={isSkillsSh ? submitSkillsSh : undefined}
            placeholder={
              isSkillsSh
                ? t("skillsPage.discover.skillsShPlaceholder")
                : t("skillsPage.discover.searchPlaceholder")
            }
            ariaLabel={
              isSkillsSh
                ? t("skillsPage.discover.skillsShAria")
                : t("skillsPage.discover.searchAria")
            }
            status={
              normalizedQuery && !isSkillsSh
                ? t("appMatrix.found", { count: visibleRows.length })
                : ""
            }
          />
          {!isSkillsSh && (
            <Button
              type="button"
              variant="quiet"
              size="regular"
              className="shrink-0"
              disabled={fetchingDiscoverable}
              onClick={reload}
            >
              <RefreshCw
                className={cn(
                  "h-4 w-4",
                  fetchingDiscoverable && "animate-spin",
                )}
                strokeWidth={2}
              />
              {t("skillsPage.discover.reload")}
            </Button>
          )}
        </div>,
      )}

      {/* 部分仓库没读到：列表照常显示读到的，横幅如实说哪些没读到。全部没读到时由空状态说明。 */}
      {!isSkillsSh && repoFailures.length > 0 && repoRows.length > 0 && (
        <div className="px-6 pt-3">
          <Notice
            tone="warning"
            title={t("skillsPage.repoFail.title", {
              count: repoFailures.length,
              repos: describeRepoFailures(repoFailures, t),
            })}
            actions={
              <Button
                type="button"
                variant="neutral"
                size="compact"
                disabled={fetchingDiscoverable}
                onClick={reload}
              >
                {t("common.retry")}
              </Button>
            }
          >
            {t("skillsPage.repoFail.discoverBody")}
          </Notice>
        </div>
      )}

      <div className="flex min-h-0 flex-1 flex-col px-6 pb-5 pt-3">
        <div className="flex min-h-0 flex-col overflow-hidden rounded-panel border border-border bg-surface">
          {/* 表头和「已安装」对齐：左边筛选，右边装到哪些应用（对应已安装的应用列） */}
          <div className="flex h-11 shrink-0 items-center gap-2 border-b border-border bg-subtle px-2">
            <SegmentedControl<SkillsPageSource>
              aria-label={t("skillsPage.discover.sourceAria")}
              size="sm"
              value={effectiveSource}
              onValueChange={setSource}
              items={[
                {
                  value: "repos",
                  label: t("skillsPage.discover.sourceRepos", {
                    count: enabledRepos.length,
                  }),
                },
                {
                  value: "skillssh",
                  label: "skills.sh",
                },
              ]}
            />
            {!isSkillsSh && (
              <>
                <RepoPopover
                  repos={repos}
                  discoverable={discoverable ?? []}
                  failures={repoFailures}
                  onToggle={setRepoEnabled}
                  onManage={onOpenRepoManager}
                />
                <label className="flex h-7 shrink-0 cursor-pointer items-center gap-2 rounded-control px-2 text-body text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1">
                  <input
                    type="checkbox"
                    className={CHECKBOX_CLASS}
                    checked={statusFilter === "uninstalled"}
                    onChange={(event) =>
                      setStatusFilter(
                        event.target.checked ? "uninstalled" : "all",
                      )
                    }
                  />
                  {t("skillsPage.discover.onlyUninstalled")}
                </label>
              </>
            )}
            <div className="flex-1" />
            <InstallToPopover
              label={installToLabel}
              fullLabel={t("skillsPage.installTo.button", {
                apps: names(installTargets),
              })}
              visibleAppIds={visibleAppIds}
              targets={installTargets}
              onChange={onInstallTargetsChange}
            />
          </div>
          <div
            ref={listScrollRef}
            className="min-h-0 overflow-auto scroll-stable"
          >
            {loadingList ? (
              <div className="flex items-center justify-center gap-2 py-16 text-body text-fg-2">
                <Loader2 className="h-4 w-4 animate-spin" />
                {isSkillsSh
                  ? t("skills.skillssh.loading")
                  : t("skills.loading")}
              </div>
            ) : visibleRows.length === 0 ? (
              renderEmpty()
            ) : (
              <ul
                aria-label={t("skillsPage.discover.listLabel")}
                className="relative m-0 min-w-[520px] list-none p-0"
                style={{ height: rowVirtualizer.getTotalSize() }}
              >
                {rowVirtualizer.getVirtualItems().map((item) => {
                  const index = item.index;
                  const row = visibleRows[index];
                  const status = statusOf(row);
                  const isInstalling = installing.has(row.key);
                  const failure = failed[row.key];
                  const line2Id = `sk-d-${index}-line2`;
                  const repo = `${row.repoOwner}/${row.repoName}`;
                  const docsUrl = discoverDocsUrl(row);
                  return (
                    <li
                      key={item.key}
                      aria-setsize={visibleRows.length}
                      aria-posinset={index + 1}
                      className={cn(
                        "absolute inset-x-0 top-0 flex h-14 items-center gap-3 pe-3 ps-4",
                        index > 0 && "border-t border-border",
                      )}
                      style={{ transform: `translateY(${item.start}px)` }}
                    >
                      <div className="flex min-w-0 flex-1 flex-col">
                        <div className="flex min-w-0 items-center gap-1.5">
                          <span className="min-w-0 truncate text-body font-medium">
                            {row.name}
                          </span>
                          {!isSkillsSh && (
                            <span
                              title={repo}
                              className="min-w-0 shrink truncate font-mono text-caption text-fg-3"
                            >
                              {repo}
                            </span>
                          )}
                          {typeof row.installs === "number" && (
                            <span
                              className="inline-flex shrink-0 items-center gap-0.5 text-caption text-fg-2"
                              title={t("skills.skillssh.installs", {
                                count: row.installs,
                              })}
                            >
                              <Download
                                aria-hidden="true"
                                className="h-3 w-3"
                                strokeWidth={2}
                              />
                              {formatInstalls(row.installs, i18n.language)}
                            </span>
                          )}
                        </div>
                        <span
                          id={line2Id}
                          className={cn(
                            "truncate text-caption",
                            failure ? "text-danger-text" : "text-fg-2",
                          )}
                          title={failure ?? row.description}
                        >
                          {failure
                            ? t("skillsPage.discover.installFailed", {
                                reason: failure,
                              })
                            : isSkillsSh
                              ? `skills.sh · ${repo}`
                              : row.description}
                        </span>
                      </div>
                      <div className="flex max-w-[180px] shrink-0 justify-end">
                        {status.kind === "installed" ? (
                          <button
                            type="button"
                            onClick={() => onShowInstalled(status.skill.id)}
                            aria-label={t("skillsPage.discover.installedAria", {
                              name: row.name,
                              count: enabledAppCount(status.skill),
                            })}
                            className="inline-flex h-7 items-center gap-0.5 rounded-control px-2 text-body text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1"
                          >
                            {t("skillsPage.discover.installed")}
                            <ChevronRight
                              className="h-3.5 w-3.5"
                              strokeWidth={2}
                            />
                          </button>
                        ) : isInstalling ? (
                          <Button
                            type="button"
                            variant="neutral"
                            size="compact"
                            aria-disabled="true"
                            aria-label={t(
                              "skillsPage.discover.installingAria",
                              {
                                name: row.name,
                              },
                            )}
                            className="cursor-not-allowed ps-2.5"
                          >
                            <Loader2 className="h-3.5 w-3.5 animate-spin" />
                            {t("skillsPage.discover.installing")}
                          </Button>
                        ) : (
                          <Button
                            type="button"
                            variant="neutral"
                            size="compact"
                            disabled={!row.repoOwner}
                            aria-label={
                              status.kind === "conflict"
                                ? t("skillsPage.alias.title")
                                : failure
                                  ? t("skillsPage.discover.retryAria", {
                                      name: row.name,
                                    })
                                  : t("skillsPage.discover.installAria", {
                                      name: row.name,
                                    })
                            }
                            aria-describedby={failure ? line2Id : undefined}
                            onClick={() => {
                              if (status.kind === "conflict") {
                                setAliasDialog({
                                  row,
                                  owner: status.skill,
                                  directory: status.skill.directory,
                                  value: "",
                                });
                              } else {
                                void handleInstall(row);
                              }
                            }}
                          >
                            {status.kind === "conflict"
                              ? t("skillsPage.alias.title")
                              : failure
                                ? t("common.retry")
                                : t("skills.install")}
                          </Button>
                        )}
                      </div>
                      {docsUrl ? (
                        <HoverTip content={t("mcpPage.openDocs")}>
                          <Button
                            type="button"
                            variant="quiet"
                            size="icon-compact"
                            className="shrink-0"
                            aria-label={t("mcpPage.openDocs")}
                            onClick={() =>
                              void settingsApi
                                .openExternal(docsUrl)
                                .catch(() => undefined)
                            }
                          >
                            <ExternalLink
                              className="h-[15px] w-[15px]"
                              strokeWidth={1.5}
                            />
                          </Button>
                        </HoverTip>
                      ) : (
                        <span aria-hidden="true" className="w-7 shrink-0" />
                      )}
                    </li>
                  );
                })}
              </ul>
            )}
          </div>
        </div>
        {isSkillsSh && accumulated.length > 0 && (
          <div className="mt-3 flex shrink-0 flex-col items-center gap-2">
            {hasMoreSkillsSh && (
              <Button
                type="button"
                variant="neutral"
                size="compact"
                disabled={fetchingSkillsSh}
                onClick={() =>
                  setSkillsShOffset((prev) => prev + SKILLSSH_PAGE_SIZE)
                }
              >
                {fetchingSkillsSh && (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                )}
                {t("skills.skillssh.loadMore")}
              </Button>
            )}
            <span className="text-caption text-fg-3">
              {t("skills.skillssh.poweredBy")}
            </span>
          </div>
        )}
      </div>
      {aliasDialog && (
        <V7Dialog
          open
          width={440}
          onOpenChange={(open) => {
            if (!open && !installing.has(aliasDialog.row.key))
              setAliasDialog(null);
          }}
        >
          <div className="flex flex-col gap-1">
            <DialogTitle className="text-section">
              {t("skillsPage.alias.title")}
            </DialogTitle>
            <DialogDescription className="text-caption text-fg-2">
              {aliasDialog.owner
                ? t("skillsPage.discover.dirTaken", {
                    name: aliasDialog.owner.name,
                    source: sourceLabel(aliasDialog.owner),
                  })
                : t("skillsPage.alias.directoryTaken", {
                    directory: aliasDialog.directory,
                  })}
            </DialogDescription>
          </div>
          <form
            className="flex flex-col gap-3"
            onSubmit={(event) => {
              event.preventDefault();
              void handleInstall(aliasDialog.row, aliasDialog.value.trim());
            }}
          >
            <label className="flex flex-col gap-1 text-body">
              {t("skillsPage.alias.label")}
              <Input
                value={aliasDialog.value}
                placeholder={aliasDialog.suggestedAlias}
                disabled={installing.has(aliasDialog.row.key)}
                maxLength={64}
                aria-describedby="skill-alias-description skill-alias-references"
                onChange={(event) =>
                  setAliasDialog({ ...aliasDialog, value: event.target.value })
                }
              />
            </label>
            <p
              id="skill-alias-description"
              className="m-0 text-caption text-fg-2"
            >
              {t("skillsPage.alias.description")}
            </p>
            <p
              id="skill-alias-references"
              className="m-0 text-caption text-fg-2"
            >
              {t("skillsPage.alias.references", {
                name: aliasDialog.directory,
                qualified: `${aliasDialog.row.repoName}:${aliasDialog.directory}`,
              })}
            </p>
            {failed[aliasDialog.row.key] && (
              <p role="alert" className="m-0 text-caption text-danger-text">
                {failed[aliasDialog.row.key]}
              </p>
            )}
            <div className="flex justify-end gap-2">
              <Button
                type="button"
                variant="neutral"
                disabled={installing.has(aliasDialog.row.key)}
                onClick={() => setAliasDialog(null)}
              >
                {t("common.cancel")}
              </Button>
              <Button
                type="submit"
                disabled={installing.has(aliasDialog.row.key)}
              >
                {t("skills.install")}
              </Button>
            </div>
          </form>
        </V7Dialog>
      )}
    </div>
  );
}

// ─── 「安装到」弹层 ──────────────────────────────────────────────────────
function InstallToPopover({
  label,
  fullLabel,
  visibleAppIds,
  targets,
  onChange,
}: {
  label: string;
  fullLabel: string;
  visibleAppIds: AppId[];
  targets: AppId[];
  onChange: (apps: AppId[]) => void;
}) {
  const { t } = useTranslation();
  const apps = APP_IDS_WITH.skills.filter((app) => visibleAppIds.includes(app));
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button
          type="button"
          variant="neutral"
          size="compact"
          title={fullLabel}
          className="min-w-0 shrink pe-2.5"
        >
          <span className="min-w-0 truncate">
            {t("skillsPage.installTo.prefix")}
            {label}
          </span>
          <ChevronDown className="h-3.5 w-3.5 shrink-0" strokeWidth={2} />
        </Button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        sideOffset={6}
        collisionPadding={8}
        className={cn(POPOVER_CLASS, "flex w-[280px] flex-col gap-2.5 p-3")}
      >
        <div className="flex items-center gap-0.5">
          <h3 className="m-0 text-caption font-semibold text-fg-2">
            {t("skillsPage.installTo.title")}
          </h3>
          <HelpTip title={t("skillsPage.installTo.helpTitle")}>
            {t("skillsPage.installTo.help")}
          </HelpTip>
        </div>
        <div className="grid grid-cols-2 gap-x-3 gap-y-2">
          {apps.map((app) => {
            const checked = targets.includes(app);
            return (
              <label
                key={app}
                className="flex h-6 cursor-pointer items-center gap-2 text-body"
              >
                <input
                  type="checkbox"
                  className={CHECKBOX_CLASS}
                  checked={checked}
                  onChange={(event) => {
                    const next = event.target.checked
                      ? [...targets, app]
                      : targets.filter((item) => item !== app);
                    // 至少留一个：后端安装必须落到某个应用
                    if (next.length) onChange(next);
                  }}
                />
                <AppGlyph app={app} size={16} badgeClassName="bg-surface" />
                <span className="truncate">{APP_DISPLAY_NAME[app]}</span>
              </label>
            );
          })}
        </div>
      </PopoverContent>
    </Popover>
  );
}

// ─── 「仓库」弹层：勾掉即停用 ────────────────────────────────────────────
function RepoPopover({
  repos,
  discoverable,
  failures,
  onToggle,
  onManage,
}: {
  repos: SkillRepo[];
  discoverable: DiscoverableSkill[];
  failures: SkillRepoFailure[];
  onToggle: (repo: SkillRepo, enabled: boolean) => Promise<void>;
  onManage: () => void;
}) {
  const { t } = useTranslation();
  const failureByRepo = new Map(
    failures.map((failure) => [repoFailureKey(failure), failure]),
  );
  const [open, setOpen] = useState(false);
  const enabled = repos.filter((repo) => repo.enabled).length;
  const label =
    enabled === repos.length
      ? t("skillsPage.repos.buttonAll")
      : t("skillsPage.repos.buttonSome", {
          count: enabled,
          total: repos.length,
        });
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button
          type="button"
          variant="quiet"
          size="compact"
          className="pe-1.5 ps-2.5 text-fg-2"
        >
          {label}
          <ChevronDown className="h-3.5 w-3.5" strokeWidth={2} />
        </Button>
      </PopoverTrigger>
      <PopoverContent
        align="start"
        sideOffset={6}
        collisionPadding={8}
        aria-label={t("skillsPage.repos.popoverAria")}
        className={cn(POPOVER_CLASS, "flex w-[300px] flex-col")}
      >
        <div className="flex max-h-[280px] flex-col overflow-y-auto">
          {repos.map((repo) => {
            const id = `${repo.owner}/${repo.name}`;
            const failure = repo.enabled
              ? failureByRepo.get(repoFailureKey(repo))
              : undefined;
            return (
              <label
                key={id}
                className="flex min-h-8 cursor-pointer items-center gap-2 rounded-control px-2 py-1 transition-colors hover:bg-subtle"
              >
                <input
                  type="checkbox"
                  className={CHECKBOX_CLASS}
                  checked={repo.enabled}
                  aria-label={t("skillsPage.repos.enableAria", { repo: id })}
                  onChange={(event) =>
                    void onToggle(repo, event.target.checked)
                  }
                />
                <span className="min-w-0 flex-1 truncate font-mono text-caption">
                  {id}
                </span>
                <span className="shrink-0 text-caption text-fg-3">
                  {displayRepoBranch(discoverable, repo)}
                </span>
                {failure ? (
                  <span
                    className="shrink-0 text-right text-caption text-warning-text"
                    title={skillErrorReason(failure.error, t)}
                  >
                    {t("skillsPage.repos.readFailed")}
                  </span>
                ) : (
                  <span className="w-12 shrink-0 text-right text-caption tabular-nums text-fg-2">
                    {repo.enabled
                      ? countRepoSkills(discoverable, repo)
                      : t("skillsPage.repos.disabledShort")}
                  </span>
                )}
              </label>
            );
          })}
        </div>
        <div aria-hidden="true" className="mx-1.5 my-1 h-px bg-border" />
        <button
          type="button"
          onClick={() => {
            setOpen(false);
            onManage();
          }}
          className="flex h-8 items-center rounded-control px-2.5 text-left text-body transition-colors hover:bg-subtle"
        >
          {t("skillsPage.repos.manage")}
        </button>
      </PopoverContent>
    </Popover>
  );
}
