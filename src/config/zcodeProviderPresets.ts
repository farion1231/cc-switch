import type { ProviderCategory, ZCodeProviderConfig } from "../types";
import type { PresetTheme, TemplateValueConfig } from "./claudeProviderPresets";
import type { PresetFamilyFields } from "./presetFamilies";
import { chatCompletionsPresets } from "./workbuddyProviderPresets";

/**
 * ZCode provider "kind" options (~/.zcode/v2/provider_config.json).
 * Mirrors the values ZCode.app uses in its built-in model catalog.
 */
const zcodeProviderKinds = [
  { value: "anthropic", label: "Anthropic" },
  { value: "openai-compatible", label: "OpenAI Compatible" },
  { value: "openai", label: "OpenAI" },
] as const;

// 只有 ZCode 4.2 起认识的协议：旧版读到会丢掉整份配置，所以只给已经在用的供应商列出来。
const ZCODE_GOOGLE_KINDS: Record<string, string> = {
  "google-generative-ai": "Google Generative AI",
  "google-interactions": "Google Interactions",
};

/** 下拉框里的协议。供应商在 ZCode 里用了别的协议时补上那一项（未知的带 `api:` 前缀）。 */
export function zcodeKindOptions(...inUse: (string | undefined)[]) {
  const options: { value: string; label: string }[] = [...zcodeProviderKinds];
  for (const kind of inUse) {
    if (!kind || options.some(({ value }) => value === kind)) continue;
    const label =
      ZCODE_GOOGLE_KINDS[kind] ??
      (kind.startsWith("api:") ? kind.slice("api:".length) : undefined);
    if (label) options.push({ value: kind, label });
  }
  return options;
}

export interface ZCodeProviderPreset extends PresetFamilyFields {
  name: string;
  nameKey?: string;
  websiteUrl: string;
  apiKeyUrl?: string;
  settingsConfig: ZCodeProviderConfig;
  isOfficial?: boolean;
  isPartner?: boolean;
  primePartner?: boolean; // 旧版的置顶合作伙伴标记；v7 起界面不再读取，新预设不写
  partnerPromotionKey?: string;
  category?: ProviderCategory;
  templateValues?: Record<string, TemplateValueConfig>;
  theme?: PresetTheme;
  icon?: string;
  iconColor?: string;
  isCustomTemplate?: boolean;
}

/**
 * Hand-written ZCode provider presets.
 *
 * cc-switch stores each provider in the ZCodeProviderConfig shape
 * { name, kind, options:{baseURL,apiKey}, enabled, source, models } and the
 * backend derives a `provider_config.json` personal rule from it: when the
 * baseURL matches a template in ZCode's builtin catalog
 * (resources/config/provider/zcode-builtin.json), the rule references that
 * templateId and inherits its endpoint + builtin models. So `kind` and
 * `baseURL` must match a real template, and `models` must list model IDs the
 * vendor actually serves — the vendor values below mirror the ZCode 3.14 catalog.
 *
 * Sponsors that serve Chat Completions don't need an entry here, see
 * `chatSponsorPresets`; write one only to offer other models or another protocol.
 */
