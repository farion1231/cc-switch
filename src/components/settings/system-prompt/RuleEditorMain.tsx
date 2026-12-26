import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { formatCharCount } from "./rules";
import type { RuleEditorController } from "./useRuleEditor";

export function RuleEditorMain({ editor }: { editor: RuleEditorController }) {
  const { t } = useTranslation();
  const {
    rule,
    language,
    sourceTruncated,
    isReplaceSection,
    sectionTag,
    sourceParts,
    canUseOriginal,
    occurrenceStats,
    promptScrollRef,
    promptInputRef,
    errors,
    touched,
    update,
    touch,
    useOriginal,
    status,
  } = editor;
  const error = errors.prompt && touched.prompt;
  const input = (
    <Textarea
      ref={promptInputRef}
      id="system-prompt-rule-prompt"
      value={rule.prompt}
      placeholder={
        isReplaceSection
          ? t("systemPrompt.editor.sectionNewPlaceholder", {
              tag: sectionTag || "tag",
            })
          : t("systemPrompt.editor.promptPlaceholder")
      }
      aria-invalid={error || undefined}
      className={cn(
        "font-mono text-caption leading-relaxed",
        sourceParts
          ? "my-1 min-h-[80px] resize-none overflow-hidden py-1.5"
          : "min-h-[220px]",
      )}
      onChange={(event) => update({ prompt: event.target.value })}
      onBlur={() => touch("prompt")}
    />
  );
  return (
    <main className="min-w-0 space-y-3.5">
      <div className="space-y-1.5">
        <div className="flex min-h-7 flex-wrap items-center justify-between gap-2">
          <label
            htmlFor="system-prompt-rule-prompt"
            className="text-caption font-medium text-fg-2"
          >
            {sourceParts
              ? t("systemPrompt.editor.inPlaceHint", { tag: sectionTag })
              : isReplaceSection
                ? t("systemPrompt.editor.sectionNewTitle")
                : t("systemPrompt.editor.promptLabel")}
          </label>
          <Button
            variant="quiet"
            size="compact"
            type="button"
            disabled={!canUseOriginal}
            onClick={useOriginal}
          >
            {isReplaceSection
              ? t("systemPrompt.editor.useOriginalSection")
              : t("systemPrompt.editor.useOriginal")}
          </Button>
        </div>
        {occurrenceStats.count > 1 && status === "matched" && (
          <p className="rounded-control border border-border bg-subtle px-3 py-2 text-caption leading-relaxed text-fg-2">
            {t("systemPrompt.editor.multipleSectionsHint", {
              count: occurrenceStats.count,
              tag: sectionTag,
            })}
          </p>
        )}
        {sourceParts ? (
          <div
            ref={promptScrollRef}
            className="relative max-h-[14rem] overflow-y-auto rounded-control border border-border bg-subtle p-3"
          >
            <pre className="m-0 whitespace-pre-wrap break-words font-mono text-caption leading-relaxed text-fg-3">
              {sourceParts.prefix}
            </pre>
            {input}
            <pre className="m-0 whitespace-pre-wrap break-words font-mono text-caption leading-relaxed text-fg-3">
              {sourceParts.suffix}
            </pre>
          </div>
        ) : (
          input
        )}
        <div className="flex flex-wrap items-center justify-between gap-2 text-caption text-fg-3">
          {error ? (
            <span className="text-danger-text">
              {isReplaceSection
                ? t("systemPrompt.editor.sectionNewEmptyError")
                : t("systemPrompt.editor.promptEmptyError")}
            </span>
          ) : (
            <span>{formatCharCount(t, language, rule.prompt.length)}</span>
          )}
          {sourceTruncated && <span>{t("systemPrompt.truncatedNotice")}</span>}
        </div>
      </div>
      <RulePreview editor={editor} />
    </main>
  );
}

function RulePreview({ editor }: { editor: RuleEditorController }) {
  const { t } = useTranslation();
  const {
    language,
    sourceText,
    trimmedPrompt,
    isReplaceSection,
    sectionTag,
    effective,
    occurrenceStats,
    restChars,
    showFullPreview,
    setShowFullPreview,
    status,
  } = editor;
  const ready = status === "matched" && Boolean(trimmedPrompt);
  const resultLength =
    effective?.length ??
    restChars + occurrenceStats.count * editor.rule.prompt.length;
  return (
    <section className="space-y-1.5 text-caption text-fg-2">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="font-medium">
          {t("systemPrompt.editor.effectivePreview")}
        </span>
        {isReplaceSection && ready && (
          <Button
            variant="quiet"
            size="compact"
            type="button"
            aria-expanded={showFullPreview}
            onClick={() => setShowFullPreview((value) => !value)}
          >
            {showFullPreview
              ? t("systemPrompt.editor.sectionPreviewFullHide")
              : t("systemPrompt.editor.sectionPreviewFullToggle")}
          </Button>
        )}
      </div>
      {ready && sourceText ? (
        <>
          <div className="flex flex-wrap gap-x-3 gap-y-1 tabular-nums">
            {isReplaceSection && (
              <span>
                {occurrenceStats.count > 1
                  ? t("systemPrompt.editor.sectionRestUnchangedMultiple", {
                      count: occurrenceStats.count,
                      tag: sectionTag,
                      chars: restChars.toLocaleString(language),
                    })
                  : t("systemPrompt.editor.sectionRestUnchanged", {
                      chars: restChars.toLocaleString(language),
                    })}
              </span>
            )}
            <span>
              {t("systemPrompt.editor.effectiveFromCapture", {
                total: sourceText.length.toLocaleString(language),
                result: resultLength.toLocaleString(language),
              })}
            </span>
          </div>
          {effective && (
            <pre className="m-0 max-h-56 overflow-auto whitespace-pre-wrap break-words rounded-control border border-border bg-subtle p-3 font-mono leading-relaxed text-fg-1">
              {effective}
            </pre>
          )}
        </>
      ) : (
        <p className="text-fg-3">
          {status && status !== "matched"
            ? t(`systemPrompt.editor.${status}`)
            : !trimmedPrompt
              ? t("systemPrompt.editor.effectiveEmpty")
              : isReplaceSection
                ? t("systemPrompt.editor.sectionPreviewNoSource", {
                    tag: sectionTag || "tag",
                  })
                : t("systemPrompt.editor.effectiveNoCapture")}
        </p>
      )}
    </section>
  );
}
