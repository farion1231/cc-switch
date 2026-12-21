import { isPlainObject } from "@/lib/requestOverrides";

/**
 * Standard 7-level reasoning ladder for OpenCode providers (e.g. OpenAI Responses
 * gateways that add `max` beyond `@ai-sdk/openai`'s default 6 levels).
 */
export const OPENCODE_STANDARD_VARIANT_LEVELS = [
  "none",
  "minimal",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
] as const;

/** Choices offered in the `reasoningEffort` dropdown. */
export const OPENCODE_EFFORT_OPTIONS = [
  ...OPENCODE_STANDARD_VARIANT_LEVELS,
  "ultra",
] as const;

/** Choices offered in the `reasoningSummary` dropdown. */
export const OPENCODE_SUMMARY_OPTIONS = [
  "auto",
  "concise",
  "detailed",
] as const;

export const OPENCODE_DEFAULT_INCLUDE_ITEM = "reasoning.encrypted_content";

/**
 * Read-only reference of default reasoning variants injected by OpenCode's
 * built-in provider transforms per AI SDK package.
 */
export const OPENCODE_PACKAGE_DEFAULT_VARIANTS: Record<
  string,
  readonly string[]
> = {
  "@ai-sdk/openai": ["none", "minimal", "low", "medium", "high", "xhigh"],
  "@ai-sdk/openai-compatible": ["low", "medium", "high"],
  "@ai-sdk/anthropic": ["low", "medium", "high", "max"],
  "@ai-sdk/google": ["minimal", "low", "medium", "high"],
  "@ai-sdk/amazon-bedrock": ["low", "medium", "high"],
};

export type OpenCodeVariantConfig = Record<string, unknown>;
export type OpenCodeVariantsMap = Record<string, OpenCodeVariantConfig>;

interface ParsedVariantFields {
  disabled: boolean;
  reasoningEffort: string;
  reasoningSummary: string;
  include: string[] | undefined;
  extra: Record<string, unknown>;
}

function isStringArray(value: unknown): value is string[] {
  return (
    Array.isArray(value) && value.every((item) => typeof item === "string")
  );
}

/**
 * Checks whether `value` matches OpenCode V1's object-map `variants` shape:
 * `{ [variantId]: { ...variantOptions } }`. Non-objects or arrays (e.g. V2)
 * return `false` so they remain accessible in the raw Model Properties list.
 */
export function isOpencodeVariantsMap(
  value: unknown,
): value is OpenCodeVariantsMap {
  if (!isPlainObject(value)) return false;
  return Object.values(value).every((entry) => isPlainObject(entry));
}

export function createStandardVariantConfig(
  level: string,
  npm?: string,
): OpenCodeVariantConfig {
  if (npm === "@ai-sdk/anthropic") {
    return { effort: level };
  }
  if (npm === "@ai-sdk/google") {
    return { thinkingConfig: { includeThoughts: true, thinkingLevel: level } };
  }
  return {
    reasoningEffort: level,
    reasoningSummary: "auto",
    include: [OPENCODE_DEFAULT_INCLUDE_ITEM],
  };
}

export function hasAllStandardOpencodeVariants(
  current?: OpenCodeVariantsMap,
): boolean {
  if (!current) return false;
  return OPENCODE_STANDARD_VARIANT_LEVELS.every((level) =>
    Object.prototype.hasOwnProperty.call(current, level),
  );
}

/**
 * Fills the 7 standard levels (`none` → `max`) in canonical ascending order.
 * Existing customized entries for those levels are preserved untouched, and any
 * non-standard custom levels are appended after the standard levels in their
 * original order.
 */
export function fillStandardOpencodeVariants(
  current?: OpenCodeVariantsMap,
  npm?: string,
): OpenCodeVariantsMap {
  const next: OpenCodeVariantsMap = {};
  const standardSet = new Set<string>(OPENCODE_STANDARD_VARIANT_LEVELS);

  for (const level of OPENCODE_STANDARD_VARIANT_LEVELS) {
    if (current && Object.prototype.hasOwnProperty.call(current, level)) {
      next[level] = current[level];
    } else {
      next[level] = createStandardVariantConfig(level, npm);
    }
  }

  if (current) {
    for (const [key, value] of Object.entries(current)) {
      if (!standardSet.has(key)) {
        next[key] = value;
      }
    }
  }

  return next;
}

/**
 * Toggles a variant level in the map. Removing the last key returns `undefined`.
 * Adding a standard level inserts it in canonical order if existing standard
 * keys are already in canonical order; otherwise preserves existing order and
 * appends at the end.
 */
