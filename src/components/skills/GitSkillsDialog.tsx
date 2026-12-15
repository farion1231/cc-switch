import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ExternalLink, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { DialogDescription, DialogTitle } from "@/components/ui/dialog";
import {
  CHECKBOX_CLASS,
  LABEL_CLASS,
  MONO_FIELD_CLASS,
  V7Dialog,
} from "@/components/mcp/formBits";
import { MatrixSearch, NeutralBadge } from "@/components/mcp/AppMatrix";
import { InstallToPopover } from "./SkillsPage";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import {
  useDiscoverAndAddSkillRepo,
  useDiscoverSkillRepo,
  useInstalledSkills,
  useInstallRepoSkills,
  useSkillRepos,
  useToggleSkillApp,
} from "@/hooks/useSkills";
import { settingsApi } from "@/lib/api";
import type { DiscoverableSkill } from "@/lib/api/skills";
import type { AppId } from "@/lib/api/types";
import { skillErrorReason } from "@/lib/errors/skillErrorParser";
import {
  GITHUB_HOST,
  isInsecureRepoUrl,
  parseRepoUrl,
  repoWebUrl,
} from "./repoUrl";
import { useAmbiguousSkillKeys } from "./useAmbiguousSkillKeys";
import type { useSkillInstallTargets } from "./useSkillInstallTargets";

// Imports may use a basename ID. Compare source documents independently of the
// branch revision, retaining the full path to distinguish same-name Skills.
function sourceDocumentPath(skill: {
  repoHost?: string;
  repoOwner?: string;
  repoName?: string;
  repoBranch?: string;
  readmeUrl?: string;
}): string | null {
  if (!skill.repoOwner || !skill.repoName || !skill.readmeUrl) return null;
  try {
    const url = new URL(skill.readmeUrl);
    const host = (skill.repoHost || GITHUB_HOST).toLowerCase();
    if (url.protocol !== "https:" || url.host.toLowerCase() !== host)
      return null;
    const prefix = `/${skill.repoOwner}/${skill.repoName}/`;
    const pathname = decodeURIComponent(url.pathname);
    if (!pathname.toLowerCase().startsWith(prefix.toLowerCase())) return null;
    const relative = pathname.slice(prefix.length);
    const markers =
      host === GITHUB_HOST
        ? ["blob/", "tree/"]
        : ["-/blob/", "-/tree/", "src/branch/", "src/tag/", "src/commit/"];
    const marker = markers.find((value) => relative.startsWith(value));
    if (!marker) return null;
    const source = relative.slice(marker.length);
    const branch = `${skill.repoBranch || "HEAD"}/`;
    if (!source.startsWith(branch)) return null;
    const path = source.slice(branch.length).split("/");
    return path.length > 0 && path.at(-1) === "SKILL.md"
      ? path.join("/")
      : null;
  } catch {
    return null;
  }
}

interface EnableFailure {
  id: string;
  app: AppId;
  error: unknown;
}

interface GitSkillsDialogProps {
  appIds: AppId[];
  targets: AppId[];
  setTargets: (apps: AppId[]) => void;
  installTo: ReturnType<typeof useSkillInstallTargets>["installTo"];
  onClose: () => void;
}

