import type { ProviderCategory } from "@/types";
import type { PresetTheme } from "./claudeProviderPresets";
import {
  getPiModelCatalogReference,
  piModel,
  type PiCatalogModel,
} from "./piModelCatalog";
import {
  getPiThinkingProfile,
  resolvePiThinkingProfile,
  type PiThinkingLevelMap,
} from "./piThinkingProfiles";
import type { PresetFamilyFields } from "./presetFamilies";

export type PiApiFormat =
  | "openai-completions"
  | "openai-responses"
  | "anthropic-messages"
  | "google-generative-ai"
  | "bedrock-converse-stream"
  | "mistral-conversations";

export type PiPresetModel = PiCatalogModel & {
  thinkingLevelMap?: PiThinkingLevelMap;
  compat?: Record<string, unknown>;
};

export interface PiProviderPreset extends PresetFamilyFields {
  name: string;
  nameKey?: string;
  providerKey: string;
  websiteUrl: string;
  apiKeyUrl?: string;
  settingsConfig: {
    name: string;
    baseUrl: string;
    api: PiApiFormat;
    apiKey: string;
    headers?: Record<string, string>;
    compat?: Record<string, unknown>;
    models: PiPresetModel[];
  };
  category?: ProviderCategory;
  isPartner?: boolean;
  primePartner?: boolean;
  partnerPromotionKey?: string;
  theme?: PresetTheme;
  icon?: string;
  iconColor?: string;
}

const OPENAI_COMPLETIONS_COMPAT = {
  supportsStore: false,
  supportsDeveloperRole: false,
  maxTokensField: "max_tokens",
} as const;

const DEEPSEEK_THINKING_COMPAT = {
  ...OPENAI_COMPLETIONS_COMPAT,
  requiresReasoningContentOnAssistantMessages: true,
  thinkingFormat: "deepseek",
} as const;

// 1823/132248: thinking.type defaults to "enabled"; disabling requires an explicit
// {"type":"disabled"}. The same doc says reasoning_content need not be echoed back
// on multi-turn, so we don't reuse DEEPSEEK_THINKING_COMPAT wholesale.
const TENCENT_DEEPSEEK_THINKING_COMPAT = {
  ...OPENAI_COMPLETIONS_COMPAT,
  thinkingFormat: "deepseek",
} as const;

const XIAOMI_THINKING_COMPAT = {
  requiresReasoningContentOnAssistantMessages: true,
  thinkingFormat: "deepseek",
} as const;

// DashScope's /compatible-mode/v1 returns reasoning in Qwen's own envelope and
// rejects the `developer` role, so neither OpenAI nor DeepSeek thinking applies.
const QWEN_THINKING_COMPAT = {
  thinkingFormat: "qwen",
  supportsDeveloperRole: false,
} as const;

const KIMI_K3_COMPAT = {
  supportsStore: false,
  supportsDeveloperRole: false,
  supportsReasoningEffort: true,
  maxTokensField: "max_tokens",
  supportsStrictMode: false,
  thinkingFormat: "openai",
  requiresReasoningContentOnAssistantMessages: true,
  deferredToolsMode: "kimi",
} as const;

// Model lists that several presets share, each named after the first preset
// that uses it. Every call builds fresh objects, so presets never share state.
const kimiModels = (): PiPresetModel[] => [
  // 2026-11-03 盘点：K2 系列 2026-10-31 起对新用户停售、2026-12 月底
  // 退役；K3.1 Pro 为现役旗舰（1M 上下文），置顶为默认
  // 官方文档：K3.1 Pro 同 K3 用顶层 reasoning_effort（low/high/max），
  // HighSpeed 与之能力相同
  {
    ...piModel("moonshotai/kimi-k3.1-pro", {
      id: "kimi-k3.1-pro",
      thinkingProfile: "kimi3",
    }),
    compat: { ...KIMI_K3_COMPAT },
  },
  {
    ...piModel("moonshotai/kimi-k3.1-pro-highspeed", {
      id: "kimi-k3.1-pro-highspeed",
      thinkingProfile: "kimi3",
    }),
    compat: { ...KIMI_K3_COMPAT },
  },
  {
    ...piModel("moonshotai/kimi-k3.2-flash", {
      id: "kimi-k3.2-flash",
      thinkingProfile: "kimiK32Flash",
    }),
    compat: { ...KIMI_K3_COMPAT },
  },
  {
    ...piModel("moonshotai/kimi-k3", {
      id: "kimi-k3",
      thinkingProfile: "kimi3",
    }),
    compat: { ...KIMI_K3_COMPAT },
  },
];

const kimiForCodingModels = (): PiPresetModel[] => [
  // 首项 = 默认，kimi-for-coding 2027-01-12 下线。套餐里的 ID 没有 kimi- 前缀；
  // Plus / Andante 及以上可用，都是 1M（2026-12-29 核对）。
  // 关思考会报 400；强度只有 low / high / max。Anthropic 接口不理会 budget_tokens（一律
  // 接近 max），只认 output_config.effort，所以要 forceAdaptiveThinking（同日真 Key 实测）
  {
    ...piModel("moonshotai/kimi-k3.2-flash", {
      id: "k3.2-flash",
      thinkingProfile: "kimi3",
    }),
    compat: { forceAdaptiveThinking: true },
  },
  piModel("moonshotai/kimi-k2.7-code", {
    id: "kimi-for-coding",
    name: "Kimi For Coding",
    // K2.8 Preview，官方文档各档会员都是 1M（2026-12-25 核对）；思考档位的传法官方
    // 没写 Anthropic 接口，其余参数仍沿用 K2.7 Code
    contextWindow: 1048576,
    maxTokens: 32768,
  }),
];

const packyCodeModels = (): PiPresetModel[] => [
  piModel("anthropic/claude-opus-5.5", {
    id: "claude-opus-5-5",
  }),
  piModel("anthropic/claude-sonnet-5.5", {
    id: "claude-sonnet-5-5",
  }),
  piModel("anthropic/claude-fable-5.1", { id: "claude-fable-5-1" }),
];

const apiNebulaModels = (): PiPresetModel[] => [
  piModel("openai/gpt-6.2-sol", {
    id: "gpt-6.2-sol",
  }),
  piModel("openai/gpt-6-astra", { id: "gpt-6-astra" }),
];

const aiCodeMirrorModels = (): PiPresetModel[] => [
  piModel("anthropic/claude-opus-5.5", {
    id: "claude-opus-5-5",
  }),
  piModel("anthropic/claude-sonnet-5.5", {
    id: "claude-sonnet-5-5",
  }),
];

const stringAiModels = (): PiPresetModel[] => [
  piModel("openai/gpt-6.2-sol", {
    id: "gpt-6.2-sol",
  }),
  piModel("openai/gpt-6-astra", {
    id: "gpt-6-astra",
  }),
];

const fennoAiModels = (): PiPresetModel[] => [
  piModel("openai/gpt-6.2-sol", {
    id: "gpt-6.2-sol",
  }),
];

const runApiModels = (): PiPresetModel[] => [
  piModel("anthropic/claude-opus-5.5", {
    id: "claude-opus-5-5",
  }),
  piModel("anthropic/claude-sonnet-5.5", {
    id: "claude-sonnet-5-5",
  }),
  piModel("anthropic/claude-haiku-5.5", {
    id: "claude-haiku-5-5",
  }),
  piModel("anthropic/claude-fable-5.1", { id: "claude-fable-5-1" }),
];

const openModelModels = (): PiPresetModel[] => [
  piModel("anthropic/claude-opus-5.5", { id: "claude-opus-5-5" }),
  piModel("anthropic/claude-sonnet-5.5", { id: "claude-sonnet-5-5" }),
  piModel("anthropic/claude-haiku-5.5", {
    id: "claude-haiku-5-5",
  }),
  piModel("anthropic/claude-fable-5.1", { id: "claude-fable-5-1" }),
];

const grooRouteProModels = (): PiPresetModel[] => [
  piModel("anthropic/claude-opus-5.5", { id: "claude-opus-5-5" }),
  piModel("anthropic/claude-sonnet-5.5", { id: "claude-sonnet-5-5" }),
];

const claudeDashIdModels = (): PiPresetModel[] => [
  piModel("anthropic/claude-opus-5.5", { id: "claude-opus-5-5" }),
  piModel("anthropic/claude-sonnet-5.5", { id: "claude-sonnet-5-5" }),
  piModel("anthropic/claude-fable-5.1", { id: "claude-fable-5-1" }),
];

const shengsuanyunModels = (): PiPresetModel[] => [
  piModel("anthropic/claude-opus-5.5", {
    id: "anthropic/claude-opus-5.5",
  }),
  piModel("anthropic/claude-sonnet-5.5", {
    id: "anthropic/claude-sonnet-5.5",
  }),
  piModel("anthropic/claude-fable-5.1", {
    id: "anthropic/claude-fable-5.1",
  }),
];

const volcengineAgentPlanModels = (): PiPresetModel[] => [
  piModel("volcengine/ark-code-latest", {
    id: "ark-code-latest",
  }),
];

const laysoModels = (): PiPresetModel[] => [
  piModel("openai/gpt-6.2-sol", { id: "gpt-6.2-sol" }),
  piModel("openai/gpt-6.3-astra", { id: "gpt-6.3-astra" }),
  piModel("deepseek/deepseek-flash", {
    id: "deepseek-v4.1-flash",
    thinkingProfile: "deepseekV4",
  }),
];

const modelflareModels = (): PiPresetModel[] => [
  piModel("openai/gpt-6.2-sol", { id: "gpt-6.2-sol" }),
  piModel("openai/gpt-6-astra", { id: "gpt-6-astra" }),
  piModel("openai/gpt-6-luna", { id: "gpt-6-luna" }),
];

const zhipuGlmModels = (): PiPresetModel[] => [
  piModel("zai/glm-5.4", { id: "glm-5.4" }),
  piModel("zai/glm-5.3", {
    id: "glm-5.3",
  }),
  piModel("zai/glm-5.3-flash", { id: "glm-5.3-flash" }),
];

const qwen4MaxModel = (): PiPresetModel => ({
  ...piModel("qwen/qwen4-max", { id: "qwen4-max" }),
  compat: { ...QWEN_THINKING_COMPAT },
});

const qwenCloudModels = (): PiPresetModel[] => [
  {
    ...piModel("qwen/qwen3.8-max", { id: "qwen3.8-max" }),
    compat: { ...QWEN_THINKING_COMPAT },
  },
  {
    ...piModel("qwen/qwen3.8-flash", { id: "qwen3.8-flash" }),
    compat: { ...QWEN_THINKING_COMPAT },
  },
  {
    ...piModel("qwen/qwen3.7-max", { id: "qwen3.7-max" }),
    compat: { ...QWEN_THINKING_COMPAT },
  },
];

const stepFunModels = (): PiPresetModel[] => [
  piModel("stepfun/step-5", { id: "step-5" }),
  piModel("stepfun/step-3.5-flash", {
    id: "step-3.5-flash-2603",
    name: "Step 3.5 Flash 2603",
  }),
  piModel("stepfun/step-3.5-flash", {
    id: "step-3.5-flash",
  }),
  piModel("stepfun/step-3.7-flash", { id: "step-3.7-flash" }),
];

const streamLakeModels = (): PiPresetModel[] => [
  piModel("streamlake/kat-coder-pro-v2.5", {
    id: "kat-coder-pro-v2.5",
  }),
];

const miniMaxPaygModels = (): PiPresetModel[] => [
  piModel("minimax/minimax-m4", {
    id: "MiniMax-M4",
    thinkingProfile: "minimaxM31",
  }),
  piModel("minimax/minimax-m3.1-flash", {
    id: "MiniMax-M3.1-Flash",
    maxTokens: 131072,
    thinkingProfile: "minimaxM31",
  }),
];

const miniMaxPlanModels = (): PiPresetModel[] => [
  ...miniMaxPaygModels(),
  piModel("minimax/deepseek-flash", {
    id: "DeepSeek-Flash",
    maxTokens: 393216,
  }),
];

// Named after the lineup, not a provider: presets that sell the same models
// share the list. A provider that diverges gets its own list instead of
// editing these.
const claude55Models = (): PiPresetModel[] => [
  piModel("anthropic/claude-opus-5.5", { id: "claude-opus-5-5" }),
  piModel("anthropic/claude-sonnet-5.5", { id: "claude-sonnet-5-5" }),
  piModel("anthropic/claude-haiku-5.5", { id: "claude-haiku-5-5" }),
];

const gpt6Models = (): PiPresetModel[] => [
  piModel("openai/gpt-6.2-sol", { id: "gpt-6.2-sol" }),
  piModel("openai/gpt-6-sol", { id: "gpt-6-sol" }),
  piModel("openai/gpt-6-astra", { id: "gpt-6-astra" }),
];

/**
 * Pi-native provider catalog.
 *
 * This list is independently maintained because provider protocol, endpoint
 * roots and model capabilities are application-specific. It was initially
 * aligned with the OpenCode catalog, but Pi does not import or derive from
 * another application's presets at runtime.
 */
