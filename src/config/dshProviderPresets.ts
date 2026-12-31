import { dshCatalogIcon } from "@/utils/providerIcon";
import catalog from "./dshCatalog.json";
import defaults from "./dshCatalogDefaults";
import {
  piProviderPresets,
  type PiPresetModel,
  type PiProviderPreset,
} from "./piProviderPresets";
import type { McodeProviderPreset } from "./mcodeProviderPresets";
import { piModel } from "./piModelCatalog";
import { getPiThinkingProfile } from "./piThinkingProfiles";

// Configurable fields offered by dsh-llm-pi-ai@0.2.1-rc.2 COMPAT_GATES, plus
// promptCacheKeyMode, which DSH offers since 0.2.3-alpha.3.
// Pi also has vendor-only switches; DSH rejects those in profile overrides.
const DSH_COMPAT_FIELDS: Record<string, ReadonlySet<string>> = {
  "openai-completions": new Set([
    "supportsStore",
    "supportsDeveloperRole",
    "supportsReasoningEffort",
    "supportsUsageInStreaming",
    "supportsFinishReason",
    "maxTokensField",
    "requiresToolResultName",
    "requiresAssistantAfterToolResult",
    "requiresThinkingAsText",
    "requiresReasoningContentOnAssistantMessages",
    "thinkingFormat",
    "chatTemplateKwargs",
    "chatTemplateArgs",
    "supportsThinkingTokenBudget",
    "thinkingTokenBudgetField",
    "vllmPriority",
    "supportsStrictMode",
    "cacheControlFormat",
    "promptCacheKeyMode",
    "supportsLongCacheRetention",
  ]),
  "openai-responses": new Set([
    "supportsDeveloperRole",
    "supportsMaxOutputTokens",
    "supportsStrictMode",
    "promptCacheKeyMode",
    "supportsLongCacheRetention",
  ]),
  "anthropic-messages": new Set([
    "supportsEagerToolInputStreaming",
    "supportsLongCacheRetention",
    "supportsCacheControlOnTools",
    "supportsTemperature",
    "forceAdaptiveThinking",
    "allowEmptySignature",
    "supportsStrictTools",
  ]),
};

function dshCompat(api: string, compat?: Record<string, unknown>) {
  const supported = Object.fromEntries(
    Object.entries(compat ?? {}).filter(([key]) =>
      DSH_COMPAT_FIELDS[api]?.has(key),
    ),
  );
  return Object.keys(supported).length > 0 ? { compat: supported } : {};
}

function reasoningEfforts(model: PiPresetModel) {
  if (!model.reasoning) return false;
  // An absent Pi base level is supported with its default wire value. Null
  // explicitly disables it; DSH instead declares only the offered levels.
  const defaults = {
    off: null,
    minimal: "minimal",
    low: "low",
    medium: "medium",
    high: "high",
  };
  return Object.fromEntries(
    Object.entries({ ...defaults, ...model.thinkingLevelMap }).filter(
      ([level, value]) =>
        value !== null ||
        (level === "off" && model.thinkingLevelMap?.off === undefined),
    ),
  );
}

// Efforts and output limits follow the model table in the official CLI
// (command-code@1.100.3); models it lists without an output limit get none here.
const commandCodeModel = (
  ...args: Parameters<typeof piModel>
): PiPresetModel => ({
  ...piModel(...args),
  thinkingLevelMap: getPiThinkingProfile("kimi3").map, // low / high / max
});

// Presets for DSH alone, in Pi's shape so they go through the same mapping.
export const dshOnlyPiPresets: PiProviderPreset[] = [
  {
    name: "Command Code",
    providerKey: "cc-switch-command-code",
    websiteUrl: "https://commandcode.ai",
    apiKeyUrl: "https://commandcode.ai/settings/keys",
    // Stays out of Pi, which most other apps derive from: since 2026-12-23 plan
    // requests without a session id fail with 400 session_id_required, and each
    // client needs its own switch to send one. DSH's is promptCacheKeyMode
    // (commandcode.ai/docs/provider, "Agents that need a setting").
    settingsConfig: {
      name: "Command Code",
      baseUrl: "https://api.commandcode.ai/provider/v1",
      api: "openai-completions",
      apiKey: "",
      compat: {
        supportsStore: false,
        supportsDeveloperRole: false,
        maxTokensField: "max_tokens",
        promptCacheKeyMode: "enabled",
      },
      // Claude models only answer on /messages, so they are not listed.
      models: [
        commandCodeModel("deepseek/deepseek-flash", {
          id: "deepseek/deepseek-v4.1-flash",
          maxTokens: undefined,
        }),
        commandCodeModel("zai/glm-5.3-flash", { id: "z-ai/glm-5.3-flash" }),
        commandCodeModel("moonshotai/kimi-k3.1-pro", {
          id: "moonshotai/Kimi-K3.1-Pro",
          maxTokens: undefined,
        }),
        commandCodeModel("zai/glm-5.3", {
          id: "zai-org/GLM-5.3",
          contextWindow: 1_000_000,
          maxTokens: undefined,
        }),
      ],
    },
    category: "third_party",
    icon: "commandcode",
  },
];

