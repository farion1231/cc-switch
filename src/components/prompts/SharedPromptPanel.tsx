import { useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Pencil, Plus, Trash2 } from "lucide-react";
import {
  MatrixCell,
  MatrixColumnHeader,
  MatrixColumnHighlight,
  NeutralBadge,
} from "@/components/mcp/AppMatrix";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import { useDelayedFlag } from "@/hooks/useDelayedFlag";
import { promptsApi, type AppId, type SharedPrompt } from "@/lib/api";
import { promptKeys, useSharedPromptsQuery } from "@/lib/query/prompts";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";
import { PromptPageFrame, type PromptScope } from "./PromptPageFrame";
import { SharedPromptForm } from "./SharedPromptForm";
import {
  firstLine,
  formatSize,
  showPromptToast,
  utf8Bytes,
} from "./promptUtils";

interface SharedPromptPanelProps {
  apps: AppId[];
  onAppChange: (scope: PromptScope) => void;
  onNavigationBlockedChange?: (blocked: boolean) => void;
}

export function SharedPromptPanel({
  apps,
  onAppChange,
  onNavigationBlockedChange,
}: SharedPromptPanelProps) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const sharedQuery = useSharedPromptsQuery();
  const sharedPrompts = sharedQuery.data ?? [];
  const columnApps = [
    ...new Set([...apps, ...sharedPrompts.flatMap((prompt) => prompt.apps)]),
  ];
  const [isFormOpen, setIsFormOpen] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [writePending, setWritePending] = useState(false);
  const writeLockRef = useRef(false);
  const controlsDisabled = useDelayedFlag(writePending) || isFormOpen;
  const editingPrompt = sharedPrompts.find(({ id }) => id === editingId);

  useEffect(() => {
    onNavigationBlockedChange?.(writePending);
    return () => onNavigationBlockedChange?.(false);
  }, [writePending, onNavigationBlockedChange]);

  const runWrite = async (write: () => Promise<void>) => {
    if (writeLockRef.current) return false;
    writeLockRef.current = true;
    setWritePending(true);
    try {
      await write();
      return true;
    } catch (error) {
      toast.error(t("prompts.saveFailed"), {
        description: extractErrorMessage(error) || undefined,
      });
      return false;
    } finally {
      await queryClient.invalidateQueries({ queryKey: promptKeys.all });
      writeLockRef.current = false;
      setWritePending(false);
    }
  };

  const setAppTicked = (targets: SharedPrompt[], app: AppId, ticked: boolean) =>
    runWrite(async () => {
      for (const prompt of targets) {
        const otherApps = prompt.apps.filter((id) => id !== app);
        await promptsApi.upsertSharedPrompt({
          ...prompt,
          apps: ticked ? [...otherApps, app] : otherApps,
        });
      }
    });

  const openForm = (id: string | null) => {
    if (writeLockRef.current) return;
    setEditingId(id);
    setIsFormOpen(true);
  };

  const handleSave = async (prompt: SharedPrompt) => {
    const isSaved = await runWrite(() => promptsApi.upsertSharedPrompt(prompt));
    if (!isSaved) return;
    setIsFormOpen(false);
    showPromptToast(t, {
      title: t(editingId ? "prompts.toast.saved" : "prompts.toast.added", {
        name: prompt.name,
      }),
    });
  };

  const handleDelete = async (prompt: SharedPrompt) => {
    const isDeleted = await runWrite(() =>
      promptsApi.deleteSharedPrompt(prompt.id),
    );
    if (!isDeleted) return;
    showPromptToast(t, {
      title: t("prompts.toast.deleted", { name: prompt.name }),
      undoneTitle: t("prompts.toast.restored", { name: prompt.name }),
      onUndo: async () => {
        await promptsApi.upsertSharedPrompt(prompt);
        await queryClient.invalidateQueries({ queryKey: promptKeys.all });
      },
    });
  };

  return (
    <PromptPageFrame
      app="shared"
      apps={apps}
      onAppChange={onAppChange}
      appSwitchDisabled={writePending}
      count={sharedPrompts.length}
      help={{
        title: t("prompts.shared.helpTitle"),
        text: t("prompts.shared.helpText"),
      }}
      primary={{
        label: t("prompts.shared.add"),
        onClick: () => openForm(null),
        disabled: controlsDisabled,
      }}
      moreItems={[]}
    >
      {sharedPrompts.length === 0 ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-2 px-10 pb-10 text-center">
          {sharedQuery.isPending ? (
            <p className="m-0 text-body text-fg-2">{t("prompts.loading")}</p>
          ) : sharedQuery.isError ? (
            <>
              <p className="m-0 text-body text-fg-2">
                {t("prompts.loadFailed")}
              </p>
              <Button
                variant="neutral"
                size="regular"
                onClick={() => void sharedQuery.refetch()}
              >
                {t("common.retry")}
              </Button>
            </>
          ) : (
            <>
              <h2 className="m-0 text-section text-fg-1">
                {t("prompts.shared.emptyTitle")}
              </h2>
              <p className="m-0 max-w-[460px] text-body text-fg-2">
                {t("prompts.shared.emptyBody")}
              </p>
              <Button
                variant="neutral"
                size="regular"
                className="mt-2"
                onClick={() => openForm(null)}
              >
                <Plus className="h-3.5 w-3.5" />
                {t("prompts.shared.add")}
              </Button>
            </>
          )}
        </div>
      ) : (
        <div className="min-h-0 overflow-auto scroll-stable rounded-panel border border-border bg-surface">
          <MatrixColumnHighlight>
            <div className="min-w-[560px]">
              <div className="sticky top-0 z-10 flex h-11 items-center border-b border-border bg-subtle pe-2 ps-4">
                <span className="min-w-0 flex-1 text-caption font-semibold text-fg-2">
                  {t("prompts.name")}
                </span>
                <div className="flex shrink-0">
                  {columnApps.map((app) => {
                    const ticked = sharedPrompts.filter((prompt) =>
                      prompt.apps.includes(app),
                    );
                    const unticked = sharedPrompts.filter(
                      (prompt) => !prompt.apps.includes(app),
                    );
                    return (
                      <MatrixColumnHeader
                        key={app}
                        app={app}
                        enabledCount={ticked.length}
                        totalCount={sharedPrompts.length}
                        scopeTotal={sharedPrompts.length}
                        scopeEnabled={ticked.length}
                        scopeFailed={0}
                        scopeKind="all"
                        noun={t("prompts.shared.noun")}
                        disabled={controlsDisabled}
                        onEnableRest={() =>
                          void setAppTicked(unticked, app, true)
                        }
                        onDisableAll={() =>
                          void setAppTicked(ticked, app, false)
                        }
                      />
                    );
                  })}
                </div>
                <span aria-hidden="true" className="w-16 shrink-0" />
              </div>
              <ul
                aria-label={t("prompts.shared.listLabel")}
                className="m-0 list-none p-0"
              >
                {sharedPrompts.map((prompt, index) => {
                  const isTickedAnywhere = prompt.apps.length > 0;
                  const inlineApps = prompt.inlineApps ?? [];
                  const inlineUse = inlineApps.length
                    ? t("prompts.shared.inlineUse", {
                        apps: inlineApps
                          .map((app) => APP_DISPLAY_NAME[app])
                          .join(t("mcpPage.listSeparator")),
                      })
                    : "";
                  const isUsed = isTickedAnywhere || Boolean(inlineUse);
                  const detail = [
                    t(`prompts.shared.${prompt.position}`),
                    inlineUse,
                    formatSize(utf8Bytes(prompt.content)),
                    firstLine(prompt.content),
                  ]
                    .filter(Boolean)
                    .join(" · ");
                  return (
                    <li
                      key={prompt.id}
                      onClick={() => openForm(prompt.id)}
                      className={cn(
                        "flex h-14 cursor-pointer items-center pe-2 ps-4 transition-colors duration-150 hover:bg-subtle",
                        index > 0 && "border-t border-border",
                      )}
                    >
                      <div className="flex min-w-0 flex-1 flex-col pe-3">
                        <div className="flex min-w-0 items-center gap-1.5">
                          <span
                            title={prompt.name}
                            className="min-w-0 truncate text-body font-medium"
                          >
                            {prompt.name}
                          </span>
                          {isTickedAnywhere ? null : (
                            <NeutralBadge>
                              {t("mcpPage.notEnabled")}
                            </NeutralBadge>
                          )}
                        </div>
                        <span
                          title={detail}
                          className="min-w-0 truncate text-caption text-fg-2"
                        >
                          {detail}
                        </span>
                      </div>
                      <div className="flex shrink-0">
                        {columnApps.map((app) => {
                          const isTicked = prompt.apps.includes(app);
                          const state = isTicked ? "on" : "off";
                          return (
                            <MatrixCell
                              key={app}
                              app={app}
                              state={state}
                              disabled={controlsDisabled}
                              label={t(`appMatrix.cell.${state}`, {
                                name: prompt.name,
                                app: APP_DISPLAY_NAME[app],
                              })}
                              onClick={() =>
                                void setAppTicked([prompt], app, !isTicked)
                              }
                            />
                          );
                        })}
                      </div>
                      <div
                        className="flex w-16 shrink-0 justify-end gap-1"
                        onClick={(event) => event.stopPropagation()}
                      >
                        <HoverTip content={t("common.edit")}>
                          <Button
                            type="button"
                            variant="quiet"
                            size="icon-compact"
                            disabled={controlsDisabled}
                            aria-label={t("prompts.editAria", {
                              name: prompt.name,
                            })}
                            onClick={() => openForm(prompt.id)}
                          >
                            <Pencil
                              className="h-[15px] w-[15px]"
                              strokeWidth={1.5}
                            />
                          </Button>
                        </HoverTip>
                        <HoverTip
                          content={
                            isTickedAnywhere
                              ? t("prompts.deleteBlocked")
                              : inlineUse || t("common.delete")
                          }
                        >
                          <Button
                            type="button"
                            variant="quiet"
                            size="icon-compact"
                            disabled={controlsDisabled}
                            aria-disabled={isUsed}
                            aria-label={t("prompts.shared.deleteAria", {
                              name: prompt.name,
                            })}
                            className="aria-disabled:cursor-not-allowed aria-disabled:opacity-45"
                            onClick={() => {
                              if (!isUsed) void handleDelete(prompt);
                            }}
                          >
                            <Trash2
                              className="h-[15px] w-[15px]"
                              strokeWidth={1.5}
                            />
                          </Button>
                        </HoverTip>
                      </div>
                    </li>
                  );
                })}
              </ul>
            </div>
          </MatrixColumnHighlight>
        </div>
      )}

      {isFormOpen ? (
        <SharedPromptForm
          initialPrompt={editingPrompt}
          takenNames={sharedPrompts
            .filter(({ id }) => id !== editingId)
            .map(({ name }) => name)}
          saving={writePending}
          onSave={(prompt) => void handleSave(prompt)}
          onClose={() => setIsFormOpen(false)}
        />
      ) : null}
    </PromptPageFrame>
  );
}
