import { isPlainObject } from "@/lib/requestOverrides";
import { OPENCODE_PRESET_MODEL_VARIANTS } from "@/config/opencodeProviderPresets";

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

const ANTHROPIC_ADAPTIVE_46_LEVELS = ["low", "medium", "high", "max"] as const;
const ANTHROPIC_ADAPTIVE_47_PLUS_LEVELS = [
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
] as const;
const ANTHROPIC_LEGACY_LEVELS = ["low", "medium", "high", "max"] as const;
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

const GEMINI_NON_CHAT_SEGMENTS = new Set([
  "image",
  "tts",
  "live",
  "audio",
  "transcribe",
  "translate",
  "embedding",
]);

const GEMINI_TIER_SUFFIXES = new Set(["minimal", "low", "medium", "high"]);

type AnthropicThinkingTier = "adaptive-47+" | "adaptive-46" | "legacy";

function stripProviderPrefix(modelId?: string): string {
  const raw = (modelId ?? "").trim();
  const lastSlash = raw.lastIndexOf("/");
  return (lastSlash >= 0 ? raw.slice(lastSlash + 1) : raw).toLowerCase();
}

/**
 * Classifies Claude models by version:
 * - >= 4.7 (including 5.x Opus/Sonnet/Haiku/Fable/Mythos & Mythos Preview):
 *   adaptive thinking (`display: "summarized"`) with 5 effort levels (`low..max` incl. `xhigh`).
 * - 4.6 (`opus-4-6`, `sonnet-4-6`, `haiku-4-6`):
 *   adaptive thinking (`display: "summarized"`) with 4 effort levels (`low..max`).
 * - Explicit legacy thinking models (4.0..4.5, 3.7):
 *   budget-based `thinking: { type: "enabled", budgetTokens }`.
 * - Unrecognized aliases or older non-thinking models return `null` (no guessed defaults).
 */
function parseAnthropicThinkingTier(
  modelId?: string,
): AnthropicThinkingTier | null {
  const normalized = stripProviderPrefix(modelId).replace(/\./g, "-");
  if (!normalized) return null;
  if (normalized.includes("mythos-preview")) return "adaptive-47+";

  // Match `<family>-<major>[-<minor>]` (both components capped at 1-2 digits with
  // `(?!\d)` so date stamps like `claude-3-7-sonnet-20250219` or
  // `claude-sonnet-4-20250514` are never parsed as version numbers)
  // or legacy `claude-<major>[-<minor>]-<family>`.
  const modernMatch = normalized.match(
    /(?:^|[-_])(?:opus|sonnet|haiku|fable|mythos)-(\d{1,2})(?!\d)(?:-(\d{1,2})(?!\d))?/,
  );
  const legacyMatch = normalized.match(
    /(?:^|[-_])claude-(\d{1,2})(?!\d)(?:-(\d{1,2})(?!\d))?-(?:opus|sonnet|haiku)/,
  );
  const match = modernMatch ?? legacyMatch;
  if (!match) return null;

  const major = Number(match[1]);
  const minor = match[2] !== undefined ? Number(match[2]) : 0;

  if (major > 4 || (major === 4 && minor >= 7)) return "adaptive-47+";
  if (major === 4 && minor === 6) return "adaptive-46";
  if ((major === 4 && minor <= 5) || (major === 3 && minor >= 7)) {
    return "legacy";
  }
  return null;
}

type GeminiThinkingProfile =
  | { kind: "level"; levels: readonly string[] }
  | { kind: "budget" };

/**
 * Mirrors `gemini_thinking_control` in `src-tauri/src/proxy/providers/transform_gemini.rs`:
 * - Gemini 3+: `thinkingLevel`, defaulting to `low / medium / high` (`3.0 Pro` omits `medium`);
 *   `minimal` is added only for confirmed models (`3.0 Flash`, `3.6 Flash`, and `flash-lite`).
 * - Gemini 2.5 Pro / Flash: `thinkingBudget` (`low / medium / high`).
 * - Non-chat models, tier-suffixed aliases (e.g. `gemini-3-pro-high`), and unrecognized
 *   model names return `null` (no guessed defaults).
 */
