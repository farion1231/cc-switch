import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, Copy, Pencil, Plus } from "lucide-react";
import type { CapturedSystemPrompt } from "@/lib/api/settings";
import { copyText } from "@/lib/clipboard";
import { toast } from "@/lib/toast";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { REFUSAL_SECTION_TAG } from "./constants";
import { appLabel } from "./rules";
import { extractSectionContent } from "./promptText";

export function PromptPreviewDialog({
  item,
  onClose,
  onEditRefusal,
  onUseAsRule,
}: {
  item: CapturedSystemPrompt;
  onClose: () => void;
  onEditRefusal: (item: CapturedSystemPrompt) => void;
  onUseAsRule: (item: CapturedSystemPrompt) => void;
}) {
  const { t, i18n } = useTranslation();
  const language = i18n.resolvedLanguage || i18n.language || "en";
  const [copied, setCopied] = useState(false);
  const hasRefusalSection =
    extractSectionContent(item.text, REFUSAL_SECTION_TAG, item.blockEnds) !==
    null;

  const copyPreview = async () => {
    try {
      await copyText(item.text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch (error) {
      toast.error(error instanceof Error ? error.message : String(error));
    }
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogContent className="max-w-3xl">
        <DialogHeader>
          <DialogTitle className="flex flex-wrap items-center gap-2">
            {t("systemPrompt.previewTitle")}
          </DialogTitle>
          <DialogDescription>
            {t("systemPrompt.previewDescription", {
              apps: item.apps.map((app) => appLabel(app, t)).join(" / "),
              chars: item.text.length.toLocaleString(language),
            })}
          </DialogDescription>
        </DialogHeader>
        <div className="min-h-0 flex-1 overflow-y-auto px-6 py-3">
          {item.truncated && (
            <div className="mb-2 rounded-control border border-border bg-subtle px-3 py-2 text-caption text-fg-2">
              {t("systemPrompt.truncatedNotice")}
            </div>
          )}
          {hasRefusalSection && (
            <div className="mb-2 flex flex-wrap items-center justify-between gap-2 rounded-control border border-border bg-subtle px-3 py-2">
              <span className="min-w-0 flex-1 text-caption text-fg-2">
                {t("systemPrompt.refusalSectionFound")}
              </span>
              <Button
                variant="neutral"
                size="compact"
                onClick={() => onEditRefusal(item)}
              >
                <Pencil className="h-3.5 w-3.5" />
                {t("systemPrompt.editRefusalSection")}
              </Button>
            </div>
          )}
          <pre className="m-0 max-h-[52vh] overflow-auto whitespace-pre-wrap break-words rounded-control border border-border bg-subtle p-3 font-mono text-caption leading-relaxed text-fg-1">
            {item.text}
          </pre>
        </div>
        <DialogFooter>
          <Button
            variant="neutral"
            size="regular"
            onClick={() => void copyPreview()}
          >
            {copied ? (
              <Check className="h-3.5 w-3.5" />
            ) : (
              <Copy className="h-3.5 w-3.5" />
            )}
            {copied ? t("systemPrompt.copied") : t("systemPrompt.copy")}
          </Button>
          <Button
            variant="neutral"
            size="regular"
            onClick={() => onUseAsRule(item)}
          >
            <Plus className="h-3.5 w-3.5" />
            {t("systemPrompt.useAsRule")}
          </Button>
          <Button variant="solid" size="regular" onClick={onClose}>
            {t("systemPrompt.close")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
