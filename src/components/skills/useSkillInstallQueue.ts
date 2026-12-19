import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useInstallSkill, useToggleSkillApp } from "@/hooks/useSkills";
import type { DiscoverableSkill } from "@/lib/api/skills";
import type { AppId } from "@/lib/api/types";
import { formatSkillError } from "@/lib/errors/skillErrorParser";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { toast } from "@/lib/toast";
import { GITHUB_HOST } from "./repoUrl";
import type { useSkillInstallTargets } from "./useSkillInstallTargets";

type Task = {
  skill: DiscoverableSkill;
  targets: AppId[];
  phase:
    | "waiting"
    | "installing"
    | "enabling"
    | "success"
    | "partial"
    | "failed";
  installedId?: string;
  failedApps?: AppId[];
  error?: string;
};

export function installKey(skill: DiscoverableSkill) {
  return JSON.stringify([
    skill.repoHost || GITHUB_HOST,
    skill.repoOwner,
    skill.repoName,
    skill.repoBranch,
    skill.directory,
  ]);
}

export function isPendingTask(task: Task | undefined) {
  return (
    task?.phase === "waiting" ||
    task?.phase === "installing" ||
    task?.phase === "enabling"
  );
}

// 两个发现页签共用同一条队列。串行执行，避免同一时间写入同一个安装目录。
export function useSkillInstallQueue(
  installTo: ReturnType<typeof useSkillInstallTargets>["installTo"],
  recordResult: (
    id: string,
    app: AppId,
    desired: boolean,
    error?: unknown,
  ) => void,
) {
  const { t } = useTranslation();
  const install = useInstallSkill();
  const toggle = useToggleSkillApp();
  const [tasks, setTasks] = useState(new Map<string, Task>());
  const active = useRef(new Set<string>());
  const tail = useRef(Promise.resolve());

  const schedule = (task: Task, notify: boolean) => {
    const { skill, targets } = task;
    const key = installKey(skill);
    if (!targets.length || active.current.has(key)) return;
    active.current.add(key);
    const update = (phase: Task["phase"], result: Partial<Task> = {}) =>
      setTasks((prev) =>
        new Map(prev).set(key, { skill, targets, phase, ...result }),
      );
    update("waiting");
    const run = async () => {
      try {
        let id = task.installedId;
        const failures: Array<{ app: AppId; error: unknown }> = [];
        if (id && task.failedApps) {
          update("enabling");
          for (const app of task.failedApps) {
            try {
              await toggle.mutateAsync({ id, app, enabled: true });
              recordResult(id, app, true);
            } catch (error) {
              failures.push({ app, error });
            }
          }
        } else {
          update("installing");
          const result = await installTo(async (currentApp) => {
            const item = await install.mutateAsync({ skill, currentApp });
            if (targets.length > 1) update("enabling");
            return [item];
          }, targets);
          id = result.installed[0].id;
          failures.push(...result.failures);
        }
        const failedApps = failures.map((failure) => failure.app);
        for (const { app, error } of failures)
          recordResult(id, app, true, error);
        update(failures.length ? "partial" : "success", {
          installedId: id,
          failedApps,
        });
        if (notify) {
          const apps = (failures.length ? failedApps : targets)
            .map((app) => APP_DISPLAY_NAME[app])
            .join(t("mcpPage.listSeparator"));
          if (failures.length)
            toast.warning(t("skillsPage.toast.enableFailed", { apps }), {
              closeButton: true,
            });
          else
            toast.success(
              t("skillsPage.toast.installed", { name: skill.name, apps }),
              { closeButton: true },
            );
        }
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        const { title, description } = formatSkillError(
          message,
          t,
          "skills.installFailed",
        );
        update("failed", { error: description || title });
      } finally {
        active.current.delete(key);
      }
    };
    tail.current = tail.current.then(run, run);
  };

  const enqueue = (skills: DiscoverableSkill[], targets: AppId[]) => {
    for (const skill of skills)
      schedule(
        { skill, targets: [...targets], phase: "waiting" },
        skills.length === 1,
      );
  };

  return {
    tasks,
    enqueue,
    retry: (task: Task) => schedule(task, true),
    clearFinished: () =>
      setTasks(
        (prev) => new Map([...prev].filter(([, task]) => isPendingTask(task))),
      ),
  };
}

export type SkillInstallQueue = ReturnType<typeof useSkillInstallQueue>;
