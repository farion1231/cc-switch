import { isPlainObject } from "@/lib/requestOverrides";

/**
 * Standard 7-level reasoning ladder for OpenAI / OpenAI-compatible gateways.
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

const ANTHROPIC_EFFORT_LEVELS = ["low", "medium", "high", "max"] as const;
const GOOGLE_GEMINI3_LEVELS = ["minimal", "low", "medium", "high"] as const;
const GOOGLE_GEMINI25_LEVELS = ["low", "medium", "high"] as const;

const ANTHROPIC_LEGACY_BUDGETS: Record<string, number> = {
  low: 5000,
  medium: 10000,
  high: 16000,
  max: 31999,
};

const GOOGLE_GEMINI25_BUDGETS: Record<string, number> = {
  low: 8192,
  medium: 16384,
  high: 24576,
};

// Matches `uses_adaptive_thinking` in src-tauri/src/proxy/thinking_optimizer.rs.
const ANTHROPIC_ADAPTIVE_MARKERS = [
  "fable-5",
  "mythos-5",
  "mythos-preview",
  "sonnet-5",
  "opus-5",
  "opus-4-8",
  "opus-4-7",
  "opus-4-6",
  "sonnet-4-6",
] as const;

function normalizeModelId(modelId?: string): string {
  return (modelId ?? "").trim().toLowerCase().replace(/\./g, "-");
}

function isAdaptiveAnthropicModel(modelId?: string): boolean {
  const normalized = normalizeModelId(modelId);
  return ANTHROPIC_ADAPTIVE_MARKERS.some((marker) =>
    normalized.includes(marker),
  );
}

function isLegacyAnthropicModel(modelId?: string): boolean {
  const normalized = normalizeModelId(modelId);
  if (!normalized || isAdaptiveAnthropicModel(normalized)) return false;
  return (
    normalized.includes("claude-") ||
    normalized.includes("sonnet-") ||
    normalized.includes("opus-") ||
    normalized.includes("haiku-")
  );
}

function isGemini25Model(modelId?: string): boolean {
  return /gemini[-_.\s]?2\.5/i.test(modelId ?? "");
}

function isGemini3PlusModel(modelId?: string): boolean {
  return /gemini[-_.\s]?[3-9]/i.test(modelId ?? "");
}

export interface OpencodeVariantProfile {
  /** Selectable standard levels and one-click fill targets for this package/model. */
  presetLevels: readonly string[];
  /** Read-only reference of default levels OpenCode injects for this package. */
  packageDefaults?: readonly string[];
  /** Builds a safe default payload for a preset level (or `{}` when unknown). */
  createConfig: (level: string) => OpenCodeVariantConfig;
}

/**
 * Resolves package- and model-appropriate preset levels and default payloads.
 * Packages or models without a certain schema (e.g. Bedrock, unknown custom
 * packages, or unrecognized Anthropic/Google model aliases) return empty presets
 * and `{}` rather than emitting invalid OpenAI-only parameters.
 */
export function getOpencodeVariantProfile(
  npm?: string,
  modelId?: string,
): OpencodeVariantProfile {
  switch (npm) {
    case "@ai-sdk/openai":
      return {
        presetLevels: OPENCODE_STANDARD_VARIANT_LEVELS,
        packageDefaults: ["none", "minimal", "low", "medium", "high", "xhigh"],
        createConfig: (level) =>
          (OPENCODE_STANDARD_VARIANT_LEVELS as readonly string[]).includes(
            level,
          )
            ? {
                reasoningEffort: level,
                reasoningSummary: "auto",
                include: [OPENCODE_DEFAULT_INCLUDE_ITEM],
              }
            : {},
      };

    case "@ai-sdk/openai-compatible":
      return {
        presetLevels: OPENCODE_STANDARD_VARIANT_LEVELS,
        packageDefaults: ["low", "medium", "high"],
        createConfig: (level) =>
          (OPENCODE_STANDARD_VARIANT_LEVELS as readonly string[]).includes(
            level,
          )
            ? { reasoningEffort: level }
            : {},
      };

    case "@ai-sdk/anthropic":
      if (isAdaptiveAnthropicModel(modelId)) {
        return {
          presetLevels: ANTHROPIC_EFFORT_LEVELS,
          packageDefaults: ANTHROPIC_EFFORT_LEVELS,
          createConfig: (level) =>
            (ANTHROPIC_EFFORT_LEVELS as readonly string[]).includes(level)
              ? {
                  thinking: { type: "adaptive" },
                  effort: level,
                }
              : {},
        };
      }
      if (isLegacyAnthropicModel(modelId)) {
        return {
          presetLevels: ANTHROPIC_EFFORT_LEVELS,
          packageDefaults: ["high", "max"],
          createConfig: (level) => {
            const budgetTokens = ANTHROPIC_LEGACY_BUDGETS[level];
            return budgetTokens !== undefined
              ? { thinking: { type: "enabled", budgetTokens } }
              : {};
          },
        };
      }
      return {
        presetLevels: [],
        createConfig: () => ({}),
      };

    case "@ai-sdk/google":
      if (isGemini25Model(modelId)) {
        return {
          presetLevels: GOOGLE_GEMINI25_LEVELS,
          createConfig: (level) => {
            const thinkingBudget = GOOGLE_GEMINI25_BUDGETS[level];
            return thinkingBudget !== undefined
              ? { thinkingConfig: { includeThoughts: true, thinkingBudget } }
              : {};
          },
        };
      }
      if (isGemini3PlusModel(modelId)) {
        return {
          presetLevels: GOOGLE_GEMINI3_LEVELS,
          packageDefaults: GOOGLE_GEMINI3_LEVELS,
          createConfig: (level) =>
            (GOOGLE_GEMINI3_LEVELS as readonly string[]).includes(level)
              ? {
                  thinkingConfig: {
                    includeThoughts: true,
                    thinkingLevel: level,
                  },
                }
              : {},
        };
      }
      return {
        presetLevels: [],
        createConfig: () => ({}),
      };

    default:
      // Includes @ai-sdk/amazon-bedrock (uses reasoningConfig) and unknown custom packages.
      return {
        presetLevels: [],
        createConfig: () => ({}),
      };
  }
}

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
  modelId?: string,
): OpenCodeVariantConfig {
  return getOpencodeVariantProfile(npm, modelId).createConfig(level);
}

