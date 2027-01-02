import {
  piProviderPresets,
  type PiApiFormat,
  type PiProviderPreset,
} from "./piProviderPresets";

/**
 * Oh My Pi provider catalog, derived from the Pi catalog.
 *
 * omp validates models.yml against its own schema, so presets on a protocol omp doesn't accept
 * are left out and each remaining Pi preset drops what omp doesn't define: the provider-level `name`, the model-level `thinkingLevelMap` (and the catalog
 * reference symbol), and the Pi-only `compat` flags. Pi's DeepSeek thinking dialect and its
 * reasoning-replay flag are translated to omp's equivalents, and so is
 * `forceAdaptiveThinking` on non-Claude models.
 */
export type OmpProviderPreset = Omit<PiProviderPreset, "settingsConfig"> & {
  settingsConfig: Omit<
    PiProviderPreset["settingsConfig"],
    "name" | "models"
  > & {
    models: Record<string, unknown>[];
  };
};

/** Pi `compat` keys that omp's schema does not define. */
const PI_ONLY_COMPAT_KEYS = new Set([
  "forceAdaptiveThinking",
  "requiresReasoningContentOnAssistantMessages",
  "deferredToolsMode",
]);

function toOmpCompat(compat: Record<string, unknown>): Record<string, unknown> {
  const result = Object.fromEntries(
    Object.entries(compat).filter(([key]) => !PI_ONLY_COMPAT_KEYS.has(key)),
  );
  // Pi's DeepSeek dialect and omp's zai dialect both send thinking.type.
  if (result.thinkingFormat === "deepseek") result.thinkingFormat = "zai";
  if (compat.requiresReasoningContentOnAssistantMessages === true) {
    result.reasoningContentField = "reasoning_content";
    result.requiresReasoningContentForToolCalls = true;
    result.requiresReasoningContentForAllAssistantTurns = true;
    result.allowsSyntheticReasoningContentForToolCalls = false;
  }
  return result;
}

function toOmpModel(
  model: PiProviderPreset["settingsConfig"]["models"][number],
): Record<string, unknown> {
  // Spreading drops the catalog reference symbol; thinkingLevelMap is Pi-only.
  const { thinkingLevelMap, compat, ...rest } = model;
  const ompCompat = toOmpCompat(compat ?? {});
  return {
    ...rest,
    // omp infers adaptive thinking only for Claude; it sends budget_tokens for
    // any other Anthropic-format model unless the entry says otherwise.
    ...(compat?.forceAdaptiveThinking === true && !/claude/i.test(model.id)
      ? {
          thinking: {
            mode: "anthropic-adaptive",
            efforts: Object.entries(thinkingLevelMap ?? {})
              .filter(([level, value]) => level !== "off" && value !== null)
              .map(([level]) => level),
          },
        }
      : {}),
    ...(Object.keys(ompCompat).length > 0 ? { compat: ompCompat } : {}),
  };
}

function toOmpPreset(preset: PiProviderPreset): OmpProviderPreset {
  const { name: _piOnly, compat, models, ...config } = preset.settingsConfig;
  return {
    ...preset,
    settingsConfig: {
      ...config,
      ...(compat !== undefined ? { compat: toOmpCompat(compat) } : {}),
      models: models.map(toOmpModel),
    },
  };
}

/** Pi `api` values omp's models.yml schema accepts (`APIS` in omp_config.rs). */
export const OMP_API_FORMATS: readonly PiApiFormat[] = [
  "openai-completions",
  "openai-responses",
  "anthropic-messages",
  "google-generative-ai",
  "bedrock-converse-stream",
];

export const ompProviderPresets: OmpProviderPreset[] = piProviderPresets
  .filter((preset) => OMP_API_FORMATS.includes(preset.settingsConfig.api))
  .map(toOmpPreset);
