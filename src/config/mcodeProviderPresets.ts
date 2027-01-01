import {
  piProviderPresets,
  withoutPiKeyPrefix,
  type PiPresetModel,
  type PiProviderPreset,
} from "./piProviderPresets";
import { piModel } from "./piModelCatalog";
import type { PiThinkingLevel } from "./piThinkingProfiles";

// The protocols presets are generated for. MCode also takes `google-generative-ai`,
// which the form offers, but no Google preset has been tested against a real key.
const MCODE_API_FORMATS = [
  "anthropic-messages",
  "openai-completions",
  "openai-responses",
] as const;

// Reuse Pi's endpoint/model metadata; models whose compat MCode cannot express are skipped.
export interface McodeProviderPreset
  extends Omit<PiProviderPreset, "settingsConfig"> {
  settingsConfig: {
    name: string;
    kind: string;
    enabled: boolean;
    api: string;
    options: {
      baseURL: string;
      apiKey: string;
      headers?: Record<string, string>;
    };
    models: Record<string, import("@/types").OpenCodeModel>;
  };
}

// The `models.<id>.compat` keys MCode (0.5.x) reads from config.yaml and layers
// over the compat it synthesizes itself. Older MCode ignores the block and falls
// back to plain requests.
const MCODE_COMPAT_FLAGS = new Set([
  "supportsStore",
  "supportsDeveloperRole",
  "supportsReasoningEffort",
  "supportsUsageInStreaming",
  "requiresToolResultName",
  "requiresAssistantAfterToolResult",
  "requiresThinkingAsText",
  "requiresReasoningContentOnAssistantMessages",
  "supportsStrictMode",
  "supportsLongCacheRetention",
  "supportsEagerToolInputStreaming",
  "supportsCacheControlOnTools",
  "supportsTemperature",
  "sendSessionAffinityHeaders",
  "sendSessionIdHeader",
  "zaiToolStream",
  "forceAdaptiveThinking",
  "allowEmptySignature",
]);

const MCODE_COMPAT_ENUMS: Record<string, readonly string[]> = {
  maxTokensField: ["max_tokens", "max_completion_tokens"],
  thinkingFormat: [
    "openai",
    "openrouter",
    "together",
    "deepseek",
    "zai",
    "qwen",
    "qwen-chat-template",
    "string-thinking",
    "ant-ling",
  ],
  cacheControlFormat: ["anthropic"],
};

const isMcodeCompatEntry = ([key, value]: [string, unknown]) =>
  MCODE_COMPAT_FLAGS.has(key)
    ? typeof value === "boolean"
    : typeof value === "string" &&
      (MCODE_COMPAT_ENUMS[key]?.includes(value) ?? false);

// Kimi's progressive tool loading, which MCode (checked up to 0.8.8) does not
// know. It is only an optimization, so drop the key and keep the model.
function mcodeModel(model: PiPresetModel): PiPresetModel {
  if (model.compat?.deferredToolsMode === undefined) return model;
  const { deferredToolsMode: _dropped, ...compat } = model.compat;
  return { ...model, compat };
}

// MCode would silently drop any other key, so a model relying on one is skipped.
const isMcodeCompatible = (model: PiPresetModel) =>
  Object.entries(model.compat ?? {}).every(isMcodeCompatEntry);

// MCode does not read Pi's thinkingLevelMap. Adaptive-thinking models get it as
// `thinking.effortOptions` instead: with those, turning thinking on always picks
// an effort, which keeps even compat-blind MCode versions off budget_tokens.
// Values are Pi's Anthropic adaptive effort for levels the map leaves unset.
const ADAPTIVE_EFFORT_FALLBACKS: [PiThinkingLevel, string][] = [
  ["minimal", "low"],
  ["low", "low"],
  ["medium", "medium"],
  ["high", "high"],
  ["xhigh", "high"],
  ["max", "high"],
];

function adaptiveEffortOptions(model: PiPresetModel): string[] {
  const efforts = ADAPTIVE_EFFORT_FALLBACKS.flatMap(([level, fallback]) => {
    const mapped = model.thinkingLevelMap?.[level];
    return mapped === null ? [] : [mapped ?? fallback];
  });
  return [...new Set(efforts)];
}

// Presets for MCode alone, in Pi's shape so they go through the same mapping.
// OpenAI API stays out of Pi: Pi ships its own OpenAI provider.
export const mcodeOnlyPiPresets: PiProviderPreset[] = [
  {
    name: "OpenAI API",
    providerKey: "cc-switch-openai-api",
    websiteUrl: "https://platform.openai.com",
    apiKeyUrl: "https://platform.openai.com/api-keys",
    settingsConfig: {
      name: "OpenAI API",
      baseUrl: "https://api.openai.com/v1",
      api: "openai-responses",
      apiKey: "",
      models: [
        // 2026-12-11：第一项是默认。日常 Sol，Astra 是最难任务，Luna 是轻量档。
        piModel("openai/gpt-6.2-sol", { id: "gpt-6.2-sol" }),
        piModel("openai/gpt-6.3-astra", { id: "gpt-6.3-astra" }),
        piModel("openai/gpt-6-luna", { id: "gpt-6-luna" }),
      ],
    },
    category: "cn_official",
    icon: "openai",
    iconColor: "#00A67E",
  },
];

const mcodeSourcePresets = [...piProviderPresets, ...mcodeOnlyPiPresets];

export const mcodeProviderPresets: McodeProviderPreset[] =
  mcodeSourcePresets.flatMap((preset) => {
    const config = preset.settingsConfig;
    const api = MCODE_API_FORMATS.find((format) => format === config.api);
    if (!api || config.compat) return [];
    const models = config.models.map(mcodeModel).filter(isMcodeCompatible);
    if (models.length === 0) return [];
    return [
      {
        ...preset,
        // MCode 的 custom_provider 和内置的 provider 分开，重名在添加时就被拦下，
        // 选择器里显示 `custom_provider:deep-seek/<模型>`。
        providerKey: withoutPiKeyPrefix(preset.providerKey),
        settingsConfig: {
          name: preset.name,
          kind: "custom",
          enabled: true,
          api,
          options: {
            baseURL: config.baseUrl,
            apiKey: "",
            ...(config.headers ? { headers: config.headers } : {}),
          },
          models: Object.fromEntries(
            models.map((model) => [
              model.id,
              {
                name: model.name,
                reasoning: model.reasoning,
                modalities: { input: model.input, output: ["text"] },
                limit: {
                  context: model.contextWindow,
                  output: model.maxTokens,
                },
                ...(model.compat ? { compat: model.compat } : {}),
                ...(model.compat?.forceAdaptiveThinking === true
                  ? {
                      thinking: {
                        effortOptions: adaptiveEffortOptions(model),
                      },
                    }
                  : {}),
              },
            ]),
          ),
        },
      },
    ];
  });
