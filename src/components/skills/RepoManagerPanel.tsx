import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ExternalLink, Plus, Trash2, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Sheet,
  SheetBody,
  SheetContent,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { HoverTip } from "@/components/ui/hover-tip";
import { settingsApi } from "@/lib/api";
import type {
  DiscoverableSkill,
  SkillRepo,
  SkillRepoFailure,
} from "@/lib/api/skills";
import { skillErrorReason } from "@/lib/errors/skillErrorParser";
import { cn } from "@/lib/utils";
import {
  CHECKBOX_CLASS,
  FieldError,
  LABEL_CLASS,
  MONO_FIELD_CLASS,
} from "@/components/mcp/formBits";
import { repoFailureKey } from "./repoFailures";
import {
  RepoTokenSection,
  type RepoTokenSectionProps,
} from "./RepoTokenSection";
import {
  GITHUB_HOST,
  isInsecureRepoUrl,
  parseRepoUrl,
  repoWebUrl,
} from "./repoUrl";

/** 明文 HTTP 的设备级开关与放行主机（#9947）；不传时保持原来的 https-only 行为 */
export interface InsecureRepoHttpSettings {
  enabled: boolean;
  hosts: string[];
  onChange: (enabled: boolean) => void | Promise<void>;
  /** 必须返回 Promise：addRepo 会立刻下载，只有放行记录保存完成才能继续 */
  onAllowHost: (host: string) => Promise<void>;
  onRemoveHost: (host: string) => void | Promise<void>;
}

interface RepoManagerPanelProps {
  repos: SkillRepo[];
  skills: DiscoverableSkill[];
  /** 本次发现没读到的仓库：显示「读取失败」而不是「识别到 0 个」 */
  failures?: SkillRepoFailure[];
  onAdd: (repo: SkillRepo) => Promise<void>;
  onRemove: (owner: string, name: string) => Promise<void>;
  /** 勾掉 = 停用（不参与发现），不删除 */
  onToggle?: (repo: SkillRepo, enabled: boolean) => Promise<void>;
  /** 访问令牌区（读私有仓库用）；不传就不显示 */
  tokens?: Omit<RepoTokenSectionProps, "knownHosts">;
  insecureHttp?: InsecureRepoHttpSettings;
  onClose: () => void;
}

export { parseRepoUrl };

/**
 * 发现结果里的 `repoBranch` 是实际下载成功的分支，不一定等于配置的分支：
 * 后端依次试「配置分支 → main → master」（`HEAD` / 空串表示默认分支，直接从
 * main 开始试，见 `try_repo_branches`）。所以按同一张候选表匹配，否则配成 HEAD
 * 或默认分支是 master 的仓库会显示 0 个（#9273）。
 */
function resolvableBranches(branch: string | undefined): string[] {
  const configured = branch ?? "";
  const branches =
    configured && configured.toUpperCase() !== "HEAD" ? [configured] : [];
  for (const fallback of ["main", "master"]) {
    if (!branches.includes(fallback)) branches.push(fallback);
  }
  return branches;
}

function isDefaultBranchSentinel(branch: string | undefined): boolean {
  const trimmed = branch?.trim() ?? "";
  return !trimmed || trimmed.toUpperCase() === "HEAD";
}

function sameRepoOrigin(skill: DiscoverableSkill, repo: SkillRepo): boolean {
  return (
    (skill.repoHost || GITHUB_HOST) === (repo.host || GITHUB_HOST) &&
    skill.repoOwner === repo.owner &&
    skill.repoName === repo.name
  );
}

export function countRepoSkills(skills: DiscoverableSkill[], repo: SkillRepo) {
  if (isDefaultBranchSentinel(repo.branch)) {
    return skills.filter((skill) => sameRepoOrigin(skill, repo)).length;
  }
  const branches = resolvableBranches(repo.branch);
  return skills.filter(
    (skill) =>
      sameRepoOrigin(skill, repo) &&
      branches.includes(skill.repoBranch || "main"),
  ).length;
}

