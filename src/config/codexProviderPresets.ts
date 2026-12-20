/**
 * Codex 预设供应商配置模板
 */
import { ProviderCategory } from "../types";
import type {
  CodexApiFormat,
  CodexCatalogModel,
  CodexChatReasoning,
  PromptCacheRoutingMode,
} from "../types";
import type { PresetTheme } from "./claudeProviderPresets";
import type { PresetFamilyFields } from "./presetFamilies";

// MiMo 官方 Codex 目录的系统提示词。
// https://mimo.mi.com/docs/tokenplan/integration/codex-configuration
const MIMO_CODEX_BASE_INSTRUCTIONS =
  "You are MiMo, an AI assistant developed by Xiaomi. Today's date: {date} {week}. Your knowledge cutoff date is December 2024.";

export interface CodexProviderPreset extends PresetFamilyFields {
  name: string;
  nameKey?: string; // i18n key for localized display name
  websiteUrl: string;
  // 第三方供应商可提供单独的获取 API Key 链接
  apiKeyUrl?: string;
  auth: Record<string, any>; // 将写入 ~/.codex/auth.json
  config: string; // 将写入 ~/.codex/config.toml（TOML 字符串）
  isOfficial?: boolean; // 标识是否为官方预设
  isPartner?: boolean; // 标识是否为商业合作伙伴
  primePartner?: boolean; // 旧版的置顶合作伙伴标记；v7 起界面不再读取，新预设不写
  partnerPromotionKey?: string; // 合作伙伴促销信息的 i18n key
  category?: ProviderCategory; // 新增：分类
  isCustomTemplate?: boolean; // 标识是否为自定义模板
  // 新增：请求地址候选列表（用于地址管理/测速）
  endpointCandidates?: string[];
  // 新增：视觉主题配置
  theme?: PresetTheme;
  // 图标配置
  icon?: string; // 图标名称
  iconColor?: string; // 图标颜色
  // Codex API 格式
  apiFormat?: CodexApiFormat;
  // 仅用于区分托管认证来源；各 OAuth provider 的认证流程彼此独立。
  providerType?: "codex_oauth" | "xai_oauth" | "github_copilot";
  // OAuth 预设：隐藏 API Key 输入，保存前要求已登录托管账号
  requiresOAuth?: boolean;
  // Codex Chat 本地路由模式下的模型目录
  modelCatalog?: CodexCatalogModel[];
  // Codex Responses -> Chat Completions reasoning capability defaults
  codexChatReasoning?: CodexChatReasoning;
  // Session-based prompt-cache routing override for Chat Completions upstreams
  promptCacheRouting?: PromptCacheRoutingMode;
  // 是否在 UI 中隐藏该预设（预设仍存在，仅不在列表中显示）
  hidden?: boolean;
}

/**
 * 生成第三方供应商的 auth.json
 */
export function generateThirdPartyAuth(apiKey: string): Record<string, any> {
  return {
    OPENAI_API_KEY: apiKey || "",
  };
}

/**
 * 生成第三方供应商的 config.toml
 */
export function generateThirdPartyConfig(
  providerName: string,
  baseUrl: string,
  modelName = "gpt-5.6-sol",
  options?: {
    // 托管 OAuth 预设（requiresOAuth 卡）必须传 false：这类卡无静态 key，
    // requires_openai_auth = true 会被后端 keyless 安全闸拒绝切换
    // （provider.codex.config.official_auth_fallback）。
    requiresOpenAiAuth?: boolean;
    reasoningEffort?: string;
  },
): string {
  const tomlString = (value: string) => JSON.stringify(value);
  const requiresOpenAiAuth = options?.requiresOpenAiAuth ?? true;

  return `model_provider = "custom"
model = ${tomlString(modelName)}
model_reasoning_effort = ${tomlString(options?.reasoningEffort ?? "high")}

[model_providers.custom]
name = ${tomlString(providerName)}
base_url = ${tomlString(baseUrl)}
wire_api = "responses"
requires_openai_auth = ${requiresOpenAiAuth}`;
}

function modelCatalog(
  models: Array<
    | string
    | {
        model: string;
        displayName?: string;
        contextWindow?: number;
        // Native Responses (direct) overrides for the generated
        // model-catalogs.json. Omitted input modalities are inferred by the
        // backend: confirmed text-only models stay text-only; everything else
        // defaults to text+image.
        supportsParallelToolCalls?: boolean;
        inputModalities?: string[];
        // Vendor's OFFICIAL base_instructions; omit to inherit the neutral
        // template default. Required by Codex, so the backend always emits one.
        baseInstructions?: string;
        // Reasoning efforts the vendor's endpoint actually accepts (subset of
        // none/minimal/low/medium/high/xhigh/max/ultra). Omit to keep the
        // template's conservative none/high default. Pre-filled from official
        // vendor docs; users can still edit per provider in the form.
        reasoningLevels?: string[];
        defaultReasoningLevel?: string;
      }
  >,
): CodexCatalogModel[] {
  return models.map((entry) =>
    typeof entry === "string"
      ? { model: entry }
      : {
          model: entry.model,
          displayName: entry.displayName,
          contextWindow: entry.contextWindow,
          supportsParallelToolCalls: entry.supportsParallelToolCalls,
          inputModalities: entry.inputModalities,
          baseInstructions: entry.baseInstructions,
          reasoningLevels: entry.reasoningLevels,
          defaultReasoningLevel: entry.defaultReasoningLevel,
        },
  );
}

// Model lists that several presets share, each named after the first preset
// that uses it. Every call builds fresh objects, so presets never share state.
const stepFunApiModels = (): CodexCatalogModel[] =>
  modelCatalog([
    // 2026-12-18：Step 5 正式版，1M 窗口；Responses 参考页列出 step-5，effort 五档，
    // 日常推荐 high（platform.stepfun.com/docs/zh/guides/models/step-5）
    {
      model: "step-5",
      displayName: "Step 5",
      contextWindow: 1000000,
      inputModalities: ["text", "image"],
      reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
      defaultReasoningLevel: "high",
    },
    {
      model: "step-3.7-flash",
      displayName: "Step 3.7 Flash",
      contextWindow: 262144,
      inputModalities: ["text", "image"],
      reasoningLevels: ["low", "medium", "high"],
      defaultReasoningLevel: "high",
    },
  ]);

const stepFunModels = (): CodexCatalogModel[] =>
  modelCatalog([
    // 档位照抄官方两站模型页与 reasoning 指南（2026-08-15 盘点）：
    // 3.7-flash 三档默认 medium、2603 两档；无后缀 3.5-flash 官方未暴露
    // effort，不填。全系无关思考形态，none 一律不列。effort 下发由后端
    // 按模型推断（2603=low_high 收敛、3.7=passthrough），预设不加
    // codexChatReasoning——显式声明是 provider 级会丢 per-model 门控。
    // step-5（2026-12-18）五档、日常推荐 high，后端同样按 passthrough 下发
    {
      model: "step-5",
      displayName: "Step 5",
      contextWindow: 1000000,
      inputModalities: ["text", "image"],
      reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
      defaultReasoningLevel: "high",
    },
    {
      model: "step-3.7-flash",
      displayName: "Step 3.7 Flash",
      contextWindow: 262144,
      reasoningLevels: ["low", "medium", "high"],
    },
    {
      model: "step-3.5-flash-2603",
      displayName: "Step 3.5 Flash 2603",
      contextWindow: 262144,
      reasoningLevels: ["low", "high"],
    },
    {
      model: "step-3.5-flash",
      displayName: "Step 3.5 Flash",
      contextWindow: 262144,
    },
  ]);

const streamLakeModels = (): CodexCatalogModel[] =>
  modelCatalog([
    {
      model: "kat-coder-pro-v2.5",
      displayName: "KAT-Coder Pro V2.5",
      contextWindow: 262144,
      inputModalities: ["text"],
      reasoningLevels: ["high"],
    },
  ]);

const miniMaxPaygModelEntries = [
  {
    model: "MiniMax-M4",
    displayName: "MiniMax-M4",
    contextWindow: 1000000,
    reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
    defaultReasoningLevel: "max",
    supportsParallelToolCalls: true,
    inputModalities: ["text", "image"],
    baseInstructions:
      "You are Codex, a coding agent based on MiniMax-M4. You and the user share the same workspace and collaborate to achieve the user's goals.",
  },
  {
    model: "MiniMax-M3.1-Flash",
    displayName: "MiniMax-M3.1-Flash",
    contextWindow: 1000000,
    reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
    supportsParallelToolCalls: true,
    inputModalities: ["text", "image"],
    baseInstructions:
      "You are Codex, a coding agent based on MiniMax-M3.1-Flash. You and the user share the same workspace and collaborate to achieve the user's goals.",
  },
];

const miniMaxPaygModels = (): CodexCatalogModel[] =>
  modelCatalog(miniMaxPaygModelEntries);

const miniMaxPlanModels = (): CodexCatalogModel[] =>
  modelCatalog([
    ...miniMaxPaygModelEntries,
    {
      model: "DeepSeek-Flash",
      displayName: "DeepSeek-Flash",
      contextWindow: 1000000,
      reasoningLevels: ["none", "low", "medium", "high", "xhigh", "max"],
      defaultReasoningLevel: "max",
      supportsParallelToolCalls: true,
      inputModalities: ["text", "image"],
      baseInstructions:
        "You are Codex, a coding agent based on DeepSeek-Flash. You and the user share the same workspace and collaborate to achieve the user's goals.",
    },
  ]);

