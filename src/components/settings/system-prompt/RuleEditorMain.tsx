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
    sourceText,
    sourceTruncated,
    trimmedPrompt,
    isReplaceSection,
    sectionTag,
    sectionTagValid,
    effective,
    sourceParts,
    sourceSectionMissing,
    canUseOriginal,
    occurrenceStats,
    restChars,
    promptScrollRef,
    promptInputRef,
    showFullPreview,
    setShowFullPreview,
    errors,
    touched,
    update,
    touch,
    useOriginal,
  } = editor;

  return (
    <main className="min-w-0 space-y-3.5">
      {isReplaceSection ? (
        <div className="space-y-1.5">
          <div className="flex min-h-7 flex-wrap items-center justify-between gap-2">
            <span className="text-caption font-medium text-fg-2">
              {sourceParts
                ? t("systemPrompt.editor.inPlaceHint", {
                    tag: sectionTag,
                  })
                : t("systemPrompt.editor.sectionNewTitle")}
            </span>
            <Button
              variant="quiet"
              size="compact"
              type="button"
              disabled={!canUseOriginal}
              onClick={useOriginal}
            >
              {t("systemPrompt.editor.useOriginalSection")}
            </Button>
          </div>
          {occurrenceStats.count > 1 && (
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
              <Textarea
                ref={promptInputRef}
                id="system-prompt-rule-prompt"
                aria-label={t("systemPrompt.editor.sectionNewTitle")}
                value={rule.prompt}
                placeholder={t("systemPrompt.editor.sectionNewPlaceholder", {
                  tag: sectionTag || "tag",
                })}
                aria-invalid={
                  errors.prompt && touched.prompt ? true : undefined
                }
                className="my-1 min-h-[80px] resize-none overflow-hidden py-1.5 font-mono text-caption leading-relaxed"
                onChange={(event) => update({ prompt: event.target.value })}
                onBlur={() => touch("prompt")}
              />
              <pre className="m-0 whitespace-pre-wrap break-words font-mono text-caption leading-relaxed text-fg-3">
                {sourceParts.suffix}
              </pre>
            </div>
          ) : (
            <>
              {sourceText && sectionTagValid && sourceSectionMissing && (
                <p className="rounded-control border border-border bg-subtle px-3 py-2 text-caption text-fg-2">
                  {t("systemPrompt.editor.sectionNotFound", {
                    tag: sectionTag,
                  })}
                </p>
              )}
              {!sourceText && (
                <p className="text-caption text-fg-3">
                  {t("systemPrompt.editor.sectionPreviewNoSource", {
                    tag: sectionTag || "tag",
                  })}
                </p>
              )}
              <Textarea
                id="system-prompt-rule-prompt"
                aria-label={t("systemPrompt.editor.sectionNewTitle")}
                value={rule.prompt}
                placeholder={t("systemPrompt.editor.sectionNewPlaceholder", {
                  tag: sectionTag || "tag",
                })}
                aria-invalid={
                  errors.prompt && touched.prompt ? true : undefined
                }
                className="min-h-[180px] font-mono text-caption leading-relaxed"
                onChange={(event) => update({ prompt: event.target.value })}
                onBlur={() => touch("prompt")}
              />
            </>
          )}
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span
              className={cn(
                "text-caption",
                errors.prompt && touched.prompt
                  ? "text-danger-text"
                  : "text-fg-3",
              )}
            >
              {errors.prompt && touched.prompt
                ? t("systemPrompt.editor.sectionNewEmptyError")
                : formatCharCount(t, language, rule.prompt.length)}
            </span>
            {sourceTruncated && (
              <span className="text-caption text-fg-3">
                {t("systemPrompt.truncatedNotice")}
              </span>
            )}
          </div>
        </div>
      ) : (
        <div className="space-y-1.5">
          <div className="flex min-h-7 flex-wrap items-center justify-between gap-2">
            <label
              htmlFor="system-prompt-rule-prompt"
              className="text-caption font-medium text-fg-2"
            >
              {t("systemPrompt.editor.promptLabel")}
            </label>
            <Button
              variant="quiet"
              size="compact"
              type="button"
              disabled={!canUseOriginal}
              onClick={useOriginal}
            >
              {t("systemPrompt.editor.useOriginal")}
            </Button>
          </div>
          <Textarea
            id="system-prompt-rule-prompt"
            value={rule.prompt}
            placeholder={t("systemPrompt.editor.promptPlaceholder")}
            aria-invalid={errors.prompt && touched.prompt ? true : undefined}
            className="min-h-[220px] font-mono text-caption leading-relaxed"
            onChange={(event) => update({ prompt: event.target.value })}
            onBlur={() => touch("prompt")}
          />
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span
              className={cn(
                "text-caption",
                errors.prompt && touched.prompt
                  ? "text-danger-text"
                  : "text-fg-3",
              )}
            >
              {errors.prompt && touched.prompt
                ? t("systemPrompt.editor.promptEmptyError")
                : formatCharCount(t, language, rule.prompt.length)}
            </span>
            {sourceTruncated && (
              <span className="text-caption text-fg-3">
                {t("systemPrompt.truncatedNotice")}
              </span>
            )}
          </div>
        </div>
      )}

      <div className="space-y-1.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="block text-caption font-medium text-fg-2">
            {t("systemPrompt.editor.effectivePreview")}
          </span>
          {isReplaceSection && effective?.matched && (
            <Button
              variant="quiet"
              size="compact"
              type="button"
              onClick={() => setShowFullPreview((value) => !value)}
            >
              {showFullPreview
                ? t("systemPrompt.editor.sectionPreviewFullHide")
                : t("systemPrompt.editor.sectionPreviewFullToggle")}
            </Button>
          )}
        </div>
        {isReplaceSection ? (
          !trimmedPrompt ? (
            <p className="text-caption text-fg-3">
              {t("systemPrompt.editor.effectiveEmpty")}
            </p>
          ) : !sourceText ? (
            <p className="text-caption text-fg-3">
              {t("systemPrompt.editor.sectionPreviewNoSource", {
                tag: sectionTag || "tag",
              })}
            </p>
          ) : !sectionTagValid || !sourceParts ? (
            <p className="text-caption text-fg-3">
              {t("systemPrompt.editor.sectionNotFound", {
                tag: sectionTag || "tag",
              })}
            </p>
          ) : (
            <>
              <div className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-control border border-border bg-subtle px-3 py-2 text-caption text-fg-2">
                <span className="font-medium text-fg-1">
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
                <span>
                  {t("systemPrompt.editor.effectiveFromCapture", {
                    total: sourceText.length.toLocaleString(language),
                    result: (
                      effective?.text.length ?? rule.prompt.length
                    ).toLocaleString(language),
                  })}
                </span>
              </div>
              {showFullPreview && effective && (
                <pre className="m-0 max-h-56 overflow-auto whitespace-pre-wrap break-words rounded-control border border-border bg-subtle p-3 font-mono text-caption leading-relaxed text-fg-1">
                  {effective.text}
                </pre>
              )}
            </>
          )
        ) : effective ? (
          <>
            <pre className="m-0 max-h-56 overflow-auto whitespace-pre-wrap break-words rounded-control border border-border bg-subtle p-3 font-mono text-caption leading-relaxed text-fg-1">
              {effective.text}
            </pre>
            <p className="text-caption text-fg-3">
              {effective.matched
                ? t("systemPrompt.editor.effectiveFromCapture", {
                    total: sourceText?.length.toLocaleString(language) ?? "",
                    result: effective.text.length.toLocaleString(language),
                  })
                : effective.sectionMissing
                  ? t("systemPrompt.editor.sectionNotFound", {
                      tag: sectionTag || "tag",
                    })
                  : effective.hasSource
                    ? t("systemPrompt.editor.effectiveUnmatched")
                    : t("systemPrompt.editor.effectiveNoCapture")}
            </p>
          </>
        ) : (
          <p className="text-caption text-fg-3">
            {t("systemPrompt.editor.effectiveEmpty")}
          </p>
        )}
      </div>
    </main>
  );
}
