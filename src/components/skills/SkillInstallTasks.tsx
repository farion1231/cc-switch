import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { isPendingTask, type SkillInstallQueue } from "./useSkillInstallQueue";

export function SkillInstallTasks({
  queue,
  onShowInstalled,
}: {
  queue: SkillInstallQueue;
  onShowInstalled: (id: string) => void;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const rows = [...queue.tasks.entries()];
  if (!rows.length) return null;
  const count = (phase: "partial" | "success" | "failed") =>
    rows.filter(([, task]) => task.phase === phase).length;
  const done = rows.filter(([, task]) => !isPendingTask(task)).length;
  const title = t("skillsPage.tasks.title");
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button type="button" variant="quiet" size="regular">
          {title}{" "}
          <span className="tabular-nums">
            {done}/{rows.length}
          </span>
        </Button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        aria-label={title}
        className="z-[110] w-[min(440px,90vw)] rounded-panel border border-border bg-surface p-3 text-fg-1 shadow-v7-md"
      >
        <div
          className="flex items-center justify-between gap-2 text-caption"
          aria-live="polite"
        >
          <span>
            {t("skillsPage.tasks.summary", {
              success: count("success"),
              partial: count("partial"),
              failed: count("failed"),
            })}
          </span>
          <Button
            type="button"
            variant="quiet"
            size="compact"
            disabled={!done}
            onClick={() => {
              if (done === rows.length) setOpen(false);
              queue.clearFinished();
            }}
          >
            {t("skillsPage.tasks.clear")}
          </Button>
        </div>
        <progress
          className="mb-1 h-1 w-full"
          aria-label={title}
          value={done}
          max={rows.length}
        />
        <div className="max-h-[min(52vh,420px)] overflow-y-auto divide-y divide-border">
          {rows.map(([key, task]) => {
            const { skill, phase, installedId, failedApps } = task;
            const source = [
              skill.repoHost,
              skill.repoOwner,
              skill.repoName,
              skill.directory,
            ]
              .filter(Boolean)
              .join("/");
            const names = task.targets
              .map((app) => APP_DISPLAY_NAME[app])
              .join(t("mcpPage.listSeparator"));
            const failed = failedApps
              ?.map((app) => APP_DISPLAY_NAME[app])
              .join(t("mcpPage.listSeparator"));
            return (
              <div
                key={key}
                className="flex items-center gap-2 py-2 text-caption"
              >
                <div className="min-w-0 flex-1">
                  <div
                    className="truncate text-body font-medium"
                    title={skill.name}
                  >
                    {skill.name}
                  </div>
                  <div className="truncate font-mono text-fg-3" title={source}>
                    {source}
                  </div>
                  <div className="text-fg-2">{names}</div>
                  <div
                    className={
                      phase === "failed" || phase === "partial"
                        ? "break-words text-danger-text"
                        : "text-fg-2"
                    }
                  >
                    {t(`skillsPage.tasks.${phase}`)}
                    {task.error && ` · ${task.error}`}
                    {failed && ` · ${failed}`}
                  </div>
                </div>
                {phase === "failed" || phase === "partial" ? (
                  <Button
                    type="button"
                    variant="neutral"
                    size="compact"
                    onClick={() => queue.retry(task)}
                  >
                    {phase === "partial"
                      ? t("skillsPage.tasks.retryApps")
                      : t("common.retry")}
                  </Button>
                ) : installedId ? (
                  <Button
                    type="button"
                    variant="quiet"
                    size="compact"
                    onClick={() => {
                      setOpen(false);
                      onShowInstalled(installedId);
                    }}
                  >
                    {t("common.view")}
                  </Button>
                ) : null}
              </div>
            );
          })}
        </div>
      </PopoverContent>
    </Popover>
  );
}