export function toggleOpencodeVariant(
  current: OpenCodeVariantsMap | undefined,
  level: string,
  npm?: string,
): OpenCodeVariantsMap | undefined {
  const map = current ?? {};
  if (Object.prototype.hasOwnProperty.call(map, level)) {
    const next: OpenCodeVariantsMap = {};
    for (const [key, value] of Object.entries(map)) {
      if (key !== level) next[key] = value;
    }
    return Object.keys(next).length > 0 ? next : undefined;
  }

  const standardOrder = OPENCODE_STANDARD_VARIANT_LEVELS as readonly string[];
  const newConfig = createStandardVariantConfig(level, npm);
  const existingKeys = Object.keys(map);
  const standardIndices = existingKeys
    .filter((key) => standardOrder.includes(key))
    .map((key) => standardOrder.indexOf(key));
  const isCanonicalOrder = standardIndices.every(
    (pos, idx) => idx === 0 || pos > standardIndices[idx - 1],
  );

  if (standardOrder.includes(level) && isCanonicalOrder) {
    const next: OpenCodeVariantsMap = {};
    const targetRank = standardOrder.indexOf(level);
    let inserted = false;
    for (const [key, value] of Object.entries(map)) {
      const rank = standardOrder.indexOf(key);
      if (!inserted && (rank === -1 || rank > targetRank)) {
        next[level] = newConfig;
        inserted = true;
      }
      next[key] = value;
    }
    if (!inserted) {
      next[level] = newConfig;
    }
    return next;
  }

  return {
    ...map,
    [level]: newConfig,
  };
}

export function extractVariantFields(
  config: OpenCodeVariantConfig,
): ParsedVariantFields {
  const disabled =
    typeof config.disabled === "boolean" ? config.disabled : false;
  const reasoningEffort =
    typeof config.reasoningEffort === "string" ? config.reasoningEffort : "";
  const reasoningSummary =
    typeof config.reasoningSummary === "string" ? config.reasoningSummary : "";
  const include = isStringArray(config.include) ? config.include : undefined;

  const extra: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(config)) {
    if (key === "disabled" && typeof value === "boolean") continue;
    if (key === "reasoningEffort" && typeof value === "string") continue;
    if (key === "reasoningSummary" && typeof value === "string") continue;
    if (key === "include" && isStringArray(value)) continue;
    extra[key] = value;
  }

  return {
    disabled,
    reasoningEffort,
    reasoningSummary,
    include,
    extra,
  };
}

export function buildVariantConfig(
  fields: ParsedVariantFields,
): OpenCodeVariantConfig {
  const result: OpenCodeVariantConfig = {};

  if (fields.disabled) {
    result.disabled = true;
  }
  const effort = fields.reasoningEffort.trim();
  if (effort) {
    result.reasoningEffort = effort;
  }
  const summary = fields.reasoningSummary.trim();
  if (summary) {
    result.reasoningSummary = summary;
  }
  if (fields.include && fields.include.length > 0) {
    result.include = fields.include;
  }
  for (const [key, value] of Object.entries(fields.extra)) {
    if (!Object.prototype.hasOwnProperty.call(result, key)) {
      result[key] = value;
    }
  }

  return result;
}

export function parseIncludeInput(raw: string): string[] | undefined {
  const seen = new Set<string>();
  const items: string[] = [];
  for (const part of raw.split(/[,\n]/)) {
    const trimmed = part.trim();
    if (trimmed && !seen.has(trimmed)) {
      seen.add(trimmed);
      items.push(trimmed);
    }
  }
  return items.length > 0 ? items : undefined;
}

export function moveVariantKey(
  variants: OpenCodeVariantsMap,
  key: string,
  direction: -1 | 1,
): OpenCodeVariantsMap | null {
  const entries = Object.entries(variants);
  const fromIndex = entries.findIndex(([entryKey]) => entryKey === key);
  const toIndex = fromIndex + direction;
  if (fromIndex === -1 || toIndex < 0 || toIndex >= entries.length) return null;
  const [moved] = entries.splice(fromIndex, 1);
  entries.splice(toIndex, 0, moved);
  return Object.fromEntries(entries);
}

export function renameVariantKey(
  variants: OpenCodeVariantsMap,
  oldKey: string,
  newKey: string,
): OpenCodeVariantsMap | null {
  const trimmed = newKey.trim();
  if (!trimmed || trimmed === oldKey) return null;
  if (Object.prototype.hasOwnProperty.call(variants, trimmed)) return null;

  const next: OpenCodeVariantsMap = {};
  for (const [key, value] of Object.entries(variants)) {
    next[key === oldKey ? trimmed : key] = value;
  }
  return next;
}
