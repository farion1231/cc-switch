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
  isSupportedApp,
  ruleMatchesText,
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

type Touched = {
  name?: boolean;
  apps?: boolean;
  match?: boolean;
  sectionTag?: boolean;
  prompt?: boolean;
};

type EffectivePreview = {
  text: string;
  matched: boolean;
  hasSource: boolean;
  sectionMissing: boolean;
};

export function useRuleEditor({
  initialRule,
  sourceText: initialSourceText,
  sourceTruncated: initialSourceTruncated,
  captures,
  onSave,
}: {
  initialRule: SystemPromptRule;
  sourceText?: string;
  sourceTruncated?: boolean;
  captures: CapturedSystemPrompt[];
  onSave: (rule: SystemPromptRule) => void;
}) {
  const { t, i18n } = useTranslation();
  const language = i18n.resolvedLanguage || i18n.language || "en";
  const [rule, setRule] = useState<SystemPromptRule>(initialRule);
  const [pickedCaptureId, setPickedCaptureId] = useState(() =>
    initialSourceText
      ? (captures.find((item) => item.text === initialSourceText)?.id ?? "")
      : "",
  );
  const [showFullPreview, setShowFullPreview] = useState(false);
  const autoTagRef = useRef(false);
  const pickedCapture = captures.find((item) => item.id === pickedCaptureId);
  const sourceText = pickedCapture?.text ?? initialSourceText;
  const sourceTruncated = pickedCapture?.truncated ?? initialSourceTruncated;
  const [touched, setTouched] = useState<Touched>({});
  const trimmedPrompt = rule.prompt.trim();
  const isReplaceSection = rule.mode === "replaceSection";
  const sectionTag = normalizeSectionTag(rule.sectionTag);
  const sectionTagValid = isValidSectionTag(sectionTag);
  const availableSections = useMemo(
    () =>
      isReplaceSection && sourceText ? listPromptSections(sourceText) : [],
    [isReplaceSection, sourceText],
  );
  const detectedSection = availableSections.find(
    (item) => item.tag === sectionTag,
  );
  const orderedSections = useMemo(() => {
    const list = [...availableSections];
    const refusalIndex = list.findIndex(
      (item) => item.tag === REFUSAL_SECTION_TAG,
    );
    if (refusalIndex > 0) {
      const [refusal] = list.splice(refusalIndex, 1);
      list.unshift(refusal);
    }
    return list;
  }, [availableSections]);

  const errors = useMemo(
    () => ({
      name: !rule.name.trim(),
      apps: rule.apps.filter(isSupportedApp).length === 0,
      match: rule.mode !== "replaceSection" && !rule.matchText.trim(),
      sectionTag: rule.mode === "replaceSection" && !sectionTagValid,
      prompt: !trimmedPrompt,
    }),
    [
      rule.name,
      rule.apps,
      rule.matchText,
      rule.mode,
      sectionTagValid,
      trimmedPrompt,
    ],
  );
  const invalid = Object.values(errors).some(Boolean);

  const update = (patch: Partial<SystemPromptRule>) =>
    setRule((previous) => ({ ...previous, ...patch }));

  const touch = (field: keyof Touched) =>
    setTouched((previous) => ({ ...previous, [field]: true }));

  const toggleApp = (app: string, checked: boolean) => {
    setRule((previous) => {
      const rest = previous.apps.filter((item) => item !== app);
      return {
        ...previous,
        apps: checked ? [...rest, app] : rest,
      };
    });
    touch("apps");
  };

  const changeMode = (value: string) => {
    const mode = value as SystemPromptOverrideMode;
    setRule((previous) => {
      if (mode !== "replaceSection") return { ...previous, mode };
      let nextTag = normalizeSectionTag(previous.sectionTag);
      if (!isValidSectionTag(nextTag)) {
        nextTag = looksLikeTagMatch(previous.matchText)
          ? normalizeSectionTag(previous.matchText)
          : "";
      }
      const nextMatch =
        isValidSectionTag(nextTag) &&
        (!previous.matchText.trim() || looksLikeTagMatch(previous.matchText))
          ? `<${nextTag}>`
          : previous.matchText;
      const nextPrompt =
        isValidSectionTag(nextTag) && !previous.prompt.trim() && sourceText
          ? (extractSectionContent(sourceText, nextTag) ?? previous.prompt)
          : previous.prompt;
      return {
        ...previous,
        mode,
        sectionTag: isValidSectionTag(nextTag) ? nextTag : previous.sectionTag,
        matchText: nextMatch,
        prompt: nextPrompt,
      };
    });
  };

  const updateSectionTag = (raw: string) => {
    setRule((previous) => {
      const next = { ...previous, sectionTag: raw };
      if (previous.mode === "replaceSection") {
        const normalized = normalizeSectionTag(raw);
        const matchIsAuto =
          !previous.matchText.trim() || looksLikeTagMatch(previous.matchText);
        if (isValidSectionTag(normalized)) {
          if (matchIsAuto) next.matchText = `<${normalized}>`;
          if (!previous.prompt.trim() && sourceText) {
            const content = extractSectionContent(sourceText, normalized);
            if (content !== null) next.prompt = content;
          }
        }
      }
      return next;
    });
  };

  const sourceParts = useMemo(
    () =>
      sourceText && isReplaceSection && sectionTagValid
        ? extractSectionParts(sourceText, sectionTag)
        : null,
    [sourceText, isReplaceSection, sectionTag, sectionTagValid],
  );
  const sourceSection = sourceParts?.content ?? null;
  const sourceSectionMissing =
    Boolean(sourceText && isReplaceSection && sectionTagValid) &&
    sourceSection === null;
  const canUseOriginal =
    Boolean(sourceText) && (!isReplaceSection || sourceSection !== null);
  const occurrenceStats = useMemo(
    () =>
      sourceText && isReplaceSection && sectionTagValid
        ? sectionOccurrenceStats(sourceText, sectionTag)
        : { count: 0, chars: 0 },
    [sourceText, isReplaceSection, sectionTag, sectionTagValid],
  );
  const restChars = sourceText
    ? Math.max(0, sourceText.length - occurrenceStats.chars)
    : 0;

  const promptScrollRef = useRef<HTMLDivElement | null>(null);
  const promptInputRef = useRef<HTMLTextAreaElement | null>(null);

  useEffect(() => {
    if (!sourceParts) return;
    const input = promptInputRef.current;
    if (!input) return;
    const border = input.offsetHeight - input.clientHeight;
    input.style.height = "auto";
    input.style.height = `${input.scrollHeight + border}px`;
  }, [rule.prompt, sourceParts]);

  useEffect(() => {
    if (!sourceParts) return;
    const scroller = promptScrollRef.current;
    const input = promptInputRef.current;
    if (!scroller || !input) return;
    const frame = window.requestAnimationFrame(() => {
      scroller.scrollTop = Math.max(
        0,
        input.offsetTop - scroller.clientHeight * 0.35,
      );
    });
    return () => window.cancelAnimationFrame(frame);
  }, [sourceParts]);

  const chooseSection = (tag: string) => {
    updateSectionTag(tag);
    const section = availableSections.find((item) => item.tag === tag);
    if (section) update({ prompt: section.content });
    touch("sectionTag");
  };

  const chooseCapture = (id: string) => {
    setPickedCaptureId(id);
    if (!isReplaceSection) return;
    const picked = captures.find((item) => item.id === id);
    if (!picked) return;
    if (sectionTagValid) {
      const content = extractSectionContent(picked.text, sectionTag);
      if (content !== null) {
        update({ prompt: content });
        return;
      }
    }
    const sections = listPromptSections(picked.text);
    if (sections.length === 0) return;
    const preferred =
      sections.find((item) => item.tag === REFUSAL_SECTION_TAG) ?? sections[0];
    update({
      sectionTag: preferred.tag,
      matchText: `<${preferred.tag}>`,
      prompt: preferred.content,
    });
    touch("sectionTag");
  };

  useEffect(() => {
    setShowFullPreview(false);
  }, [rule.mode, sectionTag]);

  useEffect(() => {
    if (sourceText || pickedCaptureId || captures.length === 0) return;
    const fallback = defaultCaptureId(captures, rule);
    if (fallback) setPickedCaptureId(fallback);
  }, [
    sourceText,
    pickedCaptureId,
    captures,
    rule.mode,
    rule.sectionTag,
    rule.matchText,
    rule.apps,
  ]);

  useEffect(() => {
    if (!isReplaceSection || !sourceText || autoTagRef.current) return;
    if (availableSections.length === 0) return;
    autoTagRef.current = true;
    if (rule.sectionTag.trim()) return;
    const preferred =
      availableSections.find((item) => item.tag === REFUSAL_SECTION_TAG) ??
      availableSections[0];
    if (!preferred) return;
    setRule((previous) => ({
      ...previous,
      sectionTag: preferred.tag,
      matchText: `<${preferred.tag}>`,
      prompt: previous.prompt.trim() ? previous.prompt : preferred.content,
    }));
  }, [isReplaceSection, sourceText, availableSections, rule.sectionTag]);

  const effective = useMemo<EffectivePreview | null>(() => {
    if (!trimmedPrompt) return null;
    if (!sourceText) {
      return {
        text: rule.prompt,
        matched: false,
        hasSource: false,
        sectionMissing: false,
      };
    }
    if (rule.mode === "replaceSection") {
      const result = applyRuleText(sourceText, rule);
      if (result === null) {
        return {
          text: rule.prompt,
          matched: false,
          hasSource: true,
          sectionMissing: true,
        };
      }
      return {
        text: result,
        matched: true,
        hasSource: true,
        sectionMissing: false,
      };
    }
    if (!ruleMatchesText(rule, sourceText)) {
      return {
        text: rule.prompt,
        matched: false,
        hasSource: true,
        sectionMissing: false,
      };
    }
    const result = applyRuleText(sourceText, rule);
    if (result === null) {
      return {
        text: rule.prompt,
        matched: false,
        hasSource: true,
        sectionMissing: true,
      };
    }
    return {
      text: result,
      matched: true,
      hasSource: true,
      sectionMissing: false,
    };
  }, [rule, sourceText, trimmedPrompt]);

  const save = () => {
    setTouched({
      name: true,
      apps: true,
      match: true,
      sectionTag: true,
      prompt: true,
    });
    if (invalid) return;
    onSave({
      ...rule,
      name: rule.name.trim(),
      apps: rule.apps.filter(isSupportedApp),
      matchText:
        rule.mode === "replaceSection"
          ? `<${sectionTag}>`
          : rule.matchText.trim(),
      sectionTag: rule.mode === "replaceSection" ? sectionTag : "",
    });
  };

  const useOriginal = () => {
    if (!sourceText) return;
    if (rule.mode === "replaceSection") {
      if (sourceSection === null) return;
      update({ prompt: sourceSection });
    } else {
      update({ mode: "replace", prompt: sourceText });
    }
    touch("prompt");
  };

  const modeHint =
    rule.mode === "append"
      ? t("systemPrompt.editor.appendHint")
      : rule.mode === "prepend"
        ? t("systemPrompt.editor.prependHint")
        : rule.mode === "replace"
          ? t("systemPrompt.editor.replaceHint")
          : t("systemPrompt.editor.replaceSectionHint", {
              tag: sectionTag || "tag",
            });

  return {
    language,
    rule,
    captures,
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