/** 展示用分支名：存量哨兵值 HEAD / 空串优先显示发现结果里的真实分支。 */
export function displayRepoBranch(
  skills: DiscoverableSkill[],
  repo: SkillRepo,
): string {
  const configured = repo.branch?.trim();
  if (configured && configured.toUpperCase() !== "HEAD") return configured;
  const resolved = skills.find(
    (skill) =>
      sameRepoOrigin(skill, repo) &&
      skill.repoBranch &&
      skill.repoBranch.toUpperCase() !== "HEAD",
  )?.repoBranch;
  return resolved || "main";
}

/** 仓库管理（右侧抽屉，宽 420）：添加、停用、删除 Skill 仓库。 */
export function RepoManagerPanel({
  repos,
  skills,
  failures = [],
  onAdd,
  onRemove,
  onToggle,
  tokens,
  insecureHttp,
  onClose,
}: RepoManagerPanelProps) {
  const { t } = useTranslation();
  const knownHosts = [
    ...new Set(repos.map((repo) => repo.host || GITHUB_HOST)),
  ];
  const failureByRepo = new Map(
    failures.map((failure) => [repoFailureKey(failure), failure]),
  );
  const [repoUrl, setRepoUrl] = useState("");
  const [branch, setBranch] = useState("");
  const [error, setError] = useState("");
  const [adding, setAdding] = useState(false);
  const [hostDraft, setHostDraft] = useState("");
  const [hostError, setHostError] = useState("");
  const [allowingHost, setAllowingHost] = useState(false);

  const handleAdd = async () => {
    setError("");
    if (isInsecureRepoUrl(repoUrl, insecureHttp?.enabled)) {
      setError(t("skills.repo.httpsOnly"));
      return;
    }
    const parsed = parseRepoUrl(repoUrl);
    if (!parsed) {
      setError(t("skills.repo.invalidUrl"));
      return;
    }
    setAdding(true);
    try {
      // 开关打开时，用户填的 http 地址本身就是对这台主机的明确放行。先记主机，
      // 再触发发现：addRepo 会立刻按新仓库去下载，后端此刻就要能查到放行记录。
      if (insecureHttp?.enabled && /^http:\/\//i.test(repoUrl.trim())) {
        if (parsed.host) {
          await insecureHttp.onAllowHost(parsed.host);
        }
      }
      await onAdd({
        ...(parsed.host ? { host: parsed.host } : {}),
        owner: parsed.owner,
        name: parsed.name,
        branch: branch.trim() || "main",
        enabled: true,
      });
      setRepoUrl("");
      setBranch("");
    } catch (e) {
      setError(e instanceof Error ? e.message : t("skills.repo.addFailed"));
    } finally {
      setAdding(false);
    }
  };

  /**
   * 手动放行一台主机。同步过来的仓库不带 scheme，本机放行清单里没有它就只能走 https，
   * 所以这里必须能在不重新添加仓库的前提下补上放行记录。
   */
  const handleAllowHost = async () => {
    if (!insecureHttp) return;
    setHostError("");
    const host = hostDraft.trim().toLowerCase();
    if (!host) return;
    if (host === GITHUB_HOST) {
      setHostError(t("skills.repo.insecureHttpHostGithub"));
      return;
    }
    if (!/^[a-z0-9.-]+(:\d{1,5})?$/.test(host)) {
      setHostError(
        t("skills.repo.insecureHttpHostInvalid", { host: hostDraft.trim() }),
      );
      return;
    }
    if (insecureHttp.hosts.some((known) => known.toLowerCase() === host)) {
      setHostDraft("");
      return;
    }
    setAllowingHost(true);
    try {
      await insecureHttp.onAllowHost(host);
      setHostDraft("");
    } catch (e) {
      setHostError(e instanceof Error ? e.message : t("skills.repo.addFailed"));
    } finally {
      setAllowingHost(false);
    }
  };

  const handleOpenRepo = async (repo: SkillRepo) => {
    try {
      const allowed = insecureHttp?.enabled
        ? insecureHttp.hosts.some(
            (host) => host.toLowerCase() === repo.host?.toLowerCase(),
          )
        : false;
      await settingsApi.openExternal(
        repoWebUrl(repo, allowed ? "http" : "https"),
      );
    } catch (err) {
      console.error("Failed to open URL:", err);
    }
  };

  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent
        width={420}
        closeLabel={t("common.close")}
        aria-describedby={undefined}
      >
        <SheetHeader className="flex h-[52px] items-center space-y-0 border-b border-border pe-12 ps-6 pt-0">
          <SheetTitle>{t("skills.repo.title")}</SheetTitle>
        </SheetHeader>
        <SheetBody className="flex flex-col gap-6 px-6 pb-6 pt-5">
          {insecureHttp && (
            <section
              aria-labelledby="sk-insecure-http-title"
              className="flex flex-col gap-2"
            >
              <label className="flex cursor-pointer items-start gap-2 text-body text-fg-1">
                <input
                  type="checkbox"
                  className={CHECKBOX_CLASS}
                  checked={insecureHttp.enabled}
                  onChange={(event) =>
                    insecureHttp.onChange(event.target.checked)
                  }
                />
                <span id="sk-insecure-http-title">
                  {t("skills.repo.allowInsecureHttp")}
                </span>
              </label>
              {insecureHttp.enabled && (
                <>
                  <p className="m-0 text-xs leading-relaxed text-warning-text">
                    {t("skills.repo.insecureHttpWarning")}
                  </p>
                  {insecureHttp.hosts.length > 0 && (
                    <ul className="m-0 flex list-none flex-wrap gap-1.5 p-0">
                      {insecureHttp.hosts.map((host) => (
                        <li key={host}>
                          <button
                            type="button"
                            className="inline-flex items-center gap-1 rounded-control border border-border px-2 py-1 font-mono text-xs text-fg-2 hover:text-danger-text"
                            title={t("skills.repo.insecureHttpRemoveHost", {
                              host,
                            })}
                            aria-label={t(
                              "skills.repo.insecureHttpRemoveHost",
                              {
                                host,
                              },
                            )}
                            onClick={() => insecureHttp.onRemoveHost(host)}
                          >
                            {host}
                            <X
                              className="h-3 w-3"
                              strokeWidth={2}
                              aria-hidden
                            />
                          </button>
                        </li>
                      ))}
                    </ul>
                  )}
                  <div className="flex items-start gap-1.5">
                    <input
                      className={cn(MONO_FIELD_CLASS, "min-w-0 flex-1")}
                      placeholder={t("skills.repo.insecureHttpHostPlaceholder")}
                      value={hostDraft}
                      aria-label={t("skills.repo.insecureHttpHostPlaceholder")}
                      aria-invalid={Boolean(hostError)}
                      aria-describedby={
                        hostError ? "sk-insecure-http-host-error" : undefined
                      }
                      autoComplete="off"
                      spellCheck={false}
                      autoCorrect="off"
                      autoCapitalize="off"
                      onChange={(event) => {
                        setHostDraft(event.target.value);
                        setHostError("");
                      }}
                      onKeyDown={(event) => {
                        if (event.key === "Enter") void handleAllowHost();
                      }}
                    />
                    <Button
                      type="button"
                      variant="neutral"
                      size="regular"
                      disabled={allowingHost || !hostDraft.trim()}
                      onClick={() => void handleAllowHost()}
                    >
                      {t("skills.repo.insecureHttpHostAdd")}
                    </Button>
                  </div>
                  {hostError && (
                    <FieldError id="sk-insecure-http-host-error">
                      {hostError}
                    </FieldError>
                  )}
                </>
              )}
            </section>
          )}
          <section
            aria-labelledby="sk-repo-add-title"
            className="flex flex-col gap-3"
          >
            <h3
              id="sk-repo-add-title"
              className="m-0 text-body font-semibold text-fg-1"
            >
              {t("skills.addRepo")}
            </h3>
            <div className="flex flex-col gap-1.5">
              <label htmlFor="sk-repo-url" className={LABEL_CLASS}>
                {t("skills.repo.url")}
              </label>
              <input
                id="sk-repo-url"
                className={MONO_FIELD_CLASS}
                placeholder={t("skills.repo.urlPlaceholder")}
                value={repoUrl}
                aria-invalid={Boolean(error)}
                aria-describedby={error ? "sk-repo-error" : undefined}
                autoComplete="off"
                spellCheck={false}
                autoCorrect="off"
                autoCapitalize="off"
                onChange={(event) => setRepoUrl(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") void handleAdd();
                }}
              />
            </div>
            <div className="flex flex-col gap-1.5">
              <label htmlFor="sk-repo-branch" className={LABEL_CLASS}>
                {t("skills.repo.branch")}
              </label>
              <input
                id="sk-repo-branch"
                className={MONO_FIELD_CLASS}
                placeholder={t("skills.repo.branchPlaceholder")}
                value={branch}
                autoComplete="off"
                spellCheck={false}
                autoCorrect="off"
                autoCapitalize="off"
                onChange={(event) => setBranch(event.target.value)}
              />
            </div>
            {error && <FieldError id="sk-repo-error">{error}</FieldError>}
            <Button
              type="button"
              variant="neutral"
              size="regular"
              className="self-start"
              disabled={adding}
              onClick={() => void handleAdd()}
            >
              <Plus className="h-4 w-4" strokeWidth={2} />
              {t("skills.repo.add")}
            </Button>
          </section>

          <section
            aria-labelledby="sk-repo-list-title"
            className="flex flex-col gap-2"
          >
            <h3
              id="sk-repo-list-title"
              className="m-0 text-body font-semibold text-fg-1"
            >
              {t("skills.repo.list")}
            </h3>
            {repos.length === 0 ? (
              <p className="m-0 rounded-panel border border-border px-4 py-6 text-center text-body text-fg-2">
                {t("skills.repo.empty")}
              </p>
            ) : (
              <ul className="m-0 list-none rounded-panel border border-border p-0">
                {repos.map((repo, index) => {
                  const id = `${repo.owner}/${repo.name}`;
                  const checkboxId = `sk-repo-manage-${index}`;
                  const failure = failureByRepo.get(repoFailureKey(repo));
                  return (
                    <li
                      key={id}
                      className={cn(
                        "flex min-h-12 items-center gap-2.5 py-1.5 pe-2 ps-3.5",
                        index > 0 && "border-t border-border",
                      )}
                    >
                      {onToggle && (
                        <input
                          id={checkboxId}
                          type="checkbox"
                          className={CHECKBOX_CLASS}
                          checked={repo.enabled}
                          aria-label={t("skillsPage.repos.enableAria", {
                            repo: id,
                          })}
                          onChange={(event) =>
                            void onToggle(repo, event.target.checked)
                          }
                        />
                      )}
                      <div className="flex min-w-0 flex-1 flex-col">
                        <span className="truncate font-mono text-caption text-fg-1">
                          {id}
                        </span>
                        <span className="text-caption text-fg-2">
                          {repo.host && repo.host !== GITHUB_HOST
                            ? `${repo.host} · `
                            : ""}
                          {displayRepoBranch(skills, repo)}
                          {" · "}
                          {!repo.enabled ? (
                            t("skillsPage.repos.disabled")
                          ) : failure ? (
                            <span
                              className="text-warning-text"
                              title={skillErrorReason(failure.error, t)}
                            >
                              {t("skillsPage.repos.readFailed")}
                            </span>
                          ) : (
                            t("skills.repo.skillCount", {
                              count: countRepoSkills(skills, repo),
                            })
                          )}
                        </span>
                      </div>
                      <HoverTip content={t("common.view")}>
                        <Button
                          type="button"
                          variant="quiet"
                          size="icon-compact"
                          aria-label={t("skillsPage.repos.openAria", {
                            repo: id,
                          })}
                          onClick={() => void handleOpenRepo(repo)}
                        >
                          <ExternalLink className="h-4 w-4" strokeWidth={1.5} />
                        </Button>
                      </HoverTip>
                      <HoverTip content={t("common.delete")}>
                        <Button
                          type="button"
                          variant="quiet"
                          size="icon-compact"
                          aria-label={t("skillsPage.repos.removeAria", {
                            repo: id,
                          })}
                          className="hover:text-danger-text"
                          onClick={() => void onRemove(repo.owner, repo.name)}
                        >
                          <Trash2 className="h-4 w-4" strokeWidth={1.5} />
                        </Button>
                      </HoverTip>
                    </li>
                  );
                })}
              </ul>
            )}
          </section>

          {tokens && <RepoTokenSection {...tokens} knownHosts={knownHosts} />}
        </SheetBody>
      </SheetContent>
    </Sheet>
  );
}
