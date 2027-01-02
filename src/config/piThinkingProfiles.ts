import type { PiModelCatalogKey } from "./piModelCatalog";
import type { PiApiFormat } from "./piProviderPresets";

export const PI_THINKING_LEVELS = [
  "off",
  "minimal",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
] as const;

export type PiThinkingLevel = (typeof PI_THINKING_LEVELS)[number];
export type PiThinkingLevelMap = Partial<
  Record<PiThinkingLevel, string | null>
>;

interface PiThinkingProfile {
  map: Readonly<PiThinkingLevelMap>;
}

/**
 * Small, reviewed Pi-native maps.
 *
 * Missing keys and null values are intentionally different. An empty profile
 * is forbidden because `{}` is reserved for a user's explicit "use Pi
 * defaults" choice.
 */
export const piThinkingProfiles = {
  offHighOnly: {
    map: {
      off: "none",
      minimal: null,
      low: null,
      medium: null,
      high: "high",
      xhigh: null,
      max: null,
    },
  },
  xhighAndMax: {
    map: {
      xhigh: "xhigh",
      max: "max",
    },
  },
  deepseekV4: {
    map: {
      minimal: null,
      low: null,
      medium: null,
      high: "high",
      max: "max",
    },
  },
  // Wylon host checks (2026-12-07): anomalyco/models.dev#13739.
  // Unlike the shared V4 profile, this endpoint also accepts low.
  // An omitted off entry permits the native thinking.type toggle.
  wylonDeepseekV41: {
    map: {
      minimal: null,
      low: "low",
      medium: null,
      high: "high",
      xhigh: null,
      max: "max",
    },
  },
  offUnsupported: {
    map: {
      off: null,
    },
  },
  kimi3: {
    map: {
      off: null,
      minimal: null,
      low: "low",
      medium: null,
      high: "high",
      xhigh: null,
      max: "max",
    },
  },
  // Kimi K3.2 Flash 在开放平台收五档，比 K3 / K3.1 Pro 多 medium 和 xhigh，关不掉思考；
  // Kimi Code 套餐里的 k3.2-flash 只有 low / high / max，用 kimi3
  kimiK32Flash: {
    map: {
      off: null,
      minimal: null,
      low: "low",
      medium: "medium",
      high: "high",
      xhigh: "xhigh",
      max: "max",
    },
  },
  openCodeGoGlm52: {
    map: {
      off: null,
      minimal: null,
      low: null,
      medium: null,
      high: "high",
      xhigh: null,
      max: "max",
    },
  },
  offUnsupportedXhighAndMax: {
    map: {
      off: null,
      xhigh: "xhigh",
      max: "max",
    },
  },
  // Claude 的五档写全：Kimi Code、Qoder 由这张表得出可选档位，只写 xhigh / max
  // 会让它们默认用 xhigh，而且选不到低档
  claudeFiveLevels: {
    map: {
      minimal: null,
      low: "low",
      medium: "medium",
      high: "high",
      xhigh: "xhigh",
      max: "max",
    },
  },
  claudeFiveLevelsAlwaysOn: {
    map: {
      off: null,
      minimal: null,
      low: "low",
      medium: "medium",
      high: "high",
      xhigh: "xhigh",
      max: "max",
    },
  },
  maxOnly: {
    map: {
      max: "max",
    },
  },
  lowMediumHighOnly: {
    map: {
      off: null,
      minimal: null,
      low: "low",
      medium: "medium",
      high: "high",
      xhigh: null,
      max: null,
    },
  },
  // Mistral Small 4 只收 reasoning_effort 的 none 和 high（Pi 1.5.0 内置
  // mistral 目录同此映射）
  noneOrHigh: {
    map: {
      off: "none",
      minimal: null,
      low: null,
      medium: null,
      high: "high",
      xhigh: null,
      max: null,
    },
  },
  openaiResponsesGpt5: {
    map: {
      off: null,
      minimal: "minimal",
      low: "low",
      medium: "medium",
      high: "high",
      xhigh: null,
      max: null,
    },
  },
  openaiResponsesGpt51: {
    map: {
      off: "none",
      minimal: null,
      low: "low",
      medium: "medium",
      high: "high",
      xhigh: null,
      max: null,
    },
  },
  openaiResponsesGpt52To55: {
    map: {
      off: "none",
      minimal: null,
      low: "low",
      medium: "medium",
      high: "high",
      xhigh: "xhigh",
      max: null,
    },
  },
  openaiResponsesGpt53CodexSpark: {
    map: {
      off: null,
      minimal: null,
      low: "low",
      medium: "medium",
      high: "high",
      xhigh: "xhigh",
      max: null,
    },
  },
  openaiResponsesGpt56: {
    map: {
      off: "none",
      minimal: null,
      low: "low",
      medium: "medium",
      high: "high",
      xhigh: "xhigh",
      max: "max",
    },
  },
  openaiResponsesGpt6Astra: {
    map: {
      off: null,
      minimal: null,
      low: "low",
      medium: "medium",
      high: "high",
      xhigh: "xhigh",
      max: "max",
    },
  },
  // MiniMax-M3.1-Flash always thinks (reasoning_effort "none" is rejected) and
  // takes low/medium/high/xhigh/max.
  minimaxM31: {
    map: {
      off: null,
      minimal: null,
      low: "low",
      medium: "medium",
      high: "high",
      xhigh: "xhigh",
      max: "max",
    },
  },
  geminiLowHigh: {
    map: {
      off: null,
      minimal: null,
      low: "LOW",
      medium: null,
      high: "HIGH",
    },
  },
} as const satisfies Record<string, PiThinkingProfile>;

