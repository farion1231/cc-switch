import { useTranslation } from "react-i18next";
import { Folder, GitFork, Plus, Trash2 } from "lucide-react";
import type { AdeThreadSummary } from "@/types/ade";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import { formatRelativeTime } from "@/components/sessions/utils";
import { cn } from "@/lib/utils";
import { pathBaseName } from "./adeUtils";

interface AdeThreadListProps {
  threads: AdeThreadSummary[];
  activeThreadId: string | null;
  onSelect: (id: string) => void;
  onCreate: () => void;
  onDelete: (id: string) => void;
  creating?: boolean;
}

export function AdeThreadList({
  threads,
  activeThreadId,
  onSelect,
  onCreate,
  onDelete,
  creating = false,
}: AdeThreadListProps) {
  const { t } = useTranslation();

  return (
    <aside
      aria-label={t("ade.threadsLabel")}
      className="flex h-full w-[220px] shrink-0 flex-col border-e border-border bg-sidebar/40"
    >
      <div className="shrink-0 p-2.5">
        <Button
          variant="neutral"
          size="compact"
          className="w-full justify-start gap-1.5"
          disabled={creating}
          onClick={onCreate}
        >
          <Plus className="h-3.5 w-3.5" strokeWidth={2} />
          <span>{t("ade.newThread")}</span>
        </Button>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-3">
        {threads.length === 0 ? (
          <div className="px-2 py-8 text-center text-caption text-fg-3">
            {t("ade.noThreads")}
          </div>
        ) : (
          <div className="flex flex-col gap-0.5">
            {threads.map((thread) => {
              const selected = thread.id === activeThreadId;
              const relative = formatRelativeTime(thread.updatedAt, t);

              return (
                <div
                  key={thread.id}
                  className={cn(
                    "group relative flex items-center rounded-control transition-colors",
                    selected
                      ? "bg-selected text-fg-1"
                      : "text-fg-2 hover:bg-subtle hover:text-fg-1",
                  )}
                >
                  <button
                    type="button"
                    aria-current={selected ? "true" : undefined}
                    onClick={() => onSelect(thread.id)}
                    className="flex min-w-0 flex-1 flex-col gap-1 px-2.5 py-2 text-start"
                  >
                    <span className="truncate text-body text-fg-1">
                      {thread.title}
                    </span>
                    <div className="flex items-center gap-1.5 text-[11px] text-fg-3">
                      {thread.workspaceDir && (
                        <span
                          title={
                            thread.gitBranch
                              ? `${thread.workspaceDir} (${thread.gitBranch})`
                              : thread.workspaceDir
                          }
                          className="inline-flex min-w-0 items-center gap-1 truncate text-fg-3"
                        >
                          <Folder className="h-3 w-3 shrink-0" />
                          <span className="truncate">
                            {pathBaseName(thread.workspaceDir)}
                            {thread.gitBranch ? ` / ${thread.gitBranch}` : ""}
                          </span>
                        </span>
                      )}
                      {thread.worktreeIsolation && (
                        <GitFork className="h-3 w-3 shrink-0 text-route-text" />
                      )}
                      <span className="ms-auto shrink-0 tabular-nums">
                        {relative}
                      </span>
                    </div>
                  </button>
                  <HoverTip content={t("ade.deleteThread")} side="right">
                    <button
                      type="button"
                      aria-label={t("ade.deleteThread")}
                      onClick={(e) => {
                        e.stopPropagation();
                        onDelete(thread.id);
                      }}
                      className="me-1.5 flex h-6 w-6 shrink-0 items-center justify-center rounded-control text-fg-3 opacity-0 transition-opacity hover:bg-surface hover:text-danger focus-visible:opacity-100 group-hover:opacity-100"
                    >
                      <Trash2 className="h-3.5 w-3.5" strokeWidth={1.5} />
                    </button>
                  </HoverTip>
                </div>
              );
            })}
          </div>
        )}
      </div>
    </aside>
  );
}