const piProviderPresetDefinitions: PiProviderPreset[] = [
  {
    name: "TokenPlus",
    websiteUrl: "https://www.tokenplus.cn/",
    apiKeyUrl: "https://www.tokenplus.cn/workspace",
    category: "aggregator",
    partnerPromotionKey: "tokenplus",
    icon: "tokenplus",
    providerKey: "cc-switch-tokenplus",
    settingsConfig: {
      name: "TokenPlus",
      baseUrl: "https://api.tokenplus.cn/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("deepseek/deepseek-v4.1-flash-1017", {
          id: "deepseek/deepseek-v4.1-flash-1017",
          name: "DeepSeek V4.1 Flash 1017",
        }),
        piModel("zai/glm-5.3-flash", {
          id: "z-ai/glm-5.3-flash",
          name: "GLM 5.3 Flash",
        }),
        piModel("moonshotai/kimi-k3.1-pro", {
          id: "moonshot-ai/kimi-k3.1-pro",
          name: "Kimi K3.1 Pro",
        }),
        piModel("minimax/minimax-m3.1-flash", {
          id: "minimax/m3.1-flash",
          name: "MiniMax M3.1 Flash",
        }),
      ],
    },
  },
  {
    name: "Kimi",
    family: "kimi",
    planKey: "payg",
    regionKey: "cn",
    providerKey: "cc-switch-kimi",
    websiteUrl:
      "https://platform.kimi.com?track_id=track-7cf2b91dcde043eda6ef9a95951a042c&aff=cc-switch",
    apiKeyUrl: "https://platform.kimi.com/console/api-keys?aff=cc-switch",
    settingsConfig: {
      name: "Kimi",
      baseUrl: "https://api.moonshot.cn/v1",
      api: "openai-completions",
      apiKey: "",
      models: kimiModels(),
    },
    category: "cn_official",
    primePartner: true,
    partnerPromotionKey: "kimi",
    icon: "kimi",
  },
  // API 开放平台海外/Global 变体：platform.kimi.ai + api.moonshot.ai 端点
  {
    name: "Kimi Global",
    family: "kimi",
    planKey: "payg",
    regionKey: "intl",
    providerKey: "cc-switch-kimi-global",
    websiteUrl:
      "https://platform.kimi.ai?track_id=track-674ed6e2af924a5682a87421f7cf753a&aff=cc-switch",
    apiKeyUrl: "https://platform.kimi.ai/console/api-keys?aff=cc-switch",
    settingsConfig: {
      name: "Kimi",
      baseUrl: "https://api.moonshot.ai/v1",
      api: "openai-completions",
      apiKey: "",
      models: kimiModels(),
    },
    category: "cn_official",
    partnerPromotionKey: "kimi",
    icon: "kimi",
  },
  {
    name: "Kimi For Coding",
    family: "kimi",
    planKey: "coding",
    regionKey: "cn",
    providerKey: "cc-switch-kimi-for-coding",
    websiteUrl: "https://www.kimi.com/code/?aff=cc-switch",
    apiKeyUrl: "https://platform.kimi.com/console/api-keys?aff=cc-switch",
    settingsConfig: {
      name: "Kimi For Coding",
      baseUrl: "https://api.kimi.com/coding",
      api: "anthropic-messages",
      apiKey: "",
      models: kimiForCodingModels(),
    },
    category: "cn_official",
    primePartner: true,
    icon: "kimi",
  },
  // 海外/Global 变体：kimi.ai/code + api.kimi.ai 端点，其余与国内版一致
  {
    name: "Kimi For Coding Global",
    family: "kimi",
    planKey: "coding",
    regionKey: "intl",
    providerKey: "cc-switch-kimi-for-coding-global",
    websiteUrl: "https://www.kimi.ai/code?aff=cc-switch",
    apiKeyUrl: "https://www.kimi.ai/code?aff=cc-switch",
    settingsConfig: {
      name: "Kimi For Coding",
      baseUrl: "https://api.kimi.ai/coding",
      api: "anthropic-messages",
      apiKey: "",
      models: kimiForCodingModels(),
    },
    category: "cn_official",
    icon: "kimi",
  },
  {
    name: "PackyCode",
    providerKey: "cc-switch-packy-code",
    websiteUrl: "https://www.packyapi.net",
    apiKeyUrl: "https://www.packyapi.net/register?aff=cc-switch",
    settingsConfig: {
      name: "PackyCode",
      baseUrl: "https://www.packyapi.net",
      api: "anthropic-messages",
      apiKey: "",
      models: packyCodeModels(),
    },
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "packycode",
    icon: "packycode",
  },
  {
    name: "APINebula",
    providerKey: "cc-switch-apinebula",
    websiteUrl: "https://apinebula.cc",
    apiKeyUrl: "https://apinebula.cc/VjM74M",
    settingsConfig: {
      name: "APINebula",
      baseUrl: "https://apinebula.cc/v1",
      api: "openai-completions",
      apiKey: "",
      models: apiNebulaModels(),
    },
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "apinebula",
    icon: "apinebula",
  },
  {
    name: "AICodeMirror",
    providerKey: "cc-switch-aicode-mirror",
    websiteUrl: "https://www.aicodemirror.net",
    apiKeyUrl: "https://www.aicodemirror.net/register?invitecode=9915W3",
    settingsConfig: {
      name: "AICodeMirror",
      baseUrl: "https://api.aicodemirror.net",
      api: "anthropic-messages",
      apiKey: "",
      models: aiCodeMirrorModels(),
    },
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "aicodemirror",
    icon: "aicodemirror",
    iconColor: "#000000",
  },
  {
    name: "hao.ai",
    providerKey: "cc-switch-hao-ai",
    websiteUrl: "https://hao.ai",
    apiKeyUrl: "https://hao.ai/invite/DTBZS3OR",
    settingsConfig: {
      name: "hao.ai",
      baseUrl: "https://api.hao.ai/anthropic",
      api: "anthropic-messages",
      apiKey: "",
      models: [
        piModel("anthropic/claude-opus-5.5", {
          id: "anthropic/claude-opus-5-5",
        }),
        piModel("anthropic/claude-sonnet-5.5", {
          id: "anthropic/claude-sonnet-5-5",
        }),
      ],
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "haoai",
    icon: "haoai",
  },
  {
    name: "StringAI",
    providerKey: "cc-switch-string-ai",
    websiteUrl: "https://www.string.ink",
    apiKeyUrl: "https://www.string.ink/register?ref=661AE533A60AF110",
    settingsConfig: {
      name: "StringAI",
      baseUrl: "https://www.string.ink/v1",
      api: "openai-completions",
      apiKey: "",
      models: stringAiModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "stringai",
    icon: "stringai",
  },
  {
    name: "FennoAI",
    providerKey: "cc-switch-fenno-ai",
    websiteUrl: "https://api.fenno.ai",
    apiKeyUrl:
      "https://api.fenno.ai/register?redirect=/purchase?tab=subscription%26group=16&aff=P9MR3D3PLCNL",
    settingsConfig: {
      name: "FennoAI",
      baseUrl: "https://api.fenno.ai/v1",
      api: "openai-completions",
      apiKey: "",
      models: fennoAiModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "fenno",
    icon: "fenno",
  },
  {
    name: "RunAPI",
    providerKey: "cc-switch-run-api",
    websiteUrl: "https://runapi.site",
    apiKeyUrl: "https://runapi.site/register?aff=iOKB",
    settingsConfig: {
      name: "RunAPI",
      baseUrl: "https://runapi.site",
      api: "anthropic-messages",
      apiKey: "",
      models: runApiModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "runapi",
    icon: "runapi",
  },
  {
    name: "LAYSO AI",
    providerKey: "cc-switch-layso-ai",
    websiteUrl: "https://layso.ai",
    apiKeyUrl: "https://www.layso.ai/?aff=ccswitch",
    // Chat Completions 入口 /v1；GPT 各分组都有这两个 GPT 型号，DeepSeek 要 Key 选了它的分组或自动路由
    // （layso.ai/api/pricing，2026-12-26），未用真 Key 验证。窗口按中转口径封顶 272K
    settingsConfig: {
      name: "LAYSO AI",
      baseUrl: "https://api.layso.ai/v1",
      api: "openai-completions",
      apiKey: "",
      models: laysoModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "layso",
    icon: "layso",
  },
  {
    name: "ModelGo",
    providerKey: "cc-switch-modelgo",
    websiteUrl: "https://modelgo.ai",
    apiKeyUrl:
      "https://modelgo.ai/?utm_source=cc-switch&utm_medium=sponsorship&utm_content=app&campaign_id=cc-switch&ad_group_id=app",
    // 文档 modelgo.ai/docs/agents：OpenAI 兼容入口 /v1，走 Chat Completions；型号见
    // modelgo.ai/models（2026-12-16），未用真 Key 验证。窗口按中转口径封顶 272K
    settingsConfig: {
      name: "ModelGo",
      baseUrl: "https://api.modelgo.ai/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("openai/gpt-6.2-sol", { id: "gpt-6.2-sol" }),
        piModel("openai/gpt-6-astra", { id: "gpt-6-astra" }),
        piModel("deepseek/deepseek-flash", {
          id: "deepseek-flash",
          thinkingProfile: "deepseekV4",
        }),
      ],
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "modelgo",
    icon: "modelgo",
  },
  {
    name: "WahoAI",
    providerKey: "cc-switch-wahoai",
    websiteUrl: "https://www.wahoai.com",
    apiKeyUrl: "https://www.wahoai.com/s/5",
    // 官网「使用密钥」：OpenAI 兼容入口 /v1。模型市场（wahoai.com/market，2026-12-28）未登录时每个品牌
    // 只显示 5 条：看得到 gpt-6.2-sol 和 deepseek-v4.1-flash；gpt-6.3-astra 只在市场页的新模型标记里。
    // 未用真 Key 验证。窗口按中转口径封顶 272K
    settingsConfig: {
      name: "WahoAI",
      baseUrl: "https://www.wahoai.com/v1",
      api: "openai-completions",
      apiKey: "",
      models: laysoModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "wahoai",
    icon: "wahoai",
  },
  {
    name: "OpenModel",
    providerKey: "cc-switch-open-model",
    websiteUrl: "https://www.openmodel.ai",
    apiKeyUrl: "https://www.openmodel.ai?ref=cc-switch",
    settingsConfig: {
      name: "OpenModel",
      baseUrl: "https://api.openmodel.ai",
      api: "anthropic-messages",
      apiKey: "",
      models: openModelModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "openmodel",
    icon: "openmodel",
  },
  {
    name: "GrooRoute Pro",
    providerKey: "cc-switch-grooroute-pro",
    websiteUrl: "https://grooroute.pro",
    apiKeyUrl: "https://grooroute.pro/sign-up?aff=qqm9",
    settingsConfig: {
      name: "GrooRoute Pro",
      baseUrl: "https://grooroute.pro",
      api: "anthropic-messages",
      apiKey: "",
      models: grooRouteProModels(),
    },
    category: "aggregator",
    icon: "grooroute",
  },
  {
    name: "BuyToken",
    providerKey: "cc-switch-buytoken",
    websiteUrl: "https://buytoken.work",
    apiKeyUrl: "https://buytoken.work/sign-up?aff=cc-switch",
    settingsConfig: {
      name: "BuyToken",
      baseUrl: "https://api.buytoken.work",
      api: "anthropic-messages",
      apiKey: "",
      models: grooRouteProModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "buytoken",
    icon: "buytoken",
  },
  {
    name: "TokenFactory",
    nameKey: "providerForm.presets.tokenfactory",
    providerKey: "cc-switch-tokenfactory",
    websiteUrl: "https://tokenfactory.cn",
    apiKeyUrl: "https://console.tokenfactory.cn/login",
    settingsConfig: {
      name: "TokenFactory",
      // 官方 Pi 文档（docs.tokenfactory.cn/tools/pi，2026-10-15 核对）；
      // 平台入口最大输出 128K，低于目录里的 131072，须覆盖
      baseUrl: "https://api.tokenfactory.cn/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("zai/glm-5.3", { id: "glm-5.3", maxTokens: 128_000 }),
        piModel("moonshotai/kimi-k3", { id: "kimi-k3" }),
        // V4.1 Flash 1017 为较新的带日期构建，窗口与最大输出取站点目录
        piModel("deepseek/deepseek-flash", {
          id: "deepseek-v4.1-flash-1017",
          name: "DeepSeek V4.1 Flash 1017",
          contextWindow: 1_000_000,
          maxTokens: 384_000,
        }),
        // V4.1 Flash 平台标注可看图，目录里的 V4 Flash 只收文本
        piModel("deepseek/deepseek-v4-flash", {
          id: "deepseek-v4.1-flash",
          name: "DeepSeek V4.1 Flash",
          input: ["text", "image"],
          contextWindow: 1_048_576,
        }),
        piModel("zai/glm-5.3-flash", {
          id: "glm-5.3-flash",
          maxTokens: 128_000,
        }),
        piModel("qwen/qwen3.8-flash", {
          id: "qwen3.8-flash",
          maxTokens: 128_000,
        }),
      ],
    },
    category: "aggregator",
    icon: "tokenfactory",
  },
  // FluxA AgentMarket 以合作价转售的百度智能云 TokenPlan：产品页写明
  // "purchase it through AgentMarket, then use Baidu AI Cloud's endpoint and
  // API key directly"，端点取其所链的百度国际站 Token Plan Enterprise 文档
  // （2026-09-16 版）team 专属基址 —— 与国内个人版 qianfan.baidubce.com/
  // .../personal 是两套部署，勿合并。阵容与 claude/codex/opencode/openclaw/
  // hermes 五 app 的 FluxA 预设同源：七款取 FluxA 产品页模型表（排除标
  // Coming soon 的 deepseek-v4-pro-0813 / glm-5.3），kimi-k2.6 是定稿赞助
  // 文案点名补的。deepseek-v4-flash-0731 无独立目录键，按 v4-flash 同款
  // 能力取用、id 写真实 wire 名。思考档位（thinkingProfile）不填：国内版
  // 有、国际 team 部署未实测，与 Codex 侧不声明 codexChatReasoning 同理
  {
    name: "FluxA Token Plan",
    providerKey: "cc-switch-fluxa-token-plan",
    websiteUrl: "https://agentmarket.fluxapay.xyz/",
    apiKeyUrl: "https://agentmarket.fluxapay.xyz/marketplace/tokenplans",
    settingsConfig: {
      name: "FluxA Token Plan",
      baseUrl: "https://api.baiduqianfan.ai/v2/tokenplan/team",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("deepseek/deepseek-v4-flash", {
          id: "deepseek-v4-flash-0731",
          name: "DeepSeek V4 Flash 0731",
        }),
        piModel("deepseek/deepseek-flash", { id: "deepseek-v4.1-flash" }),
        piModel("deepseek/deepseek-v3.2", { id: "deepseek-v3.2" }),
        piModel("zai/glm-5.3", { id: "glm-5.3" }),
        piModel("zai/glm-5.1", { id: "glm-5.1" }),
        piModel("zai/glm-5", { id: "glm-5" }),
        piModel("moonshotai/kimi-k3", { id: "kimi-k3" }),
      ],
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "fluxa",
    icon: "fluxa",
  },
  {
    name: "SudoCode.chat",
    family: "sudocode",
    providerKey: "cc-switch-sudo-code-chat",
    websiteUrl: "https://sudocode.chat",
    apiKeyUrl: "https://links.sudocode.chat/cc-switch-app",
    settingsConfig: {
      name: "SudoCode.chat",
      baseUrl: "https://api.sudocode.chat/v1",
      api: "openai-responses",
      apiKey: "",
      models: [
        piModel("openai/gpt-6.2-sol", {
          id: "gpt-6.2-sol",
        }),
        piModel("openai/gpt-6-sol", { id: "gpt-6-sol" }),
        piModel("openai/gpt-6-astra", { id: "gpt-6-astra" }),
        piModel("openai/gpt-6-luna", { id: "gpt-6-luna" }),
      ],
    },
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "sudocode",
    icon: "sudocode",
  },
  {
    name: "SudoCode.us",
    family: "sudocode",
    providerKey: "cc-switch-sudo-code-us",
    websiteUrl: "https://sudocode.us",
    apiKeyUrl: "https://sudocode.us",
    settingsConfig: {
      name: "SudoCode.us",
      baseUrl: "https://sudocode.us/v1",
      api: "openai-responses",
      apiKey: "",
      models: [
        piModel("openai/gpt-6.2-sol", {
          id: "gpt-6.2-sol",
        }),
        piModel("openai/gpt-6-sol", { id: "gpt-6-sol" }),
        piModel("openai/gpt-6-astra", { id: "gpt-6-astra" }),
      ],
    },
    category: "third_party",
    isPartner: true,
    icon: "sudocode-us",
  },
  {
    name: "AIGoCode",
    providerKey: "cc-switch-aigo-code",
    websiteUrl: "https://aigocode.net",
    apiKeyUrl: "https://aigocode.net/invite/CC-SWITCH",
    settingsConfig: {
      name: "AIGoCode",
      baseUrl: "https://api.aigocode.dev",
      api: "anthropic-messages",
      apiKey: "",
      models: packyCodeModels(),
    },
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "aigocode",
    icon: "aigocode",
    iconColor: "#5B7FFF",
  },
  {
    name: "Qiniu",
    nameKey: "providerForm.presets.qiniu",
    providerKey: "cc-switch-qiniu",
    websiteUrl: "https://s.qiniu.com/nMvAvy",
    apiKeyUrl: "https://s.qiniu.com/nMvAvy",
    settingsConfig: {
      name: "Qiniu",
      baseUrl: "https://api.qnaigc.com/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("openai/gpt-6.2-sol", { id: "gpt-6.2-sol" }),
        piModel("moonshotai/kimi-k3", {
          id: "moonshotai/kimi-k3",
        }),
        piModel("zai/glm-5.3", { id: "z-ai/glm-5.3" }),
        piModel("zai/glm-5.3-flash", { id: "z-ai/glm-5.3-flash" }),
      ],
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "qiniu",
    icon: "qiniu",
  },
  {
    name: "AICoding",
    providerKey: "cc-switch-aicoding",
    websiteUrl: "https://aicoding.inc",
    apiKeyUrl: "https://aicoding.inc/i/CCSWITCH",
    settingsConfig: {
      name: "AICoding",
      baseUrl: "https://api.aicoding.inc",
      api: "anthropic-messages",
      apiKey: "",
      models: aiCodeMirrorModels(),
    },
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "aicoding",
    icon: "aicoding",
    iconColor: "#000000",
  },
  {
    name: "SubRouter",
    providerKey: "cc-switch-sub-router",
    websiteUrl: "https://subrouter.ai",
    apiKeyUrl: "https://subrouter.ai/register?aff=l3ri",
    settingsConfig: {
      name: "SubRouter",
      baseUrl: "https://subrouter.ai/v1",
      api: "openai-completions",
      apiKey: "",
      models: apiNebulaModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "subrouter",
    icon: "subrouter",
  },
  {
    name: "Shengsuanyun",
    nameKey: "providerForm.presets.shengsuanyun",
    providerKey: "cc-switch-shengsuanyun",
    websiteUrl: "https://www.shengsuanyun.com/?from=CH_4HHXMRYF",
    apiKeyUrl: "https://www.shengsuanyun.com/?from=CH_4HHXMRYF",
    settingsConfig: {
      name: "Shengsuanyun",
      baseUrl: "https://router.shengsuanyun.com/api",
      api: "anthropic-messages",
      apiKey: "",
      models: shengsuanyunModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "shengsuanyun",
    icon: "shengsuanyun",
  },
  {
    name: "88API",
    providerKey: "cc-switch-88api",
    websiteUrl: "https://88api.net",
    apiKeyUrl: "https://88api.net/sign-up?aff=HSGY",
    settingsConfig: {
      name: "88API",
      baseUrl: "https://api.88api.net",
      api: "anthropic-messages",
      apiKey: "",
      models: openModelModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "88api",
    icon: "88api",
  },
  {
    name: "APIKEY.FUN",
    providerKey: "cc-switch-apikey-fun",
    websiteUrl: "https://apikey.fan",
    apiKeyUrl: "https://apikey.fan/register?aff=CCSwitch",
    settingsConfig: {
      name: "APIKEY.FUN",
      baseUrl: "https://ai.api.tm",
      api: "anthropic-messages",
      apiKey: "",
      models: runApiModels(),
    },
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "apikeyfun",
    icon: "apikeyfun",
  },
  {
    name: "9527CODE",
    providerKey: "cc-switch-9527-code",
    websiteUrl: "https://9527code.fun/register?channel=ccs",
    apiKeyUrl: "https://9527code.fun/register?channel=ccs",
    settingsConfig: {
      name: "9527CODE",
      baseUrl: "https://9527code.fun",
      api: "anthropic-messages",
      apiKey: "",
      models: runApiModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "9527code",
    icon: "9527code",
  },
  {
    name: "Code0",
    providerKey: "cc-switch-code0",
    websiteUrl: "https://code0.ai",
    apiKeyUrl: "https://code0.ai/agent/register/B2XHxGjGmRvqgznY",
    settingsConfig: {
      name: "Code0",
      baseUrl: "https://code0.ai/v1",
      api: "openai-completions",
      apiKey: "",
      models: apiNebulaModels(),
    },
    category: "aggregator",
    icon: "code0",
  },
  {
    name: "TeamoRouter",
    providerKey: "cc-switch-teamo-router",
    websiteUrl: "https://teamorouter.com",
    apiKeyUrl:
      "https://teamorouter.com/?utm_source=cc_switch&utm_medium=referral&utm_campaign=ai_directory",
    settingsConfig: {
      name: "TeamoRouter",
      baseUrl: "https://api.teamorouter.com/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("openai/gpt-6.2-sol", { id: "gpt-6.2-sol" }),
        piModel("openai/gpt-6-astra", { id: "gpt-6-astra" }),
        piModel("openai/gpt-5.6-sol", {
          id: "gpt-5.6-sol",
        }),
      ],
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "teamorouter",
    icon: "teamorouter",
  },
  {
    name: "TeamoRouter Claude",
    providerKey: "cc-switch-teamo-router-claude",
    websiteUrl: "https://teamorouter.com",
    apiKeyUrl:
      "https://teamorouter.com/?utm_source=cc_switch&utm_medium=referral&utm_campaign=ai_directory",
    settingsConfig: {
      name: "TeamoRouter Claude",
      baseUrl: "https://api.teamorouter.com",
      api: "anthropic-messages",
      apiKey: "",
      models: claudeDashIdModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "teamorouter",
    icon: "teamorouter",
  },
  {
    name: "Wylon",
    providerKey: "cc-switch-wylon",
    websiteUrl: "https://wylon.cn",
    apiKeyUrl: "https://dashboard.wylon.cn/account/api-keys",
    settingsConfig: {
      name: "Wylon",
      baseUrl: "https://api.wylon.cn/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        {
          // Wylon's served alias and limits: anomalyco/models.dev#13739.
          ...piModel("deepseek/deepseek-v4.1-flash-1017", {
            id: "deepseek-ai/DeepSeek-V4.1-Flash",
            name: "DeepSeek V4.1 Flash",
            maxTokens: 393216,
            thinkingProfile: "wylonDeepseekV41",
          }),
          compat: {
            supportsStore: false,
            supportsDeveloperRole: false,
            maxTokensField: "max_completion_tokens",
            thinkingFormat: "deepseek",
          },
        },
      ],
    },
    category: "cn_official",
    icon: "wylon",
  },
  {
    name: "PPIO",
    providerKey: "cc-switch-ppio",
    websiteUrl: "https://ppio.com",
    apiKeyUrl: "https://ppio.com/activity/ccswitch",
    settingsConfig: {
      name: "PPIO",
      baseUrl: "https://api.ppio.com/openai/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek/deepseek-v4.1-flash",
            name: "DeepSeek V4.1 Flash",
            contextWindow: 1_048_576,
            maxTokens: 393_216,
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...DEEPSEEK_THINKING_COMPAT },
        },
        piModel("moonshotai/kimi-k3.1-pro", { id: "moonshotai/kimi-k3.1-pro" }),
        piModel("zai/glm-5.3", { id: "zai-org/glm-5.3" }),
      ],
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "ppio",
    icon: "ppio",
    iconColor: "#2874FF",
  },
  {
    name: "ClaudeCN",
    providerKey: "cc-switch-claude-cn",
    websiteUrl: "https://claudecn.top",
    apiKeyUrl: "https://claudecn.ai/register?aff=HEL9",
    settingsConfig: {
      name: "ClaudeCN",
      baseUrl: "https://claudecn.top",
      api: "anthropic-messages",
      apiKey: "",
      models: runApiModels(),
    },
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "claudecn",
    icon: "claudecn",
  },
  {
    name: "火山 Agent Plan",
    family: "volcengine",
    planKey: "agentPlan",
    providerKey: "cc-switch-agentplan",
    websiteUrl:
      "https://www.volcengine.com/activity/agentplan?ac=MMAP8JTTCAQ2&rc=6J6FV5N2&utm_source=OWO&utm_medium=devrel-1&utm_campaign=hw&utm_term=ccswitch&utm_content=hw",
    apiKeyUrl:
      "https://www.volcengine.com/activity/agentplan?ac=MMAP8JTTCAQ2&rc=6J6FV5N2&utm_source=OWO&utm_medium=devrel-1&utm_campaign=hw&utm_term=ccswitch&utm_content=hw",
    settingsConfig: {
      name: "火山 Agent Plan",
      baseUrl: "https://ark.cn-beijing.volces.com/api/plan/v3",
      api: "openai-completions",
      apiKey: "",
      models: volcengineAgentPlanModels(),
    },
    category: "cn_official",
    isPartner: true,
    partnerPromotionKey: "volcengine_agentplan",
    icon: "huoshan",
    iconColor: "#3370FF",
  },
  {
    name: "火山 Coding Plan",
    family: "volcengine",
    planKey: "codingPlan",
    providerKey: "cc-switch-codingplan",
    websiteUrl:
      "https://www.volcengine.com/activity/codingplan?ac=MMAP8JTTCAQ2&rc=6J6FV5N2&utm_campaign=hw&utm_content=ccswitch&utm_medium=devrel_tool_web&utm_source=OWO&utm_term=ccswitch",
    apiKeyUrl:
      "https://www.volcengine.com/activity/codingplan?ac=MMAP8JTTCAQ2&rc=6J6FV5N2&utm_campaign=hw&utm_content=ccswitch&utm_medium=devrel_tool_web&utm_source=OWO&utm_term=ccswitch",
    settingsConfig: {
      name: "火山 Coding Plan",
      baseUrl: "https://ark.cn-beijing.volces.com/api/coding/v3",
      api: "openai-completions",
      apiKey: "",
      models: volcengineAgentPlanModels(),
    },
    category: "cn_official",
    isPartner: true,
    partnerPromotionKey: "volcengine_codingplan",
    icon: "huoshan",
    iconColor: "#3370FF",
  },
  {
    name: "BytePlus",
    providerKey: "cc-switch-byte-plus",
    websiteUrl:
      "https://www.byteplus.com/en/product/modelark?utm_campaign=hw&utm_content=ccswitch&utm_medium=devrel_tool_web&utm_source=OWO&utm_term=ccswitch",
    apiKeyUrl:
      "https://www.byteplus.com/en/product/modelark?utm_campaign=hw&utm_content=ccswitch&utm_medium=devrel_tool_web&utm_source=OWO&utm_term=ccswitch",
    settingsConfig: {
      name: "BytePlus",
      baseUrl: "https://ark.ap-southeast.bytepluses.com/api/coding/v3",
      api: "openai-completions",
      apiKey: "",
      models: volcengineAgentPlanModels(),
    },
    category: "cn_official",
    isPartner: true,
    partnerPromotionKey: "byteplus",
    icon: "byteplus",
    iconColor: "#3370FF",
  },
  {
    name: "Volcengine Doubao",
    family: "volcengine",
    planKey: "payg",
    nameKey: "providerForm.presets.doubaoseed",
    providerKey: "cc-switch-dou-bao-seed",
    websiteUrl:
      "https://console.volcengine.com/ark/region:ark+cn-beijing/apiKey?apikey=%7B%7D&utm_campaign=hw&utm_content=ccswitch&utm_medium=devrel_tool_web&utm_source=OWO&utm_term=ccswitch",
    apiKeyUrl:
      "https://console.volcengine.com/ark/region:ark+cn-beijing/apiKey?apikey=%7B%7D&utm_campaign=hw&utm_content=ccswitch&utm_medium=devrel_tool_web&utm_source=OWO&utm_term=ccswitch",
    settingsConfig: {
      name: "Volcengine Doubao",
      baseUrl: "https://ark.cn-beijing.volces.com/api/v3",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("volcengine/doubao-seed-2.1-pro", {
          id: "doubao-seed-2-1-pro-260915",
        }),
      ],
    },
    category: "cn_official",
    isPartner: true,
    partnerPromotionKey: "doubaoseed",
    icon: "doubao",
    iconColor: "#3370FF",
  },
  {
    name: "A6API",
    providerKey: "cc-switch-a6-api",
    websiteUrl: "https://www.a6api.vip",
    apiKeyUrl: "https://a6api.vip/register?aff=AqNr",
    settingsConfig: {
      name: "A6API",
      baseUrl: "https://api.a6api.vip/v1",
      api: "openai-completions",
      apiKey: "",
      models: apiNebulaModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "a6api",
    icon: "a6api",
  },
  {
    name: "CCSub",
    providerKey: "cc-switch-ccsub",
    websiteUrl: "https://www.ccsub.net",
    apiKeyUrl: "https://www.ccsub.net/register?ref=Y6Z8DXEA",
    settingsConfig: {
      name: "CCSub",
      baseUrl: "https://www.ccsub.net/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("openai/gpt-6.2-sol", { id: "gpt-6.2-sol" }),
        piModel("openai/gpt-6-astra", {
          id: "gpt-6-astra",
        }),
        piModel("openai/gpt-6-luna", { id: "gpt-6-luna" }),
      ],
    },
    category: "aggregator",
    icon: "ccsub",
  },
  {
    name: "SSSAiCode",
    providerKey: "cc-switch-sssai-code",
    websiteUrl: "https://sssaicodeapi.com",
    apiKeyUrl: "https://sssaicodeapi.com/register?ref=DCP0SM",
    settingsConfig: {
      name: "SSSAiCode",
      baseUrl: "https://node-hk.sssaicodeapi.com/api",
      api: "anthropic-messages",
      apiKey: "",
      models: aiCodeMirrorModels(),
    },
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "sssaicode",
    icon: "sssaicode",
    iconColor: "#000000",
  },
  {
    name: "SoleAPI",
    providerKey: "cc-switch-sole-api",
    websiteUrl: "https://soleapi.com",
    apiKeyUrl: "https://soleapi.com/r/ccswitch",
    settingsConfig: {
      name: "SoleAPI",
      baseUrl: "https://soleapi.com",
      api: "anthropic-messages",
      apiKey: "",
      models: [
        piModel("anthropic/claude-opus-5.5", {
          id: "claude-opus-5-5",
        }),
        piModel("anthropic/claude-sonnet-5.5", {
          id: "claude-sonnet-5-5",
        }),
        piModel("anthropic/claude-haiku-5.5", {
          id: "claude-haiku-5-5",
        }),
      ],
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "soleapi",
    icon: "soleapi",
  },
  {
    name: "Micu",
    providerKey: "cc-switch-micu",
    websiteUrl: "https://www.micuapi.ai",
    apiKeyUrl: "https://www.micuapi.ai/register?aff=aOYQ",
    settingsConfig: {
      name: "Micu",
      baseUrl: "https://www.micuapi.ai",
      api: "anthropic-messages",
      apiKey: "",
      models: packyCodeModels(),
    },
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "micu",
    icon: "micu",
    iconColor: "#000000",
  },
  {
    name: "RightCode",
    providerKey: "cc-switch-right-code",
    websiteUrl: "https://www.rightapi.ai",
    apiKeyUrl: "https://www.rightapi.ai/register?aff=CCSWITCH",
    settingsConfig: {
      name: "RightCode",
      baseUrl: "https://www.rightapi.ai/codex/v1",
      api: "openai-responses",
      apiKey: "",
      models: fennoAiModels(),
    },
    category: "third_party",
    icon: "rc",
    iconColor: "#E96B2C",
  },
  {
    name: "Cubence",
    providerKey: "cc-switch-cubence",
    websiteUrl: "https://cubence.com",
    apiKeyUrl: "https://cubence.com/signup?code=CCSWITCH&source=ccs",
    settingsConfig: {
      name: "Cubence",
      baseUrl: "https://api.cubence.com",
      api: "anthropic-messages",
      apiKey: "",
      models: aiCodeMirrorModels(),
    },
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "cubence",
    icon: "cubence",
    iconColor: "#000000",
  },
  {
    name: "CrazyRouter",
    providerKey: "cc-switch-crazy-router",
    websiteUrl: "https://www.crazyrouter.com",
    apiKeyUrl: "https://www.crazyrouter.com/register?aff=OZcm&ref=cc-switch",
    settingsConfig: {
      name: "CrazyRouter",
      baseUrl: "https://cn.crazyrouter.com",
      api: "anthropic-messages",
      apiKey: "",
      models: packyCodeModels(),
    },
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "crazyrouter",
    icon: "crazyrouter",
    iconColor: "#000000",
  },
  {
    name: "DMXAPI",
    providerKey: "cc-switch-dmxapi",
    websiteUrl: "https://www.dmxapi.cn",
    apiKeyUrl: "https://www.dmxapi.cn",
    settingsConfig: {
      name: "DMXAPI",
      baseUrl: "https://www.dmxapi.cn",
      api: "anthropic-messages",
      apiKey: "",
      models: aiCodeMirrorModels(),
    },
    category: "aggregator",
    icon: "dmxapi",
  },
  {
    name: "Modelflare",
    providerKey: "cc-switch-modelflare",
    websiteUrl: "https://modelflare.dev",
    apiKeyUrl:
      "https://modelflare.dev/sign-up?utm_medium=referral&utm_source=ccswitch",
    // Responses + /v1（docs.modelflare.dev/guides/endpoints，2026-10-15
    // 核对）；阵容同 OpenCode
    settingsConfig: {
      name: "Modelflare",
      baseUrl: "https://modelflare.dev/v1",
      api: "openai-responses",
      apiKey: "",
      models: modelflareModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "modelflare",
    icon: "modelflare",
  },
  {
    name: "AllTokens",
    providerKey: "cc-switch-alltokens",
    websiteUrl: "https://alltokens.cc",
    apiKeyUrl: "https://alltokens.cc/register",
    // Sub2API 网关：Key 绑定单个分组，须用 GPT 分组的 Key；GPT 账号池原生走
    // Responses（分组与模型见 alltokens.cc/api/v1/model-plaza，2026-10-17 核对）
    settingsConfig: {
      name: "AllTokens",
      baseUrl: "https://alltokens.cc/v1",
      api: "openai-responses",
      apiKey: "",
      models: modelflareModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "alltokens",
    icon: "alltokens",
  },
  {
    name: "AllTokens SI",
    providerKey: "cc-switch-alltokens-si",
    websiteUrl: "https://alltokens.si",
    // 站点关闭了个人注册（/api/status 的 register_enabled=false），只能企业注册
    apiKeyUrl: "https://alltokens.si/enterprise-register",
    // new-api 网关，目录见 alltokens.si/api/pricing（2026-10-19 核对）：GPT 分组
    // 只声明 Chat Completions，窗口按中转口径封顶 272K
    settingsConfig: {
      name: "AllTokens SI",
      baseUrl: "https://alltokens.si/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("openai/gpt-6.2-sol", { id: "gpt-6.2-sol" }),
        piModel("openai/gpt-6-astra", { id: "gpt-6-astra" }),
      ],
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "alltokens_si",
    icon: "alltokens-si",
  },
  {
    name: "APIONE",
    providerKey: "cc-switch-apione",
    websiteUrl: "https://apione.ai",
    apiKeyUrl: "https://apione.ai/zh?source=ccswitch",
    // 文档 apione.ai/docs/guides/codex.md：base_url=https://api.apione.ai/v1、wire_api=responses；
    // gpt-6.2-sol 见模型广场 apione.ai/zh/models（2026-11-28），/v1/models 要 Key，未用真 Key 验证
    settingsConfig: {
      name: "APIONE",
      baseUrl: "https://api.apione.ai/v1",
      api: "openai-responses",
      apiKey: "",
      models: [piModel("openai/gpt-6.2-sol", { id: "gpt-6.2-sol" })],
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "apione",
    icon: "apione",
  },
  {
    name: "DeepRouter",
    providerKey: "cc-switch-deeprouter",
    websiteUrl: "https://deeprouter.top",
    apiKeyUrl: "https://deeprouter.top/?from=ccswitch",
    settingsConfig: {
      name: "DeepRouter",
      baseUrl: "https://deeprouter.top",
      api: "anthropic-messages",
      apiKey: "",
      models: grooRouteProModels(),
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "deeprouter",
    icon: "deeprouter",
  },
  {
    name: "FastAIToken",
    providerKey: "cc-switch-fastaitoken",
    websiteUrl: "https://www.fastaitoken.com",
    apiKeyUrl: "https://www.fastaitoken.com/register?promo=CC-SWITCH&utm=ccs",
    // Sub2API 网关：Key 绑定分组，GPT 要用 OpenAI 分组的 Key（docs.fastaitoken.com/docs/api-manual）；
    // gpt-6.2-sol 见模型广场接口 /api/v1/model-plaza（2026-12-07），未用真 Key 验证
    settingsConfig: {
      name: "FastAIToken",
      baseUrl: "https://www.fastaitoken.com/v1",
      api: "openai-responses",
      apiKey: "",
      models: [piModel("openai/gpt-6.2-sol", { id: "gpt-6.2-sol" })],
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "fastaitoken",
    icon: "fastaitoken",
  },
  {
    name: "Amux",
    providerKey: "cc-switch-amux",
    websiteUrl: "https://amux.ai",
    apiKeyUrl: "https://amux.ai",
    settingsConfig: {
      name: "Amux",
      baseUrl: "https://api.amux.ai/v1",
      api: "openai-completions",
      apiKey: "",
      models: apiNebulaModels(),
    },
    category: "aggregator",
    icon: "amux",
  },
  {
    name: "AtlasCloud",
    providerKey: "cc-switch-atlas-cloud",
    websiteUrl: "https://www.atlascloud.ai/console/coding-plan",
    apiKeyUrl: "https://www.atlascloud.ai/console/coding-plan",
    settingsConfig: {
      name: "AtlasCloud",
      baseUrl: "https://api.atlascloud.ai/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("zai/glm-5.3", { id: "zai-org/glm-5.3" }),
        piModel("zai/glm-5.3-flash", { id: "zai-org/glm-5.3-flash" }),
        piModel("moonshotai/kimi-k3", { id: "moonshotai/kimi-k3" }),
      ],
    },
    category: "aggregator",
    icon: "atlascloud",
  },
  {
    name: "Soshow",
    providerKey: "cc-switch-soshow",
    websiteUrl: "https://aimarket.so-show.com",
    apiKeyUrl: "https://aimarket.so-show.com/workbench/access-key",
    settingsConfig: {
      name: "Soshow",
      baseUrl: "https://maas.so-show.com",
      api: "anthropic-messages",
      apiKey: "",
      models: [
        piModel("anthropic/claude-sonnet-5", {
          id: "claude-sonnet-5",
        }),
        piModel("anthropic/claude-opus-5", {
          id: "claude-opus-5",
        }),
      ],
    },
    category: "aggregator",
    icon: "soshow",
  },
  {
    name: "DeepSeek",
    providerKey: "cc-switch-deep-seek",
    websiteUrl: "https://platform.deepseek.com",
    apiKeyUrl: "https://platform.deepseek.com/api_keys",
    settingsConfig: {
      name: "DeepSeek",
      baseUrl: "https://api.deepseek.com/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("deepseek/deepseek-flash", {
          id: "deepseek-flash",
          thinkingProfile: "deepseekV4",
        }),
      ],
    },
    category: "cn_official",
    icon: "deepseek",
    iconColor: "#1E88E5",
  },
  {
    name: "Zhipu GLM",
    family: "zhipu",
    regionKey: "cn",
    providerKey: "cc-switch-zhipu-glm",
    websiteUrl: "https://open.bigmodel.cn",
    apiKeyUrl: "https://www.bigmodel.cn/claude-code",
    settingsConfig: {
      name: "Zhipu GLM",
      baseUrl: "https://open.bigmodel.cn/api/coding/paas/v4",
      api: "openai-completions",
      apiKey: "",
      models: zhipuGlmModels(),
    },
    category: "cn_official",
    icon: "zhipu",
    iconColor: "#0F62FE",
  },
  {
    name: "Zhipu GLM en",
    family: "zhipu",
    regionKey: "intl",
    providerKey: "cc-switch-zhipu-glm-en",
    websiteUrl: "https://z.ai",
    apiKeyUrl: "https://z.ai/subscribe",
    settingsConfig: {
      name: "Zhipu GLM en",
      baseUrl: "https://api.z.ai/api/coding/paas/v4",
      api: "openai-completions",
      apiKey: "",
      models: zhipuGlmModels(),
    },
    category: "cn_official",
    icon: "zhipu",
    iconColor: "#0F62FE",
  },
  {
    name: "千问AI平台",
    family: "qianwen",
    planKey: "payg",
    providerKey: "cc-switch-qianwenai",
    websiteUrl: "https://platform.qianwenai.com/?utm_content=g_20000002971",
    apiKeyUrl:
      "https://platform.qianwenai.com/home/api-keys?utm_content=g_20000002972",
    settingsConfig: {
      name: "千问AI平台",
      baseUrl: "https://maas.qianwenaiapi.com/compatible-mode/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        {
          ...piModel("qwen/qwen3.8-max", {
            id: "qwen3.8-max",
          }),
          compat: { ...QWEN_THINKING_COMPAT },
        },
      ],
    },
    category: "cn_official",
    icon: "qianwenai",
    iconColor: "#624AFF",
  },
  {
    name: "千问AI平台 Token Plan",
    family: "qianwen",
    planKey: "tokenPlan",
    providerKey: "cc-switch-qianwenai-token-plan",
    websiteUrl:
      "https://platform.qianwenai.com/pricing/token-plan?utm_content=g_20000002977",
    apiKeyUrl:
      "https://platform.qianwenai.com/home/api-keys?utm_content=g_20000002978",
    settingsConfig: {
      name: "千问AI平台 Token Plan",
      baseUrl: "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        qwen4MaxModel(),
        {
          ...piModel("qwen/qwen3.8-max", { id: "qwen3.8-max" }),
          compat: { ...QWEN_THINKING_COMPAT },
        },
        {
          ...piModel("qwen/qwen3.8-flash", { id: "qwen3.8-flash" }),
          compat: { ...QWEN_THINKING_COMPAT },
        },
      ],
    },
    category: "cn_official",
    icon: "qianwenai",
    iconColor: "#624AFF",
  },
  // ===== QwenCloud（DashScope 国际站）=====
  // 与上面国内条目是两套独立站点：域名、控制台、密钥互不通用。
  // 按量付费与 Token Plan 都走 OpenAI 兼容层（/compatible-mode/v1）。
  {
    name: "QwenCloud",
    family: "qwencloud",
    planKey: "payg",
    providerKey: "cc-switch-qwencloud",
    websiteUrl: "https://home.qwencloud.com/?utm_content=g_20000002974",
    apiKeyUrl: "https://home.qwencloud.com/api-keys?utm_content=g_20000002975",
    settingsConfig: {
      name: "QwenCloud",
      baseUrl:
        "https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1",
      api: "openai-completions",
      apiKey: "",
      models: qwenCloudModels(),
    },
    category: "cn_official",
    icon: "qwencloud",
    iconColor: "#6336E7",
  },
  {
    name: "QwenCloud For Coding",
    family: "qwencloud",
    planKey: "coding",
    providerKey: "cc-switch-qwencloud-coding",
    websiteUrl: "https://www.qwencloud.com",
    apiKeyUrl: "https://home.qwencloud.com/api-keys",
    settingsConfig: {
      name: "QwenCloud For Coding",
      baseUrl: "https://coding-intl.dashscope.aliyuncs.com/apps/anthropic",
      api: "anthropic-messages",
      apiKey: "",
      models: [
        piModel("qwen/qwen3.7-plus", { id: "qwen3.7-plus" }),
        piModel("qwen/qwen3-coder-plus", {
          id: "qwen3-coder-plus",
          contextWindow: 131_072,
        }),
      ],
    },
    category: "cn_official",
    icon: "qwencloud",
    iconColor: "#6336E7",
  },
  {
    name: "QwenCloud Token Plan",
    family: "qwencloud",
    planKey: "tokenPlan",
    providerKey: "cc-switch-qwencloud-token-plan",
    websiteUrl:
      "https://www.qwencloud.com/pricing/token-plan?utm_content=g_20000002980",
    apiKeyUrl: "https://home.qwencloud.com/api-keys?utm_content=g_20000002981",
    settingsConfig: {
      name: "QwenCloud Token Plan",
      baseUrl: "https://token-plan.maas.qwencloudapi.com/compatible-mode/v1",
      api: "openai-completions",
      apiKey: "",
      models: [qwen4MaxModel(), ...qwenCloudModels()],
    },
    category: "cn_official",
    icon: "qwencloud",
    iconColor: "#6336E7",
  },
  {
    name: "StepFun",
    family: "stepfun",
    regionKey: "cn",
    providerKey: "cc-switch-step-fun",
    websiteUrl: "https://platform.stepfun.com/step-plan",
    apiKeyUrl: "https://platform.stepfun.com/interface-key",
    settingsConfig: {
      name: "StepFun",
      baseUrl: "https://api.stepfun.com/step_plan/v1",
      api: "openai-completions",
      apiKey: "",
      models: stepFunModels(),
    },
    category: "cn_official",
    icon: "stepfun",
  },
  {
    name: "StepFun en",
    family: "stepfun",
    regionKey: "intl",
    providerKey: "cc-switch-step-fun-en",
    websiteUrl: "https://platform.stepfun.ai/step-plan",
    apiKeyUrl: "https://platform.stepfun.ai/interface-key",
    settingsConfig: {
      name: "StepFun en",
      baseUrl: "https://api.stepfun.ai/step_plan/v1",
      api: "openai-completions",
      apiKey: "",
      models: stepFunModels(),
    },
    category: "cn_official",
    icon: "stepfun",
  },
  {
    name: "StepFun Step Plan",
    providerKey: "cc-switch-step-fun-step-plan",
    websiteUrl: "https://platform.stepfun.com/docs/zh/step-plan/overview",
    apiKeyUrl: "https://platform.stepfun.com/interface-key",
    settingsConfig: {
      name: "StepFun Step Plan",
      baseUrl: "https://api.stepfun.com/step_plan/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("stepfun/step-5", { id: "step-5" }),
        piModel("stepfun/step-3.5-flash", {
          id: "step-3.5-flash",
        }),
        piModel("stepfun/step-3.7-flash", { id: "step-3.7-flash" }),
      ],
    },
    category: "cn_official",
    icon: "stepfun",
  },
  {
    name: "ModelScope",
    providerKey: "cc-switch-model-scope",
    websiteUrl: "https://modelscope.cn",
    apiKeyUrl: "https://modelscope.cn/my/myaccesstoken",
    settingsConfig: {
      name: "ModelScope",
      baseUrl: "https://api-inference.modelscope.cn/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("zai/glm-5.2", {
          id: "ZhipuAI/GLM-5.2",
        }),
      ],
    },
    category: "aggregator",
    icon: "modelscope",
    iconColor: "#624AFF",
  },
  {
    name: "StreamLake",
    family: "streamlake",
    regionKey: "cn",
    providerKey: "cc-switch-streamlake",
    websiteUrl: "https://www.streamlake.com",
    apiKeyUrl:
      "https://console.streamlake.com/console/wanqing/api-key?channel=ccswitch",
    settingsConfig: {
      name: "StreamLake",
      baseUrl: "https://wanqing.streamlakeapi.com/api/gateway/v1/endpoints",
      api: "openai-completions",
      apiKey: "",
      models: streamLakeModels(),
    },
    category: "cn_official",
    icon: "streamlake",
  },
  {
    name: "StreamLake en",
    family: "streamlake",
    regionKey: "intl",
    providerKey: "cc-switch-kat-coder",
    websiteUrl: "https://console.streamlake.ai",
    apiKeyUrl: "https://console.streamlake.ai/console/api-key?channel=ccswitch",
    settingsConfig: {
      name: "StreamLake en",
      baseUrl: "https://vanchin.streamlake.ai/api/gateway/v1/endpoints",
      api: "openai-completions",
      apiKey: "",
      models: streamLakeModels(),
    },
    category: "cn_official",
    icon: "streamlake",
  },
  {
    name: "Longcat",
    providerKey: "cc-switch-longcat",
    websiteUrl: "https://longcat.chat/platform",
    apiKeyUrl: "https://longcat.chat/platform/api_keys",
    settingsConfig: {
      name: "Longcat",
      baseUrl: "https://api.longcat.chat/openai/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        {
          ...piModel("longcat/longcat-2.5", {
            id: "LongCat-2.5",
            thinkingProfile: "offHighOnly",
          }),
          // LongCat supports a thinking.type toggle, not reasoning_effort.
          compat: {
            ...OPENAI_COMPLETIONS_COMPAT,
            thinkingFormat: "deepseek",
            supportsReasoningEffort: false,
            supportsStrictMode: false,
            supportsLongCacheRetention: false,
          },
        },
      ],
    },
    category: "cn_official",
    icon: "longcat",
    iconColor: "#29E154",
  },
  {
    name: "XingChenAGI",
    providerKey: "cc-switch-xingchenagi",
    websiteUrl: "https://www.teleai.com.cn",
    apiKeyUrl:
      "https://console.teleai.com.cn/model-service-web/system-management/api-key",
    settingsConfig: {
      name: "XingChenAGI",
      baseUrl: "https://api-maas.teleai.com.cn/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("xingchenagi/xing4.1-preview", {
          id: "Xing4.1-Preview",
        }),
      ],
    },
    category: "cn_official",
    icon: "xingchenagi",
  },
  {
    name: "MiniMax",
    family: "minimax",
    planKey: "tokenPlan",
    regionKey: "cn",
    providerKey: "cc-switch-mini-max",
    websiteUrl: "https://platform.minimax.cn",
    apiKeyUrl: "https://platform.minimax.cn/subscribe/token-plan",
    settingsConfig: {
      name: "MiniMax",
      baseUrl: "https://api.minimax.cn/v1",
      api: "openai-completions",
      apiKey: "",
      models: miniMaxPlanModels(),
    },
    category: "cn_official",
    theme: {
      backgroundColor: "#f64551",
      textColor: "#FFFFFF",
    },
    icon: "minimax",
    iconColor: "#FF6B6B",
  },
  {
    name: "MiniMax en",
    family: "minimax",
    planKey: "tokenPlan",
    regionKey: "intl",
    providerKey: "cc-switch-mini-max-en",
    websiteUrl: "https://platform.minimax.io",
    apiKeyUrl: "https://platform.minimax.io/subscribe/coding-plan",
    settingsConfig: {
      name: "MiniMax en",
      baseUrl: "https://api.minimax.io/v1",
      api: "openai-completions",
      apiKey: "",
      models: miniMaxPlanModels(),
    },
    category: "cn_official",
    theme: {
      backgroundColor: "#f64551",
      textColor: "#FFFFFF",
    },
    icon: "minimax",
    iconColor: "#FF6B6B",
  },
  {
    name: "MiniMax Pay-as-you-go",
    family: "minimax",
    planKey: "payg",
    regionKey: "cn",
    providerKey: "cc-switch-mini-max-payg",
    websiteUrl: "https://platform.minimax.cn",
    apiKeyUrl:
      "https://platform.minimax.cn/user-center/basic-information/interface-key",
    settingsConfig: {
      name: "MiniMax Pay-as-you-go",
      baseUrl: "https://api.minimax.cn/v1",
      api: "openai-completions",
      apiKey: "",
      models: miniMaxPaygModels(),
    },
    category: "cn_official",
    theme: {
      backgroundColor: "#f64551",
      textColor: "#FFFFFF",
    },
    icon: "minimax",
    iconColor: "#FF6B6B",
  },
  {
    name: "MiniMax Pay-as-you-go en",
    family: "minimax",
    planKey: "payg",
    regionKey: "intl",
    providerKey: "cc-switch-mini-max-en-payg",
    websiteUrl: "https://platform.minimax.io",
    apiKeyUrl:
      "https://platform.minimax.io/user-center/basic-information/interface-key",
    settingsConfig: {
      name: "MiniMax Pay-as-you-go en",
      baseUrl: "https://api.minimax.io/v1",
      api: "openai-completions",
      apiKey: "",
      models: miniMaxPaygModels(),
    },
    category: "cn_official",
    theme: {
      backgroundColor: "#f64551",
      textColor: "#FFFFFF",
    },
    icon: "minimax",
    iconColor: "#FF6B6B",
  },
  {
    name: "BaiLing",
    providerKey: "cc-switch-bai-ling",
    websiteUrl: "https://developer.ant-ling.com/zh-CN/docs/",
    apiKeyUrl: "https://chat.ant-ling.com/open",
    settingsConfig: {
      name: "BaiLing",
      baseUrl: "https://api.ant-ling.com/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("inclusionai/ling-2.6-1t", {
          id: "Ling-2.6-1T",
        }),
      ],
    },
    category: "cn_official",
    icon: "bailing",
  },
  {
    name: "Xiaomi MiMo",
    family: "xiaomi-mimo",
    planKey: "payg",
    providerKey: "cc-switch-xiaomi-mi-mo",
    websiteUrl: "https://platform.xiaomimimo.com",
    apiKeyUrl: "https://platform.xiaomimimo.com/#/console/api-keys",
    settingsConfig: {
      name: "Xiaomi MiMo",
      baseUrl: "https://api.xiaomimimo.com/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        {
          ...piModel("xiaomi/mimo-v2.6-pro", { id: "mimo-v2.6-pro" }),
          compat: XIAOMI_THINKING_COMPAT,
        },
        {
          ...piModel("xiaomi/mimo-v2.6-flash", { id: "mimo-v2.6-flash" }),
          compat: XIAOMI_THINKING_COMPAT,
        },
        {
          ...piModel("xiaomi/mimo-v2.6-pro-ultraspeed", {
            id: "mimo-v2.6-pro-ultraspeed",
          }),
          compat: XIAOMI_THINKING_COMPAT,
        },
      ],
    },
    category: "cn_official",
    icon: "xiaomimimo",
    iconColor: "#000000",
  },
  {
    name: "Xiaomi MiMo Token Plan (China)",
    family: "xiaomi-mimo",
    planKey: "tokenPlan",
    providerKey: "cc-switch-xiaomi-mi-mo-token-plan-china",
    websiteUrl: "https://platform.xiaomimimo.com/#/token-plan",
    apiKeyUrl: "https://platform.xiaomimimo.com/#/console/plan-manage",
    settingsConfig: {
      name: "Xiaomi MiMo Token Plan (China)",
      baseUrl: "https://token-plan-cn.xiaomimimo.com/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        {
          ...piModel("xiaomi/mimo-v2.6-pro", { id: "mimo-v2.6-pro" }),
          compat: XIAOMI_THINKING_COMPAT,
        },
        {
          ...piModel("xiaomi/mimo-v2.6-flash", { id: "mimo-v2.6-flash" }),
          compat: XIAOMI_THINKING_COMPAT,
        },
      ],
    },
    category: "cn_official",
    icon: "xiaomimimo",
    iconColor: "#000000",
  },
  {
    name: "OpenCode Go",
    providerKey: "cc-switch-open-code-go",
    websiteUrl: "https://opencode.ai/go",
    apiKeyUrl: "https://opencode.ai/go",
    settingsConfig: {
      name: "OpenCode Go",
      baseUrl: "https://opencode.ai/inference/go/openai/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        {
          ...piModel("zai/glm-5.3", {
            id: "glm-5.3",
            thinkingProfile: "openCodeGoGlm52",
          }),
          compat: { ...OPENAI_COMPLETIONS_COMPAT },
        },
        {
          ...piModel("zai/glm-5.3-flash", { id: "glm-5.3-flash" }),
          compat: { ...OPENAI_COMPLETIONS_COMPAT },
        },
        {
          ...piModel("moonshotai/kimi-k3.1-pro", {
            id: "kimi-k3.1-pro",
          }),
          compat: { ...OPENAI_COMPLETIONS_COMPAT },
        },
        {
          ...piModel("deepseek/deepseek-flash", {
            id: "deepseek-v4.1-flash",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...DEEPSEEK_THINKING_COMPAT },
        },
        {
          ...piModel("xiaomi/mimo-v2.6-pro", {
            id: "mimo-v2.6-pro",
          }),
          compat: { ...OPENAI_COMPLETIONS_COMPAT },
        },
        {
          ...piModel("qwen/qwen3.8-max", { id: "qwen3.8-max" }),
          compat: { ...OPENAI_COMPLETIONS_COMPAT },
        },
        {
          ...piModel("minimax/minimax-m3.1-flash", {
            id: "minimax-m3.1-flash",
          }),
          compat: { ...OPENAI_COMPLETIONS_COMPAT },
        },
      ],
    },
    category: "third_party",
    partnerPromotionKey: "opencode_go",
    icon: "opencode",
    iconColor: "#211E1E",
  },
  {
    name: "AiHubMix",
    providerKey: "cc-switch-ai-hub-mix",
    websiteUrl: "https://aihubmix.com",
    apiKeyUrl: "https://aihubmix.com",
    settingsConfig: {
      name: "AiHubMix",
      baseUrl: "https://aihubmix.com",
      api: "anthropic-messages",
      apiKey: "",
      models: [
        piModel("anthropic/claude-opus-5.5", {
          id: "claude-opus-5-5",
        }),
        piModel("anthropic/claude-sonnet-5.5", {
          id: "claude-sonnet-5-5",
        }),
        piModel("anthropic/claude-haiku-5.5", { id: "claude-haiku-5-5" }),
        piModel("anthropic/claude-fable-5.1", { id: "claude-fable-5-1" }),
      ],
    },
    category: "aggregator",
    icon: "aihubmix",
    iconColor: "#006FFB",
  },
  {
    name: "Genesis",
    providerKey: "cc-switch-genesis",
    websiteUrl: "https://genesis.moi.matrixorigin.cn/taas/",
    apiKeyUrl: "https://uc.moi.matrixorigin.cn/account/credentials?app=genesis",
    // 矩阵起源 TaaS 走 Chat Completions，Pi 1.2.0 实测 kimi-k3 可用。Kimi Code /
    // MiniMax Code / DeepSeek Harness / Oh My Pi 由这条派生，未逐个实测（#9269）
    settingsConfig: {
      name: "Genesis",
      baseUrl: "https://token.moi.matrixorigin.cn/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        {
          ...piModel("moonshotai/kimi-k3", { id: "kimi-k3" }),
          compat: { ...OPENAI_COMPLETIONS_COMPAT },
        },
      ],
    },
    category: "aggregator",
    icon: "genesis",
  },
  {
    name: "CherryIN",
    providerKey: "cc-switch-cherry-in",
    websiteUrl: "https://open.cherryin.ai",
    apiKeyUrl: "https://open.cherryin.ai/console/token",
    settingsConfig: {
      name: "CherryIN",
      baseUrl: "https://open.cherryin.net",
      api: "anthropic-messages",
      apiKey: "",
      models: shengsuanyunModels(),
    },
    category: "aggregator",
    icon: "cherryin",
  },
  {
    name: "OpenRouter",
    providerKey: "cc-switch-open-router",
    websiteUrl: "https://openrouter.ai",
    apiKeyUrl: "https://openrouter.ai/keys",
    settingsConfig: {
      name: "OpenRouter",
      baseUrl: "https://openrouter.ai/api",
      api: "anthropic-messages",
      apiKey: "",
      models: [
        piModel("anthropic/claude-opus-5.5", {
          id: "anthropic/claude-opus-5.5",
        }),
        piModel("anthropic/claude-sonnet-5.5", {
          id: "anthropic/claude-sonnet-5.5",
        }),
        piModel("anthropic/claude-haiku-5.5", {
          id: "anthropic/claude-haiku-5.5",
        }),
        piModel("anthropic/claude-fable-5.1", {
          id: "anthropic/claude-fable-5.1",
        }),
      ],
    },
    category: "aggregator",
    icon: "openrouter",
    iconColor: "#6566F1",
  },
  {
    name: "TheRouter",
    providerKey: "cc-switch-the-router",
    websiteUrl: "https://therouter.ai",
    apiKeyUrl: "https://dashboard.therouter.ai",
    settingsConfig: {
      name: "TheRouter",
      baseUrl: "https://api.therouter.ai/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("anthropic/claude-sonnet-5.5", {
          id: "anthropic/claude-sonnet-5-5",
        }),
        piModel("anthropic/claude-fable-5.1", {
          id: "anthropic/claude-fable-5-1",
        }),
        piModel("openai/gpt-6.2-sol", {
          id: "openai/gpt-6.2-sol",
        }),
        piModel("openai/gpt-6-astra", {
          id: "openai/gpt-6-astra",
        }),
        piModel("google/gemini-3.8-flash", {
          id: "google/gemini-3.8-flash",
        }),
        piModel("qwen/qwen3.8-max", {
          id: "qwen/qwen3.8-max",
        }),
      ],
    },
    category: "aggregator",
    icon: "therouter",
  },
  {
    name: "Baseten",
    // Pi 运行时内置了 baseten，用 cc-switch- 前缀避免同名遮蔽内置定义
    providerKey: "cc-switch-baseten",
    websiteUrl: "https://www.baseten.co",
    apiKeyUrl: "https://app.baseten.co/settings/api_keys",
    settingsConfig: {
      name: "Baseten",
      // 官方编程工具接入文档 Pi 直连 /v1 Chat（docs.baseten.co/inference/
      // model-apis/coding-agents，2026-10-14 核对）。窗口、最大输出与输入模态取
      // docs.baseten.co/development/model-apis/overview 同日模型表：目录里
      // glm-5.3 记为纯文本、131072，DeepSeek Flash 记为 1000000 / 384000，
      // 与平台声明不同，故覆盖
      baseUrl: "https://inference.baseten.co/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("zai/glm-5.3", {
          id: "zai-org/GLM-5.3",
          input: ["text", "image"],
          maxTokens: 262_144,
        }),
        piModel("moonshotai/kimi-k3", {
          id: "moonshotai/Kimi-K3",
          maxTokens: 262_144,
        }),
        piModel("zai/glm-5.3-flash", {
          id: "zai-org/GLM-5.3-Flash",
          maxTokens: 262_144,
        }),
        piModel("deepseek/deepseek-flash", {
          id: "deepseek-ai/DeepSeek-V4.1-Flash-1017",
          name: "DeepSeek V4.1 Flash 1017",
          contextWindow: 1_048_576,
          maxTokens: 262_144,
        }),
        piModel("zai/glm-5.3", {
          id: "zai-org/GLM-5.3-Fast",
          name: "GLM-5.3 Fast",
          input: ["text", "image"],
          maxTokens: 262_144,
        }),
      ],
    },
    category: "aggregator",
    icon: "baseten",
  },
  {
    name: "Novita AI",
    providerKey: "cc-switch-novita-ai",
    websiteUrl: "https://novita.ai",
    apiKeyUrl: "https://novita.ai",
    settingsConfig: {
      name: "Novita AI",
      baseUrl: "https://api.novita.ai/openai",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("zai/glm-5.3", { id: "zai-org/glm-5.3" }),
        piModel("zai/glm-5.3-flash", { id: "zai-org/glm-5.3-flash" }),
        piModel("moonshotai/kimi-k3.1-pro", { id: "moonshotai/kimi-k3.1-pro" }),
        piModel("deepseek/deepseek-flash", {
          id: "deepseek/deepseek-v4.1-flash",
        }),
        piModel("minimax/minimax-m3.1-flash", {
          id: "minimax/minimax-m3.1-flash",
        }),
        piModel("qwen/qwen3.8-max", { id: "qwen/qwen3.8-max" }),
        piModel("xiaomi/mimo-v2.6-pro", { id: "xiaomimimo/mimo-v2.6-pro" }),
      ],
    },
    category: "aggregator",
    icon: "novita",
    iconColor: "#000000",
  },
  {
    name: "Nvidia",
    providerKey: "cc-switch-nvidia",
    websiteUrl: "https://build.nvidia.com",
    apiKeyUrl: "https://build.nvidia.com/settings/api-keys",
    settingsConfig: {
      name: "Nvidia",
      baseUrl: "https://integrate.api.nvidia.com/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("moonshotai/kimi-k2.6", {
          id: "moonshotai/kimi-k2.6",
        }),
        piModel("zai/glm-5.3", { id: "z-ai/glm-5.3" }),
        piModel("zai/glm-5.3-flash", { id: "z-ai/glm-5.3-flash" }),
      ],
    },
    category: "aggregator",
    icon: "nvidia",
    iconColor: "#000000",
  },
  {
    // Pi 运行时没有内置 Ollama provider（pi-mono models.generated.ts 搜不到），
    // 不违反「勿写内置节点」契约
    name: "Ollama Cloud",
    providerKey: "cc-switch-ollama-cloud",
    websiteUrl: "https://ollama.com",
    apiKeyUrl: "https://ollama.com/settings/keys",
    settingsConfig: {
      name: "Ollama Cloud",
      // 云端 OpenAI 兼容 base（docs.ollama.com/api/openai-compatibility，
      // 2026-10-14 核对）；窗口取 https://ollama.com/api/show
      baseUrl: "https://ollama.com/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("zai/glm-5.3", { id: "glm-5.3" }),
        piModel("zai/glm-5.3-flash", { id: "glm-5.3-flash" }),
        piModel("moonshotai/kimi-k3", { id: "kimi-k3" }),
        // 2026-10-25 起 DeepSeek 一律用 Flash（Pro 贵且效果不如 Flash），
        // id 与 Codex / Hermes 的 Ollama Cloud 预设一致
        piModel("deepseek/deepseek-flash", {
          id: "deepseek-v4.1-flash",
          contextWindow: 1_048_576,
        }),
        // 目录默认 1M，Ollama 云端只开 512K，必须覆盖
        piModel("minimax/minimax-m3", {
          id: "minimax-m3",
          contextWindow: 512_000,
        }),
      ],
    },
    category: "cloud_provider",
    icon: "ollama",
  },
  {
    // Pi 运行时没有内置本机 Ollama provider，Pi 文档自己就用 models.json 写它
    name: "Ollama",
    providerKey: "cc-switch-ollama",
    websiteUrl: "https://ollama.com",
    settingsConfig: {
      name: "Ollama",
      // Pi 文档（pi-mono packages/coding-agent/docs/models.md，2026-10-14
      // 核对）的本机写法：openai-completions + http://localhost:11434/v1。
      // 服务端不校验 Key，但 Pi 文档说要填一个占位 Key 模型才会出现在列表里，
      // 添加后手填 ollama。模型换成自己已下载的
      baseUrl: "http://localhost:11434/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("qwen/qwen3.5", { id: "qwen3.5" }),
        piModel("openai/gpt-oss-20b", { id: "gpt-oss:20b" }),
      ],
    },
    category: "local",
    icon: "ollama",
  },
  {
    // Pi 运行时没有内置 LM Studio provider（pi-mono models.generated.ts 搜不到），
    // Pi 文档自己就用 models.json 写它，不违反「勿写内置节点」契约
    name: "LM Studio",
    providerKey: "cc-switch-lmstudio",
    websiteUrl: "https://lmstudio.ai",
    settingsConfig: {
      name: "LM Studio",
      // 本机 OpenAI Chat base http://localhost:1234/v1（lmstudio.ai/docs/
      // developer/openai-compat、pi-mono packages/coding-agent/docs/models.md，
      // 2026-10-14 核对）。默认不鉴权，但 Pi 要填一个占位 Key 模型才会出现在
      // 列表里，添加后手填 lmstudio。Chat 上的 reasoning_effort 未证实，同 Groq
      // 先例不写 thinkingProfile，compat 按通用 OpenAI Completions 写；最大输出
      // 取 models.dev 的 lmstudio 条目（目录里的 65536 来自 Groq）。模型换成
      // 自己已下载的；实际窗口受 LM Studio 加载时的 context length 限制
      baseUrl: "http://localhost:1234/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        {
          ...piModel("openai/gpt-oss-20b", {
            id: "openai/gpt-oss-20b",
            maxTokens: 32_768,
          }),
          compat: { ...OPENAI_COMPLETIONS_COMPAT },
        },
      ],
    },
    category: "local",
    icon: "lmstudio",
  },
  {
    // Pi 运行时没有内置 vLLM provider（pi-mono models.generated.ts 搜不到），
    // Pi 文档把 vLLM 列为用 models.json 配置兼容端点的场景，不违反「勿写内置
    // 节点」契约
    name: "vLLM",
    providerKey: "cc-switch-vllm",
    websiteUrl: "https://vllm.ai",
    settingsConfig: {
      name: "vLLM",
      // 本机 vllm serve 的 OpenAI Chat base http://localhost:8000/v1
      //（docs.vllm.ai/en/latest/serving/online_serving/openai_compatible_server、
      // pi-mono packages/coding-agent/docs/models.md，2026-10-14 核对）。不带
      // --api-key 时不校验，但 Pi 要填一个非空占位 Key 模型才会出现在列表里，
      // 添加后手填 dummy（带了 --api-key 就填那个值）。工具调用要启动时加
      // --enable-auto-tool-choice --tool-call-parser qwen3_coder。档位映射没有
      // 逐模型证据，不写 thinkingProfile。默认模型须与 /v1/models 的 id 一致，
      // 换成自己已下载的；实际窗口受 --max-model-len 限制
      baseUrl: "http://localhost:8000/v1",
      api: "openai-completions",
      apiKey: "",
      models: [piModel("qwen/qwen3.6-27b", { id: "Qwen/Qwen3.6-27B" })],
    },
    category: "local",
    icon: "vllm",
  },
  {
    name: "Meta Model API",
    providerKey: "cc-switch-meta",
    websiteUrl: "https://dev.meta.ai",
    apiKeyUrl: "https://dev.meta.ai",
    settingsConfig: {
      name: "Meta Model API",
      // OpenAI Chat 端点 /v1/chat/completions（dev.meta.ai/docs/coding-agents.md，
      // 2026-10-14 核对），Bearer 鉴权。两款常开思考（none 返回 400），关闭档
      // 隐藏；xhigh/max 原样发（dev.meta.ai/docs/reasoning.md）。Chat 参数表只
      // 列到 xhigh，max 是否被 Chat 接受未实测
      baseUrl: "https://api.meta.ai/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("meta/muse-wonder-1.0", {
          id: "muse-wonder-1.0",
          thinkingProfile: "offUnsupportedXhighAndMax",
        }),
        piModel("meta/muse-spark-1.3", {
          id: "muse-spark-1.3",
          thinkingProfile: "offUnsupportedXhighAndMax",
        }),
      ],
    },
    category: "cn_official",
    icon: "meta",
  },
  {
    name: "DeepInfra",
    providerKey: "cc-switch-deepinfra",
    websiteUrl: "https://deepinfra.com",
    apiKeyUrl: "https://deepinfra.com/dash/api_keys",
    settingsConfig: {
      name: "DeepInfra",
      // 官方 Pi 接入文档（docs.deepinfra.com/integrations/pi.md，2026-10-14
      // 核对）：Pi 未内置 DeepInfra，base 为 /v1/openai Chat。DeepSeek 两款须带
      // supportsDeveloperRole: false（否则 developer 角色报 422）与
      // thinkingFormat: "deepseek"，其余模型不加。目录里没有带日期的 DeepSeek
      // key，用不带日期的条目覆盖 id；窗口取 https://api.deepinfra.com/models/<id>
      // 同日元数据，GLM-5.2 最大输出按平台 163840 覆盖
      baseUrl: "https://api.deepinfra.com/v1/openai",
      api: "openai-completions",
      apiKey: "",
      models: [
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek-ai/DeepSeek-V4.1-Flash-1017",
            name: "DeepSeek V4.1 Flash 1017",
            contextWindow: 1_048_576,
            thinkingProfile: "deepseekV4",
          }),
          compat: { supportsDeveloperRole: false, thinkingFormat: "deepseek" },
        },
        // KIMI_K3_COMPAT 是 Moonshot 官方端点的口径，DeepInfra 未证实，不抄
        piModel("moonshotai/kimi-k3", {
          id: "moonshotai/Kimi-K3",
          thinkingProfile: "kimi3",
        }),
        piModel("zai/glm-5.3", { id: "zai-org/GLM-5.3" }),
        piModel("zai/glm-5.3-flash", { id: "zai-org/GLM-5.3-Flash" }),
      ],
    },
    category: "aggregator",
    icon: "deepinfra",
  },
  {
    name: "Vercel AI Gateway",
    family: "vercel",
    planKey: "payg",
    // vercel-ai-gateway 是 Pi 内置供应商 ID，同名节点会遮蔽内置定义，故加前缀
    providerKey: "cc-switch-vercel-ai-gateway",
    websiteUrl: "https://vercel.com/ai-gateway",
    apiKeyUrl:
      "https://vercel.com/d?to=%2F%5Bteam%5D%2F%7E%2Fai-gateway%2Fapi-keys",
    settingsConfig: {
      name: "Vercel AI Gateway",
      // 走 /coding-agent/v1 Chat（vercel.com/docs/ai-gateway/coding-agents/pi 与
      // vercel.com/docs/cli/ai-gateway，2026-10-14 核对）。Gemini 3.8 Flash 按
      // GET https://ai-gateway.vercel.sh/v1/models 同日元数据覆盖窗口与最大输出；
      // GPT 按 API 计费、窗口 1.05M，不用 catalog 的订阅窗口；Haiku 5.5 暂不收
      baseUrl: "https://ai-gateway.vercel.sh/coding-agent/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("anthropic/claude-opus-5.5", {
          id: "anthropic/claude-opus-5.5",
        }),
        piModel("anthropic/claude-sonnet-5.5", {
          id: "anthropic/claude-sonnet-5.5",
        }),
        piModel("anthropic/claude-fable-5.1", {
          id: "anthropic/claude-fable-5.1",
        }),
        piModel("openai/gpt-6.2-sol", {
          id: "openai/gpt-6.2-sol",
          contextWindow: 1_050_000,
        }),
        piModel("openai/gpt-6-astra", {
          id: "openai/gpt-6-astra",
          contextWindow: 1_050_000,
        }),
        piModel("openai/gpt-6-luna", {
          id: "openai/gpt-6-luna",
          contextWindow: 1_050_000,
        }),
        piModel("google/gemini-3.8-flash", {
          id: "google/gemini-3.8-flash",
          contextWindow: 1_000_000,
          maxTokens: 65_535,
        }),
      ],
    },
    category: "aggregator",
    icon: "vercel",
  },
  {
    name: "Vercel Token Pass",
    family: "vercel",
    planKey: "tokenPass",
    providerKey: "cc-switch-vercel-token-pass",
    websiteUrl: "https://vercel.com/docs/ai-gateway/token-pass",
    apiKeyUrl:
      "https://vercel.com/d?to=%2F%5Bteam%5D%2F%7E%2Fai-gateway%2Fapi-keys",
    settingsConfig: {
      name: "Vercel Token Pass",
      // 与按量付费版同一个端点和 Key。只列 Token Pass 包含的型号，其余型号会扣充值余额。
      // 窗口和档位取 GET https://ai-gateway.vercel.sh/v1/models：GLM、Kimi 只收
      // low / high / max；reasoning_effort 见 openai-chat-completions/reasoning。
      // 未经 Key 实测（2026-12-19）
      baseUrl: "https://ai-gateway.vercel.sh/coding-agent/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("zai/glm-5.3", {
          id: "zai/glm-5.3",
          contextWindow: 1_000_000,
          thinkingProfile: "kimi3",
        }),
        piModel("zai/glm-5.3-flash", {
          id: "zai/glm-5.3-flash",
          contextWindow: 1_000_000,
          maxTokens: 131_000,
          thinkingProfile: "kimi3",
        }),
        piModel("moonshotai/kimi-k3.1-pro", {
          id: "moonshotai/kimi-k3.1-pro",
          contextWindow: 1_000_000,
          thinkingProfile: "kimi3",
        }),
        piModel("deepseek/deepseek-flash", {
          id: "deepseek/deepseek-v4.1-flash",
          contextWindow: 1_048_576,
          maxTokens: 32_768,
          thinkingProfile: "deepseekV4",
        }),
      ],
    },
    category: "aggregator",
    icon: "vercel",
  },
  {
    name: "Nebius Token Factory",
    // models.dev 已有 nebius 供应商，加前缀以免撞上可能的内置同名 ID
    providerKey: "cc-switch-nebius-token-factory",
    websiteUrl: "https://nebius.com/token-factory",
    apiKeyUrl: "https://tokenfactory.nebius.com/project/api-keys",
    settingsConfig: {
      name: "Nebius Token Factory",
      // OpenAI Chat 端点 base 为 /v1（docs.tokenfactory.nebius.com/switch.md，
      // 2026-10-14 核对）。窗口与模态按官方公开目录
      // tokenfactory.nebius.com/api/public/models_info 同日快照覆盖；同 Novita /
      // Nvidia，聚合平台不假定厂商私有参数，不写 thinkingProfile / compat
      baseUrl: "https://api.tokenfactory.nebius.com/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("zai/glm-5.3", {
          id: "zai-org/GLM-5.3",
          contextWindow: 1_024_000,
        }),
        piModel("zai/glm-5.3-flash", {
          id: "zai-org/GLM-5.3-Flash",
          contextWindow: 1_024_000,
        }),
        piModel("moonshotai/kimi-k3", {
          id: "moonshotai/Kimi-K3",
          contextWindow: 1_024_000,
        }),
        piModel("deepseek/deepseek-flash", {
          id: "deepseek-ai/DeepSeek-V4.1-Flash",
        }),
        piModel("minimax/minimax-m3", { id: "MiniMaxAI/MiniMax-M3" }),
        piModel("minimax/minimax-m3.1-flash", {
          id: "MiniMaxAI/MiniMax-M3.1-Flash",
        }),
        piModel("moonshotai/kimi-k2.7-code", {
          id: "moonshotai/Kimi-K2.7-Code",
          input: ["text"],
        }),
      ],
    },
    category: "aggregator",
    icon: "nebius",
  },
  {
    name: "ClinePass",
    // models.dev 已有 cline-pass 供应商，加前缀以免撞上可能的内置同名 ID
    providerKey: "cc-switch-clinepass",
    websiteUrl: "https://docs.cline.bot/getting-started/clinepass",
    apiKeyUrl: "https://app.cline.bot",
    settingsConfig: {
      name: "ClinePass",
      // 官方只有 OpenAI Chat 端点（docs.cline.bot/getting-started/clinepass）。
      // 阵容取 2026-10-26 官方公开列表 api.cline.bot/api/v1/ai/cline/
      // recommended-models 的 clinePass 段；同 Novita / Nebius，聚合式套餐不
      // 假定厂商私有参数，不写 thinkingProfile / compat。窗口按 models.dev 的
      // cline-pass 供应商覆盖
      baseUrl: "https://api.cline.bot/api/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("moonshotai/kimi-k3.1-pro", { id: "cline-pass/kimi-k3.1-pro" }),
        piModel("zai/glm-5.3", {
          id: "cline-pass/glm-5.3",
          contextWindow: 1_000_000,
        }),
        piModel("zai/glm-5.3-flash", {
          id: "cline-pass/glm-5.3-flash",
          contextWindow: 1_000_000,
        }),
        piModel("moonshotai/kimi-k3", { id: "cline-pass/kimi-k3" }),
        piModel("deepseek/deepseek-v4-pro", {
          id: "cline-pass/deepseek-v4-pro",
        }),
        piModel("deepseek/deepseek-flash", {
          id: "cline-pass/deepseek-v4.1-flash",
        }),
        piModel("qwen/qwen3.8-max", {
          id: "cline-pass/qwen3.8-max",
          contextWindow: 1_000_000,
        }),
        piModel("qwen/qwen3.7-plus", { id: "cline-pass/qwen3.7-plus" }),
        piModel("minimax/minimax-m3", {
          id: "cline-pass/minimax-m3",
          contextWindow: 1_048_576,
        }),
        piModel("minimax/minimax-m3.1-flash", {
          id: "cline-pass/minimax-m3.1-flash",
        }),
        piModel("xiaomi/mimo-v2.6-pro", { id: "cline-pass/mimo-v2.6-pro" }),
        piModel("xiaomi/mimo-v2.6-flash", { id: "cline-pass/mimo-v2.6-flash" }),
      ],
    },
    category: "third_party",
    icon: "cline",
  },
  {
    name: "Mistral AI",
    // Pi 内置的 mistral provider 用同名 ID，加前缀避免遮蔽内置定义
    providerKey: "cc-switch-mistral",
    websiteUrl: "https://mistral.ai",
    // Vibe（原 Le Chat）订阅额度与 API 共用，Key 在 Code > Vibe CLI 页创建，
    // 免费 / 订阅 / 按量付费通用（同其他应用的 Mistral 预设）
    apiKeyUrl: "https://chat.mistral.ai/code/extensions",
    settingsConfig: {
      name: "Mistral AI",
      // 走 Pi 原生的 mistral-conversations 协议（Pi 1.5.0 内置 mistral provider
      // 同此写法，base 不带 /v1，由 Pi 自拼 /v1/chat/completions）。Pi 的
      // openai-completions 通道没有 Mistral 专用处理，推理时流式 content 是
      // thinking/text 分块数组，走那条路会丢正文，故不用。档位映射照 Pi 内置
      // 目录：Large 4 只收 low / medium / high，Small 4 只收 none / high。
      // 2026-11-08 用真 Key 经 Pi 1.5.0 冒烟：两模型对话、各思考档位（越界档位
      // 由 Pi 收拢到可用档）、流式 thinking、并行工具调用与多轮回传均正常
      baseUrl: "https://api.mistral.ai",
      api: "mistral-conversations",
      apiKey: "",
      models: [
        piModel("mistral/mistral-large-4", {
          id: "mistral-large-4",
          thinkingProfile: "lowMediumHighOnly",
        }),
        piModel("mistral/mistral-small-2603", {
          id: "mistral-small-2603",
          thinkingProfile: "noneOrHigh",
        }),
      ],
    },
    category: "cn_official",
    icon: "mistral",
  },
  {
    name: "Groq",
    // Pi 是否内置 groq provider 未证实，加前缀两种情况都不会遮蔽内置定义
    providerKey: "cc-switch-groq",
    websiteUrl: "https://groq.com",
    apiKeyUrl: "https://console.groq.com/keys",
    settingsConfig: {
      name: "Groq",
      // OpenAI Chat 端点 base 为 /openai/v1（console.groq.com/docs/openai，
      // 2026-10-14 核对），只收自助可用的 Production 模型 gpt-oss 两款。Groq
      // 是否接受 developer role / store 未证实，compat 按保守的通用 OpenAI
      // Completions 写；同 Novita / Nvidia，不写 thinkingProfile
      baseUrl: "https://api.groq.com/openai/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        {
          ...piModel("openai/gpt-oss-120b", { id: "openai/gpt-oss-120b" }),
          compat: { ...OPENAI_COMPLETIONS_COMPAT },
        },
        {
          ...piModel("openai/gpt-oss-20b", { id: "openai/gpt-oss-20b" }),
          compat: { ...OPENAI_COMPLETIONS_COMPAT },
        },
      ],
    },
    category: "aggregator",
    icon: "groq",
  },
  {
    name: "SambaNova",
    providerKey: "cc-switch-sambanova",
    websiteUrl: "https://sambanova.ai",
    apiKeyUrl: "https://cloud.sambanova.ai/apis",
    settingsConfig: {
      name: "SambaNova",
      // OpenAI Chat 端点 base 为 /v1（docs.sambanova.ai/docs/en/integrations/
      // opencode，2026-10-14 核对）。OpenAPI 的 Chat 请求没有 developer 角色与
      // store 字段，compat 按通用 OpenAI Completions 写。MiniMax-M3 在 SambaCloud
      // 上只收文字，须覆盖 catalog 的 text+image；窗口取公开 /v1/models 同日值，
      // maxTokens 同 MiniMax en 预设写 131072，不写 thinkingProfile。gpt-oss-120b
      // 的 reasoning_effort 枚举为 low/medium/high（OpenAPI 声明）
      baseUrl: "https://api.sambanova.ai/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        {
          ...piModel("minimax/minimax-m3", {
            id: "MiniMax-M3",
            input: ["text"],
            contextWindow: 1048576,
            maxTokens: 131072,
          }),
          compat: { ...OPENAI_COMPLETIONS_COMPAT },
        },
        {
          ...piModel("openai/gpt-oss-120b", {
            id: "gpt-oss-120b",
            thinkingProfile: "lowMediumHighOnly",
          }),
          compat: { ...OPENAI_COMPLETIONS_COMPAT },
        },
      ],
    },
    category: "cloud_provider",
    icon: "sambanova",
  },
  {
    name: "DigitalOcean",
    providerKey: "cc-switch-digitalocean",
    websiteUrl: "https://www.digitalocean.com/products/ai-platform",
    apiKeyUrl: "https://cloud.digitalocean.com/model-studio/manage-keys",
    settingsConfig: {
      name: "DigitalOcean",
      // OpenAI Chat 端点 base 为 /v1（docs.digitalocean.com/products/inference/
      // how-to/use-with-coding-agents，2026-10-14 核对），Bearer 鉴权，不加
      // compat（同 Novita 等聚合平台）。Pi 内置供应商里没有 DigitalOcean。
      // DeepSeek 用平台表所列 V4.1 Flash 1017（2026-10-25 起 DeepSeek 一律用 Flash（Pro 贵且效果不如 Flash）），
      // 借目录 V4.1 Flash 的能力值。Sonnet 5.5 须 Tier 3+
      // 账号，首行用所有等级可用的 GLM-5.3
      baseUrl: "https://inference.do-ai.run/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("zai/glm-5.3", { id: "glm-5.3" }),
        piModel("moonshotai/kimi-k3", { id: "kimi-k3" }),
        piModel("deepseek/deepseek-flash", {
          id: "deepseek-v4.1-flash-1017",
          name: "DeepSeek V4.1 Flash 1017",
          contextWindow: 1_048_576,
        }),
        piModel("anthropic/claude-sonnet-5.5", {
          id: "anthropic-claude-sonnet-5.5",
        }),
      ],
    },
    category: "cloud_provider",
    icon: "digitalocean",
  },
  {
    name: "Hugging Face",
    // Pi 运行时内置了 huggingface，用 cc-switch- 前缀避免同名遮蔽内置定义
    providerKey: "cc-switch-hugging-face",
    websiteUrl: "https://huggingface.co/inference/models",
    apiKeyUrl:
      "https://huggingface.co/settings/tokens/new?ownUserPermissions=inference.serverless.write&tokenType=fineGrained",
    settingsConfig: {
      name: "Hugging Face",
      // OpenAI Chat 端点 base 为 https://router.huggingface.co/v1
      //（huggingface.co/docs/inference-providers/integrations/pi，2026-10-14
      // 核对），Bearer 鉴权，不加 compat（同 Novita 等聚合平台）。上游钉
      // :baseten（同 Claude Code 预设）；公开 /v1/models 对 Baseten 的同日声明
      // 窗口均为 1048576，目录里记为 1000000，故覆盖。DeepSeek 2026-10-25 起
      // 只留 V4.1 Flash 1017（Pro 贵且效果不如 Flash）
      baseUrl: "https://router.huggingface.co/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("zai/glm-5.3", { id: "zai-org/GLM-5.3:baseten" }),
        piModel("zai/glm-5.3-flash", { id: "zai-org/GLM-5.3-Flash:baseten" }),
        piModel("moonshotai/kimi-k3", { id: "moonshotai/Kimi-K3:baseten" }),
        piModel("deepseek/deepseek-flash", {
          id: "deepseek-ai/DeepSeek-V4.1-Flash-1017:baseten",
          name: "DeepSeek V4.1 Flash 1017",
          contextWindow: 1_048_576,
          maxTokens: 262_144,
        }),
      ],
    },
    category: "aggregator",
    icon: "huggingface",
  },
  {
    name: "Microsoft Foundry",
    providerKey: "cc-switch-microsoft-foundry",
    websiteUrl: "https://azure.microsoft.com/en-us/products/ai-foundry",
    apiKeyUrl: "https://ai.azure.com/",
    settingsConfig: {
      name: "Microsoft Foundry",
      // 同 Claude Code 预设：Anthropic 端点 base 为 https://<资源名>.services.ai.azure.com/
      // anthropic、不带 /v1，API Key 发 x-api-key（learn.microsoft.com/en-us/azure/
      // foundry/foundry-models/how-to/use-foundry-models-claude，2026-10-14 核对）；
      // pi-ai 对普通 Key 走 Anthropic SDK 的 apiKey，发的正是 x-api-key。Pi 内置的
      // azure-openai-responses 只管 GPT，Claude 须自定义节点。资源名用字面占位符；
      // 模型 ID 填默认部署名，自定义了须同步改。Haiku 5.5 为 1M / 128K、支持思考
      //（learn.microsoft.com/en-us/azure/foundry/foundry-models/concepts/
      // claude-models 同日），目录里原先没有，已补
      baseUrl: "https://YOUR_RESOURCE_NAME.services.ai.azure.com/anthropic",
      api: "anthropic-messages",
      apiKey: "",
      models: claude55Models(),
    },
    category: "cloud_provider",
    icon: "azure",
    iconColor: "#0078D4",
  },
  {
    name: "PIPELLM",
    providerKey: "cc-switch-pipellm",
    websiteUrl: "https://code.pipellm.ai",
    apiKeyUrl: "https://code.pipellm.ai/login?ref=uvw650za",
    settingsConfig: {
      name: "PIPELLM",
      baseUrl: "https://cc-api.pipellm.ai",
      api: "anthropic-messages",
      apiKey: "",
      models: claude55Models(),
    },
    category: "aggregator",
    icon: "pipellm",
  },
  {
    name: "AICodeWith",
    providerKey: "cc-switch-aicode-with",
    websiteUrl: "https://aicodewith.ai",
    apiKeyUrl: "https://aicodewith.ai/login?tab=register",
    settingsConfig: {
      name: "AICodeWith",
      baseUrl: "https://api.aicodewith.ai/v1",
      api: "openai-responses",
      apiKey: "",
      models: gpt6Models(),
    },
    category: "aggregator",
    icon: "aicodewith",
    iconColor: "#3A3B40",
  },
  {
    name: "E-FlowCode",
    providerKey: "cc-switch-e-flow-code",
    websiteUrl: "https://e-flowcode.cc",
    apiKeyUrl: "https://e-flowcode.cc",
    settingsConfig: {
      name: "E-FlowCode",
      baseUrl: "https://e-flowcode.cc/v1",
      api: "openai-responses",
      apiKey: "",
      models: gpt6Models(),
    },
    category: "third_party",
    icon: "eflowcode",
    iconColor: "#000000",
  },
  {
    name: "AWS Bedrock",
    providerKey: "cc-switch-aws-bedrock",
    websiteUrl: "https://aws.amazon.com/bedrock/",
    settingsConfig: {
      name: "AWS Bedrock",
      baseUrl: "https://bedrock-runtime.us-east-1.amazonaws.com",
      api: "bedrock-converse-stream",
      apiKey: "",
      models: [
        piModel("anthropic/claude-opus-5", {
          id: "global.anthropic.claude-opus-5",
          thinkingProfile: "xhighAndMax",
        }),
        piModel("anthropic/claude-sonnet-5", {
          id: "global.anthropic.claude-sonnet-5",
          thinkingProfile: "xhighAndMax",
        }),
        piModel("anthropic/claude-haiku-4.5-20251001", {
          id: "global.anthropic.claude-haiku-4-5-20251001-v1:0",
        }),
        piModel("amazon/nova-pro", {
          id: "us.amazon.nova-pro-v1:0",
        }),
        piModel("meta/llama-4-maverick", {
          id: "us.meta.llama4-maverick-17b-instruct-v1:0",
        }),
        piModel("deepseek/deepseek-r1", {
          id: "us.deepseek.r1-v1:0",
        }),
      ],
    },
    category: "cloud_provider",
    icon: "aws",
    iconColor: "#FF9900",
  },
  // ===== 腾讯云 Token Plan（订阅套餐，产品线 1823/1300）=====
  // 与 claude/codex/opencode/hermes/openclaw 六 app 的腾讯预设同源：
  // 个人版国内走 api.lkeap.cloud.tencent.com/plan，其余走 tencentmaas.com/plan
  // 域族；两站 Key 不互通，双地域候选（国内→新加坡、国际→广州）仅在企业
  // 套餐存在。Pi 预设只携带默认地域 baseUrl（PiProviderPreset 无
  // endpointCandidates 字段），需要第二地域的用户在 UI 中手动改 baseUrl。
  {
    name: "Tencent Token Plan",
    family: "tencent",
    planKey: "tokenPlan",
    regionKey: "cn",
    providerKey: "cc-switch-tencent-token-plan",
    websiteUrl: "https://cloud.tencent.com/product/tokenhub",
    apiKeyUrl: "https://console.cloud.tencent.com/tokenhub/tokenplan",
    settingsConfig: {
      name: "Tencent Token Plan",
      baseUrl: "https://api.lkeap.cloud.tencent.com/plan/v3",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("tencent/tokenplan-auto", { id: "tc-code-latest" }),
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek-v4-flash-202605",
            name: "DeepSeek V4 Flash Official",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
        piModel("minimax/minimax-m2.7", { id: "minimax-m2.7" }),
        piModel("zai/glm-5", { id: "glm-5" }),
        piModel("zai/glm-5.1", { id: "glm-5.1" }),
        piModel("zai/glm-5.2", { id: "glm-5.2" }),
        piModel("tencent/hy3", { id: "hy3" }),
        piModel("tencent/hy3-preview", { id: "hy3-preview" }),
      ],
    },
    category: "cn_official",
    icon: "tencent",
    iconColor: "#00A4FF",
  },
  {
    name: "Tencent Token Plan (Intl)",
    family: "tencent",
    planKey: "tokenPlan",
    regionKey: "intl",
    providerKey: "cc-switch-tencent-token-plan-intl",
    websiteUrl: "https://www.tencentcloud.com/products/tokenhub",
    apiKeyUrl: "https://console.tencentcloud.com/tokenhub/tokenplan",
    settingsConfig: {
      name: "Tencent Token Plan (Intl)",
      baseUrl: "https://tokenhub-intl.tencentcloudmaas.com/plan/v3",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("tencent/tokenplan-auto", { id: "auto" }),
        piModel("zai/glm-5.2", { id: "glm-5.2" }),
        piModel("moonshotai/kimi-k2.6", { id: "kimi-k2.6" }),
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek-v4-flash-202605",
            name: "DeepSeek V4 Flash Official",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
        piModel("minimax/minimax-m3", { id: "minimax-m3" }),
      ],
    },
    category: "cn_official",
    icon: "tencent",
    iconColor: "#00A4FF",
  },
  {
    name: "Tencent Token Plan Enterprise Pro",
    family: "tencent",
    planKey: "enterprisePro",
    regionKey: "cn",
    providerKey: "cc-switch-tencent-token-plan-enterprise-pro",
    websiteUrl: "https://cloud.tencent.com/product/tokenhub",
    apiKeyUrl: "https://console.cloud.tencent.com/tokenhub/tokenplan-e",
    settingsConfig: {
      name: "Tencent Token Plan Enterprise Pro",
      baseUrl: "https://tokenhub.tencentmaas.com/plan/v3",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("tencent/tokenplan-auto", { id: "auto" }),
        piModel("zai/glm-5.3", { id: "glm-5.3" }),
        piModel("zai/glm-5.2", { id: "glm-5.2" }),
        piModel("zai/glm-5", { id: "glm-5" }),
        piModel("zai/glm-5.1", { id: "glm-5.1" }),
        piModel("zai/glm-5-turbo", { id: "glm-5-turbo" }),
        piModel("moonshotai/kimi-k2.7-code", {
          id: "kimi-k2.7-code",
          thinkingProfile: "offUnsupported",
        }),
        piModel("moonshotai/kimi-k2.7-code-highspeed", {
          id: "kimi-k2.7-code-highspeed",
          thinkingProfile: "offUnsupported",
        }),
        piModel("moonshotai/kimi-k2.6", { id: "kimi-k2.6" }),
        piModel("minimax/minimax-m3", { id: "minimax-m3" }),
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek-v4-flash",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek-v4-flash-0731",
            name: "DeepSeek V4 Flash 0731 GA",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek-v4-flash-202605",
            name: "DeepSeek V4 Flash Official",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
      ],
    },
    category: "cn_official",
    icon: "tencent",
    iconColor: "#00A4FF",
  },
  {
    name: "Tencent Token Plan Enterprise Pro (Intl)",
    family: "tencent",
    planKey: "enterprisePro",
    regionKey: "intl",
    providerKey: "cc-switch-tencent-token-plan-enterprise-pro-intl",
    websiteUrl: "https://www.tencentcloud.com/products/tokenhub",
    apiKeyUrl: "https://console.tencentcloud.com/tokenhub/tokenplan-e",
    settingsConfig: {
      name: "Tencent Token Plan Enterprise Pro (Intl)",
      baseUrl: "https://tokenhub-intl.tencentcloudmaas.com/plan/v3",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("tencent/tokenplan-auto", { id: "auto" }),
        piModel("zai/glm-5.3", { id: "glm-5.3" }),
        piModel("zai/glm-5.2", { id: "glm-5.2" }),
        piModel("minimax/minimax-m3", { id: "minimax-m3" }),
        piModel("moonshotai/kimi-k2.7-code", {
          id: "kimi-k2.7-code",
          thinkingProfile: "offUnsupported",
        }),
        piModel("moonshotai/kimi-k2.7-code-highspeed", {
          id: "kimi-k2.7-code-highspeed",
          thinkingProfile: "offUnsupported",
        }),
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek-v4-flash",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek-v4-flash-0731",
            name: "DeepSeek V4 Flash 0731 GA",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek-v4-flash-202605",
            name: "DeepSeek V4 Flash Official",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
      ],
    },
    category: "cn_official",
    icon: "tencent",
    iconColor: "#00A4FF",
  },
  {
    name: "Tencent Token Plan Enterprise Lite",
    family: "tencent",
    planKey: "enterpriseLite",
    regionKey: "cn",
    providerKey: "cc-switch-tencent-token-plan-enterprise-lite",
    websiteUrl: "https://cloud.tencent.com/product/tokenhub",
    apiKeyUrl: "https://console.cloud.tencent.com/tokenhub/tokenplan-e",
    settingsConfig: {
      name: "Tencent Token Plan Enterprise Lite",
      baseUrl: "https://tokenhub.tencentmaas.com/plan/v3",
      api: "openai-completions",
      apiKey: "",
      models: [piModel("tencent/tokenplan-auto", { id: "auto" })],
    },
    category: "cn_official",
    icon: "tencent",
    iconColor: "#00A4FF",
  },
  {
    name: "Tencent Token Plan Enterprise Lite (Intl)",
    family: "tencent",
    planKey: "enterpriseLite",
    regionKey: "intl",
    providerKey: "cc-switch-tencent-token-plan-enterprise-lite-intl",
    websiteUrl: "https://www.tencentcloud.com/products/tokenhub",
    apiKeyUrl: "https://console.tencentcloud.com/tokenhub/tokenplan-e",
    settingsConfig: {
      name: "Tencent Token Plan Enterprise Lite (Intl)",
      baseUrl: "https://tokenhub-intl.tencentcloudmaas.com/plan/v3",
      api: "openai-completions",
      apiKey: "",
      models: [piModel("tencent/tokenplan-auto", { id: "auto" })],
    },
    category: "cn_official",
    icon: "tencent",
    iconColor: "#00A4FF",
  },
  // ===== 腾讯云 TokenHub（按量付费 API 市场，产品线 1823/1300，/v1 端点）=====
  // 与 Token Plan 订阅线（/plan 端点）是两条独立产品线：Key 不互通、端点不同。
  // 模型清单取自官方「语言模型」列表（国内 130051 / 国际 78934），只收录支持
  // Function Calling 的通用语言模型；翻译（hy-mt2）、角色扮演（hy-role）等
  // 专用模型不收录（无法用于编码 agent）。
  {
    name: "Tencent TokenHub",
    family: "tencent",
    planKey: "payg",
    regionKey: "cn",
    providerKey: "cc-switch-tencent-tokenhub",
    websiteUrl: "https://cloud.tencent.com/product/tokenhub",
    apiKeyUrl: "https://console.cloud.tencent.com/tokenhub/apikey",
    settingsConfig: {
      name: "Tencent TokenHub",
      baseUrl: "https://tokenhub.tencentmaas.com/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("tencent/hy4-preview", { id: "hy4-preview" }),
        piModel("tencent/hy3", { id: "hy3" }),
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek-v4-flash-202605",
            name: "DeepSeek V4 Flash Official",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
        {
          ...piModel("deepseek/deepseek-v4-flash-vision-exp", {
            id: "deepseek/deepseek-v4-flash-vision-exp",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek-v4-flash-0731",
            name: "DeepSeek V4 Flash 0731 GA",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek-v4-flash",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
        piModel("zai/glm-5.3-flash", { id: "glm-5.3-flash" }),
        piModel("zai/glm-5.3", { id: "glm-5.3" }),
        piModel("zai/glm-5.2", { id: "glm-5.2" }),
        piModel("zai/glm-5.1", { id: "glm-5.1" }),
        piModel("zai/glm-5v-turbo", { id: "glm-5v-turbo" }),
        piModel("zai/glm-5-turbo", { id: "glm-5-turbo" }),
        piModel("zai/glm-5", { id: "glm-5" }),
        piModel("moonshotai/kimi-k2.7-code-highspeed", {
          id: "kimi-k2.7-code-highspeed",
          thinkingProfile: "offUnsupported",
        }),
        piModel("moonshotai/kimi-k3", { id: "kimi-k3" }),
        piModel("moonshotai/kimi-k2.7-code", {
          id: "kimi-k2.7-code",
          thinkingProfile: "offUnsupported",
        }),
        piModel("moonshotai/kimi-k2.6", { id: "kimi-k2.6" }),
        piModel("moonshotai/kimi-k2.5", { id: "kimi-k2.5" }),
        piModel("minimax/minimax-m3", { id: "minimax-m3" }),
        piModel("minimax/minimax-m2.7", { id: "minimax-m2.7" }),
        piModel("xiaomi/mimo-v2.5-pro", { id: "mimo-v2.5-pro" }),
      ],
    },
    category: "cn_official",
    icon: "tencent",
    iconColor: "#00A4FF",
  },
  {
    name: "Tencent TokenHub (Intl)",
    family: "tencent",
    planKey: "payg",
    regionKey: "intl",
    providerKey: "cc-switch-tencent-tokenhub-intl",
    websiteUrl: "https://www.tencentcloud.com/products/tokenhub",
    apiKeyUrl: "https://console.tencentcloud.com/tokenhub/apikey",
    settingsConfig: {
      name: "Tencent TokenHub (Intl)",
      baseUrl: "https://tokenhub-intl.tencentcloudmaas.com/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        piModel("tencent/hy4-preview", { id: "hy4-preview" }),
        piModel("tencent/hy3", { id: "hy3" }),
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek-v4-flash-202605",
            name: "DeepSeek V4 Flash Official",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
        {
          ...piModel("deepseek/deepseek-v4-flash-vision-exp", {
            id: "deepseek/deepseek-v4-flash-vision-exp",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek-v4-flash-0731",
            name: "DeepSeek V4 Flash 0731 GA",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
        {
          ...piModel("deepseek/deepseek-v4-flash", {
            id: "deepseek-v4-flash",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
        {
          ...piModel("deepseek/deepseek-v3.2", {
            id: "deepseek-v3.2",
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...TENCENT_DEEPSEEK_THINKING_COMPAT },
        },
        piModel("zai/glm-5.3", { id: "glm-5.3" }),
        piModel("zai/glm-5.3-flash", { id: "glm-5.3-flash" }),
        piModel("zai/glm-5.2", { id: "glm-5.2" }),
        piModel("zai/glm-5", { id: "glm-5" }),
        piModel("zai/glm-5-turbo", { id: "glm-5-turbo" }),
        piModel("zai/glm-5v-turbo", { id: "glm-5v-turbo" }),
        piModel("zai/glm-5.1", { id: "glm-5.1" }),
        piModel("moonshotai/kimi-k3", { id: "kimi-k3" }),
        piModel("moonshotai/kimi-k2.7-code-highspeed", {
          id: "kimi-k2.7-code-highspeed",
          thinkingProfile: "offUnsupported",
        }),
        piModel("moonshotai/kimi-k2.7-code", {
          id: "kimi-k2.7-code",
          thinkingProfile: "offUnsupported",
        }),
        piModel("moonshotai/kimi-k2.6", { id: "kimi-k2.6" }),
        piModel("moonshotai/kimi-k2.5", { id: "kimi-k2.5" }),
        piModel("minimax/minimax-m3", { id: "minimax-m3" }),
        piModel("minimax/minimax-m2.7", { id: "minimax-m2.7" }),
        piModel("xiaomi/mimo-v2.5-pro", { id: "mimo-v2.5-pro" }),
      ],
    },
    category: "cn_official",
    icon: "tencent",
    iconColor: "#00A4FF",
  },
  {
    name: "Tu-zi",
    nameKey: "providerForm.presets.tuzi",
    providerKey: "cc-switch-tuzi",
    websiteUrl: "https://api.tu-zi.com",
    apiKeyUrl: "https://api.tu-zi.com/token",
    settingsConfig: {
      name: "Tu-zi",
      baseUrl: "https://api.tu-zi.com",
      api: "anthropic-messages",
      apiKey: "",
      models: runApiModels(),
    },
    category: "aggregator",
    icon: "tuzi",
  },
  {
    name: "模力方舟",
    providerKey: "cc-switch-moark",
    websiteUrl: "https://moark.com",
    apiKeyUrl: "https://moark.com/dashboard/tokens",
    settingsConfig: {
      name: "模力方舟",
      baseUrl: "https://api.moark.com/v1",
      api: "openai-completions",
      apiKey: "",
      // 聚合网关，上游思考档位语义未逐一核对，交给 Pi 原生默认行为（{}）
      models: [
        piModel("deepseek/deepseek-flash", {
          id: "deepseek-v4.1-flash",
        }),
        piModel("zai/glm-5.3", { id: "GLM-5.3" }),
        piModel("zai/glm-5.3-flash", { id: "GLM-5.3-Flash" }),
        piModel("moonshotai/kimi-k3.1-pro", { id: "kimi-k3.1-pro" }),
        piModel("qwen/qwen3.8-max", { id: "qwen3.8-max" }),
        piModel("qwen/qwen3.8-flash", { id: "qwen3.8-flash" }),
        piModel("minimax/minimax-m3", { id: "MiniMax-M3" }),
        piModel("stepfun/step-3.7-flash", { id: "Step-3.7-Flash" }),
      ],
    },
    category: "aggregator",
    icon: "moark",
  },
  {
    name: "SoruxGPT",
    providerKey: "cc-switch-sorux-gpt",
    websiteUrl: "https://ai.soruxgpt.com",
    apiKeyUrl: "https://ai.soruxgpt.com/console/token",
    settingsConfig: {
      name: "SoruxGPT",
      baseUrl: "https://ai.soruxgpt.com",
      api: "anthropic-messages",
      apiKey: "",
      models: openModelModels(),
    },
    category: "aggregator",
    icon: "soruxgpt",
  },
  {
    name: "IKunCode",
    providerKey: "cc-switch-ikun-code",
    websiteUrl: "https://api.ikuncode.ai",
    apiKeyUrl: "https://api.ikuncode.ai/console/token",
    settingsConfig: {
      name: "IKunCode",
      baseUrl: "https://api.ikuncode.ai",
      api: "anthropic-messages",
      apiKey: "",
      models: openModelModels(),
    },
    category: "aggregator",
    icon: "ikuncode",
  },
  {
    name: "RunToken",
    providerKey: "cc-switch-run-token",
    websiteUrl: "https://www.runtoken.ai",
    apiKeyUrl: "https://www.runtoken.ai/console/token",
    settingsConfig: {
      name: "RunToken",
      baseUrl: "https://www.runtoken.ai",
      api: "anthropic-messages",
      apiKey: "",
      models: openModelModels(),
    },
    category: "aggregator",
    icon: "runtoken",
  },
  {
    name: "BotCF",
    providerKey: "cc-switch-bot-cf",
    websiteUrl: "https://botcf.com",
    apiKeyUrl: "https://botcf.com/console/token",
    settingsConfig: {
      name: "BotCF",
      baseUrl: "https://botcf.com",
      api: "anthropic-messages",
      apiKey: "",
      models: openModelModels(),
    },
    category: "aggregator",
    icon: "botcf",
  },
  {
    name: "YYLX",
    nameKey: "providerForm.presets.yylx",
    providerKey: "cc-switch-yylx",
    websiteUrl: "https://yylx.io",
    apiKeyUrl: "https://app.yylx.io/keys",
    settingsConfig: {
      name: "YYLX",
      baseUrl: "https://app.yylx.io",
      api: "anthropic-messages",
      apiKey: "",
      models: openModelModels(),
    },
    category: "aggregator",
    icon: "yylx",
  },
  {
    name: "TokenFlux",
    providerKey: "cc-switch-token-flux",
    websiteUrl: "https://tokenflux.com",
    apiKeyUrl: "https://tokenflux.com/keys",
    settingsConfig: {
      name: "TokenFlux",
      baseUrl: "https://tokenflux.com",
      api: "anthropic-messages",
      apiKey: "",
      models: openModelModels(),
    },
    category: "aggregator",
    icon: "tokenflux",
  },
  {
    name: "NekoCode",
    providerKey: "cc-switch-neko-code",
    websiteUrl: "https://nekoapi.ai",
    apiKeyUrl: "https://nekoapi.ai/token",
    settingsConfig: {
      name: "NekoCode",
      baseUrl: "https://nekoapi.ai",
      api: "anthropic-messages",
      apiKey: "",
      headers: {
        "User-Agent": "claude-cli/2.1.161 (external, cli)",
      },
      models: [
        piModel("anthropic/claude-opus-5.5", { id: "claude-opus-5-5" }),
        piModel("anthropic/claude-sonnet-5.5", { id: "claude-sonnet-5-5" }),
        piModel("anthropic/claude-haiku-5.5", {
          id: "claude-haiku-5-5",
        }),
      ],
    },
    category: "aggregator",
    icon: "nekocode",
  },
  {
    name: "AIComing",
    providerKey: "cc-switch-aicoming",
    websiteUrl: "https://aicoming.top",
    apiKeyUrl: "https://aicoming.top/console#keys",
    settingsConfig: {
      name: "AIComing",
      baseUrl: "https://api.aicoming.top",
      api: "anthropic-messages",
      apiKey: "",
      models: openModelModels(),
    },
    category: "aggregator",
    icon: "aicoming",
  },
  {
    name: "OpenKodo",
    providerKey: "cc-switch-openkodo",
    websiteUrl: "https://openkodo.ai",
    apiKeyUrl: "https://openkodo.ai/dashboard/keys",
    // 文档 openkodo.ai/docs/api：Chat Completions 走 /v1。只列 Lite 起每档套餐都含的
    // 型号，窗口与最大输出取 api.openkodo.ai/api/public/models（2026-12-16），Lite 真 Key 实测通过（2026-12-16）
    // 档位同该接口的 reasoning_efforts；thinking 字段按文档会原样转给上游
    settingsConfig: {
      name: "OpenKodo",
      baseUrl: "https://api.openkodo.ai/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        {
          ...piModel("deepseek/deepseek-flash", {
            id: "deepseek-v4.1-flash-1214",
            maxTokens: 65_536,
            thinkingProfile: "deepseekV4",
          }),
          compat: { ...DEEPSEEK_THINKING_COMPAT },
        },
        piModel("zai/glm-5.3", {
          id: "glm-5.3",
          contextWindow: 1_000_000,
          thinkingProfile: "lowMediumHighOnly",
        }),
        piModel("zai/glm-5.3-flash", {
          id: "glm-5.3-flash",
          contextWindow: 1_000_000,
          thinkingProfile: "lowMediumHighOnly",
        }),
      ],
    },
    category: "third_party",
    icon: "openkodo",
  },
  {
    name: "OpenDesign",
    providerKey: "cc-switch-opendesign",
    websiteUrl: "https://open-design.ai",
    apiKeyUrl: "https://open-design.ai/cloud/api-keys",
    // 型号页 router.open-design.ai/models/<型号>：Chat Completions 走 /v1。只列最低档 Go 就含的
    // 型号，窗口与最大输出取自型号页（2026-12-18），未经 Key 实测
    // 思考只写明支持 reasoning_effort，故不发 DeepSeek 的 thinking 字段；M4 没写明档位，不发强度
    settingsConfig: {
      name: "OpenDesign",
      baseUrl: "https://amr-link.open-design.ai/v1",
      api: "openai-completions",
      apiKey: "",
      models: [
        {
          ...piModel("deepseek/deepseek-flash", {
            id: "deepseek-v4.1-flash",
            name: "DeepSeek V4.1 Flash",
            maxTokens: 393_216,
            thinkingProfile: "deepseekV4",
          }),
          compat: {
            ...OPENAI_COMPLETIONS_COMPAT,
            requiresReasoningContentOnAssistantMessages: true,
          },
        },
        piModel("zai/glm-5.3-flash", {
          id: "glm-5.3-flash",
          contextWindow: 1_000_000,
          thinkingProfile: "lowMediumHighOnly",
        }),
        {
          ...piModel("minimax/minimax-m4", {
            id: "minimax-m4",
            input: ["text"],
            maxTokens: 32_000,
          }),
          compat: {
            ...OPENAI_COMPLETIONS_COMPAT,
            supportsReasoningEffort: false,
          },
        },
      ],
    },
    category: "third_party",
    icon: "opendesign",
  },
];

function materializeVerifiedThinkingProfiles(
  preset: PiProviderPreset,
): PiProviderPreset {
  return {
    ...preset,
    settingsConfig: {
      ...preset.settingsConfig,
      models: preset.settingsConfig.models.map((model) => {
        const reference = getPiModelCatalogReference(model);
        if (!reference) return model;
        const resolved = reference.presetThinkingProfileId
          ? getPiThinkingProfile(reference.presetThinkingProfileId)
          : resolvePiThinkingProfile({
              catalogKey: reference.catalogKey,
              api: preset.settingsConfig.api,
            });
        return {
          ...model,
          ...(model.reasoning ? { thinkingLevelMap: resolved?.map ?? {} } : {}),
          ...(resolved?.modelCompat
            ? {
                compat: {
                  ...model.compat,
                  ...resolved.modelCompat,
                },
              }
            : {}),
        };
      }),
    },
  };
}

export const piProviderPresets = piProviderPresetDefinitions.map(
  materializeVerifiedThinkingProfiles,
);

/**
 * Pi 预设键带 `cc-switch-`，是为了不遮蔽 pi-ai 的内置供应商（`groq`、`mistral`…）。
 * 自定义供应商和内置供应商不共用命名空间的客户端（MiniMax Code、Kimi Code、Qoder、
 * Copilot）用这个去掉前缀，选择器里显示得短一些；Oh My Pi、DSH 底层也是 pi-ai，保留前缀。
 */
export function withoutPiKeyPrefix(providerKey: string): string {
  return providerKey.replace(/^cc-switch-/, "");
}
