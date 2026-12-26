import { useTranslation } from "react-i18next";
import type {
  CapturedSystemPrompt,
  SystemPromptRule,
} from "@/lib/api/settings";
import { isTextEditableTarget } from "@/utils/domUtils";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { RuleEditorMain } from "./RuleEditorMain";
import { RuleEditorSidebar } from "./RuleEditorSidebar";
import { useRuleEditor } from "./useRuleEditor";

export function RuleEditorDialog({
  initialRule,
  sourceId,
  rules,
  saving,
  captures,
  onClose,
  onSave,
}: {
  initialRule: SystemPromptRule;
  sourceId?: string;
  rules: SystemPromptRule[];
  saving: boolean;
  captures: CapturedSystemPrompt[];
  onClose: () => void;
  onSave: (rule: SystemPromptRule) => void;
}) {
  const { t } = useTranslation();
  const editor = useRuleEditor({
    initialRule,
    sourceId,
    rules,
    captures,
    onSave,
  });

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !saving) onClose();
      }}
    >
      <DialogContent
        className="max-w-4xl h-[84vh]"
        onEscapeKeyDown={(event) => {
          if (isTextEditableTarget(event.target)) event.preventDefault();
        }}
      >
        <DialogHeader>
          <DialogTitle>{t("systemPrompt.editor.title")}</DialogTitle>
          <DialogDescription>
            {t("systemPrompt.editor.description")}
          </DialogDescription>
        </DialogHeader>
        <div
          ref={(node) => {
            if (node) node.inert = saving;
          }}
          className="min-h-0 flex-1 overflow-y-auto px-6 py-3 [scrollbar-gutter:stable]"
        >
          <div className="space-y-3">
            <div className="space-y-1.5">
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-caption font-medium text-fg-2">
                  {t("systemPrompt.editor.overrideMode")}
                </span>
                <SegmentedControl
                  size="sm"
                  aria-label={t("systemPrompt.editor.overrideMode")}
                  value={editor.rule.mode}
                  onValueChange={editor.changeMode}
                  items={[
                    { value: "append", label: t("systemPrompt.modeAppend") },
                    { value: "prepend", label: t("systemPrompt.modePrepend") },
                    { value: "replace", label: t("systemPrompt.modeReplace") },
                    {
                      value: "replaceSection",
                      label: t("systemPrompt.modeReplaceSection"),
                    },
                  ]}
                />
              </div>
              <p className="text-caption leading-relaxed text-fg-3">
                {editor.modeHint}
              </p>
            </div>
            <div className="grid gap-4 md:grid-cols-[320px_minmax(0,1fr)]">
              <RuleEditorSidebar editor={editor} />
              <RuleEditorMain editor={editor} />
            </div>
          </div>
        </div>
        <DialogFooter>
          <Button variant="outline" disabled={saving} onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button
            variant="solid"
            disabled={editor.invalid || saving}
            onClick={editor.save}
          >
            {t("common.save")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