export function hasAllPresetOpencodeVariants(
  current: OpenCodeVariantsMap | undefined,
  presetLevels: readonly string[],
): boolean {
  if (!current || presetLevels.length === 0) return false;
  return presetLevels.every((level) =>
    Object.prototype.hasOwnProperty.call(current, level),
  );
}

/**
 * Fills the package/model's preset levels in canonical ascending order.
 * Existing customized entries for those levels are preserved untouched, and any
 * non-preset custom levels are appended after the preset levels in their
 * original order.
 */
export function fillStandardOpencodeVariants(
  current?: OpenCodeVariantsMap,
  npm?: string,
  modelId?: string,
): OpenCodeVariantsMap {
  const profile = getOpencodeVariantProfile(npm, modelId);
  if (profile.presetLevels.length === 0) {
    return current ? { ...current } : {};
  }

  const next: OpenCodeVariantsMap = {};
  const presetSet = new Set<string>(profile.presetLevels);

  for (const level of profile.presetLevels) {
    if (current && Object.prototype.hasOwnProperty.call(current, level)) {
      next[level] = current[level];
    } else {
      next[level] = profile.createConfig(level);
    }
  }

  if (current) {
    for (const [key, value] of Object.entries(current)) {
      if (!presetSet.has(key)) {
        next[key] = value;
      }
    }
  }

  return next;
}

/**
 * Returns true only when all preset keys appear in ascending `presetLevels`
 * order AND every custom key sits strictly after all preset keys.
 * Moving a custom key before a preset key (e.g. `low, turbo, high`) returns
 * `false` so the UI displays keys in exact saved order.
 */
export function isCanonicalVariantOrder(
  configuredKeys: readonly string[],
  presetLevels: readonly string[],
): boolean {
  let seenCustom = false;
  let lastPresetRank = -1;
  for (const key of configuredKeys) {
    const rank = presetLevels.indexOf(key);
    if (rank === -1) {
      seenCustom = true;
    } else {
      if (seenCustom || rank <= lastPresetRank) return false;
      lastPresetRank = rank;
    }
  }
  return true;
}

/**
 * Toggles a variant level in the map. Removing the last key returns `undefined`.
 * Adding a preset level inserts it in canonical order if existing keys are in
 * canonical order; otherwise preserves existing order and appends at the end.
 */
export function toggleOpencodeVariant(
  current: OpenCodeVariantsMap | undefined,
  level: string,
  npm?: string,
  modelId?: string,
): OpenCodeVariantsMap | undefined {
  const map = current ?? {};
  if (Object.prototype.hasOwnProperty.call(map, level)) {
    const next: OpenCodeVariantsMap = {};
    for (const [key, value] of Object.entries(map)) {
      if (key !== level) next[key] = value;
    }
    return Object.keys(next).length > 0 ? next : undefined;
  }

  const profile = getOpencodeVariantProfile(npm, modelId);
  const { presetLevels } = profile;
  const newConfig = profile.createConfig(level);
  const existingKeys = Object.keys(map);
  const isCanonical = isCanonicalVariantOrder(existingKeys, presetLevels);

  if (presetLevels.includes(level) && isCanonical) {
    const next: OpenCodeVariantsMap = {};
    const targetRank = presetLevels.indexOf(level);
    let inserted = false;
    for (const [key, value] of Object.entries(map)) {
      const rank = presetLevels.indexOf(key);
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

export interface VariantFieldPatch {
  disabled?: boolean;
  reasoningEffort?: string;
  reasoningSummary?: string;
  include?: string[] | undefined;
  /** When present, replaces only the non-structured (extra) keys on the variant. */
  extra?: Record<string, unknown>;
}

/**
 * Applies only the fields explicitly present in `patch` onto `original`,
 * preserving untouched keys including explicit `disabled: false` or `include: []`.
 */
export function patchVariantConfig(
  original: OpenCodeVariantConfig,
  patch: VariantFieldPatch,
): OpenCodeVariantConfig {
  const next: OpenCodeVariantConfig = { ...original };

  if ("disabled" in patch) {
    if (patch.disabled) {
      next.disabled = true;
    } else {
      delete next.disabled;
    }
  }

  if ("reasoningEffort" in patch) {
    const effort = (patch.reasoningEffort ?? "").trim();
    if (effort) {
      next.reasoningEffort = effort;
    } else {
      delete next.reasoningEffort;
    }
  }

  if ("reasoningSummary" in patch) {
    const summary = (patch.reasoningSummary ?? "").trim();
    if (summary) {
      next.reasoningSummary = summary;
    } else {
      delete next.reasoningSummary;
    }
  }

  if ("include" in patch) {
    if (patch.include && patch.include.length > 0) {
      next.include = patch.include;
    } else {
      delete next.include;
    }
  }

  if ("extra" in patch && patch.extra !== undefined) {
    const previousExtraKeys = Object.keys(extractVariantFields(original).extra);
    for (const key of previousExtraKeys) {
      delete next[key];
    }
    for (const [key, value] of Object.entries(patch.extra)) {
      if (!Object.prototype.hasOwnProperty.call(next, key)) {
        next[key] = value;
      }
    }
  }

  return next;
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