function parseGeminiThinkingProfile(
  modelId?: string,
): GeminiThinkingProfile | null {
  const name = stripProviderPrefix(modelId);
  if (!name.startsWith("gemini-")) return null;

  const segments = name.split("-");
  if (segments.some((segment) => GEMINI_NON_CHAT_SEGMENTS.has(segment))) {
    return null;
  }
  if (GEMINI_TIER_SUFFIXES.has(segments[segments.length - 1] ?? "")) {
    return null;
  }

  const rest = name.slice("gemini-".length);
  const dashIndex = rest.indexOf("-");
  if (dashIndex <= 0) return null;

  const version = rest.slice(0, dashIndex);
  const family = rest.slice(dashIndex + 1);
  const versionParts = version.split(".");
  if (versionParts.length > 2) return null;

  const major = Number(versionParts[0]);
  const minor = versionParts.length === 2 ? Number(versionParts[1]) : 0;
  if (
    !Number.isInteger(major) ||
    !Number.isInteger(minor) ||
    major < 0 ||
    minor < 0
  ) {
    return null;
  }

  if (major >= 3) {
    const supportsMinimal =
      family.startsWith("flash-lite") ||
      (family.startsWith("flash") &&
        major === 3 &&
        (minor === 0 || minor === 6));
    const supportsMedium = !(
      major === 3 &&
      minor === 0 &&
      family.startsWith("pro")
    );
    const levels: string[] = [];
    if (supportsMinimal) levels.push("minimal");
    levels.push("low");
    if (supportsMedium) levels.push("medium");
    levels.push("high");
    return { kind: "level", levels };
  }

  if (
    major === 2 &&
    minor === 5 &&
    (family.startsWith("pro") || family.startsWith("flash"))
  ) {
    return { kind: "budget" };
  }

  return null;
}

export interface OpencodeVariantProfile {
  /** Selectable standard levels and one-click fill targets for this package/model. */
  presetLevels: readonly string[];
  /** Read-only reference of default levels OpenCode injects for this package. */
  packageDefaults?: readonly string[];
  /** Builds a safe default payload for a preset level (or `{}` when unknown). */
  createConfig: (level: string) => OpenCodeVariantConfig;
}

function cloneVariantConfig(
  config: OpenCodeVariantConfig,
): OpenCodeVariantConfig {
  return JSON.parse(JSON.stringify(config)) as OpenCodeVariantConfig;
}

/**
 * Looks up model-specific preset variants defined in `OPENCODE_PRESET_MODEL_VARIANTS`.
 * Excludes `@ai-sdk/anthropic` because those legacy entries are used for OMO key
 * discovery (`{ effort: "low" }` without `thinking` or `xhigh`), whereas the
 * OpenCode variants editor uses `parseAnthropicThinkingTier` to emit OpenCode
 * v2-compatible `thinking` + `effort` payloads.
 */