export function GitSkillsDialog({
  appIds,
  targets,
  setTargets,
  installTo,
  onClose,
}: GitSkillsDialogProps) {
  const { t } = useTranslation();
  const addRepo = useDiscoverAndAddSkillRepo();
  const discoverRepo = useDiscoverSkillRepo();
  const install = useInstallRepoSkills();
  const toggleApp = useToggleSkillApp();
  const { data: installed = [] } = useInstalledSkills();
  const { data: repos = [], refetch: refreshRepos } = useSkillRepos();
  const [url, setUrl] = useState("");
  const [branch, setBranch] = useState("main");
  const [skills, setSkills] = useState<DiscoverableSkill[] | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [query, setQuery] = useState("");
  const [error, setError] = useState("");
  const [branchNotice, setBranchNotice] = useState("");
  const [failures, setFailures] = useState<Record<string, string>>({});
  const [enableFailures, setEnableFailures] = useState<
    Record<string, EnableFailure[]>
  >({});
  const [completed, setCompleted] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const lock = useRef(false);
  const installedByDirectory = new Map(
    installed.map((skill) => [skill.directory.toLowerCase(), skill]),
  );
  const destinationFor = (skill: DiscoverableSkill) =>
    skill.directory.split(/[/\\]/).pop()!.trim().toLowerCase();
  const existingFor = (skill: DiscoverableSkill) =>
    installedByDirectory.get(destinationFor(skill));
  const isInstalled = (skill: DiscoverableSkill) => {
    const existing = existingFor(skill);
    if (completed.has(skill.key)) return true;
    if (
      (existing?.repoHost || GITHUB_HOST).toLowerCase() !==
      (skill.repoHost || GITHUB_HOST).toLowerCase()
    )
      return false;
    if (existing?.id === skill.key) return true;
    if (
      existing?.repoOwner?.toLowerCase() !== skill.repoOwner.toLowerCase() ||
      existing?.repoName?.toLowerCase() !== skill.repoName.toLowerCase()
    )
      return false;
    const source = sourceDocumentPath(skill);
    return (
      source !== null &&
      (existing.readmeUrl === skill.readmeUrl ||
        source === sourceDocumentPath(existing))
    );
  };
  const unavailable = (skill: DiscoverableSkill) =>
    completed.has(skill.key) || !!existingFor(skill);
  const selectedRepo = repos.find((repo) => url === repoWebUrl(repo));
  const ambiguousKeys = useAmbiguousSkillKeys(skills);
  const visible = (skills ?? []).filter((skill) =>
    [skill.name, skill.description, skill.directory].some((value) =>
      value.toLowerCase().includes(query.trim().toLowerCase()),
    ),
  );
  const explain = (e: unknown) =>
    skillErrorReason(e instanceof Error ? e.message : String(e), t);

  const reset = ({ refresh = false } = {}) => {
    setSkills(null);
    setBranchNotice("");
    setSelected(new Set());
    setFailures({});
    // Refreshing the same source must not discard outstanding app retries.
    // Editing the URL or branch starts a new source instead.
    if (!refresh) {
      setEnableFailures({});
      setCompleted(new Set());
    }
    setError("");
    setQuery("");
  };

  const fetchSkills = async () => {
    if (lock.current) return;
    if (isInsecureRepoUrl(url)) {
      setError(t("skills.repo.httpsOnly"));
      return;
    }
    lock.current = true;
    setBusy(true);
    reset({ refresh: true });
    try {
      const requestedBranch = branch.trim() || "main";
      // Read the current registry before deciding whether to add a new source.
      // Re-adding an existing source would overwrite its branch and enabled state.
      const { data: registry } = await refreshRepos({ throwOnError: true });
      const normalizedUrl = url.trim().replace(/\/+$/, "");
      const repo =
        registry?.find((item) => repoWebUrl(item) === normalizedUrl) ??
        parseRepoUrl(normalizedUrl);
      if (!repo) throw new Error(t("skills.repo.invalidUrl"));
      const existingRepo = registry?.find(
        (item) =>
          item.owner.toLowerCase() === repo.owner.toLowerCase() &&
          item.name.toLowerCase() === repo.name.toLowerCase(),
      );
      if (
        existingRepo &&
        (existingRepo.host || GITHUB_HOST).toLowerCase() !==
          (repo.host || GITHUB_HOST).toLowerCase()
      ) {
        throw new Error(t("skills.github.hostConflict"));
      }
      let result;
      let resolvedBranch;
      if (existingRepo) {
        ({ discovery: result } = await discoverRepo.mutateAsync({
          repo: existingRepo,
          branch: requestedBranch,
        }));
        if (result.failures.length) throw new Error(result.failures[0].error);
        resolvedBranch = result.skills[0]?.repoBranch;
      } else {
        [resolvedBranch, result] = await addRepo.mutateAsync({
          ...repo,
          branch: requestedBranch,
          enabled: true,
        });
      }
      if (resolvedBranch && resolvedBranch !== requestedBranch) {
        if (!existingRepo) setBranch(resolvedBranch);
        setBranchNotice(
          t("skills.github.branchFallback", {
            requested: requestedBranch,
            resolved: resolvedBranch,
          }),
        );
      }
      setSkills(result.skills);
    } catch (e) {
      setError(explain(e));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  };

  const installSelected = async () => {
    if (lock.current || !targets.length) return;
    lock.current = true;
    setBusy(true);
    setError("");
    const apps = [...targets];
    const destinations = new Set(installedByDirectory.keys());
    try {
      const pending: DiscoverableSkill[] = [];
      const errors: Record<string, string> = {};
      for (const skill of skills ?? []) {
        if (!selected.has(skill.key) || unavailable(skill)) continue;
        const destination = destinationFor(skill);
        if (destinations.has(destination)) {
          errors[skill.key] = t("skills.github.occupied");
          continue;
        }
        destinations.add(destination);
        pending.push(skill);
      }
      const installedKeys = new Map<string, string>();
      const completedKeys = new Set<string>();
      const result = await installTo(async (currentApp) => {
        const outcomes = await install.mutateAsync({
          skills: pending,
          currentApp,
        });
        return outcomes.flatMap((outcome, index) => {
          const key = pending[index].key;
          if ("Err" in outcome) {
            errors[key] = explain(outcome.Err);
            return [];
          }
          completedKeys.add(key);
          installedKeys.set(outcome.Ok.id, key);
          return [outcome.Ok];
        });
      }, apps);
      const failedApps: Record<string, EnableFailure[]> = {};
      for (const failure of result.failures) {
        const key = installedKeys.get(failure.id);
        if (key) (failedApps[key] ??= []).push(failure);
      }
      setEnableFailures((previous) => ({ ...previous, ...failedApps }));
      setFailures((previous) => {
        const next = { ...previous };
        for (const skill of pending) delete next[skill.key];
        return { ...next, ...errors };
      });
      setCompleted((previous) => new Set([...previous, ...completedKeys]));
      setSelected(
        (previous) =>
          new Set([...previous].filter((key) => !completedKeys.has(key))),
      );
    } catch (error) {
      setError(explain(error));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  };

  // The Skill is already installed. Retry only the failed app, even if the
  // user has since changed the targets for the next batch.
  const retryEnable = async (key: string, failure: EnableFailure) => {
    if (lock.current) return;
    lock.current = true;
    setBusy(true);
    try {
      await toggleApp.mutateAsync({
        id: failure.id,
        app: failure.app,
        enabled: true,
      });
      setEnableFailures((previous) => ({
        ...previous,
        [key]: previous[key].filter((item) => item !== failure),
      }));
    } catch (error) {
      setEnableFailures((previous) => ({
        ...previous,
        [key]: previous[key].map((item) =>
          item === failure ? { ...item, error } : item,
        ),
      }));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  };

  const openDocs = async (skill: DiscoverableSkill) => {
    try {
      let readmeUrl = skill.readmeUrl;
      if (readmeUrl) {
        // Bind preview to the same raw directory and revision as installation.
        // Do not reinterpret literal percent sequences through URL decoding.
        const repository = repoWebUrl({
          host: skill.repoHost,
          owner: skill.repoOwner,
          name: skill.repoName,
        });
        const document = new URL(readmeUrl);
        const relative = document.pathname.slice(
          new URL(repository).pathname.length + 1,
        );
        const marker = relative.startsWith("src/branch/")
          ? skill.repoCommit
            ? "src/commit"
            : "src/branch"
          : relative.startsWith("-/blob/")
            ? "-/blob"
            : "blob";
        const rootMarker = marker === "src/commit" ? "src/branch" : marker;
        const root =
          skill.directory === skill.repoName &&
          readmeUrl ===
            `${repository}/${rootMarker}/${skill.repoBranch}/SKILL.md`;
        const rawPath = root ? "SKILL.md" : `${skill.directory}/SKILL.md`;
        const path = rawPath.split("/").map(encodeURIComponent).join("/");
        readmeUrl = `${repository}/${marker}/${encodeURIComponent(skill.repoCommit || skill.repoBranch)}/${path}`;
      }
      await settingsApi.openExternal(
        readmeUrl ||
          repoWebUrl({
            host: skill.repoHost,
            owner: skill.repoOwner,
            name: skill.repoName,
          }),
      );
    } catch (e) {
      setError(explain(e));
    }
  };

  return (
    <V7Dialog
      open
      width={760}
      className="flex flex-col overflow-hidden"
      onOpenChange={(open) => {
        if (!open && !lock.current) onClose();
      }}
    >
      <div className="flex shrink-0 flex-col gap-1">
        <DialogTitle>{t("skills.github.title")}</DialogTitle>
        <DialogDescription className="text-caption text-fg-2">
          {t("skills.github.lead")}
        </DialogDescription>
      </div>
      <fieldset
        disabled={busy}
        className="flex min-h-0 min-w-0 flex-auto scroll-pt-12 flex-col gap-3 overflow-y-auto [overflow-wrap:anywhere] disabled:opacity-70"
      >
        {repos.length > 0 && (
          <div className="flex shrink-0 flex-col gap-1.5">
            <label htmlFor="git-saved-repository" className={LABEL_CLASS}>
              {t("skills.github.chooseRepo")}
            </label>
            <Select
              disabled={busy}
              value={selectedRepo ? url : ""}
              onValueChange={(value) => {
                const repo = repos.find((item) => value === repoWebUrl(item));
                if (!repo) return;
                setUrl(value);
                setBranch(repo.branch || "HEAD");
                reset();
              }}
            >
              <SelectTrigger
                id="git-saved-repository"
                className="w-full gap-3 [&>span:first-child]:min-w-0 [&>span:first-child]:flex-1"
              >
                <SelectValue
                  placeholder={t("skills.github.chooseRepoPlaceholder")}
                />
              </SelectTrigger>
              <SelectContent>
                {repos.map((repo) => {
                  const value = repoWebUrl(repo);
                  const host = repo.host || GITHUB_HOST;
                  const platform =
                    (
                      {
                        "github.com": "GitHub",
                        "gitlab.com": "GitLab",
                        "gitea.com": "Gitea",
                        "codeberg.org": "Forgejo",
                      } as Record<string, string>
                    )[host.toLowerCase()] || host;
                  return (
                    <SelectItem
                      key={value}
                      value={value}
                      textValue={`${repo.owner}/${repo.name} ${platform} ${host} ${repo.branch || "HEAD"}`}
                      className="[&>span:last-child]:min-w-0 [&>span:last-child]:w-full"
                    >
                      <span className="grid w-full grid-cols-[5rem_minmax(0,1fr)_auto] items-center gap-3 text-start">
                        <span
                          className="truncate text-caption text-fg-3"
                          title={host}
                        >
                          {platform}
                        </span>
                        <span
                          className="truncate font-mono text-caption"
                          title={value}
                        >
                          {repo.owner}/{repo.name}
                        </span>
                        <span
                          className="max-w-[10rem] truncate font-mono text-caption text-fg-3"
                          title={repo.branch || "HEAD"}
                        >
                          {repo.branch || "HEAD"}
                          {!repo.enabled &&
                            ` · ${t("skillsPage.repos.disabledShort")}`}
                        </span>
                      </span>
                    </SelectItem>
                  );
                })}
              </SelectContent>
            </Select>
          </div>
        )}
        <div
          className="grid shrink-0 grid-cols-1 gap-3 sm:grid-cols-[minmax(0,1fr)_140px_auto] sm:items-end"
          onKeyDown={(event) => {
            if (
              event.target instanceof HTMLInputElement &&
              event.key === "Enter" &&
              !event.nativeEvent.isComposing
            ) {
              event.preventDefault();
              void fetchSkills();
            }
          }}
        >
          <label className={LABEL_CLASS}>
            {t("skills.repo.url")}
            <input
              className={`${MONO_FIELD_CLASS} mt-1.5 w-full`}
              value={url}
              placeholder={t("skills.repo.urlPlaceholder")}
              autoCapitalize="off"
              autoCorrect="off"
              spellCheck={false}
              onChange={(event) => {
                setUrl(event.target.value);
                reset();
              }}
            />
          </label>
          <label className={LABEL_CLASS}>
            {t("skills.repo.branch")}
            <input
              className={`${MONO_FIELD_CLASS} mt-1.5 w-full`}
              value={branch}
              autoCapitalize="off"
              autoCorrect="off"
              spellCheck={false}
              onChange={(event) => {
                setBranch(event.target.value);
                reset();
              }}
            />
          </label>
          <Button variant="neutral" onClick={() => void fetchSkills()}>
            {busy && skills === null && (
              <Loader2 className="h-4 w-4 animate-spin" />
            )}
            {t("skills.github.fetch")}
          </Button>
        </div>
        {skills === null ? (
          <p className="text-caption text-fg-3">
            {t("skills.github.saveHint")}
          </p>
        ) : (
          <p role="status" className="sr-only">
            {t("skills.github.found", { count: skills.length })}
          </p>
        )}
        {branchNotice && (
          <p role="status" className="text-caption text-warning-text">
            {branchNotice}
          </p>
        )}
        {skills !== null && (
          <>
            <div className="sticky top-0 z-10 flex shrink-0 flex-wrap items-center gap-2 bg-surface py-1">
              <MatrixSearch
                className="min-w-[140px] flex-1"
                value={query}
                onValueChange={setQuery}
                placeholder={t("skills.github.search")}
                ariaLabel={t("skills.github.search")}
              />
              <Button
                variant="neutral"
                size="compact"
                onClick={() =>
                  setSelected(
                    (previous) =>
                      new Set([
                        ...previous,
                        ...visible
                          .filter((skill) => !unavailable(skill))
                          .map((skill) => skill.key),
                      ]),
                  )
                }
              >
                {t("skills.github.selectAll")}
              </Button>
              <Button
                variant="neutral"
                size="compact"
                onClick={() => setSelected(new Set())}
              >
                {t("skills.github.selectNone")}
              </Button>
              <p className="text-caption text-fg-2">
                {t("skills.github.count", {
                  total: skills.length,
                  selected: skills.filter(
                    (skill) => selected.has(skill.key) && !unavailable(skill),
                  ).length,
                })}
              </p>
            </div>
            <ul className="shrink-0 rounded-panel border border-border divide-y divide-border">
              {visible.map((skill) => (
                <li
                  key={skill.key}
                  className="grid grid-cols-[minmax(0,1fr)_auto] items-start gap-x-3 gap-y-1 p-3"
                >
                  <label className="flex min-w-0 flex-1 items-start gap-3">
                    <input
                      type="checkbox"
                      className={CHECKBOX_CLASS}
                      disabled={unavailable(skill)}
                      checked={selected.has(skill.key) && !unavailable(skill)}
                      onChange={(event) =>
                        setSelected((previous) => {
                          const next = new Set(previous);
                          if (event.target.checked) next.add(skill.key);
                          else next.delete(skill.key);
                          return next;
                        })
                      }
                    />
                    <span className="min-w-0">
                      <span className="flex flex-wrap items-center gap-2 text-body font-medium">
                        {skill.name}
                        {ambiguousKeys.has(skill.key) && (
                          <span
                            dir="ltr"
                            className="min-w-0 break-all font-mono text-caption font-normal text-fg-3"
                          >
                            {skill.directory}
                          </span>
                        )}
                        {isInstalled(skill) && (
                          <NeutralBadge>
                            {t("skillsPage.discover.installed")}
                          </NeutralBadge>
                        )}
                      </span>
                      <span
                        className="line-clamp-2 break-words text-caption text-fg-2"
                        title={skill.description}
                      >
                        {skill.description}
                      </span>
                      {unavailable(skill) && !isInstalled(skill) && (
                        <span className="block text-caption text-fg-2">
                          {t("skills.github.occupied")}
                        </span>
                      )}
                      {failures[skill.key] && (
                        <span
                          className="block whitespace-pre-wrap text-caption text-danger-text"
                          role="alert"
                        >
                          {failures[skill.key]}
                        </span>
                      )}
                    </span>
                  </label>
                  <Button
                    variant="quiet"
                    size="icon-compact"
                    aria-label={t("skills.github.open", {
                      name: ambiguousKeys.has(skill.key)
                        ? `${skill.name} (${skill.directory})`
                        : skill.name,
                    })}
                    onClick={() => void openDocs(skill)}
                  >
                    <ExternalLink className="h-4 w-4" />
                  </Button>
                  {enableFailures[skill.key]
                    ?.filter(
                      (failure) =>
                        !existingFor(skill) ||
                        existingFor(skill)?.id === failure.id,
                    )
                    .map((failure) => (
                      <div
                        key={failure.app}
                        className="col-span-full flex items-center gap-2 ps-7"
                      >
                        <span
                          role="alert"
                          className="min-w-0 text-caption text-danger-text"
                        >
                          {APP_DISPLAY_NAME[failure.app]}:{" "}
                          {explain(failure.error)}
                        </span>
                        <Button
                          variant="neutral"
                          size="compact"
                          aria-label={[
                            t("common.retry"),
                            APP_DISPLAY_NAME[failure.app],
                            skill.directory,
                          ].join(" ")}
                          onClick={() => void retryEnable(skill.key, failure)}
                        >
                          {t("common.retry")}
                        </Button>
                      </div>
                    ))}
                </li>
              ))}
              {visible.length === 0 && (
                <li className="p-6 text-center text-fg-2">
                  {t("skills.github.empty")}
                </li>
              )}
            </ul>
          </>
        )}
      </fieldset>
      {error && (
        <p
          role="alert"
          className="max-h-20 shrink-0 overflow-y-auto text-caption text-danger-text [overflow-wrap:anywhere]"
        >
          {error}
        </p>
      )}
      <div className="flex shrink-0 items-center justify-end gap-2">
        {skills !== null && (
          <div className="me-auto flex min-w-0">
            <InstallToPopover
              align="start"
              disabled={busy}
              visibleAppIds={appIds}
              targets={targets}
              onChange={setTargets}
            />
          </div>
        )}
        <Button variant="neutral" disabled={busy} onClick={onClose}>
          {t("common.close")}
        </Button>
        <Button
          variant="solid"
          disabled={
            busy ||
            !targets.length ||
            !(skills ?? []).some(
              (skill) => selected.has(skill.key) && !unavailable(skill),
            )
          }
          onClick={() => void installSelected()}
        >
          {busy && skills !== null && (
            <Loader2 className="h-4 w-4 animate-spin" />
          )}
          {t("skills.github.install")}
        </Button>
      </div>
    </V7Dialog>
  );
}