export type PiThinkingProfileId = keyof typeof piThinkingProfiles;

export interface PiThinkingBinding {
  catalogKey: PiModelCatalogKey;
  api: PiApiFormat;
  profileId: PiThinkingProfileId;
  modelCompat?: {
    forceAdaptiveThinking: true;
  };
}

/**
 * Generic bindings use a reviewed logical model identity and provider-level
 * API. Host-sensitive models opt in from a preset instead. Values are kept
 * only when current Pi and independent model/provider references agree on the
 * transport semantics.
 */
export const piThinkingBindings: readonly PiThinkingBinding[] = [
  // 2026-09-23 按 Anthropic 模型概览和 effort 文档核对：常开自适应思考及对应档位。
  {
    catalogKey: "anthropic/claude-opus-5.5",
    api: "anthropic-messages",
    profileId: "offUnsupportedXhighAndMax",
    modelCompat: { forceAdaptiveThinking: true },
  },
  // 2026-12-31 按 Anthropic 文档和 Pi 1.12.0 自带数据核对：两个都要用自适应思考，
  // Sonnet 5.5 关不掉思考，Haiku 5.5 可以关。
  {
    catalogKey: "anthropic/claude-sonnet-5.5",
    api: "anthropic-messages",
    profileId: "claudeFiveLevelsAlwaysOn",
    modelCompat: { forceAdaptiveThinking: true },
  },
  {
    catalogKey: "anthropic/claude-haiku-5.5",
    api: "anthropic-messages",
    profileId: "claudeFiveLevels",
    modelCompat: { forceAdaptiveThinking: true },
  },
  {
    catalogKey: "anthropic/claude-fable-5.1",
    api: "anthropic-messages",
    profileId: "offUnsupportedXhighAndMax",
    modelCompat: { forceAdaptiveThinking: true },
  },
  {
    catalogKey: "anthropic/claude-fable-5",
    api: "anthropic-messages",
    profileId: "offUnsupportedXhighAndMax",
    modelCompat: { forceAdaptiveThinking: true },
  },
  {
    catalogKey: "anthropic/claude-opus-4.6",
    api: "anthropic-messages",
    profileId: "maxOnly",
    modelCompat: { forceAdaptiveThinking: true },
  },
  {
    catalogKey: "anthropic/claude-opus-4.7",
    api: "anthropic-messages",
    profileId: "xhighAndMax",
    modelCompat: { forceAdaptiveThinking: true },
  },
  {
    catalogKey: "anthropic/claude-opus-4.8",
    api: "anthropic-messages",
    profileId: "xhighAndMax",
    modelCompat: { forceAdaptiveThinking: true },
  },
  {
    catalogKey: "anthropic/claude-opus-5",
    api: "anthropic-messages",
    profileId: "xhighAndMax",
    modelCompat: { forceAdaptiveThinking: true },
  },
  {
    catalogKey: "anthropic/claude-sonnet-5",
    api: "anthropic-messages",
    profileId: "xhighAndMax",
    modelCompat: { forceAdaptiveThinking: true },
  },
  {
    catalogKey: "google/gemini-3.1-pro-preview",
    api: "google-generative-ai",
    profileId: "geminiLowHigh",
  },
  {
    catalogKey: "google/gemini-3.5-flash",
    api: "google-generative-ai",
    profileId: "offUnsupported",
  },
  {
    catalogKey: "google/gemini-3.6-flash",
    api: "google-generative-ai",
    profileId: "offUnsupported",
  },
  {
    catalogKey: "openai/gpt-5",
    api: "openai-responses",
    profileId: "openaiResponsesGpt5",
  },
  {
    catalogKey: "openai/gpt-5-mini",
    api: "openai-responses",
    profileId: "openaiResponsesGpt5",
  },
  {
    catalogKey: "openai/gpt-5.1",
    api: "openai-responses",
    profileId: "openaiResponsesGpt51",
  },
  {
    catalogKey: "openai/gpt-5.2",
    api: "openai-responses",
    profileId: "openaiResponsesGpt52To55",
  },
  {
    catalogKey: "openai/gpt-5.3-codex",
    api: "openai-responses",
    profileId: "openaiResponsesGpt52To55",
  },
  {
    catalogKey: "openai/gpt-5.3-codex-spark",
    api: "openai-responses",
    profileId: "openaiResponsesGpt53CodexSpark",
  },
  {
    catalogKey: "openai/gpt-5.4",
    api: "openai-responses",
    profileId: "openaiResponsesGpt52To55",
  },
  {
    catalogKey: "openai/gpt-5.4-mini",
    api: "openai-responses",
    profileId: "openaiResponsesGpt52To55",
  },
  {
    catalogKey: "openai/gpt-5.5",
    api: "openai-responses",
    profileId: "openaiResponsesGpt52To55",
  },
  {
    catalogKey: "openai/gpt-5.6-luna",
    api: "openai-responses",
    profileId: "openaiResponsesGpt56",
  },
  {
    catalogKey: "openai/gpt-5.6-sol",
    api: "openai-responses",
    profileId: "openaiResponsesGpt56",
  },
  {
    catalogKey: "openai/gpt-5.6-terra",
    api: "openai-responses",
    profileId: "openaiResponsesGpt56",
  },
  {
    catalogKey: "openai/gpt-6-astra",
    api: "openai-responses",
    profileId: "openaiResponsesGpt6Astra",
  },
  {
    // 2026-12-11：effort 为 low/medium/high/xhigh/max。off 与 minimal 映射为
    // null。官方建议从 low 起步。
    catalogKey: "openai/gpt-6.3-astra",
    api: "openai-responses",
    profileId: "openaiResponsesGpt6Astra",
  },
  {
    catalogKey: "openai/gpt-6.2-sol",
    api: "openai-responses",
    profileId: "openaiResponsesGpt56",
  },
  {
    catalogKey: "openai/gpt-6.1-sol",
    api: "openai-responses",
    profileId: "openaiResponsesGpt56",
  },
  {
    catalogKey: "openai/gpt-6-sol",
    api: "openai-responses",
    profileId: "openaiResponsesGpt56",
  },
  {
    catalogKey: "openai/gpt-6-luna",
    api: "openai-responses",
    profileId: "openaiResponsesGpt56",
  },
  {
    catalogKey: "openai/o3",
    api: "openai-responses",
    profileId: "lowMediumHighOnly",
  },
  {
    catalogKey: "openai/o4-mini",
    api: "openai-responses",
    profileId: "lowMediumHighOnly",
  },
  {
    catalogKey: "xai/grok-4.5",
    api: "openai-responses",
    profileId: "lowMediumHighOnly",
  },
];