function lookupBuiltinPresetVariants(
  npm?: string,
  modelId?: string,
): OpenCodeVariantsMap | null {
  if (!npm || !modelId?.trim() || npm === "@ai-sdk/anthropic") {
    return null;
  }
  const entries = OPENCODE_PRESET_MODEL_VARIANTS[npm];
  if (!entries) return null;

  const rawLower = modelId.trim().toLowerCase();
  const strippedLower = stripProviderPrefix(modelId);
  const matched =
    entries.find((entry) => entry.id.toLowerCase() === rawLower) ??
    entries.find((entry) => entry.id.toLowerCase() === strippedLower);
  if (
    !matched ||
    !isOpencodeVariantsMap(matched.variants) ||
    Object.keys(matched.variants).length === 0
  ) {
    return null;
  }
  return matched.variants;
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
  const builtinVariants = lookupBuiltinPresetVariants(npm, modelId);
  if (builtinVariants) {
    const presetLevels = Object.keys(builtinVariants);
    const packageDefaults =
      npm === "@ai-sdk/openai"
        ? (["none", "minimal", "low", "medium", "high", "xhigh"] as const)
        : npm === "@ai-sdk/openai-compatible"
          ? (["low", "medium", "high"] as const)
          : npm === "@ai-sdk/google"
            ? presetLevels
            : undefined;
    return {
      presetLevels,
      ...(packageDefaults ? { packageDefaults } : {}),
      createConfig: (level) =>
        Object.prototype.hasOwnProperty.call(builtinVariants, level)
          ? cloneVariantConfig(builtinVariants[level])
          : {},
    };
  }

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

    case "@ai-sdk/anthropic": {
      const tier = parseAnthropicThinkingTier(modelId);
      if (tier === "adaptive-47+") {
        return {
          presetLevels: ANTHROPIC_ADAPTIVE_47_PLUS_LEVELS,
          packageDefaults: ANTHROPIC_ADAPTIVE_47_PLUS_LEVELS,
          createConfig: (level) =>
            (ANTHROPIC_ADAPTIVE_47_PLUS_LEVELS as readonly string[]).includes(
              level,
            )
              ? {
                  thinking: { type: "adaptive", display: "summarized" },
                  effort: level,
                }
              : {},
        };
      }
      if (tier === "adaptive-46") {
        return {
          presetLevels: ANTHROPIC_ADAPTIVE_46_LEVELS,
          packageDefaults: ANTHROPIC_ADAPTIVE_46_LEVELS,
          createConfig: (level) =>
            (ANTHROPIC_ADAPTIVE_46_LEVELS as readonly string[]).includes(level)
              ? {
                  thinking: { type: "adaptive", display: "summarized" },
                  effort: level,
                }
              : {},
        };
      }
      if (tier === "legacy") {
        return {
          presetLevels: ANTHROPIC_LEGACY_LEVELS,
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
    }

    case "@ai-sdk/google": {
      const gemini = parseGeminiThinkingProfile(modelId);
      if (gemini?.kind === "budget") {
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
      if (gemini?.kind === "level") {
        return {
          presetLevels: gemini.levels,
          packageDefaults: gemini.levels,
          createConfig: (level) =>
            gemini.levels.includes(level)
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
    }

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
 * Checks whether a variant key is an ECMAScript array-index key (canonical
 * integer string in `0..2^32-2`). Plain JS objects always enumerate these keys
 * first in ascending numeric order, regardless of insertion order.
 */
export function isIntegerIndexVariantKey(key: string): boolean {
  const parsed = Number(key);
  return (
    Number.isInteger(parsed) &&
    parsed >= 0 &&
    parsed < 4294967295 &&
    String(parsed) === key
  );
}

/**
 * Returns true only when all preset keys appear in ascending `presetLevels`
 * order AND every custom key sits strictly after all preset keys.
 * Moving a custom key before a preset key (e.g. `low, turbo, high`) or having
 * integer-index keys (always enumerated first by JS objects) returns `false`
 * so the UI displays keys in exact saved order.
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
      if (isIntegerIndexVariantKey(key)) return false;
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
  const next = Object.fromEntries(entries);
  const nextKeys = Object.keys(next);
  if (
    nextKeys.length !== entries.length ||
    nextKeys.some((nextKey, index) => nextKey !== entries[index][0])
  ) {
    return null;
  }
  return next;
}

export function canMoveVariantKey(
  variants: OpenCodeVariantsMap,
  key: string,
  direction: -1 | 1,
): boolean {
  return moveVariantKey(variants, key, direction) !== null;
}

/**
 * Records a variant key rename while composing transitive chains
 * (`low -> mid` + `mid -> fast` => `low -> fast`; `low -> fast` + `fast -> low` => `{}`).
 */
export function recordVariantRename(
  renames: Record<string, string> | undefined,
  oldKey: string,
  newKey: string,
): Record<string, string> {
  const next: Record<string, string> = { ...(renames ?? {}) };
  if (!oldKey || !newKey || oldKey === newKey) {
    return next;
  }
  for (const [origin, target] of Object.entries(next)) {
    if (target === oldKey) {
      if (origin === newKey) {
        delete next[origin];
      } else {
        next[origin] = newKey;
      }
      return next;
    }
  }
  if (!Object.prototype.hasOwnProperty.call(next, oldKey)) {
    next[oldKey] = newKey;
  }
  return next;
}

/**
 * Drops stale rename hints whose target key no longer exists or whose origin key
 * was re-added independently.
 */
export function pruneVariantRenames(
  renames: Record<string, string> | undefined,
  variants: OpenCodeVariantsMap | undefined,
): Record<string, string> | undefined {
  if (!renames || !variants) return undefined;
  const next: Record<string, string> = {};
  for (const [originKey, targetKey] of Object.entries(renames)) {
    if (
      Object.prototype.hasOwnProperty.call(variants, targetKey) &&
      !Object.prototype.hasOwnProperty.call(variants, originKey)
    ) {
      next[originKey] = targetKey;
    }
  }
  return Object.keys(next).length > 0 ? next : undefined;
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
