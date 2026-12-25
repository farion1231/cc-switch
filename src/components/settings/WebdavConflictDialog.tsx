import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronRight, Folder, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { SessionDiff } from "@/components/sessions/reader/SessionDiff";
import { settingsApi } from "@/lib/api";
import { buildTextDiff } from "@/lib/textDiff";
import type {
  WebDavConflictComparison,
  WebDavConflictResolution,
  WebDavMergeResult,
  WebDavSyncConflict,
} from "@/types";

type Conflicts = Extract<WebDavMergeResult, { status: "conflicts" }>;

export function WebdavConflictDialog({
  conflicts,
  busy,
  onCancel,
  onResolve,
}: {
  conflicts: Conflicts;
  busy: boolean;
  onCancel: () => void;
  onResolve: (resolution: WebDavConflictResolution) => void;
}) {
  const { t } = useTranslation();
  const [choices, setChoices] = useState<WebDavConflictResolution["choices"]>(
    {},
  );
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [comparing, setComparing] = useState<WebDavSyncConflict | null>(null);
  const [preview, setPreview] = useState<WebDavConflictComparison | null>(null);
  const [previewError, setPreviewError] = useState(false);
  const items = [
    ...new Map(conflicts.conflicts.map((c) => [c.id, c])).values(),
  ];
  const allSelected = items.every((c) => selected.has(c.id));
  const skillGroups = new Map<string, WebDavSyncConflict[]>();
  const otherConflicts: WebDavSyncConflict[] = [];
  for (const conflict of items) {
    const path = conflict.entity.startsWith("files/")
      ? conflict.entity.slice("files/".length)
      : "";
    const separator = path.indexOf("/");
    if (separator <= 0) {
      otherConflicts.push(conflict);
      continue;
    }
    const directory = path.slice(0, separator);
    const files = skillGroups.get(directory) ?? [];
    files.push(conflict);
    skillGroups.set(directory, files);
  }

  useEffect(() => {
    if (!comparing) return;
    let active = true;
    settingsApi.webdavSyncPreviewConflict(conflicts.token, comparing.id).then(
      (value) => {
        if (active) setPreview(value);
      },
      () => {
        if (active) setPreviewError(true);
      },
    );
    return () => {
      active = false;
    };
  }, [comparing, conflicts.token]);

  const choose = (ids: string[], side: "local" | "remote") => {
    setChoices((current) => ({
      ...current,
      ...Object.fromEntries(ids.map((id) => [id, side])),
    }));
  };
  const select = (ids: string[], checked: boolean) => {
    setSelected((current) => {
      const next = new Set(current);
      for (const id of ids) {
        if (checked) next.add(id);
        else next.delete(id);
      }
      return next;
    });
  };
  const choiceButtons = (conflict: WebDavSyncConflict) =>
    (["local", "remote"] as const).map((side) => (
      <Button
        key={side}
        type="button"
        size="sm"
        disabled={busy}
        variant={choices[conflict.id] === side ? "default" : "secondary"}
        aria-pressed={choices[conflict.id] === side}
        onClick={() => choose([conflict.id], side)}
      >
        {t(`settings.webdavSync.conflicts.${side}`)}
        {conflict.kind === `${side}_deleted` && (
          <span> · {t("common.delete")}</span>
        )}
      </Button>
    ));

  const conflictItem = (conflict: WebDavSyncConflict, directory?: string) => (
    <fieldset
      key={conflict.id}
      disabled={busy}
      className="space-y-2 rounded border border-border p-3"
    >
      <legend className="max-w-full break-all text-sm" title={conflict.entity}>
        {directory
          ? conflict.entity.slice(`files/${directory}/`.length)
          : conflict.entity}
        {conflict.field ? ` / ${conflict.field}` : ""}
      </legend>
      <div className="flex flex-wrap items-center gap-2">
        <Checkbox
          aria-label={t("settings.webdavSync.conflicts.selectItem", {
            entity: `${conflict.entity}${conflict.field ? ` / ${conflict.field}` : ""}`,
          })}
          checked={selected.has(conflict.id)}
          disabled={busy}
          onCheckedChange={(checked) => select([conflict.id], checked)}
        />
        {choiceButtons(conflict)}
        <Button
          type="button"
          size="sm"
          variant="outline"
          disabled={busy}
          onClick={() => {
            setPreview(null);
            setPreviewError(false);
            setComparing(conflict);
          }}
        >
          {t("settings.webdavSync.conflicts.compare")}
        </Button>
      </div>
    </fieldset>
  );

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !busy) onCancel();
      }}
    >
      <DialogContent className="max-w-3xl">
        <DialogHeader>
          <DialogTitle>{t("settings.webdavSync.conflicts.title")}</DialogTitle>
          <DialogDescription>
            {t("settings.webdavSync.conflicts.description")}
          </DialogDescription>
        </DialogHeader>
        <div className="flex flex-wrap items-center gap-3 border-b border-border px-6 py-3">
          <label className="flex items-center gap-2 text-sm">
            <Checkbox
              checked={
                allSelected ? true : selected.size ? "indeterminate" : false
              }
              disabled={busy}
              onCheckedChange={(checked) =>
                setSelected(new Set(checked ? items.map((c) => c.id) : []))
              }
            />
            {t("settings.webdavSync.conflicts.selectAll")}
          </label>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            disabled={busy}
            onClick={() =>
              setSelected(
                new Set(
                  items.filter((c) => !selected.has(c.id)).map((c) => c.id),
                ),
              )
            }
          >
            {t("settings.webdavSync.conflicts.invertSelection")}
          </Button>
          {(["local", "remote"] as const).map((side) => (
            <Button
              key={side}
              type="button"
              size="sm"
              variant="secondary"
              disabled={busy || !selected.size}
              onClick={() => choose([...selected], side)}
            >
              {t(
                `settings.webdavSync.conflicts.${side === "local" ? "bulkLocal" : "bulkRemote"}`,
              )}
            </Button>
          ))}
          <span role="status" className="text-xs text-fg-2">
            {t("settings.webdavSync.conflicts.selectionCount", {
              selected: selected.size,
              total: items.length,
              resolved: Object.keys(choices).length,
            })}
          </span>
        </div>
        <div className="min-h-0 flex-auto space-y-3 overflow-y-auto px-6 py-3">
          {otherConflicts.map((conflict) => conflictItem(conflict))}
          {[...skillGroups].map(([directory, files]) => {
            const selectedCount = files.filter((file) =>
              selected.has(file.id),
            ).length;
            return (
              <Collapsible
                key={directory}
                defaultOpen
                role="group"
                aria-label={directory}
                className="rounded border border-border"
              >
                <div className="flex items-center gap-2 bg-subtle px-3 py-2">
                  <Checkbox
                    aria-label={t(
                      "settings.webdavSync.conflicts.selectDirectory",
                      { directory },
                    )}
                    checked={
                      selectedCount === files.length
                        ? true
                        : selectedCount
                          ? "indeterminate"
                          : false
                    }
                    disabled={busy}
                    onCheckedChange={(checked) =>
                      select(
                        files.map((file) => file.id),
                        checked,
                      )
                    }
                  />
                  <CollapsibleTrigger asChild>
                    <button
                      type="button"
                      className="group flex min-w-0 flex-1 items-center gap-2 text-left text-sm font-medium"
                    >
                      <ChevronRight className="h-4 w-4 shrink-0 transition-transform group-data-[state=open]:rotate-90" />
                      <Folder className="h-4 w-4 shrink-0 text-fg-2" />
                      <span className="break-all">{directory}</span>
                      <span className="shrink-0 text-xs font-normal text-fg-2">
                        ({files.length})
                      </span>
                    </button>
                  </CollapsibleTrigger>
                </div>
                <CollapsibleContent className="space-y-3 border-t border-border p-3">
                  {files.map((conflict) => conflictItem(conflict, directory))}
                </CollapsibleContent>
              </Collapsible>
            );
          })}
        </div>
        <DialogFooter>
          <Button
            type="button"
            variant="secondary"
            disabled={busy}
            onClick={onCancel}
          >
            {t("common.cancel")}
          </Button>
          <Button
            type="button"
            disabled={busy || !items.every((c) => choices[c.id])}
            onClick={() => onResolve({ token: conflicts.token, choices })}
          >
            {busy && <Loader2 className="mr-2 h-4 w-4 animate-spin" />}
            {t("settings.webdavSync.conflicts.apply")}
          </Button>
        </DialogFooter>
      </DialogContent>
      <Dialog
        open={!!comparing}
        onOpenChange={(open) => {
          if (!open) setComparing(null);
        }}
      >
        <DialogContent
          className="w-[calc(100vw-2rem)] max-w-6xl"
          zIndex="alert"
        >
          <DialogHeader>
            <DialogTitle>
              {t("settings.webdavSync.conflicts.compare")}
            </DialogTitle>
            <DialogDescription className="break-all">
              {comparing?.entity}
              {comparing?.field ? ` / ${comparing.field}` : ""}
            </DialogDescription>
          </DialogHeader>
          <div className="min-h-0 flex-auto overflow-y-auto px-6 py-3">
            {previewError ? (
              <p role="alert">
                {t("settings.webdavSync.conflicts.previewFailed")}
              </p>
            ) : !preview ? (
              <div role="status">
                <Loader2 className="h-5 w-5 animate-spin" />
                <span className="sr-only">
                  {t("settings.webdavSync.conflicts.loading")}
                </span>
              </div>
            ) : (
              <>
                <div className="grid grid-cols-2 gap-3 pb-2 text-sm">
                  {(["local", "remote"] as const).map((side) => (
                    <div key={side}>
                      <span className="font-medium">
                        {t(
                          `settings.webdavSync.conflicts.${side === "local" ? "localVersion" : "remoteVersion"}`,
                        )}
                      </span>
                      {preview[side].size !== undefined && (
                        <p className="font-mono text-xs text-fg-2">
                          {t("settings.webdavSync.conflicts.fileMetadata", {
                            size: preview[side].size,
                            mode: preview[side].mode,
                          })}
                        </p>
                      )}
                      {!["text", "json"].includes(preview[side].kind) && (
                        <p className="text-fg-2">
                          {t(
                            `settings.webdavSync.conflicts.${preview[side].kind}`,
                          )}
                        </p>
                      )}
                      {preview[side].truncated && (
                        <p className="text-warning-text">
                          {t("settings.webdavSync.conflicts.truncated")}
                        </p>
                      )}
                    </div>
                  ))}
                </div>
                <SessionDiff
                  text={buildTextDiff(
                    preview.local.content,
                    preview.remote.content,
                  )}
                  sideBySide
                />
              </>
            )}
          </div>
          <DialogFooter>
            {comparing && choiceButtons(comparing)}
            <Button
              type="button"
              variant="outline"
              onClick={() => setComparing(null)}
            >
              {t("common.close")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Dialog>
  );
}
