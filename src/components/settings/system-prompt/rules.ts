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
  sectionStatus,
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

function condition(
  item: CapturedSystemPrompt,
  lower: string,
  rule: SystemPromptRule,
) {
  const needle = rule.matchText.trim().toLowerCase();
  if (!needle || !lower.includes(needle)) return "unmatched";
  return rule.mode === "replaceSection"
    ? sectionStatus(item.text, rule.sectionTag, rule.prompt, item.blockEnds)
    : "matched";
}

// One capture can belong to both apps; earlier rules may claim just one of them.
export function indexSamples(
  captures: CapturedSystemPrompt[],
  rules: SystemPromptRule[],
  id: string,
) {
  const position = rules.findIndex((rule) => rule.id === id);
  const preceding = rules
    .slice(0, position < 0 ? rules.length : position)
    .filter((rule) => rule.enabled && rule.prompt.trim());
  return captures.map((item) => {
    const lower = item.text.toLowerCase();
    const claimed = new Set<string>();
    if (!item.truncated)
      for (const rule of preceding) {
        if (condition(item, lower, rule) !== "matched") continue;
        for (const app of item.apps)
          if (!rule.apps.length || rule.apps.includes(app)) claimed.add(app);
        if (claimed.size === item.apps.length) break;
      }
    return { item, lower, claimed };
  });
}

export function sampleStatus(
  { item, lower, claimed }: ReturnType<typeof indexSamples>[number],
  rule: SystemPromptRule,
) {
  const apps = item.apps.filter((app) => rule.apps.includes(app));
  if (!apps.length) return "unmatched";
  if (item.truncated) return "incomplete";
  const status = condition(item, lower, rule);
  return status === "matched" && apps.every((app) => claimed.has(app))
    ? "shadowed"
    : status;
}

export function defaultCaptureId(
  captures: CapturedSystemPrompt[],
  rule: SystemPromptRule,
): string {
  if (captures.length === 0) return "";
  const newest = (items: CapturedSystemPrompt[]) =>
    [...items].sort((a, b) => b.lastSeen - a.lastSeen)[0];
  const apps = rule.apps.filter(isSupportedApp);
  const compatible = captures.filter((item) =>
    item.apps.some((app) => apps.includes(app)),
  );
  const pool = compatible.length ? compatible : captures;
  const matchNeedle = rule.matchText.trim().toLowerCase();
  if (matchNeedle) {
    const matched = newest(
      pool.filter((item) => item.text.toLowerCase().includes(matchNeedle)),
    );
    if (matched) return matched.id;
  }
  if (rule.mode === "replaceSection") {
    const tag = normalizeSectionTag(rule.sectionTag);
    if (isValidSectionTag(tag)) {
      const withTag = newest(
        pool.filter((item) => item.text.includes(`<${tag}>`)),
      );
      if (withTag) return withTag.id;
    }
  }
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
  blockEnds?: number[],
): string | null {
  switch (rule.mode) {
    case "replace":
      return rule.prompt;
    case "prepend":
      return `${rule.prompt}\n\n${original}`;
    case "replaceSection":
      return replaceSectionContent(
        original,
        rule.sectionTag,
        rule.prompt,
        blockEnds,
      );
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
  const content = extractSectionContent(
    item.text,
    REFUSAL_SECTION_TAG,
    item.blockEnds,
  );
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
