import { useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Plus, X } from "lucide-react";
import { FIELD_CLASS, LABEL_CLASS, V7Dialog } from "@/components/mcp/formBits";
import { Button } from "@/components/ui/button";
import { DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { extractErrorMessage } from "@/utils/errorUtils";
import {
  parseTagInput,
  type PersonalMetadataUpdate,
} from "@/utils/personalMetadata";

interface PersonalMetadataDialogProps {
  item: { id: string; name: string; notes?: string; tags?: string[] };
  tagCounts: ReadonlyMap<string, number>;
  pending: boolean;
  onSave: (data: PersonalMetadataUpdate) => Promise<unknown>;
  onClose: () => void;
}

export function PersonalMetadataDialog({
  item,
  tagCounts,
  pending,
  onSave,
  onClose,
}: PersonalMetadataDialogProps) {
  const { t } = useTranslation();
  const id = useId();
  const [notes, setNotes] = useState(item.notes ?? "");
  const [draft, setDraft] = useState<string | string[]>(item.tags ?? []);
  const input = typeof draft === "string" ? draft : draft.join(", ");
  const tags =
    typeof draft === "string" ? parseTagInput(draft, item.tags) : draft;
  const savingRef = useRef(false);
  const choices = new Set([...tags, ...tagCounts.keys()]);

  const save = async () => {
    if (savingRef.current || pending) return;
    savingRef.current = true;
    try {
      await onSave({ id: item.id, notes: notes.trim() || null, tags });
      toast.success(t("personalMetadata.saved"));
      onClose();
    } catch (error) {
      toast.error(t("personalMetadata.saveFailed"), {
        description: extractErrorMessage(error) || String(error),
      });
    } finally {
      savingRef.current = false;
    }
  };

  return (
    <V7Dialog
      open
      className="overflow-y-auto"
      onOpenChange={(open) => {
        if (!open && !pending) onClose();
      }}
    >
      <div className="flex min-w-0 flex-col gap-1.5">
        <DialogTitle className="text-section [overflow-wrap:anywhere]">
          {t("personalMetadata.title", { name: item.name || item.id })}
        </DialogTitle>
        <DialogDescription id={id} className="text-caption text-fg-2">
          {t("personalMetadata.localOnly")}
        </DialogDescription>
      </div>
      <form
        className="flex min-w-0 flex-col gap-4"
        onSubmit={(event) => {
          event.preventDefault();
          void save();
        }}
      >
        <label className="flex flex-col gap-1.5">
          <span className={LABEL_CLASS}>{t("personalMetadata.notes")}</span>
          <textarea
            aria-describedby={id}
            rows={4}
            disabled={pending}
            className={cn(FIELD_CLASS, "h-auto resize-y py-2")}
            value={notes}
            onChange={(event) => setNotes(event.target.value)}
          />
        </label>
        <div className="flex flex-col gap-1.5">
          <div className="flex items-center justify-between">
            <label htmlFor={id + "-tags"} className={LABEL_CLASS}>
              {t("personalMetadata.tags")}
            </label>
            <button
              type="button"
              disabled={pending || !input}
              onClick={() => setDraft("")}
              className="text-caption text-fg-2 hover:text-fg-1 disabled:opacity-50"
            >
              {t("common.clear")}
            </button>
          </div>
          <input
            id={id + "-tags"}
            className={FIELD_CLASS}
            value={input}
            autoComplete="off"
            placeholder={t("mcpPage.drawer.tagsPlaceholder")}
            disabled={pending}
            onChange={(event) => setDraft(event.target.value)}
          />
          {choices.size > 0 && (
            <div className="flex max-h-36 flex-wrap gap-1.5 overflow-y-auto py-1">
              {[...choices].map((tag) => {
                const selected = tags.includes(tag);
                const Icon = selected ? X : Plus;
                return (
                  <button
                    key={tag}
                    type="button"
                    aria-pressed={selected}
                    disabled={pending}
                    className={cn(
                      "inline-flex max-w-full items-center gap-1 rounded-full border px-2 py-0.5 text-caption hover:border-fg-3",
                      selected
                        ? "border-ring bg-action-soft text-action-text"
                        : "border-border text-fg-2",
                    )}
                    onClick={() =>
                      setDraft(
                        selected
                          ? tags.filter((value) => value !== tag)
                          : [...tags, tag],
                      )
                    }
                  >
                    <span className="truncate" title={tag}>
                      {tag}
                    </span>
                    <Icon aria-hidden className="h-3 w-3 shrink-0" />
                  </button>
                );
              })}
            </div>
          )}
        </div>
        <div className="flex justify-end gap-2">
          <Button
            type="button"
            variant="neutral"
            size="regular"
            disabled={pending}
            onClick={onClose}
          >
            {t("common.cancel")}
          </Button>
          <Button
            type="submit"
            variant="solid"
            size="regular"
            disabled={pending}
          >
            {pending ? t("common.saving") : t("common.save")}
          </Button>
        </div>
      </form>
    </V7Dialog>
  );
}