// DSH subtracts the declared output limit from the context window, keeps 65536
// tokens of the rest free for compaction and 16% of it for recent messages, and
// refuses to switch a session to a model where that does not fit
// (dsh-compaction-basic 0.3.0-rc.5). With no limit declared it subtracts nothing.
function dshOutputLimit({ contextWindow, maxTokens }: PiPresetModel) {
  if (!contextWindow || !maxTokens) return maxTokens;
  const messages = contextWindow - maxTokens;
  return messages - 65_536 > messages * 0.16 ? maxTokens : undefined;
}

const dshSourcePresets = [...piProviderPresets, ...dshOnlyPiPresets];

/** DSH's pi-ai adapter accepts these three wire protocols and native compatibility options. */
export const dshProviderPresets: McodeProviderPreset[] =
  dshSourcePresets.flatMap((preset) => {
    const config = preset.settingsConfig;
    if (
      ![
        "openai-completions",
        "openai-responses",
        "anthropic-messages",
      ].includes(config.api)
    ) {
      return [];
    }
    return [
      {
        ...preset,
        settingsConfig: {
          name: preset.name,
          kind: "custom",
          enabled: true,
          api: config.api,
          ...dshCompat(config.api, config.compat),
          options: {
            baseURL: config.baseUrl,
            apiKey: config.apiKey,
            ...(config.headers ? { headers: config.headers } : {}),
          },
          models: Object.fromEntries(
            config.models.map((model) => [
              model.id,
              {
                name: model.name,
                modalities: { input: model.input, output: ["text"] },
                limit: {
                  context: model.contextWindow,
                  output: dshOutputLimit(model),
                },
                ...dshCompat(config.api, model.compat),
                ...(model.reasoning ? { reasoning: true } : {}),
                reasoningEfforts: reasoningEfforts(model),
              },
            ]),
          ),
        },
      },
    ];
  });

export const DSH_ACCOUNT_PRESET_ID = "dsh-official-account";

// An action in the account-login group, separate from the API-key catalog:
// DSH serves the signed-in account's models itself, nothing is written here.
export const dshAccountPreset: McodeProviderPreset = {
  name: "DeepSeek",
  nameKey: "dsh.account.presetName",
  providerKey: DSH_ACCOUNT_PRESET_ID,
  websiteUrl: "https://platform.deepseek.com",
  icon: "deepseek",
  category: "official",
  settingsConfig: {
    name: "DeepSeek",
    kind: "custom",
    enabled: true,
    api: "openai-completions",
    options: { baseURL: "", apiKey: "" },
    models: {},
  },
};

// DSH 0.3.0-rc.4 resolves these IDs locally. Keep the API presets (including
// regional plans) separate: their endpoint, protocol and billing may differ.
// Model IDs from DSH 0.3.0-rc.4 are a preview. Never pin an inherited list on save.
export function dshCatalogDefaults(id: string) {
  return Object.prototype.hasOwnProperty.call(defaults, id)
    ? defaults[id as keyof typeof defaults]
    : undefined;
}

export function dshEffortEntry(
  level: string | [string, string],
): [string, string | null] {
  return Array.isArray(level) ? level : [level, level === "off" ? null : level];
}

export const dshCatalogPresets = (
  Object.keys(catalog) as (keyof typeof catalog)[]
).map(
  (providerKey): McodeProviderPreset => ({
    name: catalog[providerKey],
    icon: dshCatalogIcon(providerKey),
    providerKey,
    websiteUrl: defaults[providerKey].websiteUrl,
    category: [
      "amazon-bedrock",
      "azure",
      "cloudflare-ai-gateway",
      "cloudflare-workers-ai",
      "google-vertex",
    ].includes(providerKey)
      ? "cloud_provider"
      : ["opencode", "opencode-go", "openrouter", "vercel-ai-gateway"].includes(
            providerKey,
          )
        ? "aggregator"
        : "cn_official",
    settingsConfig: {
      name: catalog[providerKey],
      kind: "dsh-catalog",
      enabled: true,
      api: "",
      options: { baseURL: "", apiKey: "" },
      models: {},
    },
  }),
);