export interface ResolvedPiThinkingProfile {
  profileId: PiThinkingProfileId;
  map: PiThinkingLevelMap;
  modelCompat?: {
    forceAdaptiveThinking: true;
  };
}

export function clonePiThinkingLevelMap(
  map: Readonly<PiThinkingLevelMap>,
): PiThinkingLevelMap {
  return { ...map };
}

export function getPiThinkingProfile(
  profileId: PiThinkingProfileId,
): ResolvedPiThinkingProfile {
  return {
    profileId,
    map: clonePiThinkingLevelMap(piThinkingProfiles[profileId].map),
  };
}

export function resolvePiThinkingProfile(options: {
  catalogKey: PiModelCatalogKey;
  api?: string | null;
}): ResolvedPiThinkingProfile | undefined {
  const binding = (piThinkingBindings as readonly PiThinkingBinding[]).find(
    (candidate) =>
      candidate.catalogKey === options.catalogKey &&
      candidate.api === options.api,
  );
  if (!binding) return undefined;
  return {
    ...getPiThinkingProfile(binding.profileId),
    ...(binding.modelCompat ? { modelCompat: { ...binding.modelCompat } } : {}),
  };
}

export function isPiThinkingLevelMap(
  value: unknown,
): value is PiThinkingLevelMap {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const allowed = new Set<string>(PI_THINKING_LEVELS);
  return Object.entries(value).every(
    ([key, entry]) =>
      allowed.has(key) && (typeof entry === "string" || entry === null),
  );
}
