import { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  ChevronDown,
  ChevronRight,
  Copy,
  Crown,
  Folder,
  GitBranch,
  GitMerge,
  Loader2,
  Square,
  Terminal,
  Zap,
} from "lucide-react";
import type { AdeMessage } from "@/types/ade";
import { SessionMarkdown } from "@/components/sessions/reader/SessionMarkdown";
import { formatMessageTime } from "@/components/sessions/utils";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import { copyText } from "@/lib/clipboard";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { AdeMemberAvatar } from "./AdeMemberAvatar";
import { extractThinkingAndContent, pathBaseName } from "./adeUtils";

const formatThinkingChars = (count: number) =>
  count >= 1000 ? `${Number((count / 1000).toFixed(1))}k` : String(count);

interface AdeMessageCardProps {
  message: AdeMessage;
  workspaceDir?: string | null;
  showProviderBadge?: boolean;
  fallbackProviderIcon?: string | null;
  merging?: boolean;
  onMergeWorktree?: (messageId: string) => void;
  onCancelProcess?: (processId: string) => void;
}

export function AdeMessageCard({
  message,
  workspaceDir,
  showProviderBadge = false,
  fallbackProviderIcon,
  merging = false,
  onMergeWorktree,
  onCancelProcess,
}: AdeMessageCardProps) {
  const { t } = useTranslation();
  const [logsOpen, setLogsOpen] = useState(false);
  const [thinkingOpen, setThinkingOpen] = useState(false);
  const { thinking: resolvedThinking, content: resolvedContent } =
    extractThinkingAndContent(message.content, message.thinking);

  const handleCopy = async () => {
    try {
      await copyText(resolvedContent || resolvedThinking);
      toast.success(t("ade.copied"));
    } catch {
      toast.error(t("ade.copyFailed"));
    }
  };

  if (message.role === "system") {
    return (
      <div className="rounded-panel border border-border bg-subtle/50 px-3.5 py-2.5 text-caption text-fg-2">
        <SessionMarkdown
          content={message.content}
          projectDir={workspaceDir ?? undefined}
          variant="note"
        />
      </div>
    );
  }

  if (message.role === "user") {
    return (
      <div className="group/msg flex flex-col items-end gap-1">
        <div className="flex items-center gap-1.5 text-caption text-fg-3">
          {message.content && (
            <HoverTip content={t("ade.copy")}>
              <button
                type="button"
                aria-label={t("ade.copy")}
                onClick={() => void handleCopy()}
                className="flex h-5 w-5 items-center justify-center rounded-control text-fg-3 opacity-0 transition-opacity hover:bg-subtle hover:text-fg-1 focus-visible:opacity-100 group-hover/msg:opacity-100"
              >
                <Copy className="h-3 w-3" strokeWidth={1.5} />
              </button>
            </HoverTip>
          )}
          <time className="tabular-nums">
            {formatMessageTime(message.createdAt)}
          </time>
        </div>
        <div className="max-w-[78%] whitespace-pre-wrap break-words rounded-panel rounded-tr-[3px] bg-subtle px-3.5 py-2.5 text-body text-fg-1">
          {message.content}
        </div>
      </div>
    );
  }

  const isStreaming = message.status === "streaming";
  const wt = message.worktree;

  return (
    <div className="group/msg flex items-start gap-3">
      <div className="mt-0.5 shrink-0">
        {message.appId ? (
          <AdeMemberAvatar
            appId={message.appId}
            providerId={message.providerId}
            providerName={message.providerName}
            providerIcon={message.providerIcon ?? fallbackProviderIcon}
            showProviderBadge={showProviderBadge}
            size={28}
          />
        ) : (
          <div className="flex h-7 w-7 items-center justify-center rounded-full border border-border bg-surface">
            <Terminal className="h-3.5 w-3.5 text-fg-2" />
          </div>
        )}
      </div>

      <div className="min-w-0 flex-1 space-y-1.5">
        {(() => {
          const displayName = message.memberName || message.appId || "Agent";
          const showDistinctProvider = Boolean(
            message.providerName &&
              !displayName
                .toLowerCase()
                .includes(message.providerName.toLowerCase()),
          );
          const phaseLabel =
            message.phase === "dispatch"
              ? t("ade.phase.dispatch")
              : message.phase === "worker"
                ? t("ade.phase.worker")
                : message.phase === "synthesis"
                  ? t("ade.phase.synthesis")
                  : null;
          return (
            <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-caption">
              <span className="font-semibold text-fg-1">{displayName}</span>
              {message.isLead && (
                <span className="inline-flex items-center gap-0.5 rounded bg-action/10 px-1 py-px text-[10px] font-medium text-action">
                  <Crown className="h-2.5 w-2.5" />
                  {t("ade.leadBadge")}
                </span>
              )}
              {phaseLabel && (
                <span className="text-[11px] text-fg-3">{phaseLabel}</span>
              )}
              {showDistinctProvider && (
                <span className="max-w-[160px] truncate text-fg-3">
                  {message.providerName}
                </span>
              )}
              {message.isTemp && (
                <span className="inline-flex items-center gap-0.5 rounded bg-subtle px-1 py-px text-[10px] text-fg-2">
                  <Zap className="h-2.5 w-2.5" />
                  {t("ade.tempBadge")}
                </span>
              )}
              {message.workspaceDir &&
                message.workspaceDir !== workspaceDir && (
                  <span
                    title={message.workspaceDir}
                    className="inline-flex max-w-[140px] items-center gap-0.5 rounded bg-subtle/70 px-1.5 py-px text-[10px] text-fg-2"
                  >
                    <Folder className="h-2.5 w-2.5 shrink-0" />
                    <span className="truncate">
                      {pathBaseName(message.workspaceDir)}
                    </span>
                  </span>
                )}
              {isStreaming && typeof message.pid === "number" && (
                <span className="font-mono text-[10px] tabular-nums text-fg-3">
                  PID {message.pid}
                </span>
              )}
              {message.status === "cancelled" && (
                <span className="rounded bg-warning-soft px-1.5 py-px text-[10px] text-warning-text">
                  {t("ade.statusCancelled")}
                </span>
              )}
              <div className="ms-auto flex items-center gap-1.5">
                <time className="text-[11px] tabular-nums text-fg-3">
                  {formatMessageTime(message.createdAt)}
                </time>
                {isStreaming && message.processId && onCancelProcess && (
                  <HoverTip content={t("ade.stopProcess")}>
                    <button
                      type="button"
                      aria-label={t("ade.stopProcess")}
                      onClick={() =>
                        onCancelProcess(message.processId as string)
                      }
                      className="inline-flex h-5 items-center gap-1 rounded-full border border-border bg-surface px-2 text-badge text-fg-2 transition-colors hover:border-danger/40 hover:bg-danger-soft hover:text-danger-text"
                    >
                      <Square className="h-2 w-2 fill-current" />
                      <span>{t("ade.stopProcessShort")}</span>
                    </button>
                  </HoverTip>
                )}
                {(resolvedContent || resolvedThinking) && (
                  <HoverTip content={t("ade.copy")}>
                    <button
                      type="button"
                      aria-label={t("ade.copy")}
                      onClick={() => void handleCopy()}
                      className="flex h-5 w-5 items-center justify-center rounded-control text-fg-3 opacity-0 transition-opacity hover:bg-subtle hover:text-fg-1 focus-visible:opacity-100 group-hover/msg:opacity-100"
                    >
                      <Copy className="h-3 w-3" strokeWidth={1.5} />
                    </button>
                  </HoverTip>
                )}
              </div>
            </div>
          );
        })()}

        {message.assignedTask && (
          <div className="rounded-control border border-border bg-subtle/50 px-2.5 py-1.5 text-caption text-fg-2">
            <span className="font-medium text-fg-1">
              {t("ade.assignedTaskPrefix")}
            </span>{" "}
            {message.assignedTask}
          </div>
        )}

        {isStreaming && message.activity && (
          <div className="inline-flex items-center gap-1.5 rounded-full bg-subtle px-2.5 py-1 text-caption text-fg-2">
            <Loader2 className="h-3 w-3 animate-spin" />
            <span className="truncate">{message.activity}</span>
          </div>
        )}

        {resolvedThinking.length > 0 && (
          <div className="min-w-0">
            <button
              type="button"
              data-ade-thinking-toggle
              aria-expanded={thinkingOpen}
              onClick={() => setThinkingOpen((prev) => !prev)}
              className="inline-flex h-7 max-w-full items-center gap-1.5 rounded-control px-2 text-caption text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1"
            >
              {isStreaming && !resolvedContent ? (
                <Loader2 className="h-3 w-3 shrink-0 animate-spin text-fg-3" />
              ) : thinkingOpen ? (
                <ChevronDown className="h-3 w-3 shrink-0 text-fg-3" />
              ) : (
                <ChevronRight className="h-3 w-3 shrink-0 text-fg-3" />
              )}
              <span className="shrink-0 italic">
                {isStreaming && !resolvedContent
                  ? t("ade.thinking")
                  : t("ade.thinkingToggle")}
              </span>
              {!thinkingOpen && (
                <span className="min-w-0 max-w-[320px] truncate text-fg-3">
                  {resolvedThinking.replace(/\s+/g, " ").trim()}
                </span>
              )}
              <span className="shrink-0 tabular-nums text-fg-3">
                ·{" "}
                {t("ade.thinkingChars", {
                  chars: formatThinkingChars(resolvedThinking.length),
                })}
              </span>
            </button>
            {thinkingOpen && (
              <div
                role="region"
                aria-label={t("ade.thinkingToggle")}
                className="mt-1 max-h-64 overflow-auto whitespace-pre-wrap rounded-control border border-border bg-subtle/40 px-3 py-2 text-caption italic leading-relaxed text-fg-2"
              >
                {resolvedThinking}
              </div>
            )}
          </div>
        )}

        {resolvedContent ? (
          <div className="min-w-0 text-body text-fg-1">
            <SessionMarkdown
              content={resolvedContent}
              projectDir={message.workspaceDir ?? workspaceDir ?? undefined}
            />
          </div>
        ) : isStreaming && !resolvedThinking ? (
          <div className="flex items-center gap-1.5 py-1 text-caption text-fg-3">
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
            <span>{t("ade.thinking")}</span>
          </div>
        ) : null}

        {message.error && (
          <div className="rounded-control border border-danger/30 bg-danger-soft px-3 py-2 text-caption text-danger-text">
            {message.error}
          </div>
        )}

        {(wt || message.logs.length > 0) && (
          <div className="flex flex-wrap items-center gap-2 pt-0.5">
            {wt && (
              <div className="inline-flex items-center gap-2 rounded-full border border-border bg-surface px-2.5 py-0.5 text-caption text-fg-2">
                <GitBranch className="h-3 w-3 text-fg-3" />
                <span className="max-w-[180px] truncate font-mono">
                  {wt.branch}
                </span>
                {wt.changedFiles > 0 && (
                  <span className="tabular-nums text-fg-3">
                    <span className="text-success-text">+{wt.insertions}</span>{" "}
                    <span className="text-danger-text">-{wt.deletions}</span>
                  </span>
                )}
                {wt.changedFiles > 0 && onMergeWorktree && (
                  <Button
                    variant="neutral"
                    size="compact"
                    disabled={merging || isStreaming}
                    onClick={() => onMergeWorktree(message.id)}
                    className="h-5 gap-1 rounded-full px-2 text-badge"
                  >
                    {merging ? (
                      <Loader2 className="h-2.5 w-2.5 animate-spin" />
                    ) : (
                      <GitMerge className="h-2.5 w-2.5" />
                    )}
                    <span>{t("ade.mergeWorktree")}</span>
                  </Button>
                )}
              </div>
            )}

            {message.logs.length > 0 && (
              <button
                type="button"
                aria-expanded={logsOpen}
                onClick={() => setLogsOpen((prev) => !prev)}
                className="inline-flex items-center gap-1 rounded-control px-1.5 py-0.5 text-caption text-fg-3 transition-colors hover:bg-subtle hover:text-fg-1"
              >
                {logsOpen ? (
                  <ChevronDown className="h-3 w-3" />
                ) : (
                  <ChevronRight className="h-3 w-3" />
                )}
                <span className="tabular-nums">
                  {t("ade.logsToggle", { count: message.logs.length })}
                </span>
              </button>
            )}
          </div>
        )}

        {logsOpen && message.logs.length > 0 && (
          <pre
            className={cn(
              "max-h-48 overflow-auto rounded-control border border-border bg-subtle/60 p-2.5 font-mono text-[11px] leading-relaxed text-fg-2",
            )}
          >
            {message.logs.join("\n")}
          </pre>
        )}
      </div>
    </div>
  );
}
