import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type {
  CapturedSystemPrompt,
  SystemPromptOverrideMode,
  SystemPromptRule,
} from "@/lib/api/settings";
import { REFUSAL_SECTION_TAG } from "./constants";
import {
  applyRuleText,
  defaultCaptureId,
  indexSamples,
  isSupportedApp,
  sampleStatus,
} from "./rules";
import {
  extractSectionContent,
  extractSectionParts,
  isValidSectionTag,
  listPromptSections,
  looksLikeTagMatch,
  normalizeSectionTag,
  sectionOccurrenceStats,
} from "./promptText";

export function useRuleEditor({
  initialRule,
  sourceId,
  captures,
  rules,
  onSave,
}: {
  initialRule: SystemPromptRule;
  sourceId?: string;
  captures: CapturedSystemPrompt[];
  rules: SystemPromptRule[];
  onSave: (rule: SystemPromptRule) => void;
}) {
  const { t, i18n } = useTranslation();
  const language = i18n.resolvedLanguage || i18n.language || "en";
  const [rule, setRule] = useState(initialRule);
  const [pickedCaptureId, chooseCapture] = useState(
    () => sourceId ?? defaultCaptureId(captures, initialRule),
  );
  const [showFullPreview, setShowFullPreview] = useState(false);
  const pickedCapture = captures.find((item) => item.id === pickedCaptureId);
  const sourceText = pickedCapture?.text;
  const sourceTruncated = pickedCapture?.truncated;
  const blockEnds = pickedCapture?.blockEnds;
  const trimmedPrompt = rule.prompt.trim();
  const isReplaceSection = rule.mode === "replaceSection";
  const sectionTag = normalizeSectionTag(rule.sectionTag);
  const sectionTagValid = isValidSectionTag(sectionTag);
  const orderedSections = useMemo(() => {
    if (!isReplaceSection || !sourceText) return [];
    return listPromptSections(sourceText, blockEnds).sort(
      (a, b) =>
        Number(b.tag === REFUSAL_SECTION_TAG) -
        Number(a.tag === REFUSAL_SECTION_TAG),
    );
  }, [isReplaceSection, sourceText, blockEnds]);
  const detectedSection = orderedSections.find(
    (item) => item.tag === sectionTag,
  );
  const errors = {
    name: !rule.name.trim(),
    apps: !rule.apps.some(isSupportedApp),
    match: !isReplaceSection && !rule.matchText.trim(),
    sectionTag: isReplaceSection && !sectionTagValid,
    prompt: !trimmedPrompt,
  };
  type Field = keyof typeof errors;
  const [touched, setTouched] = useState<Partial<Record<Field, boolean>>>({});
  const touch = (field: Field) =>
    setTouched((previous) => ({ ...previous, [field]: true }));
  const update = (patch: Partial<SystemPromptRule>) =>
    setRule((previous) => ({ ...previous, ...patch }));
  const toggleApp = (app: string, checked: boolean) => {
    update({
      apps: checked
        ? [...rule.apps, app]
        : rule.apps.filter((item) => item !== app),
    });
    touch("apps");
  };

  const sourceParts = useMemo(
    () =>
      sourceText && isReplaceSection && sectionTagValid
        ? extractSectionParts(sourceText, sectionTag, blockEnds)
        : null,
    [sourceText, isReplaceSection, sectionTag, sectionTagValid, blockEnds],
  );
  const sourceSectionMissing = Boolean(
    sourceText && isReplaceSection && sectionTagValid && !sourceParts,
  );
  const canUseOriginal = Boolean(
    sourceText && !sourceTruncated && (!isReplaceSection || sourceParts),
  );
  const occurrenceStats = useMemo(
    () =>
      sourceParts && sourceText
        ? sectionOccurrenceStats(sourceText, sectionTag, blockEnds)
        : { count: 0, chars: 0 },
    [sourceText, sourceParts, sectionTag, blockEnds],
  );
  const restChars = (sourceText?.length ?? 0) - occurrenceStats.chars;

  const drafts = useRef(new Map<string | null, string>());
  const changeMode = (value: string) => {
    const mode = value as SystemPromptOverrideMode;
    if (mode === rule.mode) return;
    if ((mode === "replaceSection") === isReplaceSection) {
      update({ mode });
      return;
    }
    // Keep a separate draft for full prompts and each editable section.
    drafts.current.set(isReplaceSection ? sectionTag : null, rule.prompt);
    if (mode !== "replaceSection") {
      update({ mode, prompt: drafts.current.get(null) ?? "" });
      return;
    }
    const tag =
      sectionTag ||
      (looksLikeTagMatch(rule.matchText)
        ? normalizeSectionTag(rule.matchText)
        : "");
    const sections =
      !tag && sourceText ? listPromptSections(sourceText, blockEnds) : [];
    const next =
      tag ||
      (sections.find((s) => s.tag === REFUSAL_SECTION_TAG) ?? sections[0])
        ?.tag ||
      "";
    update({
      mode,
      sectionTag: next,
      prompt:
        drafts.current.get(next) ??
        (next && sourceText
          ? extractSectionContent(sourceText, next, blockEnds)
          : "") ??
        "",
    });
  };
  const updateSectionTag = (raw: string) => {
    const tag = normalizeSectionTag(raw);
    if (tag !== sectionTag && sectionTagValid) {
      if (rule.prompt === sourceParts?.content)
        drafts.current.delete(sectionTag);
      else drafts.current.set(sectionTag, rule.prompt);
    }
    const original =
      sourceText && extractSectionContent(sourceText, tag, blockEnds);
    const prompt =
      tag === sectionTag
        ? rule.prompt
        : ((tag && drafts.current.get(tag)) ?? original ?? "");
    update({ sectionTag: raw, prompt });
  };
  const chooseSection = (tag: string) => {
    updateSectionTag(tag);
    touch("sectionTag");
  };
  const useOriginal = () => {
    if (!canUseOriginal || !sourceText) return;
    if (isReplaceSection && sourceParts)
      update({ prompt: sourceParts.content });
    else update({ mode: "replace", prompt: sourceText });
    touch("prompt");
  };
  const prepared = {
    ...rule,
    name: rule.name.trim(),
    apps: rule.apps.filter(isSupportedApp),
    matchText: isReplaceSection ? `<${sectionTag}>` : rule.matchText.trim(),
    sectionTag: isReplaceSection ? sectionTag : "",
  };
  const samples = useMemo(
    () => indexSamples(captures, rules, initialRule.id),
    [captures, rules, initialRule.id],
  );
  const results = samples.map((sample) => ({
    capture: sample.item,
    status: sampleStatus(sample, prepared),
  }));
  const status = results.find(
    (result) => result.capture.id === pickedCaptureId,
  )?.status;
  const matched = results.filter(
    (result) => result.status === "matched",
  ).length;
  const invalid = Object.values(errors).some(Boolean);
  const save = () => {
    if (!invalid) onSave(prepared);
  };
  const effective =
    trimmedPrompt &&
    sourceText &&
    status === "matched" &&
    (!isReplaceSection || showFullPreview)
      ? applyRuleText(sourceText, prepared, blockEnds)
      : null;

  const promptScrollRef = useRef<HTMLDivElement | null>(null);
  const promptInputRef = useRef<HTMLTextAreaElement | null>(null);
  useEffect(() => {
    const input = promptInputRef.current;
    if (!sourceParts || !input) return;
    const border = input.offsetHeight - input.clientHeight;
    input.style.height = "auto";
    input.style.height = `${input.scrollHeight + border}px`;
  }, [rule.prompt, sourceParts]);
  useEffect(() => {
    setShowFullPreview(false);
    const scroller = promptScrollRef.current;
    const input = promptInputRef.current;
    if (!sourceParts || !scroller || !input) return;
    const frame = window.requestAnimationFrame(() => {
      scroller.scrollTop = Math.max(
        0,
        input.offsetTop - scroller.clientHeight * 0.35,
      );
    });
    return () => window.cancelAnimationFrame(frame);
  }, [sourceParts, rule.mode, pickedCaptureId]);
  const modeHint = {
    append: t("systemPrompt.editor.appendHint"),
    prepend: t("systemPrompt.editor.prependHint"),
    replace: t("systemPrompt.editor.replaceHint"),
    replaceSection: t("systemPrompt.editor.replaceSectionHint", {
      tag: sectionTag || "tag",
    }),
  }[rule.mode];
  return {
    language,
    rule,
    results,
    status,
    matched,
    sourceText,
    sourceTruncated,
    pickedCapture,
    pickedCaptureId,
    trimmedPrompt,
    isReplaceSection,
    sectionTag,
    sectionTagValid,
    detectedSection,
    orderedSections,
    errors,
    invalid,
    touched,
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
    modeHint,
    update,
    touch,
    toggleApp,
    changeMode,
    updateSectionTag,
    chooseSection,
    chooseCapture,
    save,
    useOriginal,
  };
}
export type RuleEditorController = ReturnType<typeof useRuleEditor>;
