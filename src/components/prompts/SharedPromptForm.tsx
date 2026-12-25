import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { SegmentedControl } from "@/components/ui/segmented-control";
import {
  Sheet,
  SheetDescription,
  SheetPageContent,
} from "@/components/ui/sheet";
import type { SharedPrompt, SharedPromptPosition } from "@/lib/api";
import { cn } from "@/lib/utils";
import { FieldError, promptFieldClass } from "./PromptFormPanel";
import {
  charCount,
  findSharedPromptNames,
  formatSharedPromptToken,
  formatSize,
  utf8Bytes,
} from "./promptUtils";

interface SharedPromptFormProps {
  initialPrompt?: SharedPrompt;
  takenNames: string[];
  saving: boolean;
  onSave: (prompt: SharedPrompt) => void;
  onClose: () => void;
}

export function SharedPromptForm({
  initialPrompt,
  takenNames,
  saving,
  onSave,
  onClose,
}: SharedPromptFormProps) {
  const { t } = useTranslation();
  const baseId = useId();
  const [name, setName] = useState(initialPrompt?.name ?? "");
  const [position, setPosition] = useState<SharedPromptPosition>(
    initialPrompt?.position ?? "start",
  );
  const [content, setContent] = useState(initialPrompt?.content ?? "");
  const [attempted, setAttempted] = useState(false);

  const nameError = !name.trim()
    ? t("prompts.nameRequired")
    : takenNames.includes(name.trim())
      ? t("prompts.shared.nameTaken")
      : /[{}]/.test(name)
        ? t("prompts.shared.nameInvalid")
        : "";
  const contentError = !content.trim()
    ? t("prompts.shared.contentRequired")
    : findSharedPromptNames(content).length
      ? t("prompts.shared.contentNested")
      : "";
  const showNameError = attempted && Boolean(nameError);
  const showContentError = attempted && Boolean(contentError);
  const appCount = initialPrompt?.apps.length ?? 0;
  const title = t(
    initialPrompt ? "prompts.shared.editTitle" : "prompts.shared.add",
  );

  const handleClose = () => {
    if (!saving) onClose();
  };

  const handleSave = () => {
    setAttempted(true);
    if (nameError || contentError) {
      document
        .getElementById(`${baseId}-${nameError ? "name" : "content"}`)
        ?.focus();
      return;
    }
    onSave({
      id: initialPrompt?.id ?? `shared-${Date.now()}`,
      name: name.trim(),
      content: content.trim(),
      position,
      apps: initialPrompt?.apps ?? [],
    });
  };

  return (
    <Sheet
      open
      modal={false}
      onOpenChange={(open) => {
        if (!open) handleClose();
      }}
    >
      <SheetPageContent
        title={title}
        closeLabel={t("common.back")}
        onEscapeKeyDown={(event) => {
          if (saving) event.preventDefault();
        }}
      >
        <SheetDescription className="sr-only">
          {t("prompts.shared.formDescription")}
        </SheetDescription>

        <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto scroll-stable overscroll-contain px-6 pb-6 pt-5">
          <div className="flex shrink-0 flex-col gap-1.5">
            <label
              htmlFor={`${baseId}-name`}
              className="text-body font-medium text-fg-1"
            >
              {t("prompts.name")}
              <span aria-hidden="true" className="ms-0.5 text-danger-text">
                *
              </span>
            </label>
            <input
              id={`${baseId}-name`}
              type="text"
              value={name}
              onChange={(event) => setName(event.target.value)}
              disabled={saving}
              placeholder={t("prompts.namePlaceholder")}
              aria-required="true"
              aria-invalid={showNameError}
              aria-describedby={
                showNameError ? `${baseId}-name-error` : undefined
              }
              autoComplete="off"
              autoCorrect="off"
              autoCapitalize="off"
              className={cn(promptFieldClass, "h-8")}
            />
            {showNameError ? (
              <FieldError id={`${baseId}-name-error`}>{nameError}</FieldError>
            ) : null}
          </div>

          <div className="flex shrink-0 flex-col items-start gap-1.5">
            <span className="text-body font-medium text-fg-1">
              {t("prompts.shared.position")}
            </span>
            <SegmentedControl
              size="sm"
              aria-label={t("prompts.shared.position")}
              value={position}
              onValueChange={setPosition}
              items={[
                {
                  value: "start",
                  label: t("prompts.shared.start"),
                  disabled: saving,
                },
                {
                  value: "end",
                  label: t("prompts.shared.end"),
                  disabled: saving,
                },
              ]}
            />
            <span className="text-caption text-fg-2">
              {t("prompts.shared.tokenHint", {
                token: formatSharedPromptToken(
                  name.trim() || t("prompts.name"),
                ),
              })}
            </span>
          </div>

          <div className="flex min-h-[220px] flex-1 flex-col gap-1.5">
            <label
              htmlFor={`${baseId}-content`}
              className="text-body font-medium text-fg-1"
            >
              {t("prompts.content")}
            </label>
            <textarea
              id={`${baseId}-content`}
              value={content}
              onChange={(event) => setContent(event.target.value)}
              disabled={saving}
              spellCheck={false}
              autoCorrect="off"
              autoCapitalize="off"
              placeholder={t("prompts.shared.contentPlaceholder")}
              aria-invalid={showContentError}
              aria-describedby={
                showContentError ? `${baseId}-content-error` : undefined
              }
              className={cn(
                promptFieldClass,
                "min-h-[180px] flex-1 resize-none px-3 py-2.5 font-mono text-caption leading-[18px]",
              )}
            />
            <div className="flex items-start gap-3">
              {showContentError ? (
                <FieldError id={`${baseId}-content-error`}>
                  {contentError}
                </FieldError>
              ) : null}
              <span className="ms-auto shrink-0 whitespace-nowrap text-caption tabular-nums text-fg-2">
                {t("prompts.charCount", {
                  chars: charCount(content).toLocaleString(),
                  size: formatSize(utf8Bytes(content)),
                })}
              </span>
            </div>
          </div>
        </div>

        <div className="flex h-14 shrink-0 items-center justify-end gap-2 border-t border-border px-6">
          <Button
            type="button"
            variant="neutral"
            size="regular"
            onClick={handleClose}
            disabled={saving}
          >
            {t("common.cancel")}
          </Button>
          <Button
            type="button"
            variant="solid"
            size="regular"
            onClick={handleSave}
            disabled={saving}
          >
            {saving
              ? t("common.saving")
              : !initialPrompt
                ? t("prompts.addSubmit")
                : appCount
                  ? t("prompts.shared.saveAndUpdate", { count: appCount })
                  : t("common.save")}
          </Button>
        </div>
      </SheetPageContent>
    </Sheet>
  );
}
