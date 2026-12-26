import { useTranslation } from "react-i18next";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { SUPPORTED_APPS } from "./constants";
import { appLabel, formatCharCount, formatTime } from "./rules";
import { promptSnippet } from "./promptText";
import type { RuleEditorController } from "./useRuleEditor";

export function RuleEditorSidebar({
  editor,
}: {
  editor: RuleEditorController;
}) {
  const { t } = useTranslation();
  const {
    rule,
    language,
    results,
    matched,
    pickedCapture,
    pickedCaptureId,
    isReplaceSection,
    sectionTag,
    sectionTagValid,
    orderedSections,
    detectedSection,
    sourceSectionMissing,
    errors,
    touched,
    update,
    touch,
    toggleApp,
    updateSectionTag,
    chooseSection,
    chooseCapture,
  } = editor;

  return (
    <aside className="min-w-0 space-y-3">
      <div className="space-y-1.5">
        <label
          htmlFor="system-prompt-rule-name"
          className="flex h-7 items-center text-caption font-medium text-fg-2"
        >
          {t("systemPrompt.editor.name")}
        </label>
        <Input
          id="system-prompt-rule-name"
          value={rule.name}
          placeholder={t("systemPrompt.editor.namePlaceholder")}
          aria-invalid={errors.name && touched.name ? true : undefined}
          onChange={(event) => update({ name: event.target.value })}
          onBlur={() => touch("name")}
        />
        {errors.name && touched.name && (
          <p className="text-caption text-danger-text">
            {t("systemPrompt.editor.nameEmptyError")}
          </p>
        )}
      </div>

      <div className="space-y-1.5">
        <div className="flex flex-wrap items-baseline gap-x-2">
          <span className="text-caption font-medium text-fg-2">
            {t("systemPrompt.editor.apps")}
          </span>
          <span className="text-caption text-fg-3">
            {t("systemPrompt.editor.appsHint")}
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
          {SUPPORTED_APPS.map((app) => (
            <label
              key={app}
              className="flex cursor-pointer select-none items-center gap-2 text-body text-fg-1"
            >
              <Checkbox
                checked={rule.apps.includes(app)}
                onCheckedChange={(checked) => toggleApp(app, checked === true)}
              />
              {appLabel(app, t)}
            </label>
          ))}
        </div>
        {errors.apps && touched.apps && (
          <p className="text-caption text-danger-text">
            {t("systemPrompt.editor.appsEmptyError")}
          </p>
        )}
      </div>

      {!isReplaceSection && (
        <div className="space-y-1.5">
          <label
            htmlFor="system-prompt-rule-match"
            className="block text-caption font-medium text-fg-2"
          >
            {t("systemPrompt.editor.matchText")}
          </label>
          <Input
            id="system-prompt-rule-match"
            value={rule.matchText}
            placeholder={t("systemPrompt.editor.matchTextPlaceholder")}
            aria-invalid={errors.match && touched.match ? true : undefined}
            onChange={(event) => update({ matchText: event.target.value })}
            onBlur={() => touch("match")}
          />
          {errors.match && touched.match ? (
            <p className="text-caption text-danger-text">
              {t("systemPrompt.editor.matchTextEmptyError")}
            </p>
          ) : (
            <p className="text-caption text-fg-3">
              {t("systemPrompt.editor.matchTextHelp")}
            </p>
          )}
        </div>
      )}

      {results.length > 0 ? (
        <div className="space-y-1.5">
          <label
            htmlFor="system-prompt-source-select"
            className="flex flex-wrap items-center justify-between gap-1 text-caption font-medium text-fg-2"
          >
            {t("systemPrompt.editor.pickPreview")}
            <span
              role="status"
              className="rounded-full bg-subtle px-2 py-0.5 tabular-nums text-fg-1"
            >
              {t("systemPrompt.editor.scope", {
                matched,
                total: results.length,
              })}
            </span>
          </label>
          <Select
            value={pickedCaptureId || undefined}
            onValueChange={chooseCapture}
          >
            <SelectTrigger id="system-prompt-source-select" className="w-full">
              <SelectValue>
                {pickedCapture && (
                  <span className="text-caption">
                    {pickedCapture.apps
                      .map((app) => appLabel(app, t))
                      .join(" / ")}{" "}
                    · {formatCharCount(t, language, pickedCapture.text.length)}{" "}
                    · {formatTime(pickedCapture.lastSeen, language)}
                  </span>
                )}
              </SelectValue>
            </SelectTrigger>
            <SelectContent
              position="popper"
              className="max-h-[min(18rem,var(--radix-select-content-available-height))] w-[var(--radix-select-trigger-width)]"
            >
              {results.map(({ capture, status }) => (
                <SelectItem
                  key={capture.id}
                  value={capture.id}
                  className="text-caption [&>span:last-child]:min-w-0 [&>span:last-child]:w-full"
                >
                  <span className="flex justify-between gap-2">
                    <span className="truncate">
                      {capture.apps.map((app) => appLabel(app, t)).join(" / ")}
                    </span>
                    <span className="shrink-0 tabular-nums">
                      {formatCharCount(t, language, capture.text.length)}
                    </span>
                  </span>
                  <span className="flex justify-between gap-2 text-fg-3">
                    <span className="shrink-0">
                      {formatTime(capture.lastSeen, language)}
                    </span>
                    <span
                      className={
                        status === "matched" ? "text-success-text" : "text-end"
                      }
                    >
                      {t(
                        `systemPrompt.editor.${status === "differing" || status === "oversized" ? "unmatched" : status}`,
                      )}
                    </span>
                  </span>
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          {pickedCapture && (
            <p
              className="truncate text-caption text-fg-3"
              title={promptSnippet(pickedCapture.text)}
            >
              {promptSnippet(pickedCapture.text)}
            </p>
          )}
        </div>
      ) : (
        isReplaceSection && (
          <div className="rounded-control border border-border bg-subtle px-3 py-2 text-caption leading-relaxed text-fg-2">
            {t("systemPrompt.editor.noSourceHint")}
          </div>
        )
      )}
      {isReplaceSection && (
        <div className="space-y-3">
          {orderedSections.length > 0 && (
            <div className="space-y-1.5">
              <label
                htmlFor="system-prompt-rule-section-select"
                className="block text-caption font-medium text-fg-2"
              >
                {t("systemPrompt.editor.sectionSelectLabel")}
              </label>
              <Select
                value={detectedSection ? sectionTag : ""}
                onValueChange={chooseSection}
              >
                <SelectTrigger
                  id="system-prompt-rule-section-select"
                  className="w-full"
                >
                  <SelectValue
                    placeholder={t(
                      "systemPrompt.editor.sectionSelectPlaceholder",
                    )}
                  />
                </SelectTrigger>
                <SelectContent position="popper" className="max-h-64">
                  {orderedSections.map((section) => (
                    <SelectItem
                      key={section.tag}
                      value={section.tag}
                      className="text-caption"
                    >
                      <span className="font-mono">{section.tag}</span>
                      <span className="ml-auto shrink-0 pl-2 tabular-nums text-fg-2">
                        {" · "}
                        {formatCharCount(t, language, section.content.length)}
                      </span>
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          )}

          <div className="space-y-1.5">
            <label
              htmlFor="system-prompt-rule-section"
              className="block text-caption font-medium text-fg-2"
            >
              {orderedSections.length > 0
                ? t("systemPrompt.editor.sectionTagCustom")
                : t("systemPrompt.editor.sectionTag")}
            </label>
            <Input
              id="system-prompt-rule-section"
              value={rule.sectionTag}
              placeholder={t("systemPrompt.editor.sectionTagPlaceholder")}
              aria-invalid={
                errors.sectionTag && touched.sectionTag ? true : undefined
              }
              onChange={(event) => updateSectionTag(event.target.value)}
              onBlur={() => touch("sectionTag")}
            />
            {errors.sectionTag && touched.sectionTag ? (
              <p className="text-caption text-danger-text">
                {sectionTag
                  ? t("systemPrompt.editor.sectionTagInvalidError")
                  : t("systemPrompt.editor.sectionTagEmptyError")}
              </p>
            ) : sourceSectionMissing ? (
              <p className="text-caption text-fg-3">
                {t("systemPrompt.editor.sectionNotFound", {
                  tag: sectionTag,
                })}
              </p>
            ) : (
              <p className="text-caption text-fg-3">
                {sectionTagValid
                  ? t("systemPrompt.editor.derivedMatchNote", {
                      tag: sectionTag,
                    })
                  : t("systemPrompt.editor.sectionTagHelp")}
              </p>
            )}
          </div>
        </div>
      )}
    </aside>
  );
}
