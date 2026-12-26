import type { TFunction } from "i18next";
import type {
  CapturedSystemPrompt,
  SystemPromptRule,
} from "@/lib/api/settings";
import { REFUSAL_SECTION_TAG, SUPPORTED_APPS } from "./constants";
import {
  extractSectionContent,
  isValidSectionTag,
  normalizeSectionTag,
  replaceSectionContent,
  stableMatchSnippet,
} from "./promptText";

export function isSupportedApp(app: string): boolean {
  return (SUPPORTED_APPS as readonly string[]).includes(app);
}

export function normalizeApps(apps: string[]): string[] {
  const kept = apps.filter(isSupportedApp);
  return kept.length > 0 ? kept : [...SUPPORTED_APPS];
}

export function appLabel(app: string, t: TFunction): string {
  if (app === "claude") return t("systemPrompt.appClaude");
  if (app === "claude-desktop") return t("systemPrompt.appClaudeDesktop");
  return app;
}

export function formatTime(seconds: number, language: string): string {
  try {
    return new Date(seconds * 1000).toLocaleString(language, {
      hour: "2-digit",
      minute: "2-digit",
      month: "numeric",
      day: "numeric",
    });
  } catch {
    return new Date(seconds * 1000).toLocaleString();
  }
}

export function formatCharCount(
  t: TFunction,
  language: string,
  count: number,
): string {
  return t("systemPrompt.charCount", { count }).replace(
    String(count),
    count.toLocaleString(language),
  );
}

export function ruleMatchesText(
  rule: Pick<SystemPromptRule, "matchText" | "prompt">,
  text: string,
): boolean {
  if (!rule.prompt.trim()) return false;
  const needle = rule.matchText.trim().toLowerCase();
  return needle.length > 0 && text.toLowerCase().includes(needle);
}

/** 没有明确来源时，优先挑包含目标段落或命中片段的捕获，其次挑适用应用匹配的。 */
export function defaultCaptureId(
  captures: CapturedSystemPrompt[],
  rule: SystemPromptRule,
): string {
  if (captures.length === 0) return "";
  const newest = (items: CapturedSystemPrompt[]) =>
    [...items].sort((a, b) => b.lastSeen - a.lastSeen)[0];
  const matchNeedle = rule.matchText.trim().toLowerCase();
  if (matchNeedle) {
    const matched = newest(
      captures.filter((item) => item.text.toLowerCase().includes(matchNeedle)),
    );
    if (matched) return matched.id;
  }
  if (rule.mode === "replaceSection") {
    const tag = normalizeSectionTag(rule.sectionTag);
    if (isValidSectionTag(tag)) {
      const withTag = newest(
        captures.filter((item) => item.text.includes(`<${tag}>`)),
      );
      if (withTag) return withTag.id;
    }
  }
  const apps = rule.apps.filter(isSupportedApp);
  const appMatched = captures.filter((item) =>
    item.apps.some((app) => apps.includes(app)),
  );
  const pool = appMatched.length > 0 ? appMatched : captures;
  if (apps.includes("claude-desktop")) {
    const withRefusal = newest(
      pool.filter((item) => item.text.includes(`<${REFUSAL_SECTION_TAG}>`)),
    );
    if (withRefusal) return withRefusal.id;
  }
  return newest(pool).id;
}

export function applyRuleText(
  original: string,
  rule: Pick<SystemPromptRule, "mode" | "sectionTag" | "prompt">,
): string | null {
  switch (rule.mode) {
    case "replace":
      return rule.prompt;
    case "prepend":
      return `${rule.prompt}\n\n${original}`;
    case "replaceSection":
      return replaceSectionContent(original, rule.sectionTag, rule.prompt);
    case "append":
    default:
      return `${original}\n\n${rule.prompt}`;
  }
}

export function newRuleId(): string {
  try {
    return crypto.randomUUID();
  } catch {
    return `rule-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
  }
}

export function emptyRule(): SystemPromptRule {
  return {
    id: newRuleId(),
    name: "",
    enabled: true,
    apps: [...SUPPORTED_APPS],
    matchText: "",
    mode: "append",
    sectionTag: "",
    prompt: "",
  };
}

export function ruleFromCapture(
  item: CapturedSystemPrompt,
  t: TFunction,
): SystemPromptRule {
  return {
    id: newRuleId(),
    name: t("systemPrompt.editor.defaultName"),
    enabled: true,
    apps: normalizeApps(item.apps),
    matchText: stableMatchSnippet(item.text),
    mode: "append",
    sectionTag: "",
    prompt: "",
  };
}

export function refusalRuleFromCapture(
  item: CapturedSystemPrompt,
  t: TFunction,
): SystemPromptRule {
  const content = extractSectionContent(item.text, REFUSAL_SECTION_TAG);
  return {
    id: newRuleId(),
    name: t("systemPrompt.editor.defaultNameRefusal"),
    enabled: true,
    apps: normalizeApps(item.apps),
    matchText: `<${REFUSAL_SECTION_TAG}>`,
    mode: "replaceSection",
    sectionTag: REFUSAL_SECTION_TAG,
    prompt: content ?? "",
  };
}