const handWrittenPresets: ZCodeProviderPreset[] = [
  // ===== Z.AI / BigModel (智谱) — Anthropic-compatible coding endpoints =====
  {
    name: "Z.ai API Key",
    websiteUrl: "https://z.ai",
    apiKeyUrl: "https://z.ai/subscribe",
    settingsConfig: {
      name: "Z.ai API Key",
      kind: "anthropic",
      enabled: true,
      source: "custom",
      options: {
        baseURL: "https://api.z.ai/api/anthropic",
        apiKey: "",
      },
      models: {
        "GLM-5.4": { name: "GLM-5.4" },
        "GLM-5.3": { name: "GLM-5.3" },
        "GLM-5.3-Flash": { name: "GLM-5.3 Flash" },
      },
    },
    category: "cn_official",
    icon: "zhipu",
    iconColor: "#0F62FE",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    name: "BigModel API Key",
    websiteUrl: "https://open.bigmodel.cn",
    apiKeyUrl: "https://open.bigmodel.cn",
    settingsConfig: {
      name: "BigModel API Key",
      kind: "anthropic",
      enabled: true,
      source: "custom",
      options: {
        baseURL: "https://open.bigmodel.cn/api/anthropic",
        apiKey: "",
      },
      models: {
        "GLM-5.4": { name: "GLM-5.4" },
        "GLM-5.3": { name: "GLM-5.3" },
        "GLM-5.3-Flash": { name: "GLM-5.3 Flash" },
      },
    },
    category: "cn_official",
    icon: "zhipu",
    iconColor: "#0F62FE",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },

  // ===== Other official CN providers observed in ZCode catalog =====
  {
    name: "Moonshot Kimi",
    websiteUrl: "https://platform.moonshot.cn",
    apiKeyUrl: "https://platform.moonshot.cn/console/api-keys",
    settingsConfig: {
      name: "Moonshot Kimi",
      kind: "anthropic",
      enabled: true,
      source: "custom",
      options: {
        baseURL: "https://api.moonshot.cn/anthropic",
        apiKey: "",
      },
      models: {
        "kimi-k3.1-pro": { name: "Kimi K3.1 Pro" },
        "kimi-k3.1-pro-highspeed": { name: "Kimi K3.1 Pro HighSpeed" },
        "kimi-k3.2-flash": { name: "Kimi K3.2 Flash" },
        "kimi-k3": { name: "Kimi K3" },
      },
    },
    category: "cn_official",
    icon: "kimi",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "sk-...",
        editorValue: "",
      },
    },
  },
  {
    name: "DeepSeek",
    websiteUrl: "https://platform.deepseek.com",
    apiKeyUrl: "https://platform.deepseek.com/api_keys",
    settingsConfig: {
      name: "DeepSeek",
      kind: "anthropic",
      enabled: true,
      source: "custom",
      options: {
        baseURL: "https://api.deepseek.com/anthropic",
        apiKey: "",
      },
      models: {
        "deepseek-flash": { name: "DeepSeek Flash" },
        "deepseek-v4-pro": { name: "DeepSeek V4 Pro" },
      },
    },
    category: "cn_official",
    icon: "deepseek",
    iconColor: "#4D6BFE",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "sk-...",
        editorValue: "",
      },
    },
  },
  {
    name: "MiniMax",
    family: "minimax",
    planKey: "tokenPlan",
    regionKey: "cn",
    websiteUrl: "https://platform.minimax.cn",
    apiKeyUrl: "https://platform.minimax.cn/subscribe/token-plan",
    settingsConfig: {
      name: "MiniMax",
      kind: "anthropic",
      enabled: true,
      source: "custom",
      options: {
        baseURL: "https://api.minimax.cn/anthropic",
        apiKey: "",
      },
      models: {
        "MiniMax-M4": { name: "MiniMax M4" },
        "MiniMax-M3.1-Flash": { name: "MiniMax M3.1 Flash" },
        "DeepSeek-Flash": { name: "DeepSeek Flash" },
      },
    },
    category: "cn_official",
    icon: "minimax",
    iconColor: "#FF6B6B",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    name: "MiniMax Pay-as-you-go",
    family: "minimax",
    planKey: "payg",
    regionKey: "cn",
    websiteUrl: "https://platform.minimax.cn",
    apiKeyUrl:
      "https://platform.minimax.cn/user-center/basic-information/interface-key",
    settingsConfig: {
      name: "MiniMax Pay-as-you-go",
      kind: "anthropic",
      enabled: true,
      source: "custom",
      options: {
        baseURL: "https://api.minimax.cn/anthropic",
        apiKey: "",
      },
      models: {
        "MiniMax-M4": { name: "MiniMax M4" },
        "MiniMax-M3.1-Flash": { name: "MiniMax M3.1 Flash" },
      },
    },
    category: "cn_official",
    icon: "minimax",
    iconColor: "#FF6B6B",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    name: "Qwen",
    websiteUrl: "https://bailian.console.aliyun.com",
    apiKeyUrl: "https://bailian.console.aliyun.com/#/api-key",
    settingsConfig: {
      name: "Qwen",
      kind: "anthropic",
      enabled: true,
      source: "custom",
      options: {
        baseURL: "https://dashscope.aliyuncs.com/apps/anthropic",
        apiKey: "",
      },
      models: {
        "qwen3.8-max": { name: "Qwen 3.8 Max" },
        "qwen3.8-flash": { name: "Qwen 3.8 Flash" },
        "qwen3.5-plus": { name: "Qwen 3.5 Plus" },
      },
    },
    category: "cn_official",
    icon: "bailian",
    iconColor: "#624AFF",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "sk-...",
        editorValue: "",
      },
    },
  },
  {
    name: "Xiaomi MiMo",
    websiteUrl: "https://platform.xiaomimimo.com",
    apiKeyUrl: "https://platform.xiaomimimo.com/#/console/api-keys",
    settingsConfig: {
      name: "Xiaomi MiMo",
      kind: "anthropic",
      enabled: true,
      source: "custom",
      options: {
        baseURL: "https://api.xiaomimimo.com/anthropic",
        apiKey: "",
      },
      models: {
        "mimo-v2.6-pro": { name: "MiMo V2.6 Pro" },
        "mimo-v2.6-flash": { name: "MiMo V2.6 Flash" },
      },
    },
    category: "cn_official",
    icon: "xiaomimimo",
    iconColor: "#000000",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },

  // ===== Sponsors: not in ZCode's catalog, written as a custom API endpoint =====
  {
    // https://modelgo.ai/docs/agents/zcode (Chat Completions, base URL ends in /v1).
    // Limits are explicit: without them ZCode asks for 128000 output tokens.
    name: "ModelGo",
    websiteUrl: "https://modelgo.ai",
    apiKeyUrl:
      "https://modelgo.ai/?utm_source=cc-switch&utm_medium=sponsorship&utm_content=app&campaign_id=cc-switch&ad_group_id=app",
    settingsConfig: {
      name: "ModelGo",
      kind: "openai-compatible",
      enabled: true,
      source: "custom",
      options: {
        baseURL: "https://api.modelgo.ai/v1",
        apiKey: "",
      },
      models: {
        "gpt-6.2-sol": {
          name: "GPT-6.2 Sol",
          limit: { context: 272000, output: 128000 },
        },
        "gpt-6-astra": {
          name: "GPT-6 Astra",
          limit: { context: 272000, output: 128000 },
        },
        "deepseek-flash": {
          name: "DeepSeek V4.1 Flash",
          limit: { context: 1000000, output: 384000 },
        },
      },
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "modelgo",
    icon: "modelgo",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    // https://deeprouter.top (Chat Completions, base URL ends in /v1). Every GPT
    // group serves both models (deeprouter.top/api/pricing, 2026-12-25).
    name: "DeepRouter",
    websiteUrl: "https://deeprouter.top",
    apiKeyUrl: "https://deeprouter.top/?from=ccswitch",
    settingsConfig: {
      name: "DeepRouter",
      kind: "openai-compatible",
      enabled: true,
      source: "custom",
      options: {
        baseURL: "https://deeprouter.top/v1",
        apiKey: "",
      },
      models: {
        "gpt-6.3-astra": {
          name: "GPT-6.3 Astra",
          limit: { context: 272000, output: 128000 },
        },
        "gpt-6.2-sol": {
          name: "GPT-6.2 Sol",
          limit: { context: 272000, output: 128000 },
        },
      },
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "deeprouter",
    icon: "deeprouter",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    // OpenModel has no Chat Completions route, so this one uses Responses
    // (checked with an invalid key, 2026-12-25).
    name: "OpenModel",
    websiteUrl: "https://www.openmodel.ai",
    apiKeyUrl: "https://www.openmodel.ai?ref=cc-switch",
    settingsConfig: {
      name: "OpenModel",
      kind: "openai",
      enabled: true,
      source: "custom",
      options: {
        baseURL: "https://api.openmodel.ai/v1",
        apiKey: "",
      },
      models: {
        "gpt-6.2-sol": {
          name: "GPT-6.2 Sol",
          limit: { context: 272000, output: 128000 },
        },
      },
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "openmodel",
    icon: "openmodel",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    // https://openkodo.ai/docs/api (Chat Completions, base URL ends in /v1).
    // Only models every plan includes; limits from api.openkodo.ai/api/public/models.
    name: "OpenKodo",
    websiteUrl: "https://openkodo.ai",
    apiKeyUrl: "https://openkodo.ai/dashboard/keys",
    settingsConfig: {
      name: "OpenKodo",
      kind: "openai-compatible",
      enabled: true,
      source: "custom",
      options: {
        baseURL: "https://api.openkodo.ai/v1",
        apiKey: "",
      },
      models: {
        "deepseek-v4.1-flash-1214": {
          name: "DeepSeek V4.1 Flash",
          limit: { context: 1000000, output: 65536 },
        },
        "glm-5.3": {
          name: "GLM-5.3",
          limit: { context: 1000000, output: 131072 },
        },
        "glm-5.3-flash": {
          name: "GLM-5.3 Flash",
          limit: { context: 1000000, output: 131072 },
        },
      },
    },
    category: "third_party",
    icon: "openkodo",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "ok_live_...",
        editorValue: "",
      },
    },
  },
  {
    // https://router.open-design.ai/models/ (Chat Completions, base URL ends in /v1).
    // Only models the entry Go plan includes; limits from each model page.
    name: "OpenDesign",
    websiteUrl: "https://open-design.ai",
    apiKeyUrl: "https://open-design.ai/cloud/api-keys",
    settingsConfig: {
      name: "OpenDesign",
      kind: "openai-compatible",
      enabled: true,
      source: "custom",
      options: {
        baseURL: "https://amr-link.open-design.ai/v1",
        apiKey: "",
      },
      models: {
        "deepseek-v4.1-flash": {
          name: "DeepSeek V4.1 Flash",
          limit: { context: 1000000, output: 393216 },
        },
        "glm-5.3-flash": {
          name: "GLM-5.3 Flash",
          limit: { context: 1000000, output: 131072 },
        },
        "minimax-m4": {
          name: "MiniMax M4",
          limit: { context: 1000000, output: 32000 },
        },
      },
    },
    category: "third_party",
    icon: "opendesign",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
];

// Written as a custom API endpoint, like the hand-written sponsors above. Limits are
// explicit for the same reason: without them ZCode asks for 128000 output tokens.
const chatSponsorPresets: ZCodeProviderPreset[] = chatCompletionsPresets
  .filter(
    ({ name, isPartner }) =>
      isPartner && !handWrittenPresets.some((preset) => preset.name === name),
  )
  .map(
    ({ settingsConfig: source, providerKey: _providerKey, ...identity }) => ({
      ...identity,
      settingsConfig: {
        name: identity.name,
        kind: "openai-compatible",
        enabled: true,
        source: "custom",
        options: { baseURL: source.baseUrl, apiKey: "" },
        models: Object.fromEntries(
          source.models.map((model) => [
            model.id,
            {
              name: model.name,
              limit: { context: model.contextWindow, output: model.maxTokens },
            },
          ]),
        ),
      },
      templateValues: {
        apiKey: { label: "API Key", placeholder: "", editorValue: "" },
      },
    }),
  );

const customTemplate: ZCodeProviderPreset = {
  name: "Custom OpenAI-Compatible",
  websiteUrl: "",
  settingsConfig: {
    name: "Custom OpenAI-Compatible",
    kind: "openai-compatible",
    enabled: true,
    source: "custom",
    options: {
      baseURL: "",
      apiKey: "",
    },
    models: {},
  },
  category: "custom",
  icon: "zcode",
  iconColor: "#7C3AED",
  isCustomTemplate: true,
  templateValues: {
    baseURL: {
      label: "Base URL",
      placeholder: "https://api.example.com/v1",
      defaultValue: "",
      editorValue: "",
    },
    apiKey: {
      label: "API Key",
      placeholder: "",
      editorValue: "",
    },
  },
};

export const zcodeProviderPresets: ZCodeProviderPreset[] = [
  ...handWrittenPresets,
  ...chatSponsorPresets,
  customTemplate,
];