export const codexProviderPresets: CodexProviderPreset[] = [
  {
    name: "OpenAI Official",
    websiteUrl: "https://chatgpt.com/codex",
    isOfficial: true,
    category: "official",
    providerType: "codex_oauth",
    auth: {},
    config: ``,
    theme: {
      icon: "codex",
      backgroundColor: "#1F2937", // gray-800
      textColor: "#FFFFFF",
    },
    icon: "openai",
    iconColor: "#00A67E",
  },
  {
    name: "GitHub Copilot",
    websiteUrl: "https://github.com/features/copilot",
    auth: {},
    // Codex talks Responses to the local proxy. The proxy selects Copilot's
    // native Responses or Chat Completions transport from model capabilities.
    config: generateThirdPartyConfig(
      "github-copilot",
      "https://api.githubcopilot.com",
      "gpt-6-astra",
      { requiresOpenAiAuth: false },
    ),
    endpointCandidates: ["https://api.githubcopilot.com"],
    providerType: "github_copilot",
    requiresOAuth: true,
    // Image modalities come from live Copilot capabilities; otherwise infer them.
    modelCatalog: modelCatalog([
      {
        model: "gpt-6-astra",
        displayName: "GPT-6 Astra",
        contextWindow: 272000,
        reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
        supportsParallelToolCalls: true,
      },
      {
        model: "gpt-5.6-sol",
        displayName: "GPT-5.6 Sol",
        contextWindow: 272000,
        reasoningLevels: ["none", "low", "medium", "high", "xhigh", "max"],
        supportsParallelToolCalls: true,
      },
      {
        model: "gpt-5.6-terra",
        displayName: "GPT-5.6 Terra",
        contextWindow: 272000,
        reasoningLevels: ["none", "low", "medium", "high", "xhigh", "max"],
        supportsParallelToolCalls: true,
      },
      {
        model: "gpt-5.6-luna",
        displayName: "GPT-5.6 Luna",
        contextWindow: 200000,
        reasoningLevels: ["none", "low", "medium", "high", "xhigh", "max"],
        supportsParallelToolCalls: true,
      },
      {
        model: "gpt-5.5",
        displayName: "GPT-5.5",
        contextWindow: 272000,
        reasoningLevels: ["none", "low", "medium", "high", "xhigh"],
        supportsParallelToolCalls: true,
      },
    ]),
    category: "third_party",
    icon: "github",
    iconColor: "#000000",
  },
  // ===== 赞助商预设：文件顺序与 README 赞助商表对齐（仅维护约定；应用内一律按显示名排序，不置顶）=====
  {
    name: "Kimi",
    family: "kimi",
    planKey: "payg",
    regionKey: "cn",
    primePartner: true,
    websiteUrl:
      "https://platform.kimi.com?track_id=track-7cf2b91dcde043eda6ef9a95951a042c&aff=cc-switch",
    apiKeyUrl: "https://platform.kimi.com/console/api-keys?aff=cc-switch",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "kimi",
      "https://api.moonshot.cn/v1",
      "kimi-k3.1-pro",
    ),
    endpointCandidates: ["https://api.moonshot.cn/v1"],
    // 原生 Responses 直连（不需要本地路由接管）：官方 Codex 接入文档
    //（platform.kimi.com/docs/guide/codex-kimi.md，直接以 CC Switch 为例）
    // 给出 base_url = https://api.moonshot.cn/v1 + wire_api = "responses"，
    // 并明写开放平台「原生支持 Codex 使用的 Responses API，无需协议转换或本
    // 地代理」；接口参考 platform.kimi.com/docs/api/responses.md（POST
    // /v1/responses、reasoning.effort 枚举 low/high/max、tool_choice 仅
    // auto、支持 prompt_cache_key，usage 带 cached_tokens）。2026-09-09 真
    // Key 探针：Codex 0.153.4 的全量请求形态（include
    // reasoning.encrypted_content + reasoning.summary + text.verbosity）与
    // 流式事件序列均 200（当时测的是 kimi-k3）。存量 openai_chat 卡片的
    // thinking/reasoning_effort 注入来自卡片自身 meta.codexChatReasoning
    //（预设已不再携带），那条路径的 Kimi 400 仍首查该注入
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      // 首行 = 默认模型（catalog[0] 须与 config.toml 的 model 一致）。
      // 2026-12-17 核对官方文档：Codex 接入教程改用 kimi-k3.1-pro，Responses
      // 接口支持的就是下面三个；K2 系列 2026-12 月底下线，已删。
      // 三个模型都关不掉思考，档位 low/high/max，none 不列。不声明 default：
      // native 模板默认 high ∈ 子集 → 后端保留 high，与本预设 config.toml 顶层
      // model_reasoning_effort = "high"（实际下发值）一致；声明官方默认的 max
      // 会在 /model 选择器里展示一个实际不下发的默认值。
      // supportsParallelToolCalls 填 true：Kimi Code 官方 catalog 同系模型明写
      // true；不填会让 Codex ≤0.148 用户从 ProxyChat 模板的 true 退化成 native
      // 模板的 false（0.153.4 起该字段已不存在，填了无害）
      {
        model: "kimi-k3.1-pro",
        displayName: "Kimi K3.1 Pro",
        contextWindow: 1048576,
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "kimi-k3.1-pro-highspeed",
        displayName: "Kimi K3.1 Pro HighSpeed",
        contextWindow: 1048576,
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "kimi-k3",
        displayName: "Kimi K3",
        contextWindow: 1048576,
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "high", "max"],
      },
    ]),
    category: "cn_official",
    partnerPromotionKey: "kimi",
    icon: "kimi",
    iconColor: "#6366F1",
  },
  // API 开放平台海外/Global 变体：platform.kimi.ai + api.moonshot.ai 端点；
  // 接入形态与国内版一致（原生 Responses 直连），依据见上方国内版注释
  {
    name: "Kimi Global",
    family: "kimi",
    planKey: "payg",
    regionKey: "intl",
    websiteUrl:
      "https://platform.kimi.ai?track_id=track-674ed6e2af924a5682a87421f7cf753a&aff=cc-switch",
    apiKeyUrl: "https://platform.kimi.ai/console/api-keys?aff=cc-switch",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "kimi",
      "https://api.moonshot.ai/v1",
      "kimi-k3.1-pro",
    ),
    endpointCandidates: ["https://api.moonshot.ai/v1"],
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      {
        model: "kimi-k3.1-pro",
        displayName: "Kimi K3.1 Pro",
        contextWindow: 1048576,
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "kimi-k3.1-pro-highspeed",
        displayName: "Kimi K3.1 Pro HighSpeed",
        contextWindow: 1048576,
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "kimi-k3",
        displayName: "Kimi K3",
        contextWindow: 1048576,
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "high", "max"],
      },
    ]),
    category: "cn_official",
    partnerPromotionKey: "kimi",
    icon: "kimi",
    iconColor: "#6366F1",
  },
  {
    name: "Kimi For Coding",
    family: "kimi",
    planKey: "coding",
    regionKey: "cn",
    primePartner: true,
    websiteUrl: "https://www.kimi.com/code/?aff=cc-switch",
    apiKeyUrl: "https://www.kimi.com/code/?aff=cc-switch",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "kimi_coding",
      "https://api.kimi.com/coding/v1",
      "kimi-for-coding",
    ),
    endpointCandidates: ["https://api.kimi.com/coding/v1"],
    // 原生 Responses 直连（不需要本地路由接管）：官方 Codex 接入文档
    //（kimi.com/code/docs/third-party-tools/codex.html，以 CC Switch 为例）
    // 给出 base_url = https://api.kimi.com/coding/v1 且 wire_api「必须填
    // responses」，并明写「Kimi Code 服务端原生支持 OpenAI Responses API
    //（流式/非流式、reasoning、function calling 均可用），无需任何本地路由
    // 或协议转换工具」。2026-09-09 真 Key 探针：四个模型在 Codex 全量请求
    // 形态下均 200，reasoning item 带真实 encrypted_content；同
    // prompt_cache_key 的二次请求命中 cached_tokens——直连时
    // prompt_cache_key 由 Codex 自己发，不再需要转换层的 promptCacheRouting
    // 重注入
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      // 官方 Codex 指南（2026-09-15）：kimi-for-coding 已升级 K2.8 Preview，
      // 最高 1M 上下文、low/high/max。高速版仍为 256K，独立保留其档位。
      // k3 / k3-256k 于 2026-12-18 20:00（UTC+8）从套餐下线，换成 k3.1-pro 两款，
      // 参数照官方 Codex 教程的 models.json。Plus / Moderato 的 k3.1-pro 只有
      // 256K（超出报 403），官方示例仍统一写 1M。
      {
        model: "kimi-for-coding",
        displayName: "Kimi For Coding (K2.8 Preview)",
        contextWindow: 1048576,
        supportsParallelToolCalls: true,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "high",
      },
      {
        model: "kimi-for-coding-highspeed",
        displayName: "Kimi For Coding HighSpeed",
        contextWindow: 262144,
        supportsParallelToolCalls: true,
        reasoningLevels: ["high"],
      },
      {
        model: "k3.1-pro",
        displayName: "Kimi K3.1 Pro",
        contextWindow: 1048576,
        supportsParallelToolCalls: true,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "high",
      },
      {
        model: "k3.1-pro-highspeed",
        displayName: "Kimi K3.1 Pro HighSpeed",
        contextWindow: 1048576,
        supportsParallelToolCalls: true,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "high",
      },
    ]),
    category: "cn_official",
    icon: "kimi",
    iconColor: "#6366F1",
  },
  // 海外/Global 变体：kimi.ai/code + api.kimi.ai 端点；接入形态与国内版一致
  //（原生 Responses 直连，wire_api = "responses"），依据见上方国内版注释
  {
    name: "Kimi For Coding Global",
    family: "kimi",
    planKey: "coding",
    regionKey: "intl",
    websiteUrl: "https://www.kimi.ai/code?aff=cc-switch",
    apiKeyUrl: "https://www.kimi.ai/code?aff=cc-switch",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "kimi_coding",
      "https://api.kimi.ai/coding/v1",
      "kimi-for-coding",
    ),
    endpointCandidates: ["https://api.kimi.ai/coding/v1"],
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      {
        model: "kimi-for-coding",
        displayName: "Kimi For Coding",
        contextWindow: 1048576,
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "max",
      },
      {
        model: "kimi-for-coding-highspeed",
        displayName: "Kimi For Coding HighSpeed",
        contextWindow: 262144,
        supportsParallelToolCalls: true,
        reasoningLevels: ["high"],
      },
      {
        model: "k3.1-pro",
        displayName: "Kimi K3.1 Pro",
        contextWindow: 1048576,
        supportsParallelToolCalls: true,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "high",
      },
      {
        model: "k3.1-pro-highspeed",
        displayName: "Kimi K3.1 Pro HighSpeed",
        contextWindow: 1048576,
        supportsParallelToolCalls: true,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "high",
      },
    ]),
    category: "cn_official",
    icon: "kimi",
    iconColor: "#6366F1",
  },
  {
    name: "PackyCode",
    websiteUrl: "https://www.packyapi.net",
    apiKeyUrl: "https://www.packyapi.net/register?aff=cc-switch",
    category: "third_party",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "packycode",
      "https://www.packyapi.net/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://www.packyapi.net/v1",
      "https://www.packyapi.ai/v1",
      "https://cf.api.fan/v1",
      "https://slb-v1.api.fan/v1",
      "https://www.packyapi.com/v1",
    ],
    isPartner: true, // 合作伙伴
    partnerPromotionKey: "packycode", // 促销信息 i18n key
    icon: "packycode",
  },
  {
    name: "APINebula",
    websiteUrl: "https://apinebula.cc",
    apiKeyUrl: "https://apinebula.cc/VjM74M",
    category: "third_party",
    auth: generateThirdPartyAuth(""),
    config: `model_provider = "custom"
model = "gpt-6.2-sol"
review_model = "gpt-6.2-sol"
model_reasoning_effort = "high"

[model_providers.custom]
name = "APINebula"
base_url = "https://apinebula.cc/v1"
wire_api = "responses"
requires_openai_auth = true`,
    endpointCandidates: ["https://apinebula.cc/v1", "https://apinebula.ai/v1"],
    apiFormat: "openai_responses",
    isPartner: true,
    partnerPromotionKey: "apinebula",
    icon: "apinebula",
  },
  {
    name: "AICodeMirror",
    websiteUrl: "https://www.aicodemirror.net",
    apiKeyUrl: "https://www.aicodemirror.net/register?invitecode=9915W3",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "aicodemirror",
      "https://api.aicodemirror.net/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://api.aicodemirror.net/v1",
      "https://api.claudecode.net.cn/v1",
      "https://api.aicodemirror.ai/v1",
    ],
    isPartner: true,
    partnerPromotionKey: "aicodemirror",
    icon: "aicodemirror",
    iconColor: "#000000",
  },
  {
    name: "PatewayAI",
    websiteUrl: "https://pateway.ai",
    apiKeyUrl: "https://pateway.ai/?ch=etzpm8&aff=WB6M6F67#/",
    category: "third_party",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "patewayai",
      "https://api.pateway.ai/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://api.pateway.ai/v1"],
    isPartner: true,
    partnerPromotionKey: "patewayai",
    icon: "pateway",
  },
  {
    name: "Modelflare",
    websiteUrl: "https://modelflare.dev",
    apiKeyUrl:
      "https://modelflare.dev/sign-up?utm_medium=referral&utm_source=ccswitch",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    // 官方 Codex 文档（docs.modelflare.dev/guides/clients/codex，2026-10-15
    // 核对）：base 为 /v1、wire_api = "responses"、默认 gpt-5.6-sol；
    // 目录（modelflare.dev/api/pricing，2026-12-07）已有 gpt-6.2-sol，默认随之上调
    config: generateThirdPartyConfig(
      "modelflare",
      "https://modelflare.dev/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://modelflare.dev/v1",
      "https://origin.modelflare.dev/v1",
    ],
    isPartner: true,
    partnerPromotionKey: "modelflare",
    icon: "modelflare",
  },
  {
    name: "hao.ai",
    websiteUrl: "https://hao.ai",
    apiKeyUrl: "https://hao.ai/invite/DTBZS3OR",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    // 接入文档 hao.ai/docs/integrations/codex/model-provider：/v1 + Responses；
    // 模型 ID 带 openai/ 前缀（hao.ai/models，2026-10-21）
    config: generateThirdPartyConfig(
      "hao_ai",
      "https://api.hao.ai/v1",
      "openai/gpt-6.2-sol",
    ),
    isPartner: true,
    partnerPromotionKey: "haoai",
    icon: "haoai",
  },
  {
    name: "StringAI",
    websiteUrl: "https://www.string.ink",
    apiKeyUrl: "https://www.string.ink/register?ref=661AE533A60AF110",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "stringai",
      "https://www.string.ink/v1",
      "gpt-6.2-sol",
    ),
    isPartner: true,
    partnerPromotionKey: "stringai",
    icon: "stringai",
  },
  {
    name: "FennoAI",
    websiteUrl: "https://api.fenno.ai",
    apiKeyUrl:
      "https://api.fenno.ai/register?redirect=/purchase?tab=subscription%26group=16&aff=P9MR3D3PLCNL",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "fenno",
      "https://api.fenno.ai",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://api.fenno.ai"],
    isPartner: true,
    partnerPromotionKey: "fenno",
    icon: "fenno",
  },
  {
    name: "RunAPI",
    websiteUrl: "https://runapi.site",
    apiKeyUrl: "https://runapi.site/register?aff=iOKB",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "runapi",
      "https://runapi.site/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://runapi.site/v1",
      "https://runapi.host/v1",
      "https://runapi.co/v1",
    ],
    isPartner: true,
    partnerPromotionKey: "runapi",
    icon: "runapi",
  },
  {
    name: "ModelGo",
    websiteUrl: "https://modelgo.ai",
    apiKeyUrl:
      "https://modelgo.ai/?utm_source=cc-switch&utm_medium=sponsorship&utm_content=app&campaign_id=cc-switch&ad_group_id=app",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    // 文档 modelgo.ai/docs/agents/codex：base_url 带 /v1、wire_api=responses；
    // gpt-6.2-sol 的模型页声明支持 Responses（2026-12-16），未用真 Key 验证
    config: generateThirdPartyConfig(
      "modelgo",
      "https://api.modelgo.ai/v1",
      "gpt-6.2-sol",
    ),
    isPartner: true,
    partnerPromotionKey: "modelgo",
    icon: "modelgo",
  },
  {
    name: "OpenModel",
    websiteUrl: "https://www.openmodel.ai",
    apiKeyUrl: "https://www.openmodel.ai?ref=cc-switch",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "openmodel",
      "https://api.openmodel.ai/v1",
      "gpt-6.2-sol",
    ),
    isPartner: true,
    partnerPromotionKey: "openmodel",
    icon: "openmodel",
  },
  {
    name: "GrooRoute Pro",
    websiteUrl: "https://grooroute.pro",
    apiKeyUrl: "https://grooroute.pro/sign-up?aff=qqm9",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "grooroute_pro",
      "https://grooroute.pro/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://grooroute.pro/v1",
      "https://grooroute.xyz/v1",
    ],
    isPartner: true,
    partnerPromotionKey: "grooroute",
    icon: "grooroute",
  },
  {
    name: "BuyToken",
    websiteUrl: "https://buytoken.work",
    apiKeyUrl: "https://buytoken.work/sign-up?aff=cc-switch",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    // 须用 Codex 分组的 Key；地址必须带 /v1（buytoken.work/docs，2026-10-23）
    config: generateThirdPartyConfig(
      "buytoken",
      "https://api.buytoken.work/v1",
      "gpt-6.2-sol",
    ),
    isPartner: true,
    partnerPromotionKey: "buytoken",
    icon: "buytoken",
  },
  {
    name: "TokenFactory",
    nameKey: "providerForm.presets.tokenfactory",
    websiteUrl: "https://tokenfactory.cn",
    apiKeyUrl: "https://console.tokenfactory.cn/login",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    // 官方 Codex 文档（docs.tokenfactory.cn/tools/codex，2026-10-15 核对）：
    // base 为 /v1、wire_api = "responses"
    config: generateThirdPartyConfig(
      "tokenfactory",
      "https://api.tokenfactory.cn/v1",
      "glm-5.3",
    ),
    endpointCandidates: ["https://api.tokenfactory.cn/v1"],
    apiFormat: "openai_responses",
    // 模型 ID、窗口、输入模态取 api.tokenfactory.cn/v1/public/models；档位取
    // 平台各模型文档（同日）：GLM / Kimi / DeepSeek 为 low/high/max，Qwen3.8
    // Flash 为 low/medium/xhigh（无 high，故单独给默认档）。首行 = 默认模型
    modelCatalog: modelCatalog([
      {
        model: "glm-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1048576,
        inputModalities: ["text"],
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "kimi-k3",
        displayName: "Kimi K3",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "deepseek-v4.1-flash",
        displayName: "DeepSeek V4.1 Flash",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "glm-5.3-flash",
        displayName: "GLM-5.3-Flash",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "qwen3.8-flash",
        displayName: "Qwen3.8 Flash",
        contextWindow: 1000000,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "medium", "xhigh"],
        defaultReasoningLevel: "xhigh",
      },
    ]),
    icon: "tokenfactory",
  },
  {
    // FluxA AgentMarket 以合作价转售的百度智能云 TokenPlan：产品页写明
    // "purchase it through AgentMarket, then use Baidu AI Cloud's endpoint and
    // API key directly"，端点取其所链的百度国际站 Token Plan Enterprise 文档
    // （2026-09-16 版）team 专属基址 —— 与国内个人版 qianfan.baidubce.com/
    // .../personal 是两套部署，勿合并。OpenAI 兼容基址 /v2/tokenplan/team
    // （文档给的完整端点 .../chat/completions），故 apiFormat=openai_chat 走
    // 本地路由转换，与国内 Token Plan 预设同款。阵容与窗口按 FluxA 产品页模型表
    // （glm-5.2 500k ≠ 国内版千帆平台 1M，国际 team 部署口径，勿按国内预设
    // "修正"）；标注 Coming soon 的 deepseek-v4-pro-0813 不收；
    // 2026-10-24 产品页已列 glm-5.3 / deepseek-v4.1-flash，新增为前置行（窗口取站点调研值，
    // 未经 Key 实测），旧型号仍保留。
    // Kimi K2.6 是定稿赞助文案点名的模型，FluxA 产品页模型表与百度国际站
    // team 文档都没列它：id / 窗口取 FluxA baidu-ai-cloud 模型目录（categories
    // 只有 text）与国内 Token Plan 预设（262144）双重印证，非臆造。
    // 思考档位（codexChatReasoning）国内版有、国际 team 部署未实测，先不声明，
    // 拿到 key 实测后再补
    name: "FluxA Token Plan",
    websiteUrl: "https://agentmarket.fluxapay.xyz/",
    apiKeyUrl: "https://agentmarket.fluxapay.xyz/marketplace/tokenplans",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "fluxa_tokenplan",
      "https://api.baiduqianfan.ai/v2/tokenplan/team",
      "deepseek-v4.1-flash",
    ),
    endpointCandidates: ["https://api.baiduqianfan.ai/v2/tokenplan/team"],
    apiFormat: "openai_chat",
    // 模型表 Capabilities 列只有 Text / Thinking、无视觉项 —— 显式声明纯文本，
    // 与国内 Token Plan 预设一致（勿依赖全局名单）
    modelCatalog: modelCatalog([
      {
        model: "deepseek-v4.1-flash",
        displayName: "DeepSeek V4.1 Flash",
        contextWindow: 1048576,
        inputModalities: ["text"],
      },
      {
        model: "deepseek-v4-flash-0731",
        displayName: "DeepSeek V4 Flash 0731",
        contextWindow: 1048576,
        inputModalities: ["text"],
      },
      {
        model: "deepseek-v4-flash",
        displayName: "DeepSeek V4 Flash",
        contextWindow: 1048576,
        inputModalities: ["text"],
      },
      {
        model: "deepseek-v3.2",
        displayName: "DeepSeek V3.2",
        contextWindow: 131072,
        inputModalities: ["text"],
      },
      {
        model: "glm-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1000000,
        inputModalities: ["text"],
      },
      {
        model: "glm-5.2",
        displayName: "GLM-5.2",
        contextWindow: 500000,
        inputModalities: ["text"],
      },
      {
        model: "glm-5.1",
        displayName: "GLM-5.1",
        contextWindow: 198000,
        inputModalities: ["text"],
      },
      {
        model: "glm-5",
        displayName: "GLM-5",
        contextWindow: 198000,
        inputModalities: ["text"],
      },
      {
        model: "kimi-k2.6",
        displayName: "Kimi K2.6",
        contextWindow: 262144,
        inputModalities: ["text"],
      },
    ]),
    isPartner: true,
    partnerPromotionKey: "fluxa",
    icon: "fluxa",
  },
  {
    name: "SudoCode.chat",
    family: "sudocode",
    websiteUrl: "https://sudocode.chat",
    apiKeyUrl: "https://links.sudocode.chat/cc-switch-app",
    category: "third_party",
    auth: generateThirdPartyAuth(""),
    config: `model_provider = "custom"
model = "gpt-6.2-sol"
review_model = "gpt-6.2-sol"
model_reasoning_effort = "high"

[model_providers.custom]
name = "SudoCode"
base_url = "https://api.sudocode.chat/v1"
wire_api = "responses"
requires_openai_auth = true`,
    endpointCandidates: [
      "https://api.sudocode.chat/v1",
      "https://api.sudorelay.com/v1",
    ],
    apiFormat: "openai_responses",
    isPartner: true,
    partnerPromotionKey: "sudocode",
    icon: "sudocode",
  },
  {
    name: "SudoCode.us",
    family: "sudocode",
    websiteUrl: "https://sudocode.us",
    apiKeyUrl: "https://sudocode.us",
    category: "third_party",
    auth: generateThirdPartyAuth(""),
    config: `model_provider = "custom"
model = "gpt-6.2-sol"
review_model = "gpt-6.2-sol"
model_reasoning_effort = "high"
model_verbosity = "high"

[model_providers.custom]
name = "sudocode"
base_url = "https://sudocode.us/v1"
wire_api = "responses"
requires_openai_auth = true`,
    endpointCandidates: ["https://sudocode.us/v1", "https://sudocode.run/v1"],
    apiFormat: "openai_responses",
    isPartner: true,
    icon: "sudocode-us",
  },
  {
    name: "AIGoCode",
    websiteUrl: "https://aigocode.net",
    apiKeyUrl: "https://aigocode.net/invite/CC-SWITCH",
    category: "third_party",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "aigocode",
      "https://api.aigocode.dev",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://api.aigocode.dev",
      "https://api.aigocode.app",
    ],
    isPartner: true, // 合作伙伴
    partnerPromotionKey: "aigocode", // 促销信息 i18n key
    icon: "aigocode",
    iconColor: "#5B7FFF",
  },
  {
    name: "Qiniu",
    nameKey: "providerForm.presets.qiniu",
    websiteUrl: "https://s.qiniu.com/nMvAvy",
    apiKeyUrl: "https://s.qiniu.com/nMvAvy",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "qiniu",
      "https://api.qnaigc.com/bypass/openai/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://api.qnaigc.com/bypass/openai/v1",
      "https://api.modelink.ai/bypass/openai/v1",
    ],
    isPartner: true,
    partnerPromotionKey: "qiniu",
    icon: "qiniu",
  },
  {
    name: "AICoding",
    websiteUrl: "https://aicoding.inc",
    apiKeyUrl: "https://aicoding.inc/i/CCSWITCH",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "aicoding",
      "https://api.aicoding.inc",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://api.aicoding.inc"],
    isPartner: true,
    partnerPromotionKey: "aicoding",
    icon: "aicoding",
    iconColor: "#000000",
  },
  {
    name: "SubRouter",
    websiteUrl: "https://subrouter.ai",
    apiKeyUrl: "https://subrouter.ai/register?aff=l3ri",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "subrouter",
      "https://subrouter.ai/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://subrouter.ai/v1"],
    isPartner: true,
    partnerPromotionKey: "subrouter",
    icon: "subrouter",
  },
  {
    name: "OspreyAI",
    websiteUrl: "https://open.ospreyai.cn",
    apiKeyUrl: "https://open.ospreyai.cn",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    // 目录（open.ospreyai.cn/api/pricing，2026-12-07）有 gpt-6.2-sol，令牌选 GPT 分组；
    // /v1/responses 假 Key 探测 401，未用真 Key 验证
    config: generateThirdPartyConfig(
      "ospreyai",
      "https://open.ospreyai.cn/v1",
      "gpt-6.2-sol",
    ),
    isPartner: true,
    partnerPromotionKey: "ospreyai",
    icon: "ospreyai",
  },
  {
    name: "Shengsuanyun",
    nameKey: "providerForm.presets.shengsuanyun",
    websiteUrl: "https://www.shengsuanyun.com/?from=CH_4HHXMRYF",
    apiKeyUrl: "https://www.shengsuanyun.com/?from=CH_4HHXMRYF",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "shengsuanyun",
      "https://router.shengsuanyun.com/api/v1",
      "openai/gpt-6.2-sol",
    ),
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "shengsuanyun",
    icon: "shengsuanyun",
  },
  {
    name: "88API",
    websiteUrl: "https://88api.net",
    apiKeyUrl: "https://88api.net/sign-up?aff=HSGY",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "88api",
      "https://api.88api.net/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://api.88api.net/v1", "https://88api.net/v1"],
    isPartner: true,
    partnerPromotionKey: "88api",
    icon: "88api",
  },
  {
    name: "APIKEY.FUN",
    websiteUrl: "https://apikey.fan",
    apiKeyUrl: "https://apikey.fan/register?aff=CCSwitch",
    category: "third_party",
    auth: generateThirdPartyAuth(""),
    config: `model_provider = "custom"
model = "gpt-6.2-sol"
review_model = "gpt-6.2-sol"
model_reasoning_effort = "high"

[model_providers.custom]
name = "APIKEY.FUN"
base_url = "https://api.apikey.fan/v1"
wire_api = "responses"
requires_openai_auth = true`,
    endpointCandidates: [
      "https://api.apikey.fan/v1",
      "https://api.apikey.fun/v1",
      "https://slb.apikey.fun/v1",
    ],
    apiFormat: "openai_responses",
    isPartner: true,
    partnerPromotionKey: "apikeyfun",
    icon: "apikeyfun",
  },
  {
    name: "9527CODE",
    websiteUrl: "https://9527code.fun/register?channel=ccs",
    apiKeyUrl: "https://9527code.fun/register?channel=ccs",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "9527code",
      "https://9527code.fun/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://9527code.fun/v1",
      "https://9527code.fit/v1",
      "https://9527.codes/v1",
      "https://api.9527.codes/v1",
      "https://cdn.9527.codes/v1",
    ],
    isPartner: true,
    partnerPromotionKey: "9527code",
    icon: "9527code",
  },
  {
    name: "Code0",
    websiteUrl: "https://code0.ai",
    apiKeyUrl: "https://code0.ai/agent/register/B2XHxGjGmRvqgznY",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "code0",
      "https://code0.ai/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://code0.ai/v1"],
    icon: "code0",
  },
  {
    name: "TeamoRouter",
    websiteUrl: "https://teamorouter.com",
    apiKeyUrl:
      "https://teamorouter.com/?utm_source=cc_switch&utm_medium=referral&utm_campaign=ai_directory",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "teamorouter",
      "https://api.teamorouter.com/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://api.teamorouter.com/v1"],
    isPartner: true,
    partnerPromotionKey: "teamorouter",
    icon: "teamorouter",
  },
  {
    name: "PPIO",
    websiteUrl: "https://ppio.com",
    apiKeyUrl: "https://ppio.com/activity/ccswitch",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "ppio",
      "https://api.ppio.com/openai/v1",
      "deepseek/deepseek-v4.1-flash",
    ),
    endpointCandidates: ["https://api.ppio.com/openai/v1"],
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      {
        model: "deepseek/deepseek-v4.1-flash",
        displayName: "DeepSeek V4.1 Flash",
        contextWindow: 1048576,
        inputModalities: ["text"],
      },
    ]),
    codexChatReasoning: {
      supportsThinking: true,
      supportsEffort: false,
      thinkingParam: "thinking",
      effortParam: "none",
      outputFormat: "reasoning_content",
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "ppio",
    icon: "ppio",
    iconColor: "#2874FF",
  },
  {
    name: "ClaudeCN",
    websiteUrl: "https://claudecn.top",
    apiKeyUrl: "https://claudecn.ai/register?aff=HEL9",
    category: "third_party",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "claudecn",
      "https://claudecn.top/v1",
      "gpt-6.2-sol",
    ),
    isPartner: true,
    partnerPromotionKey: "claudecn",
    icon: "claudecn",
  },
  {
    name: "火山 Agent Plan",
    family: "volcengine",
    planKey: "agentPlan",
    websiteUrl:
      "https://www.volcengine.com/activity/agentplan?ac=MMAP8JTTCAQ2&rc=6J6FV5N2&utm_source=OWO&utm_medium=devrel-1&utm_campaign=hw&utm_term=ccswitch&utm_content=hw",
    apiKeyUrl:
      "https://www.volcengine.com/activity/agentplan?ac=MMAP8JTTCAQ2&rc=6J6FV5N2&utm_source=OWO&utm_medium=devrel-1&utm_campaign=hw&utm_term=ccswitch&utm_content=hw",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "ark_agentplan",
      "https://ark.cn-beijing.volces.com/api/plan/v3",
      "ark-code-latest",
    ),
    // ⚠️ 计费红线（官方 warning）：Agent Plan 必须走 /api/plan/v3；
    // 按量端点 /api/v3 不消耗套餐额度、按量另计费，Coding Plan 的
    // /api/coding/v3 是另一份订阅——两者都绝不能混入候选
    endpointCandidates: ["https://ark.cn-beijing.volces.com/api/plan/v3"],
    // 官方 Codex 文档（docs.volcengine.com/docs/82379/2556054，2026-08-24 更新）：
    // Agent Plan /api/plan/v3 与 Coding Plan /api/coding/v3 均已支持
    // Responses API（wire_api=responses），无需路由接管转换
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      {
        model: "ark-code-latest",
        displayName: "Ark Code Latest",
        contextWindow: 256000,
        // 四份官方 Codex 接入文档（82379/2556054~2556057）一致限定
        // model_reasoning_effort 只能是 low/medium/high；none/xhigh/max 是
        // glm-5-2 专属值（82379/1449737），别名可指向任意后端模型故不可填
        reasoningLevels: ["low", "medium", "high"],
      },
    ]),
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
    websiteUrl:
      "https://www.volcengine.com/activity/codingplan?ac=MMAP8JTTCAQ2&rc=6J6FV5N2&utm_campaign=hw&utm_content=ccswitch&utm_medium=devrel_tool_web&utm_source=OWO&utm_term=ccswitch",
    apiKeyUrl:
      "https://www.volcengine.com/activity/codingplan?ac=MMAP8JTTCAQ2&rc=6J6FV5N2&utm_campaign=hw&utm_content=ccswitch&utm_medium=devrel_tool_web&utm_source=OWO&utm_term=ccswitch",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "ark_codingplan",
      "https://ark.cn-beijing.volces.com/api/coding/v3",
      "ark-code-latest",
    ),
    // ⚠️ 计费红线（官方 warning）：Coding Plan 必须走 /api/coding/v3；
    // 按量端点 /api/v3 不消耗套餐额度、按量另计费，Agent Plan 的
    // /api/plan/v3 是另一份订阅——两者都绝不能混入候选
    endpointCandidates: ["https://ark.cn-beijing.volces.com/api/coding/v3"],
    // 官方 Codex 文档（volcengine.com/docs/82379/2556056，2026-07 更新）：
    // Coding Plan /api/coding/v3 已支持 Responses API（wire_api=responses），
    // 无需路由接管转换
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      {
        model: "ark-code-latest",
        displayName: "Ark Code Latest",
        contextWindow: 256000,
        // 同 Agent Plan：官方 Codex 文档钉死 low/medium/high 三档
        reasoningLevels: ["low", "medium", "high"],
      },
    ]),
    category: "cn_official",
    isPartner: true,
    partnerPromotionKey: "volcengine_codingplan",
    icon: "huoshan",
    iconColor: "#3370FF",
  },
  {
    name: "BytePlus",
    websiteUrl:
      "https://www.byteplus.com/en/product/modelark?utm_campaign=hw&utm_content=ccswitch&utm_medium=devrel_tool_web&utm_source=OWO&utm_term=ccswitch",
    apiKeyUrl:
      "https://www.byteplus.com/en/product/modelark?utm_campaign=hw&utm_content=ccswitch&utm_medium=devrel_tool_web&utm_source=OWO&utm_term=ccswitch",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "byteplus",
      "https://ark.ap-southeast.bytepluses.com/api/coding/v3",
      "ark-code-latest",
    ),
    endpointCandidates: [
      "https://ark.ap-southeast.bytepluses.com/api/coding/v3",
    ],
    // 国际站已核实（2026-08-15 盘点）：BytePlus 官方 Codex 接入文档
    //（docs.byteplus.com/en/docs/ModelArk/2556056）标准 config.toml 的
    // base_url 就是本端点且 wire_api="responses"，OpenCode 文档亦明写
    // Responses 优先——与国内站火山双 Plan 对齐切原生直连
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      {
        model: "ark-code-latest",
        displayName: "Ark Code Latest",
        contextWindow: 256000,
        // 官方 Codex 文档 model_reasoning_effort 限定 low/medium/high，与
        // 国内站同名模型四份文档交叉印证。⚠️auto 路由别名固有不确定性：
        // 路由到 glm-5-2-260617 时官方明载 low/medium 按 high 等价处理
        reasoningLevels: ["low", "medium", "high"],
      },
    ]),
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
    websiteUrl:
      "https://console.volcengine.com/ark/region:ark+cn-beijing/apiKey?apikey=%7B%7D&utm_campaign=hw&utm_content=ccswitch&utm_medium=devrel_tool_web&utm_source=OWO&utm_term=ccswitch",
    apiKeyUrl:
      "https://console.volcengine.com/ark/region:ark+cn-beijing/apiKey?apikey=%7B%7D&utm_campaign=hw&utm_content=ccswitch&utm_medium=devrel_tool_web&utm_source=OWO&utm_term=ccswitch",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "doubaoseed",
      "https://ark.cn-beijing.volces.com/api/v3",
      "doubao-seed-2-1-pro-260915",
    ),
    endpointCandidates: ["https://ark.cn-beijing.volces.com/api/v3"],
    // 火山方舟主数据面 /api/v3 原生支持 Responses API（/api/v3/responses），无需路由接管转换
    apiFormat: "openai_responses",
    // 无官方 catalog：合成 MiMo 式（shell_command 编辑、不发 freeform apply_patch），
    // 让 Codex 直连显示模型并避免 custom 工具被网关拒绝
    modelCatalog: modelCatalog([
      {
        model: "doubao-seed-2-1-pro-260915",
        displayName: "Doubao Seed 2.1 Pro",
        contextWindow: 262144,
        // 方舟深度思考文档（82379/1449737）7 值枚举中本模型无限制的通用四档；
        // none/xhigh 仅 glm-5-2、max 的 deepseek 名单标注 Responses 待支持。
        // minimal=方舟的"关闭思考直接回答"档；官方点名本模型服务端默认 high
        reasoningLevels: ["minimal", "low", "medium", "high"],
      },
    ]),
    category: "cn_official",
    isPartner: true,
    partnerPromotionKey: "doubaoseed",
    icon: "doubao",
    iconColor: "#3370FF",
  },
  {
    name: "SiliconFlow",
    family: "siliconflow",
    regionKey: "cn",
    websiteUrl: "https://siliconflow.cn",
    apiKeyUrl: "https://cloud.siliconflow.cn/i/YflgU2Ve",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "siliconflow",
      "https://api.siliconflow.cn/v1",
      "deepseek-ai/DeepSeek-V4-Flash",
    ),
    endpointCandidates: ["https://api.siliconflow.cn/v1"],
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      // 国内 M2.5 于 2026-09-11 下线；siliconflow.cn/models 当前可用的
      // V4 Flash 为 0731 版本。平台 Chat API 只区分 high/max，不能照抄原厂档位：
      // https://docs.siliconflow.cn/docs/api/chat-completions-post
      {
        model: "deepseek-ai/DeepSeek-V4-Flash",
        displayName: "DeepSeek V4 Flash",
        contextWindow: 1048576,
        inputModalities: ["text"],
        reasoningLevels: ["high", "max"],
        defaultReasoningLevel: "high",
      },
    ]),
    // 显式覆盖平台旧的 supportsEffort:false 推断，使目录中的两档实际下发。
    codexChatReasoning: {
      supportsThinking: true,
      supportsEffort: true,
      thinkingParam: "enable_thinking",
      effortParam: "reasoning_effort",
      effortValueMode: "deepseek",
      outputFormat: "reasoning_content",
    },
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "siliconflow",
    icon: "siliconflow",
    iconColor: "#6E29F6",
  },
  {
    name: "SiliconFlow en",
    family: "siliconflow",
    regionKey: "intl",
    websiteUrl: "https://siliconflow.com",
    apiKeyUrl: "https://cloud.siliconflow.cn/i/YflgU2Ve",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "siliconflow_en",
      "https://api.siliconflow.com/v1",
      "MiniMaxAI/MiniMax-M3",
    ),
    endpointCandidates: ["https://api.siliconflow.com/v1"],
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      // 2026-08-15 盘点：M2.7 在 SiliconFlow 从未上架，.com 站换 M3（官方页
      // 1M 窗口=1049K tokens；.cn 站无 M3 勿互套）。SiliconFlow 平台开关是
      // enable_thinking 布尔（后端按平台推断兜底），M3 可关思考 → 两态
      {
        model: "MiniMaxAI/MiniMax-M3",
        displayName: "MiniMax M3",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
      },
    ]),
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "siliconflow",
    icon: "siliconflow",
    iconColor: "#000000",
  },
  {
    name: "A6API",
    websiteUrl: "https://www.a6api.vip",
    apiKeyUrl: "https://a6api.vip/register?aff=AqNr",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "a6api",
      "https://api.a6api.vip/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://api.a6api.vip/v1"],
    isPartner: true,
    partnerPromotionKey: "a6api",
    icon: "a6api",
  },
  {
    name: "Compshare",
    family: "compshare",
    planKey: "payg",
    nameKey: "providerForm.presets.ucloud",
    websiteUrl: "https://www.compshare.cn",
    apiKeyUrl:
      "https://www.compshare.cn/coding-plan?ytag=GPU_YY_YX_git_cc-switch",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "compshare",
      "https://api.modelverse.cn/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://api.modelverse.cn/v1"],
    category: "aggregator",
    isPartner: true, // 合作伙伴
    partnerPromotionKey: "ucloud", // 促销信息 i18n key
    icon: "ucloud",
    iconColor: "#000000",
  },
  {
    name: "Compshare Coding Plan",
    family: "compshare",
    planKey: "codingPlan",
    nameKey: "providerForm.presets.ucloudCoding",
    websiteUrl: "https://www.compshare.cn",
    apiKeyUrl:
      "https://www.compshare.cn/coding-plan?ytag=GPU_YY_YX_git_cc-switch",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "compshare_coding",
      "https://cp.compshare.cn/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://cp.compshare.cn/v1"],
    category: "aggregator",
    isPartner: true, // 合作伙伴
    partnerPromotionKey: "ucloud", // 促销信息 i18n key（复用）
    icon: "ucloud",
    iconColor: "#000000",
  },
  {
    name: "CCSub",
    websiteUrl: "https://www.ccsub.net",
    apiKeyUrl: "https://www.ccsub.net/register?ref=Y6Z8DXEA",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "ccsub",
      "https://www.ccsub.net/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://www.ccsub.net/v1"],
    isPartner: true,
    icon: "ccsub",
  },
  {
    name: "SSSAiCode",
    websiteUrl: "https://sssaicodeapi.com",
    apiKeyUrl: "https://sssaicodeapi.com/register?ref=DCP0SM",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "sssaicode",
      "https://node-hk.sssaicodeapi.com/api/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://node-hk.sssaicodeapi.com/api/v1",
      "https://node-hk.sssaiapi.com/api/v1",
      "https://node-cf.sssaicodeapi.com/api/v1",
    ],
    category: "third_party",
    isPartner: true, // 合作伙伴
    partnerPromotionKey: "sssaicode", // 促销信息 i18n key
    icon: "sssaicode",
    iconColor: "#000000",
  },
  {
    name: "SoleAPI",
    websiteUrl: "https://soleapi.com",
    apiKeyUrl: "https://soleapi.com/r/ccswitch",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "soleapi",
      "https://soleapi.com/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://soleapi.com/v1"],
    isPartner: true,
    partnerPromotionKey: "soleapi",
    icon: "soleapi",
  },
  {
    name: "Micu",
    websiteUrl: "https://www.micuapi.ai",
    apiKeyUrl: "https://www.micuapi.ai/register?aff=aOYQ",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "micu",
      "https://www.micuapi.ai/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://www.micuapi.ai/v1"],
    category: "third_party",
    isPartner: true, // 合作伙伴
    partnerPromotionKey: "micu", // 促销信息 i18n key
    icon: "micu",
    iconColor: "#000000",
  },
  {
    name: "RightCode",
    websiteUrl: "https://www.rightapi.ai",
    apiKeyUrl: "https://www.rightapi.ai/register?aff=CCSWITCH",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "rightcode",
      "https://www.rightapi.ai/codex/v1",
      "gpt-6.2-sol",
    ),
    category: "third_party",
    icon: "rc",
    iconColor: "#E96B2C",
  },
  {
    name: "Cubence",
    websiteUrl: "https://cubence.com",
    apiKeyUrl: "https://cubence.com/signup?code=CCSWITCH&source=ccs",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "cubence",
      "https://api.cubence.com/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://api.cubence.com/v1",
      "https://api-cf.cubence.com/v1",
      "https://api-dmit.cubence.com/v1",
      "https://api-bwg.cubence.com/v1",
    ],
    category: "third_party",
    isPartner: true, // 合作伙伴
    partnerPromotionKey: "cubence", // 促销信息 i18n key
    icon: "cubence",
    iconColor: "#000000",
  },
  {
    name: "CrazyRouter",
    websiteUrl: "https://www.crazyrouter.com",
    apiKeyUrl: "https://www.crazyrouter.com/register?aff=OZcm&ref=cc-switch",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "crazyrouter",
      "https://cn.crazyrouter.com/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://cn.crazyrouter.com/v1"],
    isPartner: true,
    partnerPromotionKey: "crazyrouter",
    icon: "crazyrouter",
    iconColor: "#000000",
  },
  {
    name: "DMXAPI",
    websiteUrl: "https://www.dmxapi.cn",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "dmxapi",
      "https://www.dmxapi.cn/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://www.dmxapi.cn/v1"],
    icon: "dmxapi",
  },
  {
    name: "XycAi",
    websiteUrl: "https://xycai.us",
    apiKeyUrl: "https://xycai.us/register?aff=Uhu9",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "xycai",
      "https://apicdn.xycai.us/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://apicdn.xycai.us/v1",
      "https://apicdn.xyc.ai/v1",
    ],
    isPartner: true,
    partnerPromotionKey: "xycai",
    icon: "xycai",
  },
  {
    name: "AllTokens",
    websiteUrl: "https://alltokens.cc",
    apiKeyUrl: "https://alltokens.cc/register",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    // Sub2API 网关：Key 绑定单个分组，须用 GPT 分组的 Key（分组与模型见
    // alltokens.cc/api/v1/model-plaza，2026-10-17 核对）
    config: generateThirdPartyConfig(
      "alltokens",
      "https://alltokens.cc/v1",
      "gpt-6.2-sol",
    ),
    isPartner: true,
    partnerPromotionKey: "alltokens",
    icon: "alltokens",
  },
  {
    name: "AllTokens SI",
    websiteUrl: "https://alltokens.si",
    // 站点关闭了个人注册（/api/status 的 register_enabled=false），只能企业注册
    apiKeyUrl: "https://alltokens.si/enterprise-register",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    // GPT 分组（alltokens.si/api/pricing，2026-10-19）。目录只声明 Chat，但
    // new-api 的 OpenAI 渠道同样转发 /v1/responses，按 Codex 惯例走 Responses
    config: generateThirdPartyConfig(
      "alltokens_si",
      "https://alltokens.si/v1",
      "gpt-6.2-sol",
    ),
    isPartner: true,
    partnerPromotionKey: "alltokens_si",
    icon: "alltokens-si",
  },
  {
    name: "APIONE",
    websiteUrl: "https://apione.ai",
    apiKeyUrl: "https://apione.ai/zh?source=ccswitch",
    category: "aggregator",
    // 文档 apione.ai/docs/guides/codex.md：base_url=https://api.apione.ai/v1、wire_api=responses；
    // gpt-6.2-sol 见模型广场 apione.ai/zh/models（2026-11-28），/v1/models 要 Key，未用真 Key 验证
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "apione",
      "https://api.apione.ai/v1",
      "gpt-6.2-sol",
    ),
    apiFormat: "openai_responses",
    isPartner: true,
    partnerPromotionKey: "apione",
    icon: "apione",
  },
  {
    name: "FastAIToken",
    websiteUrl: "https://www.fastaitoken.com",
    apiKeyUrl: "https://www.fastaitoken.com/register?promo=CC-SWITCH&utm=ccs",
    category: "aggregator",
    // Sub2API 网关：Key 绑定分组，GPT 要用 OpenAI 分组的 Key（docs.fastaitoken.com/docs/api-manual）；
    // gpt-6.2-sol 见模型广场接口 /api/v1/model-plaza（2026-12-07），未用真 Key 验证
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "fastaitoken",
      "https://www.fastaitoken.com/v1",
      "gpt-6.2-sol",
    ),
    apiFormat: "openai_responses",
    isPartner: true,
    partnerPromotionKey: "fastaitoken",
    icon: "fastaitoken",
  },
  // ===== 非赞助商预设：应用内展示按显示名排序，此处文件顺序不影响展示 =====
  {
    name: "Tu-zi",
    nameKey: "providerForm.presets.tuzi",
    websiteUrl: "https://api.tu-zi.com",
    apiKeyUrl: "https://api.tu-zi.com/token",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "tuzi",
      "https://api.tu-zi.com/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://api.tu-zi.com/v1",
      "https://api.ourzhishi.top/v1",
      "https://api.sydney-ai.com/v1",
      "https://apicdn.tu-zi.com/v1",
    ],
    icon: "tuzi",
  },
  {
    name: "Amux",
    websiteUrl: "https://amux.ai",
    apiKeyUrl: "https://amux.ai",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "amux",
      "https://api.amux.ai/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://api.amux.ai/v1"],
    icon: "amux",
  },
  {
    name: "AtlasCloud",
    websiteUrl: "https://www.atlascloud.ai/console/coding-plan",
    apiKeyUrl: "https://www.atlascloud.ai/console/coding-plan",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: `model_provider = "custom"
model = "zai-org/glm-5.3"

[model_providers.custom]
name = "AtlasCloud"
base_url = "https://api.atlascloud.ai/v1"
wire_api = "responses"
requires_openai_auth = true`,
    endpointCandidates: ["https://api.atlascloud.ai/v1"],
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      // 2026-10-24 公开目录 https://api.atlascloud.ai/v1/models 已有 GLM-5.3，
      // 默认由 5.2 上调（Coding Plan 是否同步收录 5.3 未经 Key 实测）。
      {
        model: "zai-org/glm-5.3",
        displayName: "GLM 5.3",
        contextWindow: 1048576,
        inputModalities: ["text"],
        reasoningLevels: ["high"],
      },
    ]),
    // 平台未确认该模型的思考开关/effort 契约；单档仅表示思考模式，
    // 显式覆盖以免后端按 GLM 模型名注入原厂 thinking 字段。
    codexChatReasoning: {
      supportsThinking: false,
      supportsEffort: false,
      thinkingParam: "none",
      effortParam: "none",
      outputFormat: "reasoning_content",
    },
    icon: "atlascloud",
  },
  {
    // 平台文档只写了 chat/completions 与 messages；/v1/responses 经探测是
    // 真实路由（未知路径 404、该路径 401 缺鉴权），GPT 系按原生 Responses 直连。
    name: "Soshow",
    websiteUrl: "https://aimarket.so-show.com",
    apiKeyUrl: "https://aimarket.so-show.com/workbench/access-key",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "soshow",
      "https://maas.so-show.com/v1",
      "gpt-6.2-sol",
    ),
    icon: "soshow",
  },
  {
    name: "Azure OpenAI",
    websiteUrl:
      "https://learn.microsoft.com/en-us/azure/ai-foundry/openai/how-to/codex",
    category: "third_party",
    isOfficial: true,
    auth: generateThirdPartyAuth(""),
    config: `model_provider = "custom"
model = "gpt-5.6-sol"
model_reasoning_effort = "high"

[model_providers.custom]
name = "Azure OpenAI"
base_url = "https://YOUR_RESOURCE_NAME.openai.azure.com/openai"
query_params = { "api-version" = "2025-04-01-preview" }
wire_api = "responses"
requires_openai_auth = true`,
    endpointCandidates: ["https://YOUR_RESOURCE_NAME.openai.azure.com/openai"],
    theme: {
      icon: "codex",
      backgroundColor: "#0078D4",
      textColor: "#FFFFFF",
    },
    icon: "azure",
    iconColor: "#0078D4",
  },
  {
    // OpenAI 平台 API Key 直连（按量计费，和上面的 ChatGPT 登录卡是两套额度）。
    // api.openai.com 已在原生 Responses 白名单里，GPT 行由后端镜像官方目录，不另写 modelCatalog。
    name: "OpenAI API",
    websiteUrl: "https://platform.openai.com",
    apiKeyUrl: "https://platform.openai.com/api-keys",
    auth: generateThirdPartyAuth(""),
    // 2026-12-11：日常默认 gpt-6.2-sol。gpt-6.3-astra 由后端镜像的官方目录
    // 带出，不写进默认模型。Codex 对 Sol 的默认窗口是 500K。
    config: generateThirdPartyConfig(
      "openai",
      "https://api.openai.com/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://api.openai.com/v1"],
    category: "cn_official",
    icon: "openai",
    iconColor: "#00A67E",
  },
  {
    // Google Gemini 官方 OpenAI 兼容端点（Chat Completions，不支持原生 /v1/responses）：
    // - API 请求地址与官网对齐用户/AI Studio 配置（/v1beta/openai/v1/）
    // - gemini-4-carbon（low/medium/high）、gemini-4-hydrogen & gemini-4-neon（low/medium/high/xhigh）
    //   均为 1M（1,048,576）上下文、支持图文输入，且均不支持关闭思考或 minimal
    // - 后端已对 Chat 历史中的 Gemini thought_signature 自动回填兜底
    name: "Gemini",
    websiteUrl: "https://aistudio.google.com/",
    apiKeyUrl: "https://aistudio.google.com/app/apikey",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "gemini",
      "https://generativelanguage.googleapis.com/v1beta/openai/v1/",
      "gemini-4-carbon",
    ),
    endpointCandidates: [
      "https://generativelanguage.googleapis.com/v1beta/openai/v1/",
    ],
    apiFormat: "openai_chat",
    modelCatalog: [
      {
        model: "gemini-4-carbon",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "medium", "high"],
      },
      {
        model: "gemini-4-hydrogen",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "medium", "high", "xhigh"],
      },
      {
        model: "gemini-4-neon",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "medium", "high", "xhigh"],
      },
    ],
    codexChatReasoning: {
      supportsThinking: false,
      supportsEffort: true,
      thinkingParam: "none",
      effortParam: "reasoning_effort",
      effortValueMode: "passthrough",
      outputFormat: "auto",
    },
    category: "cn_official",
    icon: "gemini",
    iconColor: "#4285F4",
  },
  {
    name: "DeepSeek",
    websiteUrl: "https://platform.deepseek.com",
    apiKeyUrl: "https://platform.deepseek.com/api_keys",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "deepseek",
      "https://api.deepseek.com",
      "deepseek-flash",
    ),
    endpointCandidates: ["https://api.deepseek.com"],
    // DeepSeek 官方 Codex 文档（api-docs.deepseek.com → agent_integrations/codex）：
    // 当前官方推荐 deepseek-flash（V4.1 Flash）；旧 v4-flash 别名继续由后端兼容。
    // deepseek-flash 原生 Responses（wire_api=responses 对自家 base_url），无需路由接管转换。
    // 后端按 deepseek.com host 直接镜像官方 models.json（freeform apply_patch +
    // GPT-5 harness + low/high/max 思考档，需 codex >= 0.144.0），这里只保留行清单与展示名。
    // 档位照抄官方 catalog（low/high/max 默认 high，2026-08-15 复核 flash/pro
    // 逐字节一致）：per-row 值会覆盖官方镜像，DeepSeek 官方目录变更时须同步这里
    // （Jason 2026-08-15 拍板：表单可见性优先于快照过时风险，"未设置"误导性更大）
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      {
        model: "deepseek-flash",
        displayName: "DeepSeek V4.1 Flash",
        inputModalities: ["text", "image"],
        contextWindow: 1048576,
        reasoningLevels: ["low", "high", "max"],
      },
      // 2026-10-25 起不再列 deepseek-v4-pro：Pro 贵且效果不如 Flash
    ]),
    category: "cn_official",
    icon: "deepseek",
    iconColor: "#1E88E5",
  },
  {
    name: "Zhipu GLM",
    family: "zhipu",
    regionKey: "cn",
    websiteUrl: "https://open.bigmodel.cn",
    apiKeyUrl: "https://www.bigmodel.cn/claude-code",
    auth: generateThirdPartyAuth(""),
    // 智谱三端点分立（docs.bigmodel.cn/cn/coding-plan/tool/others）：Anthropic
    // /api/anthropic、OpenAI Chat /api/coding/paas/v4、OpenAI Responses /api/v1，
    // 并明示「错误配置端点将导致无法使用 GLM Coding Plan 套餐额度」。Codex 直连
    // 发的是 Responses wire，base_url 必须是 /api/v1；Chat 端点上的 /responses
    // 是严格旧网关（拒 type=custom 工具 → #6944 的 400）
    config: generateThirdPartyConfig(
      "zhipu_glm",
      "https://open.bigmodel.cn/api/v1",
      "glm-5.4",
    ),
    endpointCandidates: ["https://open.bigmodel.cn/api/v1"],
    // 官方 Codex 接入页（docs.bigmodel.cn/cn/coding-plan/tool/codex，2026-09-04
    // 核对）：wire_api=responses 对自家 /api/v1，与 MiMo/MiniMax 同为原生直连
    // → NativeResponses profile（shell_command 编辑、不发 freeform apply_patch；
    // 官方目录虽声明 freeform，无真机验证前按保守口径，不引入 400 风险）
    apiFormat: "openai_responses",
    // 档位/上下文/模态照抄官方 models.json：glm-5.4（2026-12-18 核对，多模态）与
    // glm-5.3 均为 low/high/max 默认 max；
    // glm-5-turbo 官方档位为空、默认 max——cc-switch 表达不了空档位（回落会得到
    // 模板 none/high，none 在原生直连下没有转换层兜底、会原样发给严格网关），
    // 按官方默认收成单档 max。两模型为纯文本、并行工具调用 true。
    // glm-5.3-flash 例外：官方 Codex models.json 尚未收录（2026-09-26 核对），
    // 依据是模型页 docs.bigmodel.cn/cn/guide/models/vlm/glm-5.3-flash——原生
    // 多模态、1M 上下文、「文本参数与 GLM-5.3 保持一致」、GLM Coding Plan 已全量
    // 开放；档位与并行工具调用据此对齐 glm-5.3。预设自带这一行，用户就不必把
    // glm-5.3 行改名成 flash（改名会连带继承该行隐藏的 ["text"] 声明，Codex
    // 因此拦截图片，见 #7688）。
    modelCatalog: modelCatalog([
      {
        model: "glm-5.4",
        displayName: "GLM-5.4",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "max",
      },
      {
        model: "glm-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1048576,
        inputModalities: ["text"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "max",
      },
      {
        model: "glm-5.3-flash",
        displayName: "GLM-5.3-Flash",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "max",
      },
      {
        model: "glm-5-turbo",
        displayName: "GLM-5-Turbo",
        contextWindow: 204800,
        inputModalities: ["text"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["max"],
      },
    ]),
    category: "cn_official",
    icon: "zhipu",
    iconColor: "#0F62FE",
  },
  {
    name: "Zhipu GLM en",
    family: "zhipu",
    regionKey: "intl",
    websiteUrl: "https://z.ai",
    apiKeyUrl: "https://z.ai/subscribe",
    auth: generateThirdPartyAuth(""),
    // 国际站同上（docs.z.ai/devpack/tool/others + devpack/tool/codex，2026-09-04
    // 核对）：Responses 端点 /api/v1。官方 models.json 2026-12-18 起只列 glm-5.4，
    // glm-5.3 保留给已在用的会话。
    // glm-5.3-flash 同国内站：依据国际站模型页 docs.z.ai/guides/vlm/glm-5.3-flash
    // （Coding Plan 同样全量开放），models.json 尚未收录（2026-09-26 核对）
    config: generateThirdPartyConfig(
      "zhipu_glm_en",
      "https://api.z.ai/api/v1",
      "glm-5.4",
    ),
    endpointCandidates: ["https://api.z.ai/api/v1"],
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      {
        model: "glm-5.4",
        displayName: "GLM-5.4",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "max",
      },
      {
        model: "glm-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1048576,
        inputModalities: ["text"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "max",
      },
      {
        model: "glm-5.3-flash",
        displayName: "GLM-5.3-Flash",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "max",
      },
    ]),
    category: "cn_official",
    icon: "zhipu",
    iconColor: "#0F62FE",
  },
  {
    name: "Baidu Qianfan",
    family: "baidu-qianfan",
    planKey: "payg",
    websiteUrl: "https://cloud.baidu.com/product/qianfan_modelbuilder",
    apiKeyUrl:
      "https://console.bce.baidu.com/qianfan/ais/console/applicationConsole/application",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "qianfan",
      "https://qianfan.baidubce.com/v2",
      "deepseek-v4-flash",
    ),
    // 通用按量 Responses：cloud.baidu.com/doc/qianfan-docs/s/4mi400l1m。
    // 与 /v2/coding、/v2/tokenplan/personal 的专属 Key/额度分开，不互作候选。
    endpointCandidates: ["https://qianfan.baidubce.com/v2"],
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      // 官方 Responses 支持名单中的 V4 两款只收 Flash（2026-10-25 起不用 Pro：
      // 贵且效果不如 Flash），窗口按千帆部署的 1M。
      // 纯文本，不继承 DeepSeek 原厂将旧 Flash 别名升级为视觉模型的行为。
      // high 与生成的配置一致；不把 Chat 的 thinking 开关当成 Responses none。
      {
        model: "deepseek-v4-flash",
        displayName: "DeepSeek V4 Flash",
        contextWindow: 1048576,
        inputModalities: ["text"],
        reasoningLevels: ["high"],
      },
    ]),
    category: "cn_official",
    icon: "baidu",
    iconColor: "#2932E1",
  },
  {
    name: "Baidu Qianfan Coding Plan",
    family: "baidu-qianfan",
    planKey: "codingPlan",
    websiteUrl: "https://cloud.baidu.com/product/qianfan_modelbuilder",
    apiKeyUrl:
      "https://console.bce.baidu.com/qianfan/ais/console/applicationConsole/application",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "qianfan_coding",
      "https://qianfan.baidubce.com/v2/coding",
      "qianfan-code-latest",
    ),
    endpointCandidates: ["https://qianfan.baidubce.com/v2/coding"],
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      // 两态（2026-08-15 盘点）：千帆 v2 官方 thinking:{type:enabled/disabled}
      // 覆盖 Coding Plan 主力六模型，官方 OpenCode 接入文档在 /v2/coding 上
      // 对 minimax-m2.5/glm-5/kimi-k2.5 照发该字段。⚠️别名固有缺陷：控制台把
      // qianfan-code-latest 解析到 ernie-4.5-turbo 时 none 不会真关思考
      {
        model: "qianfan-code-latest",
        displayName: "Qianfan Code Latest",
        contextWindow: 131072,
        reasoningLevels: ["none", "high"],
      },
    ]),
    // 千帆 v2 Chat API 官方顶层参数（与智谱同形态）；平台对不支持的参数
    // "忽略不报错"（官方多处明载），别名解析到非清单模型时只失效不 400
    codexChatReasoning: {
      supportsThinking: true,
      supportsEffort: false,
      thinkingParam: "thinking",
      effortParam: "none",
      outputFormat: "reasoning_content",
    },
    category: "cn_official",
    icon: "baidu",
    iconColor: "#2932E1",
  },
  {
    // Token Plan 个人版：2026-07-13 起替代 Coding Plan 发售（Coding Plan
    // 停止新购、存量可用至到期，故上面的旧预设保留）。无别名机制，直接
    // 指定真实模型 id；官方 Codex 接入指南 wire_api 省略=chat 默认，与
    // Coding Plan 同走本地路由。API Key 是订阅页专属 Key（非通用应用 Key）
    name: "Baidu Qianfan Token Plan",
    family: "baidu-qianfan",
    planKey: "tokenPlan",
    websiteUrl: "https://cloud.baidu.com/product/codingplan.html",
    apiKeyUrl: "https://console.bce.baidu.com/qianfan/resource/token-plan",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "qianfan_tokenplan",
      "https://qianfan.baidubce.com/v2/tokenplan/personal",
      "deepseek-v4-flash",
    ),
    endpointCandidates: ["https://qianfan.baidubce.com/v2/tokenplan/personal"],
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      // 阵容与排序=Token Plan 个人版文档（2026-08-14 版）；ernie-5.1 官方
      // 标注 8/20 下线不收。窗口=千帆平台模型列表页口径（2026-08-06 版，
      // glm-5.1 与官方 OpenCode 接入页 198000 双重印证）。2026-10-25 起不列
      // deepseek-v4-pro（贵且效果不如 Flash），默认改为 deepseek-v4-flash
      {
        // 千帆 Token Plan 托管的 DeepSeek V4 是纯文本部署（Coding Plan 文档明写"暂未支持图像理解能力"，附图 400），
        // 与官方端点把 v4-flash 路由到识图的 V4.1 Flash 不同——显式声明纯文本，勿依赖全局名单（#7283 follow-up）
        model: "deepseek-v4-flash",
        displayName: "DeepSeek V4 Flash",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high", "max"],
        inputModalities: ["text"],
      },
      {
        // 平台模型列表无独立条目、思考双清单均未收录——窗口按 v4-flash
        // 同款填，档位无证据不造
        model: "deepseek-v4-flash-0731",
        displayName: "DeepSeek V4 Flash 0731",
        contextWindow: 1048576,
        inputModalities: ["text"],
      },
      {
        // 千帆平台标 1M（≠智谱自家 coding 端点 200K 口径，窗口是平台部署
        // 属性）；thinking 清单（2026-05-27 版）未收录，档位不填
        model: "glm-5.2",
        displayName: "GLM-5.2",
        contextWindow: 1048576,
      },
      {
        model: "glm-5.1",
        displayName: "GLM-5.1",
        contextWindow: 198000,
        // thinking 清单内，且官方 OpenCode 接入页在 Token Plan 端点上对它
        // 一手下发 thinking:{type:"enabled"} → 真实两态
        reasoningLevels: ["none", "high"],
      },
      {
        // thinking 清单未收录，档位不填
        model: "kimi-k2.6",
        displayName: "Kimi K2.6",
        contextWindow: 262144,
      },
    ]),
    // 与 Coding Plan 的差异：这里开 supportsEffort——Coding Plan 因别名不知
    // 解析到谁而保持 false；Token Plan catalog 全为显式模型，默认模型
    // deepseek-v4-flash 在 reasoning_effort 官方清单内（清单仅 v4-pro/v4-flash，
    // 档位仅 high/max）。effortValueMode:"deepseek"（max/xhigh/ultra→max、
    // 其余→high）与千帆官方向下兼容映射（low/medium→high、xhigh→max）逐字
    // 吻合；非清单模型收到 reasoning_effort 按平台明文"忽略不报错"，无害
    codexChatReasoning: {
      supportsThinking: true,
      supportsEffort: true,
      thinkingParam: "thinking",
      effortParam: "reasoning_effort",
      effortValueMode: "deepseek",
      outputFormat: "reasoning_content",
    },
    category: "cn_official",
    icon: "baidu",
    iconColor: "#2932E1",
  },
  {
    name: "千问AI平台",
    family: "qianwen",
    planKey: "payg",
    websiteUrl: "https://platform.qianwenai.com/?utm_content=g_20000002971",
    apiKeyUrl:
      "https://platform.qianwenai.com/home/api-keys?utm_content=g_20000002972",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "qianwenai",
      "https://maas.qianwenaiapi.com/compatible-mode/v1",
      "qwen3.8-max",
    ),
    endpointCandidates: [
      "https://maas.qianwenaiapi.com/compatible-mode/v1",
      "https://dashscope.aliyuncs.com/compatible-mode/v1",
    ],
    // DashScope 原生支持 OpenAI Responses API（/compatible-mode/v1/responses，同一 base_url），无需路由接管转换
    apiFormat: "openai_responses",
    // 档位与窗口照抄官方 Codex model-catalog.local.json——该元数据段落不分
    // 套餐，按量付费与 Token Plan 用同一份（qwen3.8 系只收 low/medium/xhigh，
    // 默认 xhigh；无 high 档，勿按常规四档补齐）
    modelCatalog: modelCatalog([
      {
        model: "qwen3.8-max",
        displayName: "Qwen3.8 Max",
        contextWindow: 983616,
        supportsParallelToolCalls: false,
        reasoningLevels: ["low", "medium", "xhigh"],
        defaultReasoningLevel: "xhigh",
      },
      // 官方 Responses 支持清单中的开放权重型号（2026-09-15）。模型页
      // model-studio/qwen3-8-2-4t-a95b、qwen3-8-27b：总窗口 1000000、思考模式
      // 最大输入 983616；2.4T 纯文本，27B 支持图片/视频。HF 模型卡：effort
      // low/medium/xhigh（默认 xhigh），2.4T 不可关思考。
      // 仅加入按量平台；可用模型受地域与套餐约束，不复制到 Token Plan。
      {
        model: "qwen3.8-2.4t-a95b",
        displayName: "Qwen3.8 2.4T A95B",
        contextWindow: 983616,
        inputModalities: ["text"],
        supportsParallelToolCalls: false,
        reasoningLevels: ["low", "medium", "xhigh"],
        defaultReasoningLevel: "xhigh",
      },
      {
        model: "qwen3.8-27b",
        displayName: "Qwen3.8 27B",
        contextWindow: 983616,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: false,
        reasoningLevels: ["low", "medium", "xhigh"],
        defaultReasoningLevel: "xhigh",
      },
    ]),
    category: "cn_official",
    icon: "qianwenai",
    iconColor: "#624AFF",
  },
  {
    name: "千问AI平台 Token Plan",
    family: "qianwen",
    planKey: "tokenPlan",
    websiteUrl:
      "https://platform.qianwenai.com/pricing/token-plan?utm_content=g_20000002977",
    apiKeyUrl:
      "https://platform.qianwenai.com/home/api-keys?utm_content=g_20000002978",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "qianwenai_token_plan",
      "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
      "qwen4-max",
    ),
    endpointCandidates: [
      "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
      "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1",
    ],
    apiFormat: "openai_responses",
    // 档位与窗口照抄官方 Codex model-catalogs.json（qwen3.8 系只收
    // low/medium/xhigh，默认 xhigh；无 high 档，勿按常规四档补齐）
    modelCatalog: modelCatalog([
      // 2026-12-18：官方 Token Plan 目录（个人版与团队版）已列 qwen4-max，档位
      // low/high/xhigh、默认 high（与 qwen3.8 系不同）；按量计费目录未列，不复制过去
      {
        model: "qwen4-max",
        displayName: "Qwen4 Max",
        contextWindow: 983616,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: false,
        reasoningLevels: ["low", "high", "xhigh"],
        defaultReasoningLevel: "high",
      },
      {
        model: "qwen3.8-max",
        displayName: "Qwen3.8 Max",
        contextWindow: 983616,
        supportsParallelToolCalls: false,
        reasoningLevels: ["low", "medium", "xhigh"],
        defaultReasoningLevel: "xhigh",
      },
      {
        model: "qwen3.8-flash",
        displayName: "Qwen3.8 Flash",
        contextWindow: 983616,
        supportsParallelToolCalls: false,
        reasoningLevels: ["low", "medium", "xhigh"],
        defaultReasoningLevel: "xhigh",
      },
    ]),
    category: "cn_official",
    icon: "qianwenai",
    iconColor: "#624AFF",
  },
  // ===== QwenCloud（DashScope 国际站）=====
  // 与上面国内条目是两套独立站点：域名、控制台、密钥互不通用。
  // 按量付费与 Token Plan 走 /compatible-mode/v1 原生 Responses。
  {
    name: "QwenCloud",
    family: "qwencloud",
    planKey: "payg",
    websiteUrl: "https://home.qwencloud.com/?utm_content=g_20000002974",
    apiKeyUrl: "https://home.qwencloud.com/api-keys?utm_content=g_20000002975",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "qwencloud",
      "https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1",
      "qwen3.8-max",
    ),
    endpointCandidates: [
      "https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1",
      "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
    ],
    apiFormat: "openai_responses",
    // 档位与窗口照抄官方 Codex model-catalogs.json（qwen3.8 系只收
    // low/medium/xhigh，默认 xhigh；无 high 档，勿按常规四档补齐）
    modelCatalog: modelCatalog([
      {
        model: "qwen3.8-max",
        displayName: "Qwen3.8 Max",
        contextWindow: 983616,
        supportsParallelToolCalls: false,
        reasoningLevels: ["low", "medium", "xhigh"],
        defaultReasoningLevel: "xhigh",
      },
      {
        model: "qwen3.8-flash",
        displayName: "Qwen3.8 Flash",
        contextWindow: 983616,
        supportsParallelToolCalls: false,
        reasoningLevels: ["low", "medium", "xhigh"],
        defaultReasoningLevel: "xhigh",
      },
      {
        model: "qwen3.7-max",
        displayName: "Qwen3.7 Max",
        contextWindow: 1000000,
        inputModalities: ["text"],
      },
      // 官方 Responses 支持清单中的开放权重型号（2026-09-15）。模型页
      // model-studio/qwen3-8-2-4t-a95b、qwen3-8-27b：总窗口 1000000、思考模式
      // 最大输入 983616；2.4T 纯文本，27B 支持图片/视频。HF 模型卡：effort
      // low/medium/xhigh（默认 xhigh），2.4T 不可关思考。
      // 仅加入按量平台；可用模型受地域与套餐约束，不复制到 Token Plan。
      {
        model: "qwen3.8-2.4t-a95b",
        displayName: "Qwen3.8 2.4T A95B",
        contextWindow: 983616,
        inputModalities: ["text"],
        supportsParallelToolCalls: false,
        reasoningLevels: ["low", "medium", "xhigh"],
        defaultReasoningLevel: "xhigh",
      },
      {
        model: "qwen3.8-27b",
        displayName: "Qwen3.8 27B",
        contextWindow: 983616,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: false,
        reasoningLevels: ["low", "medium", "xhigh"],
        defaultReasoningLevel: "xhigh",
      },
    ]),
    category: "cn_official",
    icon: "qwencloud",
    iconColor: "#6336E7",
  },
  {
    name: "QwenCloud For Coding",
    family: "qwencloud",
    planKey: "coding",
    websiteUrl: "https://www.qwencloud.com",
    apiKeyUrl: "https://home.qwencloud.com/api-keys",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "qwencloud_coding",
      "https://coding-intl.dashscope.aliyuncs.com/v1",
      "qwen3.7-plus",
    ),
    endpointCandidates: ["https://coding-intl.dashscope.aliyuncs.com/v1"],
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      {
        model: "qwen3.7-plus",
        displayName: "Qwen3.7 Plus",
        contextWindow: 1000000,
      },
      {
        model: "qwen3.6-plus",
        displayName: "Qwen3.6 Plus",
        contextWindow: 1000000,
      },
      {
        model: "qwen3-coder-plus",
        displayName: "Qwen3 Coder Plus",
        contextWindow: 131072,
        inputModalities: ["text"],
      },
    ]),
    category: "cn_official",
    icon: "qwencloud",
    iconColor: "#6336E7",
  },
  {
    name: "QwenCloud Token Plan",
    family: "qwencloud",
    planKey: "tokenPlan",
    websiteUrl:
      "https://www.qwencloud.com/pricing/token-plan?utm_content=g_20000002980",
    apiKeyUrl: "https://home.qwencloud.com/api-keys?utm_content=g_20000002981",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "qwencloud_token_plan",
      "https://token-plan.maas.qwencloudapi.com/compatible-mode/v1",
      "qwen4-max",
    ),
    endpointCandidates: [
      "https://token-plan.maas.qwencloudapi.com/compatible-mode/v1",
      "https://token-plan.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1",
    ],
    apiFormat: "openai_responses",
    // 档位与窗口照抄官方 Codex model-catalogs.json（qwen3.8 系只收
    // low/medium/xhigh，默认 xhigh；无 high 档，勿按常规四档补齐）
    modelCatalog: modelCatalog([
      // 2026-12-18：官方 Token Plan 目录（个人版与团队版）已列 qwen4-max，档位
      // low/high/xhigh、默认 high（与 qwen3.8 系不同）；按量计费目录未列，不复制过去
      {
        model: "qwen4-max",
        displayName: "Qwen4 Max",
        contextWindow: 983616,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: false,
        reasoningLevels: ["low", "high", "xhigh"],
        defaultReasoningLevel: "high",
      },
      {
        model: "qwen3.8-max",
        displayName: "Qwen3.8 Max",
        contextWindow: 983616,
        supportsParallelToolCalls: false,
        reasoningLevels: ["low", "medium", "xhigh"],
        defaultReasoningLevel: "xhigh",
      },
      {
        model: "qwen3.8-flash",
        displayName: "Qwen3.8 Flash",
        contextWindow: 983616,
        supportsParallelToolCalls: false,
        reasoningLevels: ["low", "medium", "xhigh"],
        defaultReasoningLevel: "xhigh",
      },
      {
        model: "qwen3.7-max",
        displayName: "Qwen3.7 Max",
        contextWindow: 1000000,
        inputModalities: ["text"],
      },
    ]),
    category: "cn_official",
    icon: "qwencloud",
    iconColor: "#6336E7",
  },
  {
    name: "Tencent Hunyuan",
    family: "tencent",
    planKey: "payg",
    regionKey: "cn",
    websiteUrl: "https://cloud.tencent.com/product/tokenhub",
    apiKeyUrl: "https://console.cloud.tencent.com/tokenhub/apikey",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "hy3_tokenhub",
      "https://tokenhub.tencentmaas.com/v1",
      "hy3",
    ),
    // 官方备用域名 tencentmaas.cn（文档 1823/130078）；国际站 tokenhub-intl
    // 属不同地域，API Key 不跨站通用，不作候选
    endpointCandidates: [
      "https://tokenhub.tencentmaas.com/v1",
      "https://tokenhub.tencentmaas.cn/v1",
    ],
    // 腾讯 TokenHub 官方 Codex 文档（cloud.tencent.com/document/product/1823/133532）：
    // hy3 原生 Responses（wire_api=responses；官方要求的
    // disable_response_storage=true 在 Codex 里已是恒定行为，恒发 store:false）。
    // ⚠️ 须用 TokenHub API Key（创建时范围需勾选 Hy3）；Coding Plan / Token Plan
    // 订阅 Key 只能走各自 /plan 端点，对本预设的 /v1 不通。
    // hy3 在带 tools 的请求里会把 reasoning_effort=low 服务端自动升为 high
    // （Codex 恒带 tools），默认 high 即真实行为。
    apiFormat: "openai_responses",
    // 无官方 catalog：合成 MiMo 式（shell_command 编辑、不发 freeform apply_patch）
    modelCatalog: modelCatalog([
      {
        model: "hy3",
        displayName: "Hy3",
        contextWindow: 256000,
        // hy3 不在官方图片理解模型名单（1823/136956），纯文本
        inputModalities: ["text"],
        // 官方档位枚举只有 low/high（1823/131208 + 开源权重 chat template
        // 对其他 effort 值直接 raise）；带 tools 时 low 被服务端升为 high
        reasoningLevels: ["low", "high"],
      },
      {
        // 混元指南（1300/80695）：总窗口 1M、最大输入 960k、最大输出 64k，
        // 按最大输入口径填（同千问 983616）；深度思考文档（1300/80637）：
        // reasoning_effort 默认 high，支持 none/high。保留 Hy3 为默认模型。
        model: "hy4-preview",
        displayName: "Hy4 Preview",
        contextWindow: 960000,
        inputModalities: ["text"],
        reasoningLevels: ["none", "high"],
        defaultReasoningLevel: "high",
      },
      {
        model: "hy3-preview",
        displayName: "Hy3 Preview",
        contextWindow: 256000,
        inputModalities: ["text"],
        // 同 hy3：官方枚举 low/high（1823/130930 交错式思考模式文档）
        reasoningLevels: ["low", "high"],
      },
    ]),
    category: "cn_official",
    icon: "hunyuan",
    iconColor: "#0055E9",
  },
  {
    // 腾讯云 Token Plan 个人版（1823/130060，2026-08-21 版）：通用 + Hy 两
    // 系列共用同一端点与 API Key，catalog 合并两系列；Auto 智能路由的调用
    // ID 是 tc-code-latest。kimi-k2.5 官方标注 2026-08-31 下线不收（真 Key
    // 实测仍通，过期即弃）。minimax-m2.5 不在套餐文档表内、但 /plan/v3/models
    // 收录且真 Key 实测可用，照实收录。
    // 注意与 TokenHub 按量 API 市场（1823 线，Hunyuan 预设的 /v1 端点）是
    // 两条产品线：订阅 Key 只能走 /plan 端点，TokenHub Key 对 /plan 不通
    name: "Tencent Token Plan",
    family: "tencent",
    planKey: "tokenPlan",
    regionKey: "cn",
    websiteUrl: "https://cloud.tencent.com/product/tokenhub",
    apiKeyUrl: "https://console.cloud.tencent.com/tokenhub/tokenplan",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "tencent_token_plan",
      "https://api.lkeap.cloud.tencent.com/plan/v3",
      "tc-code-latest",
    ),
    endpointCandidates: ["https://api.lkeap.cloud.tencent.com/plan/v3"],
    // Token Plan 仅提供 Chat Completions；Codex 需要本地路由转换
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      // 阵容=个人版文档（2026-08-21 版）+ /models 实测；窗口=平台型号列表页
      // （intl 1300/78934，2026-08-28 版）口径。思考档位全部真 Key 实测
      // （2026-08-31）：thinking 开关对 tc-code-latest/deepseek/GLM/hy3
      // 真实生效；minimax-m2.5/m2.7 关不掉（参数被静默忽略，非报错），
      // 只列 high 防"选 none 却照样思考"的假档
      {
        model: "tc-code-latest",
        displayName: "Auto",
        // Auto 的窗口只有官方 OpenClaw 接入页给出（1823/130062、
        // 1300/81503）：196608；不写则后端回落 128K 默认值
        contextWindow: 196608,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "deepseek-v4-flash-202605",
        displayName: "DeepSeek V4 Flash",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "minimax-m2.7",
        displayName: "MiniMax M2.7",
        contextWindow: 200000,
        reasoningLevels: ["high"],
      },
      {
        model: "glm-5",
        displayName: "GLM-5",
        contextWindow: 200000,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "glm-5.1",
        displayName: "GLM-5.1",
        contextWindow: 200000,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "glm-5.2",
        displayName: "GLM-5.2",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
      },
      // Hy Token Plan 系列（与通用系列共用端点与 Key）；hy3-preview
      // 调用自动路由至 hy3（官方公告）；纯文本（1823/136956 名单无 hy3）
      {
        model: "hy3",
        displayName: "Hy3",
        contextWindow: 256000,
        inputModalities: ["text"],
        reasoningLevels: ["none", "high"],
      },
      {
        model: "hy3-preview",
        displayName: "Hy3 Preview",
        contextWindow: 256000,
        inputModalities: ["text"],
        reasoningLevels: ["none", "high"],
      },
    ]),
    // 真 Key 实测（2026-08-31）：thinking 参数在 /plan 端点真实生效
    // （开/关均验证，thinking 文档 1300/80637 覆盖 /plan）；reasoning_effort
    // 全模型容忍不报错（含默认 high）。effortValueMode 不声明=passthrough，
    // 档位值域已由各模型 reasoningLevels 限定为实测安全集
    codexChatReasoning: {
      supportsThinking: true,
      supportsEffort: true,
      thinkingParam: "thinking",
      effortParam: "reasoning_effort",
      outputFormat: "reasoning_content",
    },
    category: "cn_official",
    icon: "tencent",
    iconColor: "#0052D9",
  },
  {
    // 国际站（新加坡地域）个人版（intl 1300/81315，2026-08-20 版）：
    // Auto 调用 ID 是 auto（≠国内个人版 tc-code-latest），阵容与国内不同
    // （无 GLM-5/5.1/Hy3，多 GLM-5.2/MiniMax-M3）。端点用国际站文档钦定的
    // tencentcloudmaas.com 域（DNS 实测解析新加坡节点）；国内站文档对新加坡
    // 地域给的是 tokenhub-intl.tencentmaas.com，Key 按站独立不跨站通用，
    // 故互不作候选
    name: "Tencent Token Plan (Intl)",
    family: "tencent",
    planKey: "tokenPlan",
    regionKey: "intl",
    websiteUrl: "https://www.tencentcloud.com/products/tokenhub",
    apiKeyUrl: "https://console.tencentcloud.com/tokenhub/tokenplan",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "tencent_token_plan_intl",
      "https://tokenhub-intl.tencentcloudmaas.com/plan/v3",
      "auto",
    ),
    endpointCandidates: ["https://tokenhub-intl.tencentcloudmaas.com/plan/v3"],
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      // 思考档位真 Key 实测（2026-08-31）：INTL auto 的 thinking 开关真实
      // 生效（与国内 auto 忽略关思考不同）；minimax-m3 关思考生效
      {
        model: "auto",
        displayName: "Auto",
        // Auto 的窗口只有官方 OpenClaw 接入页给出（1823/130062、
        // 1300/81503）：196608；不写则后端回落 128K 默认值
        contextWindow: 196608,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "glm-5.2",
        displayName: "GLM-5.2",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "kimi-k2.6",
        displayName: "Kimi K2.6",
        contextWindow: 262144,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "deepseek-v4-flash-202605",
        displayName: "DeepSeek V4 Flash",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "minimax-m3",
        displayName: "MiniMax M3",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
      },
    ]),
    // thinking/reasoning_effort 实测同国内个人版（全模型容忍、开关生效）
    codexChatReasoning: {
      supportsThinking: true,
      supportsEffort: true,
      thinkingParam: "thinking",
      effortParam: "reasoning_effort",
      outputFormat: "reasoning_content",
    },
    category: "cn_official",
    icon: "tencent",
    iconColor: "#0052D9",
  },
  {
    // Token Plan 企业版专业套餐（1823/130659，2026-08-25 版，广州地域）：
    // kimi-k2.5 官方标注 2026-08-31 下线不收；minimax-m2.5 型号列表已除名
    // 但真 Key 实测仍可用（2026-08-31），照实收录。新加坡地域阵容不同且
    // Key 不跨站，见 (Intl) 预设
    name: "Tencent Token Plan Enterprise Pro",
    family: "tencent",
    planKey: "enterprisePro",
    regionKey: "cn",
    websiteUrl: "https://cloud.tencent.com/product/tokenhub",
    apiKeyUrl: "https://console.cloud.tencent.com/tokenhub/tokenplan-e",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "tencent_token_plan_enterprise_pro",
      "https://tokenhub.tencentmaas.com/plan/v3",
      "auto",
    ),
    // 广州地域为默认端点；国内站企业套餐另可选新加坡地域（1823/130659、
    // 131173 双地域表：tokenhub-intl.tencentmaas.com，需开通新加坡地域，
    // 不支持跨地域调用，故仅作候选端点）
    endpointCandidates: [
      "https://tokenhub.tencentmaas.com/plan/v3",
      "https://tokenhub-intl.tencentmaas.com/plan/v3",
    ],
    // 企业套餐接入表已列 /plan/v3/responses（1823/130659、131173；1300/81489、
    // 81490），但 TokenHub /v1 协议矩阵（1300/80632）标 Kimi K2.7 Code 不支持
    // Responses、DeepSeek V4/GLM-5.2 为服务端转 Chat 的兼容模式；目录与档位均为
    // Chat 实测结果，逐模型真 Key 验证前保持 Chat 路由
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      // 阵容与排序=企业专业版文档广州标签页（2026-08-25 版）。思考档位
      // 全部真 Key 实测（2026-08-31）：glm-5.3 始终思考且档位严格枚举
      // low/high/max（medium/xhigh 直接 400，错误信息即枚举来源）；
      // kimi-k2.7-code(-highspeed) 仅接受 thinking:enabled；
      // minimax-m2.5/m2.7 关思考被静默忽略；国内 auto 同样忽略关思考；
      // 其余模型 thinking 开关真实生效
      {
        model: "auto",
        displayName: "Auto",
        // Auto 的窗口只有官方 OpenClaw 接入页给出（1823/130062、
        // 1300/81503）：196608；不写则后端回落 128K 默认值
        contextWindow: 196608,
        reasoningLevels: ["high"],
      },
      {
        model: "glm-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1048576,
        reasoningLevels: ["low", "high", "max"],
        // 显式默认 high：模板默认 medium 不在严格枚举内会被丢弃，回落
        // canonical.last()=max——最慢最耗额度，非厂商钦定默认（真 Key 实测
        // 未发现无参默认值证据），按预算套餐取向选 high
        defaultReasoningLevel: "high",
      },
      {
        model: "glm-5.2",
        displayName: "GLM-5.2",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "glm-5",
        displayName: "GLM-5",
        contextWindow: 200000,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "glm-5.1",
        displayName: "GLM-5.1",
        contextWindow: 200000,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "glm-5-turbo",
        displayName: "GLM-5 Turbo",
        contextWindow: 200000,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "kimi-k2.7-code",
        displayName: "Kimi K2.7 Code",
        contextWindow: 262144,
        reasoningLevels: ["high"],
      },
      {
        model: "kimi-k2.7-code-highspeed",
        displayName: "Kimi K2.7 Code HighSpeed",
        contextWindow: 262144,
        reasoningLevels: ["high"],
      },
      {
        model: "kimi-k2.6",
        displayName: "Kimi K2.6",
        contextWindow: 262144,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "minimax-m3",
        displayName: "MiniMax M3",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
      },
      {
        // 腾讯 Token Plan 托管的 DeepSeek V4 是纯文本部署（套餐清单 2026-09-10 版模态=文本；vision-exp 未入本预设），
        // 与官方端点把 v4-flash 路由到识图的 V4.1 Flash 不同——显式声明纯文本，勿依赖全局名单（#7283 follow-up）
        model: "deepseek-v4-flash",
        displayName: "DeepSeek V4 Flash",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
        inputModalities: ["text"],
      },
      {
        model: "deepseek-v4-flash-0731",
        displayName: "DeepSeek V4 Flash 0731 GA",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
        inputModalities: ["text"],
      },
      {
        model: "deepseek-v4-flash-202605",
        displayName: "DeepSeek V4 Flash Official",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
        inputModalities: ["text"],
      },
    ]),
    // reasoning_effort 默认 high 全模型实测容忍；glm-5.3 的 medium/xhigh
    // 会 400，档位值域已由各模型 reasoningLevels 限定为实测安全集
    codexChatReasoning: {
      supportsThinking: true,
      supportsEffort: true,
      thinkingParam: "thinking",
      effortParam: "reasoning_effort",
      outputFormat: "reasoning_content",
    },
    category: "cn_official",
    icon: "tencent",
    iconColor: "#0052D9",
  },
  {
    // 国际站企业版专业套餐（intl 1300/81489，2026-08-26 版，新加坡地域）：
    // 阵容为广州地域子集（无 GLM-5/5.1/5-Turbo、Kimi-K2.6、MiniMax-M2.7）
    name: "Tencent Token Plan Enterprise Pro (Intl)",
    family: "tencent",
    planKey: "enterprisePro",
    regionKey: "intl",
    websiteUrl: "https://www.tencentcloud.com/products/tokenhub",
    apiKeyUrl: "https://console.tencentcloud.com/tokenhub/tokenplan-e",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "tencent_token_plan_enterprise_pro_intl",
      "https://tokenhub-intl.tencentcloudmaas.com/plan/v3",
      "auto",
    ),
    // 新加坡地域为默认端点；国际站企业套餐另可选广州地域（1300/81489、
    // 81490 双地域表：tokenhub.tencentcloudmaas.com，需开通广州地域，
    // 不支持跨地域调用，故仅作候选端点）
    endpointCandidates: [
      "https://tokenhub-intl.tencentcloudmaas.com/plan/v3",
      "https://tokenhub.tencentcloudmaas.com/plan/v3",
    ],
    // 企业套餐接入表已列 /plan/v3/responses（1823/130659、131173；1300/81489、
    // 81490），但 TokenHub /v1 协议矩阵（1300/80632）标 Kimi K2.7 Code 不支持
    // Responses、DeepSeek V4/GLM-5.2 为服务端转 Chat 的兼容模式；目录与档位均为
    // Chat 实测结果，逐模型真 Key 验证前保持 Chat 路由
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      // 阵容与排序=国际站企业专业版文档（新加坡地域）。思考档位真 Key
      // 实测（2026-08-31）：INTL auto 关思考真实生效（≠国内 auto 忽略）；
      // glm-5.3 严格枚举 low/high/max；kimi-k2.7-code(-highspeed) 仅
      // thinking:enabled；其余开关生效
      {
        model: "auto",
        displayName: "Auto",
        // Auto 的窗口只有官方 OpenClaw 接入页给出（1823/130062、
        // 1300/81503）：196608；不写则后端回落 128K 默认值
        contextWindow: 196608,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "glm-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1048576,
        reasoningLevels: ["low", "high", "max"],
        // 显式默认 high：模板默认 medium 不在严格枚举内会被丢弃，回落
        // canonical.last()=max——最慢最耗额度，非厂商钦定默认（真 Key 实测
        // 未发现无参默认值证据），按预算套餐取向选 high
        defaultReasoningLevel: "high",
      },
      {
        model: "glm-5.2",
        displayName: "GLM-5.2",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "minimax-m3",
        displayName: "MiniMax M3",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
      },
      {
        model: "kimi-k2.7-code",
        displayName: "Kimi K2.7 Code",
        contextWindow: 262144,
        reasoningLevels: ["high"],
      },
      {
        model: "kimi-k2.7-code-highspeed",
        displayName: "Kimi K2.7 Code HighSpeed",
        contextWindow: 262144,
        reasoningLevels: ["high"],
      },
      {
        // 同国内版：腾讯托管 DeepSeek V4 纯文本，显式声明勿依赖全局名单（#7283 follow-up）
        model: "deepseek-v4-flash",
        displayName: "DeepSeek V4 Flash",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
        inputModalities: ["text"],
      },
      {
        model: "deepseek-v4-flash-0731",
        displayName: "DeepSeek V4 Flash 0731 GA",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
        inputModalities: ["text"],
      },
      {
        model: "deepseek-v4-flash-202605",
        displayName: "DeepSeek V4 Flash Official",
        contextWindow: 1048576,
        reasoningLevels: ["none", "high"],
        inputModalities: ["text"],
      },
    ]),
    // reasoning_effort 默认 high 全模型实测容忍；同国内企业专业版
    codexChatReasoning: {
      supportsThinking: true,
      supportsEffort: true,
      thinkingParam: "thinking",
      effortParam: "reasoning_effort",
      outputFormat: "reasoning_content",
    },
    category: "cn_official",
    icon: "tencent",
    iconColor: "#0052D9",
  },
  {
    // Token Plan 企业版轻享套餐（1823/131173，2026-08-28 版）：仅 Auto 模型。
    // 国内 auto 关思考被静默忽略（真 Key 实测 2026-08-31），只列 high
    name: "Tencent Token Plan Enterprise Lite",
    family: "tencent",
    planKey: "enterpriseLite",
    regionKey: "cn",
    websiteUrl: "https://cloud.tencent.com/product/tokenhub",
    apiKeyUrl: "https://console.cloud.tencent.com/tokenhub/tokenplan-e",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "tencent_token_plan_enterprise_lite",
      "https://tokenhub.tencentmaas.com/plan/v3",
      "auto",
    ),
    // 广州地域为默认端点；国内站企业套餐另可选新加坡地域（1823/130659、
    // 131173 双地域表：tokenhub-intl.tencentmaas.com，需开通新加坡地域，
    // 不支持跨地域调用，故仅作候选端点）
    endpointCandidates: [
      "https://tokenhub.tencentmaas.com/plan/v3",
      "https://tokenhub-intl.tencentmaas.com/plan/v3",
    ],
    // 企业套餐接入表已列 /plan/v3/responses（1823/130659、131173；1300/81489、
    // 81490），但 TokenHub /v1 协议矩阵（1300/80632）标 Kimi K2.7 Code 不支持
    // Responses、DeepSeek V4/GLM-5.2 为服务端转 Chat 的兼容模式；目录与档位均为
    // Chat 实测结果，逐模型真 Key 验证前保持 Chat 路由
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      {
        model: "auto",
        displayName: "Auto",
        // Auto 的窗口只有官方 OpenClaw 接入页给出（1823/130062、
        // 1300/81503）：196608；不写则后端回落 128K 默认值
        contextWindow: 196608,
        reasoningLevels: ["high"],
      },
    ]),
    codexChatReasoning: {
      supportsThinking: true,
      supportsEffort: true,
      thinkingParam: "thinking",
      effortParam: "reasoning_effort",
      outputFormat: "reasoning_content",
    },
    category: "cn_official",
    icon: "tencent",
    iconColor: "#0052D9",
  },
  {
    // 国际站企业版轻享套餐（intl 1300/81490）：新加坡地域（资源调度范围
    // Global），仅 Auto 模型。INTL auto 关思考真实生效（真 Key 实测）
    name: "Tencent Token Plan Enterprise Lite (Intl)",
    family: "tencent",
    planKey: "enterpriseLite",
    regionKey: "intl",
    websiteUrl: "https://www.tencentcloud.com/products/tokenhub",
    apiKeyUrl: "https://console.tencentcloud.com/tokenhub/tokenplan-e",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "tencent_token_plan_enterprise_lite_intl",
      "https://tokenhub-intl.tencentcloudmaas.com/plan/v3",
      "auto",
    ),
    // 新加坡地域为默认端点；国际站企业套餐另可选广州地域（1300/81489、
    // 81490 双地域表：tokenhub.tencentcloudmaas.com，需开通广州地域，
    // 不支持跨地域调用，故仅作候选端点）
    endpointCandidates: [
      "https://tokenhub-intl.tencentcloudmaas.com/plan/v3",
      "https://tokenhub.tencentcloudmaas.com/plan/v3",
    ],
    // 企业套餐接入表已列 /plan/v3/responses（1823/130659、131173；1300/81489、
    // 81490），但 TokenHub /v1 协议矩阵（1300/80632）标 Kimi K2.7 Code 不支持
    // Responses、DeepSeek V4/GLM-5.2 为服务端转 Chat 的兼容模式；目录与档位均为
    // Chat 实测结果，逐模型真 Key 验证前保持 Chat 路由
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      {
        model: "auto",
        displayName: "Auto",
        // Auto 的窗口只有官方 OpenClaw 接入页给出（1823/130062、
        // 1300/81503）：196608；不写则后端回落 128K 默认值
        contextWindow: 196608,
        reasoningLevels: ["none", "high"],
      },
    ]),
    codexChatReasoning: {
      supportsThinking: true,
      supportsEffort: true,
      thinkingParam: "thinking",
      effortParam: "reasoning_effort",
      outputFormat: "reasoning_content",
    },
    category: "cn_official",
    icon: "tencent",
    iconColor: "#0052D9",
  },
  {
    name: "StepFun API",
    family: "stepfun",
    planKey: "payg",
    regionKey: "cn",
    websiteUrl: "https://platform.stepfun.com",
    apiKeyUrl: "https://platform.stepfun.com/interface-key",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "stepfun_api",
      "https://api.stepfun.com/v1",
      "step-5",
    ),
    // 常规 API Responses 官方列 step-5 / step-5-preview / step-3.7-flash（2026-12-18）：
    // platform.stepfun.com/docs/zh/api-reference/responses/responses-create。
    // Step Plan 的 /step_plan/v1 仍单列 Chat，不与按量接口混用。
    endpointCandidates: ["https://api.stepfun.com/v1"],
    apiFormat: "openai_responses",
    modelCatalog: stepFunApiModels(),
    category: "cn_official",
    icon: "stepfun",
    iconColor: "#16D6D2",
  },
  {
    name: "StepFun API en",
    family: "stepfun",
    planKey: "payg",
    regionKey: "intl",
    websiteUrl: "https://platform.stepfun.ai",
    apiKeyUrl: "https://platform.stepfun.ai/interface-key",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "stepfun_api_en",
      "https://api.stepfun.ai/v1",
      "step-5",
    ),
    // 国际站使用独立域名/Key；与 Step Plan 国际预设分别计费。
    endpointCandidates: ["https://api.stepfun.ai/v1"],
    apiFormat: "openai_responses",
    modelCatalog: stepFunApiModels(),
    category: "cn_official",
    icon: "stepfun",
    iconColor: "#16D6D2",
  },
  {
    name: "StepFun",
    family: "stepfun",
    planKey: "stepPlan",
    regionKey: "cn",
    websiteUrl: "https://platform.stepfun.com/step-plan",
    apiKeyUrl: "https://platform.stepfun.com/interface-key",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "stepfun",
      "https://api.stepfun.com/step_plan/v1",
      "step-5",
    ),
    endpointCandidates: ["https://api.stepfun.com/step_plan/v1"],
    apiFormat: "openai_chat",
    modelCatalog: stepFunModels(),
    category: "cn_official",
    icon: "stepfun",
    iconColor: "#16D6D2",
  },
  {
    name: "StepFun en",
    family: "stepfun",
    planKey: "stepPlan",
    regionKey: "intl",
    websiteUrl: "https://platform.stepfun.ai/step-plan",
    apiKeyUrl: "https://platform.stepfun.ai/interface-key",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "stepfun_en",
      "https://api.stepfun.ai/step_plan/v1",
      "step-5",
    ),
    endpointCandidates: ["https://api.stepfun.ai/step_plan/v1"],
    apiFormat: "openai_chat",
    modelCatalog: stepFunModels(),
    category: "cn_official",
    icon: "stepfun",
    iconColor: "#16D6D2",
  },
  {
    name: "ModelScope",
    websiteUrl: "https://modelscope.cn",
    apiKeyUrl: "https://modelscope.cn/my/myaccesstoken",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "modelscope",
      "https://api-inference.modelscope.cn/v1",
      "ZhipuAI/GLM-5.2",
    ),
    endpointCandidates: ["https://api-inference.modelscope.cn/v1"],
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      {
        // 2026-08-15 盘点：GLM-5.1 裸 id 不在 ModelScope 免费 API-Inference
        // 43 条服务清单（只有需自托管阿里云密钥的 :DashScope 变体），换 GLM-5.2
        //（在清单内、免费"魔搭社区"路由）。档位不填：ModelScope 是否把思考
        // 字段透传给上游未证实
        model: "ZhipuAI/GLM-5.2",
        displayName: "ZhipuAI / GLM-5.2",
        contextWindow: 200000,
      },
    ]),
    // 平台方言修正（2026-08-15 盘点）：thinking:{type} 是智谱自家端点形态，
    // ModelScope 平台文档零出现；平台真实开关=顶层 enable_thinking 布尔
    //（官方模型页 extra_body 范例+百炼 GLM 一手文档双证）。整块必须保留——
    // 删掉会落到后端 glm 模型名推断、错误方言原地复活
    codexChatReasoning: {
      supportsThinking: true,
      supportsEffort: false,
      thinkingParam: "enable_thinking",
      effortParam: "none",
      outputFormat: "reasoning_content",
    },
    category: "aggregator",
    icon: "modelscope",
    iconColor: "#624AFF",
  },
  {
    name: "StreamLake",
    family: "streamlake",
    regionKey: "cn",
    websiteUrl: "https://www.streamlake.com",
    apiKeyUrl:
      "https://console.streamlake.com/console/wanqing/api-key?channel=ccswitch",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "streamlake",
      "https://wanqing.streamlakeapi.com/api/gateway/v1/endpoints",
      "kat-coder-pro-v2.5",
    ),
    endpointCandidates: [
      "https://wanqing.streamlakeapi.com/api/gateway/v1/endpoints",
    ],
    // 万擎「Responses API 协议」与 Chat 共用按量 base（/api/gateway/v1/endpoints），
    // 原生 Responses，无需路由接管转换。模型 ID 照抄官方 KwaiKAT 接入指南的
    // kat-coder-pro-v2.5（公共推理点，免建 ep-）；订阅 Coding Plan 改用 /api/gateway/coding/v1
    apiFormat: "openai_responses",
    // 官方只写支持 reasoning.effort、未列档位：同 LongCat 只给 high，不提供 none 假开关
    modelCatalog: streamLakeModels(),
    category: "cn_official",
    icon: "streamlake",
  },
  {
    name: "StreamLake en",
    family: "streamlake",
    regionKey: "intl",
    websiteUrl: "https://console.streamlake.ai",
    apiKeyUrl: "https://console.streamlake.ai/console/api-key?channel=ccswitch",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "streamlake_en",
      "https://vanchin.streamlake.ai/api/gateway/v1/endpoints",
      "kat-coder-pro-v2.5",
    ),
    endpointCandidates: [
      "https://vanchin.streamlake.ai/api/gateway/v1/endpoints",
    ],
    // 国际站接入形态同国内版
    apiFormat: "openai_responses",
    modelCatalog: streamLakeModels(),
    category: "cn_official",
    icon: "streamlake",
  },
  {
    name: "Longcat",
    websiteUrl: "https://longcat.chat/platform",
    apiKeyUrl: "https://longcat.chat/platform/api_keys",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "longcat",
      "https://api.longcat.chat/openai/v1",
      "LongCat-2.5",
    ),
    endpointCandidates: ["https://api.longcat.chat/openai/v1"],
    // 美团 LongCat 官方 Codex 文档用 wire_api=responses 对自家 base_url，原生 Responses，无需路由接管转换
    apiFormat: "openai_responses",
    // 无官方 catalog：合成 MiMo 式（shell_command 编辑、不发 freeform apply_patch）。
    // 注：LongCat 的 /responses 工具类型契约文档化程度最低，建议真机冒烟一次
    modelCatalog: modelCatalog([
      {
        model: "LongCat-2.5",
        displayName: "LongCat 2.5",
        contextWindow: 1048576,
        // LongCat 无档位可调：全站唯一 effort 证据=官方 Codex 示例的 high；
        // 关思考走另一字段 thinking:{type:disabled}（effort 拼写无文档），
        // models API 的 supported_parameters 也不含 reasoning，故不提供 none 假开关
        reasoningLevels: ["high"],
      },
    ]),
    category: "cn_official",
    icon: "longcat",
    iconColor: "#29E154",
  },
  {
    name: "XingChenAGI",
    websiteUrl: "https://www.teleai.com.cn",
    apiKeyUrl:
      "https://console.teleai.com.cn/model-service-web/system-management/api-key",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "xingchenagi",
      "https://api-maas.teleai.com.cn/v1",
      "Xing4.1-Preview",
    ),
    endpointCandidates: ["https://api-maas.teleai.com.cn/v1"],
    // 天翼 AI 官方 Codex 文档用 wire_api=responses 对自家 /v1，原生 Responses，无需路由转换
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      {
        model: "Xing4.1-Preview",
        displayName: "Xing4.1-Preview",
        contextWindow: 1024000,
        inputModalities: ["text"],
        // Responses 文档：reasoning.effort 只认 none / low / high
        reasoningLevels: ["none", "low", "high"],
        defaultReasoningLevel: "high",
      },
    ]),
    category: "cn_official",
    icon: "xingchenagi",
  },
  {
    name: "MiniMax",
    family: "minimax",
    planKey: "tokenPlan",
    regionKey: "cn",
    websiteUrl: "https://platform.minimax.cn",
    apiKeyUrl: "https://platform.minimax.cn/subscribe/token-plan",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "minimax",
      "https://api.minimax.cn/v1",
      "MiniMax-M4",
      { reasoningEffort: "max" },
    ),
    endpointCandidates: ["https://api.minimax.cn/v1"],
    apiFormat: "openai_responses",
    // Token Plan: M4 (default) + M3.1-Flash + DeepSeek-Flash (accepts none).
    modelCatalog: miniMaxPlanModels(),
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
    websiteUrl: "https://platform.minimax.io",
    apiKeyUrl: "https://platform.minimax.io/subscribe/coding-plan",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "minimax_en",
      "https://api.minimax.io/v1",
      "MiniMax-M4",
      { reasoningEffort: "max" },
    ),
    endpointCandidates: ["https://api.minimax.io/v1"],
    apiFormat: "openai_responses",
    modelCatalog: miniMaxPlanModels(),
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
    websiteUrl: "https://platform.minimax.cn",
    apiKeyUrl:
      "https://platform.minimax.cn/user-center/basic-information/interface-key",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "minimax_payg",
      "https://api.minimax.cn/v1",
      "MiniMax-M4",
      { reasoningEffort: "max" },
    ),
    endpointCandidates: ["https://api.minimax.cn/v1"],
    apiFormat: "openai_responses",
    // Pay-as-you-go: M4 + M3.1-Flash only (DeepSeek-Flash is plan-only).
    modelCatalog: miniMaxPaygModels(),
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
    websiteUrl: "https://platform.minimax.io",
    apiKeyUrl:
      "https://platform.minimax.io/user-center/basic-information/interface-key",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "minimax_en_payg",
      "https://api.minimax.io/v1",
      "MiniMax-M4",
      { reasoningEffort: "max" },
    ),
    endpointCandidates: ["https://api.minimax.io/v1"],
    apiFormat: "openai_responses",
    modelCatalog: miniMaxPaygModels(),
    category: "cn_official",
    theme: {
      backgroundColor: "#f64551",
      textColor: "#FFFFFF",
    },
    icon: "minimax",
    iconColor: "#FF6B6B",
  },
  {
    name: "Astron Coding Plan",
    websiteUrl: "https://maas.xfyun.cn/packageSubscription",
    apiKeyUrl: "https://maas.xfyun.cn/packageSubscription",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "astron_coding_plan",
      "https://maas-coding-api.cn-huabei-1.xf-yun.com/v1",
      "astron-code-latest",
    ),
    // 讯飞官方 Codex 配置：www.xfyun.cn/doc/spark/CodingPlan.html。
    // Responses 用 /v1；Chat 的 /v2 以及常规 maas-api 服务均不能混用。
    endpointCandidates: ["https://maas-coding-api.cn-huabei-1.xf-yun.com/v1"],
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      {
        // 别名在控制台切换底层模型；窗口/模态沿用官方保守接入示例。
        model: "astron-code-latest",
        displayName: "Astron Code Latest",
        contextWindow: 92160,
        inputModalities: ["text"],
        reasoningLevels: ["high"],
        defaultReasoningLevel: "high",
      },
    ]),
    category: "cn_official",
    icon: "astron",
  },
  {
    name: "BaiLing",
    websiteUrl: "https://developer.ant-ling.com/zh-CN/docs/",
    apiKeyUrl: "https://chat.ant-ling.com/open",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "bailing",
      "https://api.ant-ling.com/v1",
      "Ling-2.6-1T",
    ),
    endpointCandidates: ["https://api.ant-ling.com/v1"],
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      {
        model: "Ling-2.6-1T",
        displayName: "Ling-2.6-1T",
        contextWindow: 262144,
      },
    ]),
    category: "cn_official",
    icon: "bailing",
  },
  {
    name: "Xiaomi MiMo",
    family: "xiaomi-mimo",
    planKey: "payg",
    websiteUrl: "https://platform.xiaomimimo.com",
    apiKeyUrl: "https://platform.xiaomimimo.com/#/console/api-keys",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "xiaomi_mimo",
      "https://api.xiaomimimo.com/v1",
      "mimo-v2.6-pro",
    ),
    endpointCandidates: ["https://api.xiaomimimo.com/v1"],
    // 小米 MiMo 官方 Codex 文档已声明原生支持 Responses API（wire_api=responses 对自家 base_url），无需路由接管转换
    apiFormat: "openai_responses",
    // 官方目录 2026-09-23 起改为四档（none/low/medium/high）、默认 low。
    // https://mimo.mi.com/docs/tokenplan/integration/codex-configuration
    // v2.6 三款收音频：Responses 的 input_audio + audio_url（data URL）正是 Codex 发的写法。
    // https://mimo.mi.com/docs/en-US/api/chat/responses-post.md
    // 仅同步模型元数据，沿用现有工具传输配置。
    modelCatalog: modelCatalog([
      {
        model: "mimo-v2.6-pro",
        displayName: "MiMo V2.6 Pro",
        contextWindow: 1048576,
        inputModalities: ["text", "image", "audio"],
        supportsParallelToolCalls: false,
        baseInstructions: MIMO_CODEX_BASE_INSTRUCTIONS,
        reasoningLevels: ["none", "low", "medium", "high"],
        defaultReasoningLevel: "low",
      },
      {
        model: "mimo-v2.6-flash",
        displayName: "MiMo V2.6 Flash",
        contextWindow: 1048576,
        inputModalities: ["text", "image", "audio"],
        supportsParallelToolCalls: false,
        baseInstructions: MIMO_CODEX_BASE_INSTRUCTIONS,
        reasoningLevels: ["none", "low", "medium", "high"],
        defaultReasoningLevel: "low",
      },
      {
        model: "mimo-v2.6-pro-ultraspeed",
        displayName: "MiMo V2.6 Pro UltraSpeed",
        contextWindow: 1048576,
        inputModalities: ["text", "image", "audio"],
        supportsParallelToolCalls: false,
        baseInstructions: MIMO_CODEX_BASE_INSTRUCTIONS,
        reasoningLevels: ["none", "low", "medium", "high"],
        defaultReasoningLevel: "low",
      },
    ]),
    category: "cn_official",
    icon: "xiaomimimo",
    iconColor: "#000000",
  },
  {
    name: "Xiaomi MiMo Token Plan (China)",
    family: "xiaomi-mimo",
    planKey: "tokenPlan",
    websiteUrl: "https://platform.xiaomimimo.com/#/token-plan",
    apiKeyUrl: "https://platform.xiaomimimo.com/#/console/plan-manage",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "xiaomi_mimo_token_plan",
      "https://token-plan-cn.xiaomimimo.com/v1",
      "mimo-v2.6-pro",
    ),
    endpointCandidates: ["https://token-plan-cn.xiaomimimo.com/v1"],
    // 小米 MiMo 官方 Codex 文档已声明原生支持 Responses API（wire_api=responses 对自家 base_url），无需路由接管转换
    apiFormat: "openai_responses",
    // 官方目录 2026-09-23 起改为四档（none/low/medium/high）、默认 low。
    // https://mimo.mi.com/docs/tokenplan/integration/codex-configuration
    // v2.6 三款收音频：Responses 的 input_audio + audio_url（data URL）正是 Codex 发的写法。
    // https://mimo.mi.com/docs/en-US/api/chat/responses-post.md
    // 仅同步模型元数据，沿用现有工具传输配置。
    modelCatalog: modelCatalog([
      {
        model: "mimo-v2.6-pro",
        displayName: "MiMo V2.6 Pro",
        contextWindow: 1048576,
        inputModalities: ["text", "image", "audio"],
        supportsParallelToolCalls: false,
        baseInstructions: MIMO_CODEX_BASE_INSTRUCTIONS,
        reasoningLevels: ["none", "low", "medium", "high"],
        defaultReasoningLevel: "low",
      },
      {
        model: "mimo-v2.6-flash",
        displayName: "MiMo V2.6 Flash",
        contextWindow: 1048576,
        inputModalities: ["text", "image", "audio"],
        supportsParallelToolCalls: false,
        baseInstructions: MIMO_CODEX_BASE_INSTRUCTIONS,
        reasoningLevels: ["none", "low", "medium", "high"],
        defaultReasoningLevel: "low",
      },
    ]),
    category: "cn_official",
    icon: "xiaomimimo",
    iconColor: "#000000",
  },
  {
    name: "Baseten",
    websiteUrl: "https://www.baseten.co",
    apiKeyUrl: "https://app.baseten.co/settings/api_keys",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "baseten",
      "https://inference.baseten.co/v1",
      "zai-org/GLM-5.3",
    ),
    endpointCandidates: ["https://inference.baseten.co/v1"],
    // 只有 /v1/chat/completions 与 beta 的 /v1/messages，文档与 OpenAPI 都没有
    // /v1/responses（docs.baseten.co/development/model-apis/overview，
    // 2026-10-14 核对），走本地路由转 Chat
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      // 档位来源：https://docs.baseten.co/inference/model-apis/reasoning
      //（2026-10-14）。GLM-5.3 系列平台声明 none/low/high/max，但注明 none 按
      // low 处理（假关），故不列 none；首行 = 默认模型，须与 config 的 model 一致
      {
        model: "zai-org/GLM-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "high",
      },
      // Kimi K3：API 不传 effort 时默认 max；显式 high，与 config.toml 一致
      {
        model: "moonshotai/Kimi-K3",
        displayName: "Kimi K3",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["none", "low", "high", "max"],
        defaultReasoningLevel: "high",
      },
      {
        model: "zai-org/GLM-5.3-Flash",
        displayName: "GLM-5.3 Flash",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "high",
      },
      // V4.1 Flash 不支持 low（传了按默认档处理）；1017 是 2026-10-17 的新版
      //（models.dev baseten，1M 窗口）
      {
        model: "deepseek-ai/DeepSeek-V4.1-Flash-1017",
        displayName: "DeepSeek V4.1 Flash 1017",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["none", "high", "max"],
        defaultReasoningLevel: "high",
      },
      {
        model: "zai-org/GLM-5.3-Fast",
        displayName: "GLM-5.3 Fast",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "high",
      },
    ]),
    // 思考开关是嵌套的 chat_template_args.enable_thinking，与顶层
    // enable_thinking 对不上，不声明开关；effort 按 OpenAPI 枚举
    //（none|minimal|low|medium|high|xhigh|max）原样透传
    codexChatReasoning: {
      supportsThinking: false,
      supportsEffort: true,
      thinkingParam: "none",
      effortParam: "reasoning_effort",
      effortValueMode: "passthrough",
      outputFormat: "reasoning_content",
    },
    category: "aggregator",
    icon: "baseten",
  },
  {
    name: "Novita AI",
    websiteUrl: "https://novita.ai",
    apiKeyUrl: "https://novita.ai",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "novita",
      "https://api.novita.ai/openai/v1",
      "zai-org/glm-5.3",
    ),
    endpointCandidates: ["https://api.novita.ai/openai/v1"],
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      // 官方可用目录（2026-09-10）：https://api.novita.ai/openai/v1/models
      // GLM-5.3 为 text-only、1M；平台未逐模型确认 enable_thinking/effort。
      {
        model: "zai-org/glm-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1048576,
        inputModalities: ["text"],
        reasoningLevels: ["high"],
      },
    ]),
    // 不沿用旧模型的开关推断；保留显式覆盖，阻止按模型名注入原厂参数。
    codexChatReasoning: {
      supportsThinking: false,
      supportsEffort: false,
      thinkingParam: "none",
      effortParam: "none",
      outputFormat: "reasoning_content",
    },
    category: "aggregator",
    icon: "novita",
    iconColor: "#000000",
  },
  {
    name: "xAI (Grok)",
    websiteUrl: "https://x.ai/api",
    apiKeyUrl: "https://console.x.ai",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig("xai", "https://api.x.ai/v1", "grok-4.7"),
    endpointCandidates: ["https://api.x.ai/v1"],
    // xAI 官方以 /v1/responses 为一等端点（docs.x.ai api-reference）：Codex 硬依赖的
    // store:false / include=["reasoning.encrypted_content"] / reasoning effort 均支持，
    // 原生 Responses，无需路由接管转换
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      // https://docs.x.ai/developers/models/grok-4.7（2026-09-23 收录；
      // 2026-11-03 复核：官方默认 effort=high，子集最高档为 xhigh → 显式声明）
      {
        model: "grok-4.7",
        displayName: "Grok 4.7",
        contextWindow: 500000,
        supportsParallelToolCalls: true,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "medium", "high", "xhigh"],
        defaultReasoningLevel: "high",
      },
      {
        model: "grok-4.5",
        displayName: "Grok 4.5",
        contextWindow: 500000,
        supportsParallelToolCalls: true,
        inputModalities: ["text", "image"],
        // 实测（2026-08-30，native /v1/responses 逐档探测）：grok-4.5 接受
        // low/medium/high/xhigh，拒绝 max（HTTP 400 "Invalid reasoning
        // effort"）；"Reasoning cannot be disabled" 故无 none 档。Codex 不按
        // catalog clamp 越界档位（Desktop UI 选出的 max 会原样发出），此列表
        // 必须与上游实收集合一致，勿凭文档增删。
        // ⚠️ docs.x.ai/developers/grok-4-5 页面实际渲染的是 grok-4.6 内容勿引
        reasoningLevels: ["low", "medium", "high", "xhigh"],
      },
    ]),
    category: "third_party",
    icon: "xai",
    iconColor: "#000000",
  },
  {
    name: "xAI (Grok) OAuth",
    websiteUrl: "https://x.ai/grok",
    auth: generateThirdPartyAuth(""),
    // 托管 OAuth：真实 token 由本地代理按请求注入，CodexAdapter 硬定向
    // api.x.ai；这里的 base_url / 空 auth 只是配置快照，转发时不生效。
    // requires_openai_auth 必须是 false：keyless + true 会被后端安全闸
    // 拒绝切换（后端写入层对存量卡也会强制归一为 false）。
    config: generateThirdPartyConfig("xai", "https://api.x.ai/v1", "grok-4.7", {
      requiresOpenAiAuth: false,
    }),
    apiFormat: "openai_responses",
    providerType: "xai_oauth",
    requiresOAuth: true,
    modelCatalog: modelCatalog([
      // 同 API-key 条目（docs.x.ai 2026-11-03 复核：官方默认 effort=high）
      {
        model: "grok-4.7",
        displayName: "Grok 4.7",
        contextWindow: 500000,
        supportsParallelToolCalls: true,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "medium", "high", "xhigh"],
        defaultReasoningLevel: "high",
      },
      {
        model: "grok-4.5",
        displayName: "Grok 4.5",
        contextWindow: 500000,
        supportsParallelToolCalls: true,
        inputModalities: ["text", "image"],
        // 实测（2026-08-30，native /v1/responses 逐档探测）：grok-4.5 接受
        // low/medium/high/xhigh，拒绝 max（HTTP 400 "Invalid reasoning
        // effort"）；"Reasoning cannot be disabled" 故无 none 档。Codex 不按
        // catalog clamp 越界档位（Desktop UI 选出的 max 会原样发出），此列表
        // 必须与上游实收集合一致，勿凭文档增删。
        // ⚠️ docs.x.ai/developers/grok-4-5 页面实际渲染的是 grok-4.6 内容勿引
        reasoningLevels: ["low", "medium", "high", "xhigh"],
      },
    ]),
    category: "third_party",
    icon: "xai",
    iconColor: "#000000",
  },
  {
    name: "Nvidia",
    websiteUrl: "https://build.nvidia.com",
    apiKeyUrl: "https://build.nvidia.com/settings/api-keys",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "nvidia",
      "https://integrate.api.nvidia.com/v1",
      "moonshotai/kimi-k2.6",
    ),
    endpointCandidates: ["https://integrate.api.nvidia.com/v1"],
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      {
        // NIM 上 moonshotai/kimi-k3 已于 2026-10-15 下线（410），K2.6 是现存唯一 Kimi；
        // K2.6 在 NIM 的思考参数未实测，档位与 codexChatReasoning 先不声明
        model: "moonshotai/kimi-k2.6",
        displayName: "Kimi K2.6",
        contextWindow: 262144,
        inputModalities: ["text", "image"],
      },
    ]),
    category: "aggregator",
    icon: "nvidia",
    iconColor: "#000000",
  },
  {
    name: "Ollama Cloud",
    websiteUrl: "https://ollama.com",
    apiKeyUrl: "https://ollama.com/settings/keys",
    auth: generateThirdPartyAuth(""),
    // 官方 OpenAI 兼容文档（docs.ollama.com/api/openai-compatibility，
    // 2026-10-14 核对）：云端 base 为 https://ollama.com/v1，/v1/responses
    // 只支持无状态（不认 previous_response_id；Codex 恒发 store:false、
    // 每轮发完整 input，不受影响）
    config: generateThirdPartyConfig(
      "ollama_cloud",
      "https://ollama.com/v1",
      "glm-5.3",
    ),
    endpointCandidates: ["https://ollama.com/v1"],
    // 云端不支持 custom/freeform 工具回放与内置 web search：NativeResponses
    // 档案不发 freeform apply_patch，改用 shell_command 改文件
    apiFormat: "openai_responses",
    // 档位取平台自己声明的 https://ollama.com/api/show thinking.values
    //（2026-10-14）；平台声明的关闭值是 false 而非 none，Codex 的 none 能否
    // 映射过去未证实，故不列 none。每档都含 high，后端保留模板默认 high，与
    // config 的 model_reasoning_effort = "high" 一致，无需 defaultReasoningLevel。
    // minimax-m3 平台未声明档位，不收。首行 = 默认模型，须与 config 的 model 一致
    modelCatalog: modelCatalog([
      {
        model: "glm-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1048576,
        inputModalities: ["text"],
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "glm-5.3-flash",
        displayName: "GLM-5.3-Flash",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "kimi-k3",
        displayName: "Kimi K3",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "deepseek-v4.1-flash",
        displayName: "DeepSeek V4.1 Flash",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
      },
    ]),
    category: "cloud_provider",
    icon: "ollama",
  },
  {
    name: "Ollama",
    websiteUrl: "https://ollama.com",
    // 本机服务端不校验 Key，但表单要求必填，预填占位值 ollama（同官方示例）
    auth: generateThirdPartyAuth("ollama"),
    // 本机 /v1/responses（docs.ollama.com/api/openai-compatibility，2026-10-14
    // 核对）：文档写 v0.13.3 起，Codex 自己对 --oss 要求 0.13.4+；只支持无状态
    // 请求（不认 previous_response_id）；Codex 恒发 store:false、每轮发完整
    // input，不受影响。默认只监听 127.0.0.1:11434。gpt-oss:20b 是 codex --oss
    // 的默认模型（docs.ollama.com/integrations/codex），需先 ollama pull，或换成
    // 自己已下载的模型 / 用「获取模型」从 /v1/models 拉取
    config: generateThirdPartyConfig(
      "ollama",
      "http://localhost:11434/v1",
      "gpt-oss:20b",
    ),
    endpointCandidates: [
      "http://localhost:11434/v1",
      "http://127.0.0.1:11434/v1",
    ],
    // 本机 Responses 不认 custom 工具，回放 custom_tool_call 直接报 unknown
    // input item type（ollama 源码 openai/responses.go）：NativeResponses 档案
    // 不发 freeform apply_patch，改用 shell_command。Ollama 自己生成的 Codex
    // 目录也是不带工具、不并行（cmd/launch/codex.go）
    apiFormat: "openai_responses",
    // 窗口取模型原生值；实际受服务端限制（显存低于 24 GiB 默认只有 4k），
    // 官方要求编程工具至少 64k（docs.ollama.com/context-length）。gpt-oss 档位
    // 取 ollama.com/api/show 的 thinking.values；qwen3.5 只支持开关，文档写
    // none 映射为关、其余档位映射为开，故两态。都含 high，沿用模板默认 high。
    // 首行 = 默认模型，须与 config 的 model 一致
    modelCatalog: modelCatalog([
      {
        model: "gpt-oss:20b",
        displayName: "GPT-OSS 20B",
        contextWindow: 131072,
        inputModalities: ["text"],
        supportsParallelToolCalls: false,
        reasoningLevels: ["low", "medium", "high"],
      },
      {
        model: "gpt-oss:120b",
        displayName: "GPT-OSS 120B",
        contextWindow: 131072,
        inputModalities: ["text"],
        supportsParallelToolCalls: false,
        reasoningLevels: ["low", "medium", "high"],
      },
      {
        model: "qwen3.5",
        displayName: "Qwen3.5",
        contextWindow: 262144,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: false,
        reasoningLevels: ["none", "high"],
      },
    ]),
    category: "local",
    icon: "ollama",
  },
  {
    name: "LM Studio",
    websiteUrl: "https://lmstudio.ai",
    // 默认不鉴权，但表单要求必填，预填官方占位值 lmstudio；开启 Require
    // Authentication 后换成 App 里创建的 API Token
    auth: generateThirdPartyAuth("lmstudio"),
    // 本机 /v1/responses（0.3.29 起，lmstudio.ai/blog/lmstudio-v0.3.29、
    // lmstudio.ai/docs/integrations/codex，2026-10-14 核对），base 带 /v1，支持
    // 流式、previous_response_id 与函数工具。lmstudio 是 Codex 内置的保留
    // provider id，这里照常写 [model_providers.custom]。openai/gpt-oss-20b 是
    // codex --oss 的默认模型，需先在 LM Studio 下载，或换成自己已下载的模型 /
    // 用「获取模型」从 /v1/models 拉取
    config: generateThirdPartyConfig(
      "lm_studio",
      "http://localhost:1234/v1",
      "openai/gpt-oss-20b",
    ),
    endpointCandidates: [
      "http://localhost:1234/v1",
      "http://127.0.0.1:1234/v1",
    ],
    // 文档所说的 custom tool calling 指函数工具，是否接受 type=custom 的
    // freeform apply_patch 未证实：NativeResponses 档案不发 freeform，改用
    // shell_command，两种情况都安全
    apiFormat: "openai_responses",
    // 窗口取模型原生值；实际受 LM Studio 加载模型时的 context length 限制
    //（UI 设置或 lms load --context-length），官方要求至少约 25K，加载窗口
    // 更小时一起调小。档位取 LM Studio 声明的 reasoning.effort 枚举（blog
    // v0.3.29），含 high，沿用模板默认 high。首行 = 默认模型，须与 config 的
    // model 一致
    modelCatalog: modelCatalog([
      {
        model: "openai/gpt-oss-20b",
        displayName: "GPT-OSS 20B",
        contextWindow: 131072,
        inputModalities: ["text"],
        reasoningLevels: ["low", "medium", "high"],
      },
    ]),
    category: "local",
    icon: "lmstudio",
  },
  {
    name: "llama.cpp",
    websiteUrl: "https://github.com/ggml-org/llama.cpp",
    // 不带 --api-key 启动时不校验 Key，但表单要求必填，预填占位值 no-key（同
    // README 示例）；带了 --api-key 就填那个值
    auth: generateThirdPartyAuth("no-key"),
    // 本机 llama-server 的 /v1/responses（b7793 起，PR #18486；github.com/
    // ggml-org/llama.cpp/blob/master/tools/server/README.md，2026-10-14 核对），
    // base 带 /v1。只是部分实现：内部先转成 Chat 再处理，不认
    // previous_response_id；Codex 恒发 store:false、每轮发完整 input，
    // 不受影响。默认端口 b11521（PR #30159）起为 9931，v0.6.0 及更早、Homebrew
    // 与 Docker 仍是 8080，见候选地址；只监听 IPv4 的 127.0.0.1。默认模型取
    // ggml-org 官方 GGUF 的 Qwen3-Coder 30B A3B，换成自己已下载的模型，或用
    // 「获取模型」从 /v1/models 拉取（单模型启动时 model 字段被忽略）
    config: generateThirdPartyConfig(
      "llamacpp",
      "http://127.0.0.1:9931/v1",
      "ggml-org/Qwen3-Coder-30B-A3B-Instruct-Q8_0-GGUF",
    ),
    endpointCandidates: [
      "http://127.0.0.1:9931/v1",
      "http://127.0.0.1:8080/v1",
    ],
    // 非 function 工具（custom / web_search / namespace）自 b9161（PR #23041）起
    // 被跳过而不报错，输入里出现 custom_tool_call 则直接 400（源码
    // tools/server/server-chat.cpp）：NativeResponses 档案不发 freeform
    // apply_patch，改用 shell_command 改文件。MCP 的 namespace 工具同样会被跳过，
    // 需要时改 openai_chat 走路由
    apiFormat: "openai_responses",
    // Qwen3-Coder 不思考；llama.cpp 把 reasoning_effort 交给模型模板处理，该模板
    // 不读，照 Nebius 先例只钉单档 high，与模板默认 high 一致。窗口取模型原生值，
    // 本地实际窗口受 -c / --fit / -np 限制（以 /v1/models 的 meta.n_ctx 为准），
    // 更小时一起调小。首行 = 默认模型，须与 config 的 model 一致
    modelCatalog: modelCatalog([
      {
        model: "ggml-org/Qwen3-Coder-30B-A3B-Instruct-Q8_0-GGUF",
        displayName: "Qwen3-Coder 30B A3B",
        contextWindow: 262144,
        inputModalities: ["text"],
        reasoningLevels: ["high"],
      },
    ]),
    category: "local",
    icon: "llamacpp",
  },
  {
    name: "vLLM",
    websiteUrl: "https://vllm.ai",
    // 不带 --api-key 启动时不校验 Key，但表单要求必填，预填官方占位值 dummy
    //（vLLM Codex 接入页写 VLLM_API_KEY=dummy）；带了 --api-key 就填那个值
    auth: generateThirdPartyAuth("dummy"),
    // 本机 vllm serve 的 /v1/responses（docs.vllm.ai/en/stable/serving/
    // integrations/codex，v0.31.0 源码，2026-10-14 核对），base 带 /v1，官方写法
    // 即 wire_api = "responses"；非 gpt-oss 模型的函数调用自 v0.11.1 起支持，
    // 统一要求 vLLM ≥ 0.23.0。store 默认被静默关掉；Codex 恒发 store:false、
    // 每轮发完整 input，不受影响。默认端口 8000，不带 --host 时监听全部
    // IPv4 网卡，建议加 --host 127.0.0.1；工具调用要启动时加
    // --enable-auto-tool-choice --tool-call-parser qwen3_coder（思考另加
    // --reasoning-parser qwen3）。默认模型取 Codex 接入页的示例
    // Qwen/Qwen3.6-27B，须与 /v1/models 的 id 一致，换成自己已下载的模型，或用
    // 「获取模型」从 /v1/models 拉取
    config: generateThirdPartyConfig(
      "vllm",
      "http://localhost:8000/v1",
      "Qwen/Qwen3.6-27B",
    ),
    endpointCandidates: [
      "http://localhost:8000/v1",
      "http://127.0.0.1:8000/v1",
    ],
    // v0.31.0 的非 Harmony 路径只把 function / namespace 工具放进 prompt，custom
    // 与 web_search 被静默丢弃，回放 custom_tool_call 报 Unsupported input item
    // type（vllm entrypoints/openai/responses/utils.py）：NativeResponses 档案
    // 不发 freeform apply_patch，改用 shell_command 改文件。完整支持（PR #57322）
    // 尚未发版，发版前不要改档案
    apiFormat: "openai_responses",
    // vLLM 把 reasoning_effort 交给 chat template，用户没设 enable_thinking 时
    // 自动设成 effort != "none"（responses/protocol.py，v0.31.0），Qwen3.6 模板
    // 只有开关、没有档位差异，故两态；含 high，沿用模板默认 high。窗口取模型
    // 原生值，本地实际窗口受 --max-model-len 限制，更小时一起调小。首行 = 默认
    // 模型，须与 config 的 model 一致
    modelCatalog: modelCatalog([
      {
        model: "Qwen/Qwen3.6-27B",
        displayName: "Qwen3.6 27B",
        contextWindow: 262144,
        inputModalities: ["text", "image"],
        reasoningLevels: ["none", "high"],
      },
    ]),
    category: "local",
    icon: "vllm",
  },
  {
    name: "Meta Model API",
    websiteUrl: "https://dev.meta.ai",
    apiKeyUrl: "https://dev.meta.ai",
    auth: generateThirdPartyAuth(""),
    // 官方 Codex 接入文档（dev.meta.ai/docs/coding-agents.md，2026-10-14 核对）：
    // wire_api = "responses"，base 带 /v1，Bearer，默认 effort high
    config: generateThirdPartyConfig(
      "meta",
      "https://api.meta.ai/v1",
      "muse-wonder-1.0",
    ),
    endpointCandidates: ["https://api.meta.ai/v1"],
    // Responses 接受 custom 工具（dev.meta.ai/docs/tool-calling.md，Chat 才
    // 400），这里不是拒收问题；NativeResponses 档案靠 shell_command 改文件，
    // 不开 verbosity（文档注明未实现）
    apiFormat: "openai_responses",
    // 档位来源：dev.meta.ai/docs/models.md 与 reasoning.md（2026-10-14）。两款
    // 都常开思考，none 返回 400 故不列；minimal 到 max 全支持（max 只限非
    // contributor 版本）。每档都含 high，后端保留模板默认 high，与 config 的
    // model_reasoning_effort = "high" 一致，无需 defaultReasoningLevel。
    // 首行 = 默认模型，须与 config 的 model 一致
    modelCatalog: modelCatalog([
      {
        model: "muse-wonder-1.0",
        displayName: "Muse Wonder 1.0",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["minimal", "low", "medium", "high", "xhigh", "max"],
      },
      {
        model: "muse-spark-1.3",
        displayName: "Muse Spark 1.3",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["minimal", "low", "medium", "high", "xhigh", "max"],
      },
    ]),
    category: "cn_official",
    icon: "meta",
  },
  {
    name: "DeepInfra",
    websiteUrl: "https://deepinfra.com",
    apiKeyUrl: "https://deepinfra.com/dash/api_keys",
    auth: generateThirdPartyAuth(""),
    // 官方 Responses 文档（docs.deepinfra.com/api-reference/responses/
    // openai-responses.md，2026-10-14 核对）路径为 POST /v1/responses，Bearer
    // 鉴权；/v1/openai/responses 也存在（无 Key 401）但文档未写，按文档用 /v1
    config: generateThirdPartyConfig(
      "deepinfra",
      "https://api.deepinfra.com/v1",
      "deepseek-ai/DeepSeek-V4.1-Flash-1017",
    ),
    endpointCandidates: ["https://api.deepinfra.com/v1"],
    // 文档列了 function / web_search / namespace 工具，没写 custom 工具：
    // NativeResponses 档案不发 freeform apply_patch，改用 shell_command 改文件。
    // 文档未列支持 Responses 的模型清单，逐模型可用性未经真 Key 实测
    apiFormat: "openai_responses",
    // 平台没有逐模型档位声明（docs.deepinfra.com/chat/reasoning.md 只给通用
    // 枚举），退回厂商官方档位：DeepSeek 同 DeepSeek 直连预设，Kimi K3、
    // GLM-5.3 同各自官方预设，均为 low/high/max。GLM-5.2 已于 2026-10-24 从目录移除
    // （公开 /v1/openai/models 已有 GLM-5.3）。每档都含 high，与 config 的 model_reasoning_effort = "high" 一致，
    // 无需 defaultReasoningLevel。窗口取 https://api.deepinfra.com/models/<id>
    // 同日元数据。首行 = 默认模型，须与 config 的 model 一致
    modelCatalog: modelCatalog([
      {
        model: "deepseek-ai/DeepSeek-V4.1-Flash-1017",
        displayName: "DeepSeek V4.1 Flash 1017",
        contextWindow: 1048576,
        inputModalities: ["text"],
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "moonshotai/Kimi-K3",
        displayName: "Kimi K3",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "zai-org/GLM-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1048576,
        inputModalities: ["text"],
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "zai-org/GLM-5.3-Flash",
        displayName: "GLM-5.3 Flash",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
      },
    ]),
    category: "aggregator",
    icon: "deepinfra",
  },
  {
    name: "Vercel AI Gateway",
    family: "vercel",
    planKey: "payg",
    websiteUrl: "https://vercel.com/ai-gateway",
    apiKeyUrl:
      "https://vercel.com/d?to=%2F%5Bteam%5D%2F%7E%2Fai-gateway%2Fapi-keys",
    auth: generateThirdPartyAuth(""),
    // 官方 Codex 接入文档（vercel.com/docs/ai-gateway/coding-agents/openai-codex，
    // 2026-10-14 核对）：base 为 /codex/v1、wire_api 只能是 responses，文档默认
    // openai/gpt-6-astra，这里和其他中转站统一用 gpt-6.2-sol。/codex/v1/models 按 Codex ModelsResponse 返回，其余
    // 路径落回标准 /v1
    config: generateThirdPartyConfig(
      "vercel",
      "https://ai-gateway.vercel.sh/codex/v1",
      "openai/gpt-6.2-sol",
    ),
    endpointCandidates: ["https://ai-gateway.vercel.sh/codex/v1"],
    // 平台目录对全部模型声明 apply_patch_tool_type = freeform（含 Claude），
    // 但未经真 Key 实测非 OpenAI 模型经 Responses 收 custom 工具
    apiFormat: "openai_responses",
    // 窗口、模态、并行工具与档位取 GET https://ai-gateway.vercel.sh/codex/v1/models
    // 同日公开快照：GPT-6 系 272000（/v1/models 写 1050000，但 Codex 面给
    // 272000，且 272K 以上计费翻倍；6.2 Sol 的 Codex 面 2026-12-07 给 500000，
    // 同样因计费取 272000），Claude 5.5 系 1000000。档位按 Codex 面的
    // supported_reasoning_levels，GPT-6 Astra / 6.2 Sol 另声明的 ultra（自动
    // 分派任务）不放。每档都含 high，与 config 的 model_reasoning_effort =
    // "high" 一致，无需 defaultReasoningLevel。首行 = 默认模型，须与 config 的
    // model 一致
    modelCatalog: modelCatalog([
      {
        model: "openai/gpt-6.2-sol",
        displayName: "GPT-6.2 Sol",
        contextWindow: 272000,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
      },
      {
        model: "openai/gpt-6-astra",
        displayName: "GPT-6 Astra",
        contextWindow: 272000,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
      },
      {
        model: "openai/gpt-6-luna",
        displayName: "GPT-6 Luna",
        contextWindow: 272000,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
      },
      {
        model: "anthropic/claude-sonnet-5.5",
        displayName: "Claude Sonnet 5.5",
        contextWindow: 1000000,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "medium", "high", "xhigh"],
      },
      {
        model: "anthropic/claude-opus-5.5",
        displayName: "Claude Opus 5.5",
        contextWindow: 1000000,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "medium", "high", "xhigh"],
      },
    ]),
    category: "aggregator",
    icon: "vercel",
  },
  {
    name: "Vercel Token Pass",
    family: "vercel",
    planKey: "tokenPass",
    websiteUrl: "https://vercel.com/docs/ai-gateway/token-pass",
    apiKeyUrl:
      "https://vercel.com/d?to=%2F%5Bteam%5D%2F%7E%2Fai-gateway%2Fapi-keys",
    auth: generateThirdPartyAuth(""),
    // 与按量付费版同一个端点。只列 Token Pass 包含的型号，其余型号会扣充值余额；
    // 默认型号同官方示例（token-pass/coding-agents）。未经 Key 实测（2026-12-19）
    config: generateThirdPartyConfig(
      "vercel_token_pass",
      "https://ai-gateway.vercel.sh/codex/v1",
      "zai/glm-5.3",
    ),
    endpointCandidates: ["https://ai-gateway.vercel.sh/codex/v1"],
    apiFormat: "openai_responses",
    // 窗口、模态、档位取 GET https://ai-gateway.vercel.sh/codex/v1/models
    modelCatalog: modelCatalog([
      {
        model: "zai/glm-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1000000,
        inputModalities: ["text"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "medium", "high", "xhigh"],
      },
      {
        model: "zai/glm-5.3-flash",
        displayName: "GLM-5.3 Flash",
        contextWindow: 1000000,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "medium", "high", "xhigh"],
      },
      {
        model: "moonshotai/kimi-k3.1-pro",
        displayName: "Kimi K3.1 Pro",
        contextWindow: 1000000,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "medium", "high", "xhigh"],
      },
      {
        model: "deepseek/deepseek-v4.1-flash",
        displayName: "DeepSeek V4.1 Flash",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        supportsParallelToolCalls: true,
        reasoningLevels: ["low", "medium", "high", "xhigh"],
      },
    ]),
    category: "aggregator",
    icon: "vercel",
  },
  {
    name: "Nebius Token Factory",
    websiteUrl: "https://nebius.com/token-factory",
    apiKeyUrl: "https://tokenfactory.nebius.com/project/api-keys",
    auth: generateThirdPartyAuth(""),
    // 官方 base 为 https://api.tokenfactory.nebius.com/v1（docs.tokenfactory.
    // nebius.com/switch.md，2026-10-14 核对），OpenAPI（api.tokenfactory.
    // nebius.com/openapi.json）有 POST /v1/responses，Bearer 鉴权，无 Key 401
    config: generateThirdPartyConfig(
      "nebius",
      "https://api.tokenfactory.nebius.com/v1",
      "zai-org/GLM-5.3",
    ),
    endpointCandidates: ["https://api.tokenfactory.nebius.com/v1"],
    // Responses schema 收 custom / namespace / apply_patch 工具与
    // reasoning.encrypted_content，但照搬自 OpenAI SDK，真实模型是否处理未经
    // 真 Key 实测；NativeResponses 档案不发 freeform apply_patch，改用
    // shell_command 改文件
    apiFormat: "openai_responses",
    // 模型、窗口与模态取官方公开目录 tokenfactory.nebius.com/api/public/
    // models_info 同日快照，只收 use_cases 含 responses_api 的固定版本 ID。
    // 平台不按模型声明档位，Responses 的 reasoning.effort 枚举又没有 max，
    // 厂商官方 low/high/max 照抄会被拒，故每档只钉 high（与 config 的
    // model_reasoning_effort = "high" 一致），真 Key 实测出枚举后再扩。
    // Kimi K2.7 Code 目录 type 为 text2text、use_cases 却含 image，保守按纯文本。
    // 首行 = 默认模型，须与 config 的 model 一致
    modelCatalog: modelCatalog([
      {
        model: "zai-org/GLM-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1024000,
        inputModalities: ["text"],
        reasoningLevels: ["high"],
      },
      {
        model: "zai-org/GLM-5.3-Flash",
        displayName: "GLM-5.3-Flash",
        contextWindow: 1024000,
        inputModalities: ["text", "image"],
        reasoningLevels: ["high"],
      },
      {
        model: "moonshotai/Kimi-K3",
        displayName: "Kimi K3",
        contextWindow: 1024000,
        inputModalities: ["text", "image"],
        reasoningLevels: ["high"],
      },
      {
        model: "moonshotai/Kimi-K2.7-Code",
        displayName: "Kimi K2.7 Code",
        contextWindow: 262144,
        inputModalities: ["text"],
        reasoningLevels: ["high"],
      },
      {
        model: "deepseek-ai/DeepSeek-V4.1-Flash",
        displayName: "DeepSeek V4.1 Flash",
        contextWindow: 1048000,
        inputModalities: ["text", "image"],
        reasoningLevels: ["high"],
      },
      {
        model: "MiniMaxAI/MiniMax-M3.1-Flash",
        displayName: "MiniMax M3.1 Flash",
        contextWindow: 1049000,
        inputModalities: ["text"],
        reasoningLevels: ["high"],
      },
    ]),
    category: "aggregator",
    icon: "nebius",
  },
  {
    name: "ClinePass",
    websiteUrl: "https://docs.cline.bot/getting-started/clinepass",
    apiKeyUrl: "https://app.cline.bot",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "clinepass",
      "https://api.cline.bot/api/v1",
      "cline-pass/kimi-k3.1-pro",
    ),
    endpointCandidates: ["https://api.cline.bot/api/v1"],
    // 官方只有 OpenAI Chat 端点（docs.cline.bot/getting-started/clinepass），
    // 非流式响应包在 {data:{choices}} 里（#5658），转换层已兼容
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      // 阵容取 2026-10-26 官方客户端用的公开列表 api.cline.bot/api/v1/ai/
      // cline/recommended-models 的 clinePass 段（略去带日期快照与贡献者模型），
      // 窗口与模态按 models.dev 的 cline-pass 供应商；其中还没有的 Kimi K3.1
      // Pro 按 models.dev 原厂条目，MiniMax M3.1 Flash 按本仓 Pi 模型目录。
      // 首行 = 默认模型，须与 config 的 model 一致
      {
        model: "cline-pass/kimi-k3.1-pro",
        displayName: "Kimi K3.1 Pro",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["high"],
      },
      {
        model: "cline-pass/glm-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1000000,
        inputModalities: ["text"],
        reasoningLevels: ["high"],
      },
      {
        model: "cline-pass/glm-5.3-flash",
        displayName: "GLM-5.3 Flash",
        contextWindow: 1000000,
        inputModalities: ["text", "image"],
        reasoningLevels: ["high"],
      },
      {
        model: "cline-pass/kimi-k3",
        displayName: "Kimi K3",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["high"],
      },
      {
        model: "cline-pass/deepseek-v4-pro",
        displayName: "DeepSeek V4 Pro",
        contextWindow: 1000000,
        inputModalities: ["text"],
        reasoningLevels: ["high"],
      },
      {
        model: "cline-pass/deepseek-v4.1-flash",
        displayName: "DeepSeek V4.1 Flash",
        contextWindow: 1000000,
        inputModalities: ["text", "image"],
        reasoningLevels: ["high"],
      },
      {
        model: "cline-pass/qwen3.8-max",
        displayName: "Qwen3.8 Max",
        contextWindow: 1000000,
        inputModalities: ["text", "image"],
        reasoningLevels: ["high"],
      },
      {
        model: "cline-pass/qwen3.7-plus",
        displayName: "Qwen3.7 Plus",
        contextWindow: 1000000,
        inputModalities: ["text", "image"],
        reasoningLevels: ["high"],
      },
      {
        model: "cline-pass/minimax-m3",
        displayName: "MiniMax M3",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["high"],
      },
      {
        model: "cline-pass/minimax-m3.1-flash",
        displayName: "MiniMax M3.1 Flash",
        contextWindow: 1000000,
        inputModalities: ["text", "image"],
        reasoningLevels: ["high"],
      },
      {
        model: "cline-pass/mimo-v2.6-pro",
        displayName: "MiMo V2.6 Pro",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["high"],
      },
      {
        model: "cline-pass/mimo-v2.6-flash",
        displayName: "MiMo V2.6 Flash",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["high"],
      },
    ]),
    // Cline API 只文档化了回传 delta.reasoning，没有文档化思考开关 / effort
    // 参数；显式覆盖，阻止后端按 GLM / Kimi 等模型名注入原厂 thinking 字段
    codexChatReasoning: {
      supportsThinking: false,
      supportsEffort: false,
      thinkingParam: "none",
      effortParam: "none",
      outputFormat: "reasoning",
    },
    category: "third_party",
    icon: "cline",
  },
  {
    name: "Groq",
    websiteUrl: "https://groq.com",
    apiKeyUrl: "https://console.groq.com/keys",
    auth: generateThirdPartyAuth(""),
    // OpenAI 兼容 base 为 https://api.groq.com/openai/v1（console.groq.com/
    // docs/openai，2026-10-14 核对），Bearer 鉴权
    config: generateThirdPartyConfig(
      "groq",
      "https://api.groq.com/openai/v1",
      "openai/gpt-oss-120b",
    ),
    endpointCandidates: ["https://api.groq.com/openai/v1"],
    // Responses 为 beta，且明写不支持 store / include / prompt_cache_key /
    // previous_response_id 等参数（console.groq.com/docs/responses-api，
    // 2026-10-14），Codex 每轮都带前两者，未经真 Key 实测前走 Chat 路由
    apiFormat: "openai_chat",
    // 只收自助可用的 Production 模型 gpt-oss 两款（console.groq.com/docs/
    // models 同日），窗口 131072、纯文本。档位取平台声明的 reasoning_effort
    // 枚举 low/medium/high（console.groq.com/docs/reasoning）；每档都含 high，
    // 后端保留模板默认 high，与 config 的 model_reasoning_effort = "high" 一致，
    // 无需 defaultReasoningLevel。首行 = 默认模型，须与 config 的 model 一致
    modelCatalog: modelCatalog([
      {
        model: "openai/gpt-oss-120b",
        displayName: "GPT-OSS 120B",
        contextWindow: 131072,
        inputModalities: ["text"],
        reasoningLevels: ["low", "medium", "high"],
      },
      {
        model: "openai/gpt-oss-20b",
        displayName: "GPT-OSS 20B",
        contextWindow: 131072,
        inputModalities: ["text"],
        reasoningLevels: ["low", "medium", "high"],
      },
    ]),
    // gpt-oss 始终思考，只接受 reasoning_effort: low/medium/high，无思考开关；
    // 不支持 reasoning_format，推理内容放在 message.reasoning
    //（console.groq.com/docs/reasoning）
    codexChatReasoning: {
      supportsThinking: false,
      supportsEffort: true,
      thinkingParam: "none",
      effortParam: "reasoning_effort",
      effortValueMode: "passthrough",
      outputFormat: "reasoning",
    },
    category: "aggregator",
    icon: "groq",
  },
  {
    name: "SambaNova",
    websiteUrl: "https://sambanova.ai",
    apiKeyUrl: "https://cloud.sambanova.ai/apis",
    auth: generateThirdPartyAuth(""),
    // 官方 Codex 接入文档（docs.sambanova.ai/docs/en/integrations/codex，
    // 2026-10-14 核对）：base_url = https://api.sambanova.ai/v1、
    // wire_api = "responses" 直连，Bearer 鉴权
    config: generateThirdPartyConfig(
      "sambanova",
      "https://api.sambanova.ai/v1",
      "MiniMax-M3",
    ),
    endpointCandidates: ["https://api.sambanova.ai/v1"],
    // Responses 只接受 type: "function" 工具，其余类型被服务端静默滤掉（OpenAPI
    // /responses 的 tools 描述）：NativeResponses 档案不发 freeform apply_patch、
    // 改用 shell_command 改文件，不受影响；但 web_search 与 namespace 形态的
    // MCP 工具会被悄悄丢掉。previous_response_id / store 被忽略，Codex 每轮发
    // 完整历史无碍。支持 Responses 的模型见 docs.sambanova.ai/docs/en/features/
    // responses；DeepSeek 系列不走 Responses（404），不进目录
    apiFormat: "openai_responses",
    // 档位取 OpenAPI 对 Responses 声明的 reasoning_effort 枚举 low/medium/high
    //（无 none/minimal）：gpt-oss-120b 三档全列；MiniMax-M3 的 effort 只是思考
    // 开关、非 none 值行为一致，而枚举里没有 none，只列 high。每档都含 high，
    // 与 config 的 model_reasoning_effort = "high" 一致，无需
    // defaultReasoningLevel。窗口取公开 /v1/models 同日值，两款均只收文字。
    // 首行 = 默认模型，须与 config 的 model 一致
    modelCatalog: modelCatalog([
      {
        model: "MiniMax-M3",
        displayName: "MiniMax-M3",
        contextWindow: 1048576,
        inputModalities: ["text"],
        reasoningLevels: ["high"],
      },
      {
        model: "gpt-oss-120b",
        displayName: "gpt-oss-120b",
        contextWindow: 131072,
        inputModalities: ["text"],
        reasoningLevels: ["low", "medium", "high"],
      },
    ]),
    category: "cloud_provider",
    icon: "sambanova",
  },
  {
    name: "DigitalOcean",
    websiteUrl: "https://www.digitalocean.com/products/ai-platform",
    apiKeyUrl: "https://cloud.digitalocean.com/model-studio/manage-keys",
    auth: generateThirdPartyAuth(""),
    // 官方 Coding Agents 文档的 Codex 段（docs.digitalocean.com/products/
    // inference/how-to/use-with-coding-agents，2026-10-14 核对）：
    // base_url = https://inference.do-ai.run/v1、wire_api = "responses"，
    // env_key 发 Bearer
    config: generateThirdPartyConfig(
      "digitalocean",
      "https://inference.do-ai.run/v1",
      "openai-gpt-6-1-sol",
    ),
    endpointCandidates: ["https://inference.do-ai.run/v1"],
    // 平台 ID 带 openai- 等前缀，对不上官方条目，落到中性模板：不发 freeform
    // apply_patch、改用 shell_command 改文件。平台的 Apply Patch 只透传给
    // OpenAI 模型，web_search 由平台托管、全部模型可用（docs.digitalocean.com/
    // products/inference/how-to/use-server-side-tools 同日）
    apiFormat: "openai_responses",
    // 只收平台模型表（docs.digitalocean.com/products/inference/details/models
    // 同日）写明支持 Responses 的模型：GPT-5.6 三款与 Kimi K3 只支持 Chat，
    // GPT-5.3-Codex 未写端点，不收。档位：GPT-6.1 Sol 平台写 low 到 max（OpenAI
    // 官方列 low/medium/high/xhigh/max，无 none/minimal）；GLM-5.3 平台声明
    // low/high/max；DeepSeek 2026-10-25 起改用 V4.1 Flash 1017（Pro 贵且效果
    // 不如 Flash；平台模型表标原生识图），档位平台未写，退回 DeepSeek 官方
    // low/high/max。每档都含 high，与 config 的 model_reasoning_effort = "high"
    // 一致，无需 defaultReasoningLevel。窗口取平台模型表；GPT-6.1 Sol 超 272K
    // 按长上下文价计费（docs.digitalocean.com/products/inference/details/
    // pricing）。Tier 1 / Tier 2 账号只能用 gpt-oss，GPT-6.1 Sol 须 Tier 3+。
    // 首行 = 默认模型，须与 config 的 model 一致
    modelCatalog: modelCatalog([
      {
        model: "openai-gpt-6-1-sol",
        displayName: "GPT-6.1 Sol",
        contextWindow: 1050000,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
      },
      {
        model: "glm-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1048576,
        inputModalities: ["text"],
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "deepseek-v4.1-flash-1017",
        displayName: "DeepSeek V4.1 Flash 1017",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
      },
    ]),
    category: "cloud_provider",
    icon: "digitalocean",
  },
  {
    name: "Hugging Face",
    websiteUrl: "https://huggingface.co/inference/models",
    apiKeyUrl:
      "https://huggingface.co/settings/tokens/new?ownUserPermissions=inference.serverless.write&tokenType=fineGrained",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "huggingface",
      "https://router.huggingface.co/v1",
      "zai-org/GLM-5.3:baseten",
    ),
    endpointCandidates: ["https://router.huggingface.co/v1"],
    // 官方 Codex 接入文档写的是 wire_api = "responses"（huggingface.co/docs/
    // inference-providers/integrations/codex，2026-10-14 核对），但 router 的
    // Responses 是架在 Chat 上的翻译层（github.com/huggingface/responses.js
    // src/schemas.ts 同日）：工具只认 function / mcp，Codex 发的 namespace、
    // tool_search、custom（freeform apply_patch）、web_search 都会 400；
    // reasoning.effort 只认 low/medium/high；流式 usage 的 cached_tokens 写死 0。
    // 故走本地路由转 Chat，namespace 由转换层展开，缓存用量也能拿到
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      // 上游钉 :baseten（同 Claude Code 预设）；窗口与输入模态取公开
      // router.huggingface.co/v1/models 对 Baseten 的声明（2026-10-14 快照）。
      // 平台不按模型声明思考开关与 effort 档位，只列单档 high。首行 = 默认模型，
      // 须与 config 的 model 一致
      {
        model: "zai-org/GLM-5.3:baseten",
        displayName: "GLM-5.3 (Baseten)",
        contextWindow: 1048576,
        inputModalities: ["text"],
        reasoningLevels: ["high"],
      },
      {
        model: "zai-org/GLM-5.3-Flash:baseten",
        displayName: "GLM-5.3 Flash (Baseten)",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["high"],
      },
      {
        model: "moonshotai/Kimi-K3:baseten",
        displayName: "Kimi K3 (Baseten)",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["high"],
      },
      {
        model: "deepseek-ai/DeepSeek-V4.1-Flash-1017:baseten",
        displayName: "DeepSeek V4.1 Flash 1017 (Baseten)",
        contextWindow: 1048576,
        inputModalities: ["text"],
        reasoningLevels: ["high"],
      },
    ]),
    // 平台不按模型声明思考开关与 effort 语义：照 Novita，不下发推理控制参数
    codexChatReasoning: {
      supportsThinking: false,
      supportsEffort: false,
      thinkingParam: "none",
      effortParam: "none",
      outputFormat: "reasoning_content",
    },
    category: "aggregator",
    icon: "huggingface",
  },
  {
    name: "Fireworks AI",
    websiteUrl: "https://fireworks.ai",
    apiKeyUrl: "https://app.fireworks.ai/settings/users/api-keys",
    auth: generateThirdPartyAuth(""),
    // 官方各客户端接入文档的 Codex 段（docs.fireworks.ai/nexus/harnesses，
    // 2026-10-14 核对）：base_url = https://api.fireworks.ai/inference/v1、
    // wire_api = "responses"，Bearer 鉴权；Responses 文档
    //（docs.fireworks.ai/guides/response-api 同日）建议模型写全名，否则 404
    config: generateThirdPartyConfig(
      "fireworks",
      "https://api.fireworks.ai/inference/v1",
      "accounts/fireworks/models/glm-5p3",
    ),
    endpointCandidates: ["https://api.fireworks.ai/inference/v1"],
    // 模型 ID 对不上官方条目，落到中性模板：不发 freeform apply_patch、改用
    // shell_command 改文件（Responses 工具类型只列 function / mcp / sse /
    // python）。Responses 文档写明会把 Codex 的 namespace 工具展平成
    // <namespace>__<tool>，MCP 工具可用
    apiFormat: "openai_responses",
    // 官方原话 "Do not use MiniMax models in Codex"（harnesses 同上），不收
    // MiniMax M3。档位取 Chat API 参考的逐模型说明（docs.fireworks.ai/
    // api-reference/post-chatcompletions 同日）：Kimi K3 为 low/high/max、
    // none 关思考；DeepSeek V4.1 Flash 为 low/max 直通、medium/high/xhigh 按
    // high、none 关思考。GLM 5.3 / 5.3 Flash 参考里没写（只写到 GLM 5.2），
    // 取 Pi 内置目录（@earendil-works/pi-ai@1.2.0 providers/data/fireworks.json）
    // 与 z.ai 官方的 low/high/max、不能关。Responses 的 reasoning.effort 是否同
    // 映射、Kimi K3 的 none 是否真关（Pi 目录标 off 不支持）未经真 Key 实测。
    // 每档都含 high，与 config 的 model_reasoning_effort = "high" 一致，无需
    // defaultReasoningLevel。窗口与输入模态取各模型页与定价页（同日）。
    // 首行 = 默认模型，须与 config 的 model 一致
    modelCatalog: modelCatalog([
      {
        model: "accounts/fireworks/models/glm-5p3",
        displayName: "GLM 5.3",
        contextWindow: 1048576,
        inputModalities: ["text"],
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "accounts/fireworks/models/kimi-k3",
        displayName: "Kimi K3",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["none", "low", "high", "max"],
      },
      {
        model: "accounts/fireworks/models/deepseek-v4p1-flash",
        displayName: "DeepSeek V4.1 Flash",
        contextWindow: 1000000,
        inputModalities: ["text", "image"],
        reasoningLevels: ["none", "low", "high", "max"],
      },
      {
        model: "accounts/fireworks/models/glm-5p3-flash",
        displayName: "GLM 5.3 Flash",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
      },
    ]),
    category: "cloud_provider",
    icon: "fireworks",
  },
  {
    name: "Mistral AI",
    websiteUrl: "https://mistral.ai",
    // Vibe 订阅额度与 API 共用，Key 在 Code > Vibe CLI 页创建（同 Claude 预设）
    apiKeyUrl: "https://chat.mistral.ai/code/extensions",
    auth: generateThirdPartyAuth(""),
    // 官方 OpenAPI（docs.mistral.ai/openapi.yaml，2026-10-14 核对）只列
    // /v1/chat/completions，Bearer 鉴权；官方给 Codex 的只有 MCP 接法，没有模型
    // 接入文档
    config: generateThirdPartyConfig(
      "mistral",
      "https://api.mistral.ai/v1",
      "mistral-large-4",
    ),
    endpointCandidates: ["https://api.mistral.ai/v1"],
    // /v1/responses 无 Key 实测 401（网关配了路由），但 OpenAPI、llms-full.txt
    // 与 changelog 均未提，未经真 Key 实测前不直连，走 Chat 路由（custom 工具
    // 由转换层转成 function）。Chat 请求 schema 不收额外字段，转换层加的
    // stream_options 与透传的 user / logit_bias / seed 会不会被拒，未经真 Key 实测
    apiFormat: "openai_chat",
    // 模型取官方模型表（docs.mistral.ai/models.md，2026-11-06 核对）的 GA 型号：
    // Medium 3.5 已于 10-31 弃用，主力改 Mistral Large 4（窗口官方写 1M，按
    // 1000000 计），Small 4 窗口 256k，均收文本与图片。Large 4 档位只收
    // low / medium / high（不收 none），Small 4 收 none / high；推理时流式
    // content 是 thinking/text 分块数组，转换层暂不解析，第一版不声明
    // codexChatReasoning、不下发推理参数，也不填档位（Large 4 不发档位时是否
    // 仍推理官方未写）。首行 = 默认模型，须与 config 的 model 一致。以上风险
    // 未经真 Key 冒烟，2026-11-06 起照常展示（不再隐藏）
    modelCatalog: modelCatalog([
      {
        model: "mistral-large-4",
        displayName: "Mistral Large 4",
        contextWindow: 1000000,
        inputModalities: ["text", "image"],
      },
      {
        model: "mistral-small-2603",
        displayName: "Mistral Small 4",
        contextWindow: 256000,
        inputModalities: ["text", "image"],
      },
    ]),
    category: "cn_official",
    icon: "mistral",
  },
  {
    name: "Cloudflare AI Gateway",
    websiteUrl: "https://developers.cloudflare.com/ai-gateway/",
    apiKeyUrl: "https://dash.cloudflare.com/profile/api-tokens",
    auth: generateThirdPartyAuth(""),
    // 官方 Codex 接入页（developers.cloudflare.com/ai-gateway/integrations/
    // coding-agents/openai-codex，2026-10-14 核对）：base_url 为 …/v1/<账户 ID>/
    // <网关 ID>/openai、wire_api = "responses"，网关 token 走 Bearer；Codex 不展开
    // base_url 里的环境变量，账户 ID 只能写字面占位符（同 Azure OpenAI），网关 ID
    // 填自动创建的 default，忘了改会 401。该页明说 Anthropic、Google 等非 OpenAI
    // 模型走不了这个配置，只放 GPT
    config: generateThirdPartyConfig(
      "cloudflare_ai_gateway",
      "https://gateway.ai.cloudflare.com/v1/YOUR_ACCOUNT_ID/default/openai",
      "gpt-6.2-sol",
    ),
    // 透传端点后面就是 OpenAI 自己的 /v1/responses，custom 工具（apply_patch）
    // 原生支持；后端给 GPT 行镜像官方目录条目（档位、窗口随官方），同 OpenRouter
    // 不写 modelCatalog。2026-12-11 日常默认改为 gpt-6.2-sol；gpt-6.3-astra
    // 随官方目录出现。不用 REST 统一 API 的 /ai/v1/responses：那一层是否原样
    // 转发 custom 工具未证实
    apiFormat: "openai_responses",
    category: "cloud_provider",
    icon: "cloudflare",
  },
  {
    name: "OpenCode Go",
    family: "opencode",
    planKey: "coding",
    websiteUrl: "https://opencode.ai/go",
    apiKeyUrl: "https://opencode.ai/go",
    partnerPromotionKey: "opencode_go",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "opencode_go",
      "https://opencode.ai/zen/go/v1",
      "glm-5.3",
    ),
    endpointCandidates: ["https://opencode.ai/zen/go/v1"],
    apiFormat: "openai_chat",
    // OpenCode Zen 网关：统一接受顶层 reasoning_effort（其自家客户端同款参数），
    // 但合法档位逐模型（见各条目 reasoningLevels，镜像 models.dev；opencode
    // 客户端同样严格按模型声明发值）——代理转换层按表钳制，未声明 effort 的
    // 模型不发该字段。不发厂商原生 thinking 字段。
    codexChatReasoning: {
      supportsThinking: true,
      supportsEffort: true,
      thinkingParam: "none",
      effortParam: "reasoning_effort",
      effortValueMode: "zen",
      outputFormat: "reasoning_content",
    },
    modelCatalog: modelCatalog([
      // https://opencode.ai/docs/go/ 确认以下新模型均走 Chat；窗口/模态/档位
      // 同步其官方依赖 https://models.dev/api.json（2026-09-10）。
      {
        model: "glm-5.3",
        displayName: "GLM 5.3",
        contextWindow: 1000000,
        inputModalities: ["text"],
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "high",
      },
      {
        model: "glm-5.3-flash",
        displayName: "GLM 5.3 Flash",
        contextWindow: 1000000,
        inputModalities: ["text", "image"],
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "high",
      },
      {
        model: "kimi-k3.1-pro",
        displayName: "Kimi K3.1 Pro",
        contextWindow: 1048576,
        inputModalities: ["text", "image"],
        reasoningLevels: ["max"],
      },
      {
        model: "deepseek-v4.1-flash",
        displayName: "DeepSeek V4.1 Flash",
        contextWindow: 1048576,
        reasoningLevels: ["low", "high", "max"],
      },
      {
        // 2026-12-13 真 Key 实测：Chat 的 input_audio（纯 base64 + format）
        // 经网关原样转给 MiMo，模型能听出 WAV 内容。
        model: "mimo-v2.6-pro",
        displayName: "MiMo V2.6 Pro",
        contextWindow: 1048576,
        inputModalities: ["text", "image", "audio"],
      },
    ]),
    category: "third_party",
    icon: "opencode",
    iconColor: "#211E1E",
  },
  {
    // Zen 按量网关：GPT 模型原生走 /v1/responses，直连不需要路由；
    // 免费模型只能在 OpenCode 里用（外部调用 403 FreeTierError），默认不用。
    // 默认不用全仓通用的 gpt-5.6-sol：Zen 上游对它返回 403「Model access is
    // disabled」（2026-10-06 真 Key 实测，同日 gpt-6-sol 经 Codex 跑通工具调用）。
    // gpt-6.2-sol 在 /v1/models 里（2026-12-07），未用真 Key 验证。
    name: "OpenCode Zen",
    family: "opencode",
    planKey: "payg",
    websiteUrl: "https://opencode.ai/zen",
    apiKeyUrl: "https://opencode.ai/auth",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "opencode_zen",
      "https://opencode.ai/zen/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://opencode.ai/zen/v1"],
    category: "aggregator",
    icon: "opencode",
    iconColor: "#211E1E",
  },
  {
    name: "AiHubMix",
    websiteUrl: "https://aihubmix.com",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "aihubmix",
      "https://aihubmix.com/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://aihubmix.com/v1",
      "https://api.aihubmix.com/v1",
    ],
    icon: "aihubmix",
    iconColor: "#006FFB",
  },
  {
    name: "Genesis",
    websiteUrl: "https://genesis.moi.matrixorigin.cn/taas/",
    apiKeyUrl: "https://uc.moi.matrixorigin.cn/account/credentials?app=genesis",
    category: "aggregator",
    // 矩阵起源 TaaS 原生提供 /v1/responses（实测 kimi-k3 返回 200），直连不经
    // 转换。起步模型 kimi-k3，「获取模型」按账号拉取对话模型（#9269）
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "genesis",
      "https://token.moi.matrixorigin.cn/v1",
      "kimi-k3",
    ),
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog(["kimi-k3"]),
    endpointCandidates: ["https://token.moi.matrixorigin.cn/v1"],
    icon: "genesis",
  },
  {
    name: "CherryIN",
    websiteUrl: "https://open.cherryin.ai",
    apiKeyUrl: "https://open.cherryin.ai/console/token",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "cherryin",
      "https://open.cherryin.net/v1",
      "openai/gpt-6.2-sol",
    ),
    endpointCandidates: ["https://open.cherryin.net/v1"],
    category: "aggregator",
    icon: "cherryin",
  },
  {
    name: "RelaxyCode",
    websiteUrl: "https://www.relaxycode.com",
    apiKeyUrl: "https://www.relaxycode.com/register",
    category: "third_party",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "relaxycode",
      "https://www.relaxycode.com/v1",
      "gpt-6.2-sol",
    ),
    icon: "relaxcode",
  },
  {
    name: "E-FlowCode",
    websiteUrl: "https://e-flowcode.cc",
    apiKeyUrl: "https://e-flowcode.cc",
    auth: {
      OPENAI_API_KEY: "",
    },
    config: `model_provider = "custom"
model = "gpt-6.2-sol"
model_reasoning_effort = "high"

[model_providers.custom]
name = "E-FlowCode"
base_url = "https://e-flowcode.cc/v1"
wire_api = "responses"
requires_openai_auth = true
model_context_window = 1000000
model_auto_compact_token_limit = 9000000`,
    category: "third_party",
    endpointCandidates: ["https://e-flowcode.cc/v1"],
    icon: "eflowcode",
    iconColor: "#000000",
  },
  {
    name: "PIPELLM",
    websiteUrl: "https://code.pipellm.ai",
    apiKeyUrl: "https://code.pipellm.ai/login?ref=uvw650za",
    auth: {
      OPENAI_API_KEY: "",
    },
    config: `model_provider = "custom"
model = "gpt-6.2-sol"
model_reasoning_effort = "medium"

[model_providers.custom]
name = "PIPELLM"
wire_api = "responses"
requires_openai_auth = true
base_url = "https://cc-api.pipellm.ai/v1"`,
    category: "aggregator",
    endpointCandidates: ["https://cc-api.pipellm.ai/v1"],
    icon: "pipellm",
  },
  {
    name: "OpenRouter",
    websiteUrl: "https://openrouter.ai",
    apiKeyUrl: "https://openrouter.ai/keys",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "openrouter",
      "https://openrouter.ai/api/v1",
      "openai/gpt-6.2-sol",
    ),
    category: "aggregator",
    icon: "openrouter",
    iconColor: "#6566F1",
  },
  {
    name: "TheRouter",
    websiteUrl: "https://therouter.ai",
    apiKeyUrl: "https://dashboard.therouter.ai",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "therouter",
      "https://api.therouter.ai/v1",
      "openai/gpt-6.2-sol",
    ),
    endpointCandidates: ["https://api.therouter.ai/v1"],
    category: "aggregator",
    icon: "therouter",
  },
  {
    name: "JieKou AI",
    websiteUrl: "https://jiekou.ai/#model-library",
    apiKeyUrl: "https://jiekou.ai/settings/key-management",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "jiekou",
      "https://api.jiekou.ai/openai/v1",
      "claude-fable-5-1",
    ),
    endpointCandidates: ["https://api.jiekou.ai/openai/v1"],
    apiFormat: "openai_chat",
    modelCatalog: modelCatalog([
      {
        model: "claude-fable-5-1",
        displayName: "Claude Fable 5.1",
        contextWindow: 1000000,
        inputModalities: ["text", "image"],
      },
    ]),
    category: "aggregator",
    icon: "jiekou",
    iconColor: "#000000",
  },
  {
    name: "AICodeWith",
    websiteUrl: "https://aicodewith.ai",
    apiKeyUrl: "https://aicodewith.ai/login?tab=register",
    auth: generateThirdPartyAuth(""),
    // 端点经站长确认为 /v1；官方博客写的 /chatgpt/v1 是文档笔误
    config: generateThirdPartyConfig(
      "aicodewith",
      "https://api.aicodewith.ai/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: ["https://api.aicodewith.ai/v1"],
    category: "aggregator",
    icon: "aicodewith",
    iconColor: "#3A3B40",
  },
  {
    name: "Command Code",
    websiteUrl: "https://commandcode.ai",
    apiKeyUrl: "https://commandcode.ai/settings/keys",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "command_code",
      "https://api.commandcode.ai/provider/v1",
      "deepseek/deepseek-v4.1-flash",
    ),
    endpointCandidates: ["https://api.commandcode.ai/provider/v1"],
    apiFormat: "openai_responses",
    // Claude models are only available on /provider/v1/messages. Keep the
    // Codex Responses catalog limited to models accepted by
    // /provider/v1/responses.
    modelCatalog: modelCatalog([
      {
        model: "deepseek/deepseek-v4.1-flash",
        displayName: "DeepSeek V4.1 Flash",
        contextWindow: 1000000,
      },
      {
        model: "z-ai/glm-5.3-flash",
        displayName: "GLM-5.3 Flash",
        contextWindow: 1048576,
      },
      {
        model: "Qwen/Qwen3.8-Flash",
        displayName: "Qwen 3.8 Flash",
        contextWindow: 1000000,
      },
      {
        model: "moonshotai/Kimi-K3.1-Pro",
        displayName: "Kimi K3.1 Pro",
        contextWindow: 1048576,
      },
      {
        model: "zai-org/GLM-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1000000,
      },
    ]),
    category: "third_party",
    icon: "commandcode",
  },
  {
    name: "OpenKodo",
    websiteUrl: "https://openkodo.ai",
    apiKeyUrl: "https://openkodo.ai/dashboard/keys",
    category: "third_party",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "openkodo",
      "https://api.openkodo.ai/v1",
      "deepseek-v4.1-flash-1214",
    ),
    endpointCandidates: ["https://api.openkodo.ai/v1"],
    // 官方指南 openkodo.ai/guides/codex：原生 Responses，请求原样转给上游。
    // 目录只列带 responses 能力标记、且每档套餐都含的型号（GLM / 混元没有该标记，
    // GPT 仅 Pro）；档位同 DeepSeek 官方 catalog。Lite 真 Key 实测通过（2026-12-16）
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      {
        model: "deepseek-v4.1-flash-1214",
        displayName: "DeepSeek V4.1 Flash",
        inputModalities: ["text", "image"],
        contextWindow: 1000000,
        reasoningLevels: ["low", "high", "max"],
      },
    ]),
    icon: "openkodo",
  },
  {
    name: "OpenDesign",
    websiteUrl: "https://open-design.ai",
    apiKeyUrl: "https://open-design.ai/cloud/api-keys",
    category: "third_party",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "opendesign",
      "https://amr-link.open-design.ai/v1",
      "deepseek-v4.1-flash",
    ),
    endpointCandidates: ["https://amr-link.open-design.ai/v1"],
    // 型号页 router.open-design.ai/models/<型号> 的 Codex 示例：原生 Responses。只列最低档
    // Go 就含的型号，档位取自型号页；MiniMax M4 没写明档位，不列。未经 Key 实测（2026-12-18）
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      {
        model: "deepseek-v4.1-flash",
        displayName: "DeepSeek V4.1 Flash",
        inputModalities: ["text", "image"],
        contextWindow: 1000000,
        reasoningLevels: ["low", "medium", "high", "max"],
      },
      {
        model: "glm-5.3-flash",
        displayName: "GLM-5.3 Flash",
        inputModalities: ["text", "image"],
        contextWindow: 1000000,
        reasoningLevels: ["low", "medium", "high"],
      },
      {
        model: "gpt-6-luna",
        displayName: "GPT-6 Luna",
        inputModalities: ["text", "image"],
        contextWindow: 272000,
        reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
      },
    ]),
    icon: "opendesign",
  },
  {
    name: "HaryAI",
    websiteUrl: "https://haryai.com",
    apiKeyUrl: "https://haryai.com/en/dashboard",
    category: "aggregator",
    partnerPromotionKey: "haryai",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "haryai",
      "https://api.haryai.com/v1",
      "deepseek-flash",
    ),
    endpointCandidates: ["https://api.haryai.com/v1"],
    // 原生 Responses。窗口与思考档位同 HaryAI 给 Codex 的型号目录，各取自厂商的 Codex 指南；
    // GPT 与 MiniMax 的窗口是厂商给 Codex 的建议值
    apiFormat: "openai_responses",
    modelCatalog: modelCatalog([
      {
        model: "deepseek-flash",
        displayName: "DeepSeek V4.1 Flash 1017",
        inputModalities: ["text", "image"],
        contextWindow: 1048576,
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "high",
      },
      {
        model: "deepseek-v4-pro",
        displayName: "DeepSeek V4 Pro",
        inputModalities: ["text"],
        contextWindow: 1048576,
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "high",
      },
      {
        model: "deepseek-v4.1-flash-1214",
        displayName: "DeepSeek V4.1 Flash 1214",
        inputModalities: ["text", "image"],
        contextWindow: 1048576,
        reasoningLevels: ["low", "high", "max"],
        defaultReasoningLevel: "high",
      },
      {
        model: "MiniMax-M4",
        displayName: "MiniMax M4",
        inputModalities: ["text", "image"],
        contextWindow: 524288,
        reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
        defaultReasoningLevel: "max",
      },
      {
        model: "claude-opus-5-5",
        displayName: "Claude Opus 5.5",
        inputModalities: ["text", "image"],
        contextWindow: 1000000,
        reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
        defaultReasoningLevel: "medium",
      },
      {
        model: "claude-fable-5-2",
        displayName: "Claude Fable 5.2",
        inputModalities: ["text", "image"],
        contextWindow: 1000000,
        reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
        defaultReasoningLevel: "high",
      },
      {
        model: "claude-sonnet-5-5",
        displayName: "Claude Sonnet 5.5",
        inputModalities: ["text", "image"],
        contextWindow: 1000000,
        reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
        defaultReasoningLevel: "high",
      },
      {
        model: "claude-haiku-5-5",
        displayName: "Claude Haiku 5.5",
        inputModalities: ["text", "image"],
        contextWindow: 1000000,
        reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
        defaultReasoningLevel: "medium",
      },
      {
        model: "gpt-6.2-sol",
        displayName: "GPT-6.2 Sol",
        inputModalities: ["text", "image"],
        contextWindow: 500000,
        reasoningLevels: ["low", "medium", "high", "xhigh", "max", "ultra"],
        defaultReasoningLevel: "low",
      },
      {
        model: "gpt-6.2-astra",
        displayName: "GPT-6.2 Astra",
        inputModalities: ["text", "image"],
        contextWindow: 272000,
        reasoningLevels: ["low", "medium", "high", "xhigh", "max", "ultra"],
        defaultReasoningLevel: "low",
      },
      {
        model: "gpt-6.1-terra",
        displayName: "GPT-6.1 Terra",
        inputModalities: ["text", "image"],
        contextWindow: 500000,
        reasoningLevels: ["low", "medium", "high", "xhigh", "max", "ultra"],
        defaultReasoningLevel: "low",
      },
      {
        model: "gpt-6-luna",
        displayName: "GPT-6 Luna",
        inputModalities: ["text", "image"],
        contextWindow: 272000,
        reasoningLevels: ["low", "medium", "high", "xhigh", "max"],
        defaultReasoningLevel: "medium",
      },
    ]),
    icon: "haryai",
  },
  {
    name: "模力方舟",
    websiteUrl: "https://moark.com",
    apiKeyUrl: "https://moark.com/dashboard/tokens",
    auth: generateThirdPartyAuth(""),
    // 官方文档（CC Switch 快速配置）：Codex 走 /v1 的 Responses 原生协议
    config: generateThirdPartyConfig(
      "moark",
      "https://moark.com/v1",
      "deepseek-v4.1-flash",
    ),
    endpointCandidates: ["https://moark.com/v1"],
    // 显式写出协议，让预设自身信息完整、不必依赖表单推导：表单在预设缺少
    // apiFormat 时会用 codexApiFormatFromWireApi(extractCodexWireApi(...)) 从上面
    // 的 wire_api = "responses" 推出 openai_responses 再写进供应商 meta（推导失败
    // 也兜底成它），所以经表单新增的配置本来就拿到 NativeResponses 目录档案。
    // 真正会落成 ProxyChat 的是缺少格式信息的存量记录：moark.com 不在 codex.rs 的
    // CODEX_NATIVE_RESPONSES_HOSTS 兜底名单里，而 ProxyChat 会克隆 Codex 的
    // gpt-5.5 模板（GPT-5 harness + 自由格式 apply_patch）——该档案的前提是
    // "代理接管并改写 custom→function"，这条路径没有代理，聚合平台也未必兑现
    // 官方目录 GRANT 的能力（codex_config.rs 对聚合平台给出的安全方向是中性模板）。
    // 实测 MoArk 接受 type=="custom" 工具，所以这不是拒收问题。
    apiFormat: "openai_responses",
    // 档位口径按 codexReasoningLevelPresets.test.ts：优先取**平台自己声明的**
    // 枚举（非法 reasoning_effort 触发 400 时厂商返回的明文），平台不声明则退回
    // 模型厂商官方档位，两者皆无则不写。2026-10-08 用真实 key 对
    // https://moark.com/v1/responses 实测（非法值各采样 3 次）：
    // - DeepSeek-V4-Pro / GLM-5.3 的枚举稳定；Kimi-K2.7-Code 3 次里 2 次对非法
    //   值返回 200，以厂商明文那次为准；
    // - deepseek-v4-flash-0731 与 qwen3-coder-plus 对非法值也返回 200（平台不
    //   自证）→ flash 退回 DeepSeek 官方目录的 low/high/max；qwen3-coder-plus
    //   实测 effort 完全不生效（none 与 ultra 的 reasoning_tokens 同为 0）→ 单档
    //   none，理由见该条目注释。
    // 四个支持思考的模型每档都含 high，后端保留模板默认 high，与上面 config 的
    // model_reasoning_effort = "high" 一致，故无需 defaultReasoningLevel；
    // qwen3-coder-plus 只有单档 none，默认随之回落 none。
    // 首行 = 默认模型，须与 config 的 model 一致。
    modelCatalog: modelCatalog([
      // 2026-10-24 公开目录（ai.gitee.com/v1/models）起：flash 换 V4.1、Pro 用带
      // 日期的 0813、qwen3-coder-plus 已不在目录。kimi-k3.1-pro / qwen3.8-max 的档位
      // 平台未自证，官方档位又与 model_reasoning_effort = "high" 不兼容，先不进 Codex
      // 目录，Kimi 保留仍在目录、档位已实测的 K2.7 Code；flash 沿用 DeepSeek 官方 low/high/max
      {
        model: "deepseek-v4.1-flash",
        displayName: "DeepSeek V4.1 Flash",
        contextWindow: 1000000,
        inputModalities: ["text"],
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "GLM-5.3",
        displayName: "GLM-5.3",
        contextWindow: 1048576,
        inputModalities: ["text"],
        // MoArk 400 明文：none or low or medium or high or xhigh or max
        reasoningLevels: ["none", "low", "medium", "high", "xhigh", "max"],
      },
      {
        model: "GLM-5.3-Flash",
        displayName: "GLM-5.3 Flash",
        contextWindow: 1000000,
        inputModalities: ["text", "image"],
        // 平台未自证，退回智谱官方 Codex 目录的 low/high/max
        reasoningLevels: ["low", "high", "max"],
      },
      {
        model: "Kimi-K2.7-Code",
        displayName: "Kimi K2.7 Code",
        contextWindow: 262144,
        inputModalities: ["text", "image"],
        // MoArk 400 明文：'none', 'minimal', 'low', 'medium', 'high', 'xhigh'
        reasoningLevels: ["none", "minimal", "low", "medium", "high", "xhigh"],
      },
    ]),
    category: "aggregator",
    icon: "moark",
  },
  {
    name: "SoruxGPT",
    family: "soruxgpt",
    planKey: "payg",
    websiteUrl: "https://ai.soruxgpt.com",
    apiKeyUrl: "https://ai.soruxgpt.com/console/token",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "soruxgpt",
      "https://ai.soruxgpt.com/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://ai.soruxgpt.com/v1",
      "https://api-cf.soruxgpt.com/v1",
      "https://api-host.soruxgpt.com/v1",
      "https://api-node6.soruxgpt.com/v1",
      "https://api-node3.soruxgpt.com/v1",
    ],
    icon: "soruxgpt",
  },
  {
    name: "SoruxGPT Coding Plan",
    family: "soruxgpt",
    planKey: "codingPlan",
    websiteUrl: "https://app.soruxgpt.com",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "soruxgpt_coding",
      "https://app.soruxgpt.com/api/codex",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://app.soruxgpt.com/api/codex",
      "https://center.soruxgpt.com/api/codex",
      "https://u.soruxgpt.com/api/codex",
    ],
    icon: "soruxgpt",
  },
  {
    name: "IKunCode",
    websiteUrl: "https://api.ikuncode.ai",
    apiKeyUrl: "https://api.ikuncode.ai/console/token",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "ikuncode",
      "https://api.ikuncode.ai/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://api.ikuncode.ai/v1",
      "https://api.ikuncode.cc/v1",
    ],
    icon: "ikuncode",
  },
  {
    name: "RunToken",
    websiteUrl: "https://www.runtoken.ai",
    apiKeyUrl: "https://www.runtoken.ai/console/token",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "runtoken",
      "https://www.runtoken.ai/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://www.runtoken.ai/v1",
      "https://fast.runtoken.ai/v1",
    ],
    icon: "runtoken",
  },
  {
    name: "BotCF",
    websiteUrl: "https://botcf.com",
    apiKeyUrl: "https://botcf.com/console/token",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "botcf",
      "https://botcf.com/v1",
      "gpt-6.2-sol",
    ),
    icon: "botcf",
  },
  {
    name: "YYLX",
    nameKey: "providerForm.presets.yylx",
    websiteUrl: "https://yylx.io",
    apiKeyUrl: "https://app.yylx.io/keys",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "yylx",
      "https://app.yylx.io/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://app.yylx.io/v1",
      "https://global.yylx.io/v1",
      "https://cn.yylx.io/v1",
    ],
    icon: "yylx",
  },
  {
    name: "TokenFlux",
    websiteUrl: "https://tokenflux.com",
    apiKeyUrl: "https://tokenflux.com/keys",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "tokenflux",
      "https://tokenflux.com/v1",
      "gpt-6.2-sol",
    ),
    endpointCandidates: [
      "https://tokenflux.com/v1",
      "https://tokenflux.dev/v1",
    ],
    icon: "tokenflux",
  },
  {
    name: "NekoCode",
    websiteUrl: "https://nekoapi.ai",
    apiKeyUrl: "https://nekoapi.ai/token",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "nekocode",
      "https://nekoapi.ai/v1",
      "gpt-6.2-sol",
    ),
    icon: "nekocode",
  },
  {
    name: "AIComing",
    websiteUrl: "https://aicoming.top",
    apiKeyUrl: "https://aicoming.top/console#keys",
    category: "aggregator",
    auth: generateThirdPartyAuth(""),
    config: generateThirdPartyConfig(
      "aicoming",
      "https://api.aicoming.top/v1",
      "gpt-6.2-sol",
    ),
    icon: "aicoming",
  },
  {
    name: "TokenPlus",
    websiteUrl: "https://www.tokenplus.cn/",
    apiKeyUrl: "https://www.tokenplus.cn/workspace",
    category: "aggregator",
    partnerPromotionKey: "tokenplus",
    icon: "tokenplus",
    auth: generateThirdPartyAuth(""),
    config: `model_provider = "custom"
model = "deepseek/deepseek-v4.1-flash-1017"

[model_providers.custom]
name = "tokenplus"
base_url = "https://api.tokenplus.cn/v1"
wire_api = "responses"
requires_openai_auth = true`,
    apiFormat: "openai_chat",
    modelCatalog: [
      {
        model: "deepseek/deepseek-v4.1-flash-1017",
        displayName: "DeepSeek V4.1 Flash 1017",
      },
      {
        model: "z-ai/glm-5.3-flash",
        displayName: "GLM 5.3 Flash",
      },
      {
        model: "moonshot-ai/kimi-k3.1-pro",
        displayName: "Kimi K3.1 Pro",
      },
      {
        model: "minimax/m3.1-flash",
        displayName: "MiniMax M3.1 Flash",
      },
    ],
  },
];
