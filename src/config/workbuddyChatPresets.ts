import { providerPresets } from "./claudeProviderPresets";
import { codexProviderPresets } from "./codexProviderPresets";
import { hermesProviderPresets } from "./hermesProviderPresets";
import { piModel } from "./piModelCatalog";
import {
  piProviderPresets,
  type PiPresetModel,
  type PiProviderPreset,
} from "./piProviderPresets";
import { getPiThinkingProfile } from "./piThinkingProfiles";

/**
 * 只给 WorkBuddy 用的预设：这些供应商在 Pi 里走别的协议或没有预设，但有 OpenAI Chat
 * Completions 接口。写成 Pi 的形状，和 Pi 预设走同一套转换；不改 Pi 预设本身，Kimi Code、
 * Qoder CLI 等也从它派生。
 *
 * 官网、Key 链接、图标、赞助标记按 `name` 从已有预设取，这里只写 Chat 地址和模型。
 * 地址于 2026-12-07 核对（AICodeMirror、AWS Bedrock 于 2026-12-10 补）：
 * 多数用假 Key 对比真实路径和编造路径的响应，其余按官方文档；都没有用真 Key 请求过。
 *
 * 不收的：OpenModel 文档写明不提供 Chat Completions；RelaxyCode 没有 Chat 接口；Azure OpenAI、
 * Microsoft Foundry 要填自己的部署名（Foundry 上 Claude 也只走 Messages），且 GPT 带工具时不能
 * 思考；Tencent Hunyuan 和已有的 Tencent TokenHub 是同一个地址；TeamoRouter Claude 和已有的
 * TeamoRouter 是同一个 Chat 地址，Chat 上只放 GPT。
 */
interface ChatPreset
  extends Partial<
    Pick<
      PiProviderPreset,
      "category" | "family" | "planKey" | "regionKey" | "versionKey"
    >
  > {
  name: string;
  /** Pi 里没有同名预设时必填 */
  providerKey?: string;
  baseUrl: string;
  models: PiPresetModel[];
}

const gpt62 = (id = "gpt-6.2-sol"): PiPresetModel[] => [
  piModel("openai/gpt-6.2-sol", { id }),
];

const claudeModels = (): PiPresetModel[] => [
  piModel("anthropic/claude-opus-5.5", { id: "claude-opus-5-5" }),
  piModel("anthropic/claude-sonnet-5.5", { id: "claude-sonnet-5-5" }),
  piModel("anthropic/claude-haiku-5.5", { id: "claude-haiku-5-5" }),
  piModel("anthropic/claude-fable-5.1", { id: "claude-fable-5-1" }),
];

const kimiForCodingModels = (): PiPresetModel[] => [
  piModel("moonshotai/kimi-k2.7-code", {
    id: "kimi-for-coding",
    maxTokens: 32768,
  }),
];

const qwenCodingPlanModels = (): PiPresetModel[] => [
  piModel("qwen/qwen3.7-plus", { id: "qwen3.7-plus" }),
  piModel("qwen/qwen3.6-plus", { id: "qwen3.6-plus" }),
];

const stepFunApiModels = (): PiPresetModel[] => [
  piModel("stepfun/step-5", { id: "step-5" }),
  piModel("stepfun/step-3.7-flash", { id: "step-3.7-flash" }),
  piModel("stepfun/step-3.5-flash", { id: "step-3.5-flash" }),
];

/** 目录里没有的模型，参数取自 Codex / OpenClaw / Hermes 的同名预设；没核对过的不写。 */
const model = (
  id: string,
  contextWindow: number,
  options: Partial<
    Pick<
      PiPresetModel,
      "reasoning" | "input" | "maxTokens" | "thinkingLevelMap"
    >
  > = {},
) =>
  ({
    id,
    name: id,
    contextWindow,
    reasoning: false,
    input: ["text"],
    ...options,
  }) as PiPresetModel;

// 同一地址也提供 Chat Completions 的中转，模型用各家 GPT 分组的 gpt-6.2-sol。
const GPT_RELAYS: [name: string, baseUrl: string, modelId?: string][] = [
  ["88API", "https://api.88api.net/v1"],
  ["9527CODE", "https://9527code.fun/v1"],
  // Key 按产品分开，用 Codex 那把 GPT Key；Chat 路径上 gpt-6.2-sol 能过模型路由（假 Key 报
  // Key 无效，假模型名报 MODEL_ROUTE_NOT_FOUND）
  ["AICodeMirror", "https://api.aicodemirror.net/v1"],
  ["AICodeWith", "https://api.aicodewith.ai/v1"],
  ["AICoding", "https://api.aicoding.inc/v1"],
  ["AIComing", "https://api.aicoming.top/v1"],
  ["AIGoCode", "https://api.aigocode.dev/v1"],
  ["AiHubMix", "https://aihubmix.com/v1"],
  ["AllTokens", "https://alltokens.cc/v1"],
  ["APIKEY.FUN", "https://api.apikey.fan/v1"],
  ["APIONE", "https://api.apione.ai/v1"],
  ["BotCF", "https://botcf.com/v1"],
  ["BuyToken", "https://api.buytoken.work/v1"],
  ["CherryIN", "https://open.cherryin.net/v1", "openai/gpt-6.2-sol"],
  ["ClaudeCN", "https://claudecn.top/v1"],
  ["CrazyRouter", "https://cn.crazyrouter.com/v1"],
  ["Cubence", "https://api.cubence.com/v1"],
  ["DMXAPI", "https://www.dmxapi.cn/v1"],
  ["E-FlowCode", "https://e-flowcode.cc/v1"],
  ["GrooRoute Pro", "https://grooroute.pro/v1"],
  ["hao.ai", "https://api.hao.ai/v1", "openai/gpt-6.2-sol"],
  ["IKunCode", "https://api.ikuncode.ai/v1"],
  ["Micu", "https://www.micuapi.ai/v1"],
  ["Modelflare", "https://modelflare.dev/v1"],
  ["NekoCode", "https://nekoapi.ai/v1"],
  ["OspreyAI", "https://open.ospreyai.cn/v1"],
  ["PackyCode", "https://www.packyapi.net/v1"],
  // 文档（docs.pipellm.ai/guides/chat.md）的 Chat 地址是 api，不是其他应用用的 cc-api
  ["PIPELLM", "https://api.pipellm.ai/v1"],
  // 网关先验 Key 再分路由，探测不出路径；首页写明支持 Chat Completions，地址用 GPT 分组的
  ["RightCode", "https://www.rightapi.ai/codex/v1"],
  ["RunAPI", "https://runapi.site/v1"],
  ["RunToken", "https://www.runtoken.ai/v1"],
  [
    "Shengsuanyun",
    "https://router.shengsuanyun.com/api/v1",
    "openai/gpt-6.2-sol",
  ],
  ["SoleAPI", "https://soleapi.com/v1"],
  ["Soshow", "https://maas.so-show.com/v1"],
  ["SSSAiCode", "https://node-hk.sssaicodeapi.com/api/v1"],
  ["SudoCode.chat", "https://api.sudocode.chat/v1"],
  ["SudoCode.us", "https://sudocode.us/v1"],
  ["TokenFlux", "https://tokenflux.com/v1"],
  ["Tu-zi", "https://api.tu-zi.com/v1"],
  ["YYLX", "https://app.yylx.io/v1"],
];

const CHAT_PRESETS: ChatPreset[] = [
  ...GPT_RELAYS.map(([name, baseUrl, modelId]) => ({
    name,
    baseUrl,
    models: gpt62(modelId),
  })),
  {
    name: "PatewayAI",
    providerKey: "cc-switch-pateway-ai",
    baseUrl: "https://api.pateway.ai/v1",
    models: gpt62(),
  },
  {
    name: "XycAi",
    providerKey: "cc-switch-xycai",
    baseUrl: "https://apicdn.xycai.us/v1",
    models: gpt62(),
  },
  {
    name: "SoruxGPT",
    family: "soruxgpt",
    planKey: "payg",
    baseUrl: "https://ai.soruxgpt.com/v1",
    models: gpt62(),
  },
  {
    name: "SoruxGPT Coding Plan",
    providerKey: "cc-switch-soruxgpt-coding",
    baseUrl: "https://app.soruxgpt.com/api/codex",
    models: gpt62(),
  },
  {
    name: "Compshare",
    providerKey: "cc-switch-compshare",
    baseUrl: "https://api.modelverse.cn/v1",
    models: [
      ...gpt62(),
      piModel("moonshotai/kimi-k3", { id: "kimi-k3" }),
      piModel("zai/glm-5.3", { id: "glm-5.3" }),
      piModel("qwen/qwen3.8-max", { id: "qwen3.8-max" }),
      piModel("xiaomi/mimo-v2.6-pro", { id: "mimo-v2.6-pro" }),
    ],
  },
  {
    // 每个路径都先验 Key，探测不出；官网写明兼容 OpenAI 格式，Hermes 预设同此地址走 Chat
    name: "Compshare Coding Plan",
    providerKey: "cc-switch-compshare-coding",
    baseUrl: "https://cp.compshare.cn/v1",
    models: gpt62(),
  },
  {
    // 公开价格表没有 gpt-6.2-sol，各模型都标了 openai 接口
    name: "ClaudeAPI",
    providerKey: "cc-switch-claudeapi",
    baseUrl: "https://gw.apito.ai/v1",
    models: [
      ...claudeModels(),
      piModel("openai/gpt-6.1-sol", { id: "gpt-6.1-sol" }),
    ],
  },
  {
    name: "JieKou AI",
    providerKey: "cc-switch-jiekou",
    baseUrl: "https://api.jiekou.ai/openai/v1",
    models: claudeModels(),
  },
  {
    name: "OpenRouter",
    baseUrl: "https://openrouter.ai/api/v1",
    models: [
      piModel("anthropic/claude-opus-5.5", { id: "anthropic/claude-opus-5.5" }),
      piModel("anthropic/claude-sonnet-5.5", {
        id: "anthropic/claude-sonnet-5.5",
      }),
      piModel("anthropic/claude-haiku-5.5", {
        id: "anthropic/claude-haiku-5.5",
      }),
      ...gpt62("openai/gpt-6.2-sol"),
      piModel("google/gemini-3.8-flash", { id: "google/gemini-3.8-flash" }),
    ],
  },
  {
    // V2：官方 /inference 的 OpenAI Chat Completions 入口。
    // Zen 的 GPT 只走 Responses、Claude 只走 Messages，Chat 只有开源和国产模型
    name: "OpenCode Zen",
    providerKey: "cc-switch-opencode-zen",
    family: "opencode",
    planKey: "payg",
    versionKey: "v2",
    baseUrl: "https://opencode.ai/inference/openai/v1",
    models: [
      piModel("zai/glm-5.3", { id: "glm-5.3" }),
      piModel("moonshotai/kimi-k3", { id: "kimi-k3" }),
      piModel("qwen/qwen3.8-max", { id: "qwen3.8-max" }),
      piModel("minimax/minimax-m3", { id: "minimax-m3" }),
      piModel("zai/glm-5.3-flash", { id: "glm-5.3-flash" }),
    ],
  },
  {
    // V1：旧 /zen 入口。
    name: "OpenCode Zen (V1)",
    providerKey: "cc-switch-opencode-zen-v1",
    family: "opencode",
    planKey: "payg",
    versionKey: "v1",
    baseUrl: "https://opencode.ai/zen/v1",
    models: [
      piModel("zai/glm-5.3", { id: "glm-5.3" }),
      piModel("moonshotai/kimi-k3", { id: "kimi-k3" }),
      piModel("qwen/qwen3.8-max", { id: "qwen3.8-max" }),
      piModel("minimax/minimax-m3", { id: "minimax-m3" }),
      piModel("zai/glm-5.3-flash", { id: "glm-5.3-flash" }),
    ],
  },
  {
    // Claude 只走 Messages，不列
    name: "Command Code",
    providerKey: "cc-switch-command-code",
    baseUrl: "https://api.commandcode.ai/provider/v1",
    models: [
      ...gpt62(),
      model("deepseek/deepseek-v4.1-flash", 1000000, { reasoning: true }),
      piModel("moonshotai/kimi-k3", { id: "moonshotai/Kimi-K3" }),
      piModel("qwen/qwen3.8-max", { id: "Qwen/Qwen3.8-Max" }),
    ],
  },
  {
    name: "Together AI",
    providerKey: "cc-switch-together",
    baseUrl: "https://api.together.xyz/v1",
    models: [
      piModel("qwen/qwen3.7-max", { id: "Qwen/Qwen3.7-Max" }),
      model("deepseek-ai/DeepSeek-V4.1-Flash", 1048576, { reasoning: true }),
      piModel("moonshotai/kimi-k3", { id: "moonshotai/Kimi-K3" }),
      piModel("zai/glm-5.3", { id: "zai-org/GLM-5.3" }),
      piModel("zai/glm-5.3-flash", { id: "zai-org/GLM-5.3-Flash" }),
      piModel("minimax/minimax-m3", {
        id: "MiniMaxAI/MiniMax-M3",
        contextWindow: 524288,
      }),
    ],
  },
  {
    name: "SiliconFlow",
    providerKey: "cc-switch-siliconflow",
    baseUrl: "https://api.siliconflow.cn/v1",
    models: [
      model("deepseek-ai/DeepSeek-V4-Flash", 1048576, {
        reasoning: true,
        maxTokens: 384000,
      }),
    ],
  },
  {
    name: "SiliconFlow en",
    providerKey: "cc-switch-siliconflow-en",
    baseUrl: "https://api.siliconflow.com/v1",
    models: [piModel("minimax/minimax-m3", { id: "MiniMaxAI/MiniMax-M3" })],
  },
  {
    name: "Fireworks AI",
    providerKey: "cc-switch-fireworks",
    baseUrl: "https://api.fireworks.ai/inference/v1",
    models: [
      piModel("zai/glm-5.3", { id: "accounts/fireworks/models/glm-5p3" }),
      piModel("moonshotai/kimi-k3", {
        id: "accounts/fireworks/models/kimi-k3",
      }),
      model("accounts/fireworks/models/deepseek-v4p1-flash", 1000000, {
        reasoning: true,
        input: ["text", "image"],
        maxTokens: 384000,
      }),
      piModel("zai/glm-5.3-flash", {
        id: "accounts/fireworks/models/glm-5p3-flash",
      }),
      // Fireworks 的 MiniMax M3 只开 512K、不收图片
      piModel("minimax/minimax-m3", {
        id: "accounts/fireworks/models/minimax-m3",
        contextWindow: 512000,
        maxTokens: 131072,
        input: ["text"],
      }),
    ],
  },
  {
    // 账户 ID 要自己替换。GPT 在 Chat 上带工具时不能思考，WorkBuddy 只对 OpenAI / Azure 的
    // 域名去掉思考参数，所以这里不列 GPT
    name: "Cloudflare AI Gateway",
    providerKey: "cc-switch-cloudflare",
    baseUrl:
      "https://api.cloudflare.com/client/v4/accounts/YOUR_ACCOUNT_ID/ai/v1",
    models: [piModel("moonshotai/kimi-k3", { id: "moonshotai/kimi-k3" })],
  },
  {
    // Bedrock API Key 走 Bearer。Claude 在 Bedrock 上不支持 Chat Completions（模型卡），只能列
    // 开源模型；用 mantle 而不是 bedrock-runtime/openai/v1，因为 gpt-oss 的模型卡只在 mantle 上
    // 写了工具调用。区域默认 us-east-1，Key 和模型开通在别的区域要改地址
    name: "AWS Bedrock (API Key)",
    providerKey: "cc-switch-aws-bedrock-api-key",
    baseUrl: "https://bedrock-mantle.us-east-1.api.aws/v1",
    models: [piModel("openai/gpt-oss-120b", { id: "openai.gpt-oss-120b" })],
  },
  {
    // GPT 在 Chat 上带工具时不能思考，WorkBuddy 会对 api.openai.com 去掉思考参数，
    // 所以这里不提供思考开关
    name: "OpenAI API",
    providerKey: "cc-switch-openai-api",
    baseUrl: "https://api.openai.com/v1",
    models: [
      // 2026-12-11。WorkBuddy 会对 api.openai.com 去掉思考参数，所以仍关闭思考。
      piModel("openai/gpt-6.2-sol", { id: "gpt-6.2-sol", reasoning: false }),
      piModel("openai/gpt-6.3-astra", {
        id: "gpt-6.3-astra",
        reasoning: false,
      }),
      piModel("openai/gpt-6-luna", { id: "gpt-6-luna", reasoning: false }),
    ],
  },
  {
    // 工具调用要回传的 thought_signature 由 WorkBuddy 按域名处理
    name: "Gemini",
    providerKey: "cc-switch-gemini",
    baseUrl: "https://generativelanguage.googleapis.com/v1beta/openai",
    models: [
      model("gemini-4-carbon", 1048576, {
        reasoning: true,
        input: ["text", "image"],
        thinkingLevelMap: getPiThinkingProfile("lowMediumHighOnly").map,
      }),
    ],
  },
  {
    name: "xAI (Grok)",
    providerKey: "cc-switch-xai",
    baseUrl: "https://api.x.ai/v1",
    models: [
      model("grok-4.7", 500000, { reasoning: true, input: ["text", "image"] }),
    ],
  },
  {
    // 思考时流式 content 是分块数组，按普通 Chat 解析会丢正文（见 Pi 预设）；Large 4 关不掉
    // 思考，只放默认不思考的 Small 4
    name: "Mistral AI",
    baseUrl: "https://api.mistral.ai/v1",
    models: [
      piModel("mistral/mistral-small-2603", {
        id: "mistral-small-2603",
        reasoning: false,
      }),
    ],
  },
  {
    // Hermes 里是它的官方供应商；WorkBuddy 的 official 专指 WorkBuddy 登录卡
    name: "Nous Research",
    providerKey: "cc-switch-nous",
    category: "third_party",
    baseUrl: "https://inference-api.nousresearch.com/v1",
    models: [model("Hermes-4-405B", 131072), model("Hermes-4-70B", 131072)],
  },
  {
    name: "Kimi For Coding",
    baseUrl: "https://api.kimi.com/coding/v1",
    models: kimiForCodingModels(),
  },
  {
    name: "Kimi For Coding Global",
    baseUrl: "https://api.kimi.ai/coding/v1",
    models: kimiForCodingModels(),
  },
  {
    name: "千问AI平台 Coding Plan",
    providerKey: "cc-switch-qianwenai-coding-plan",
    baseUrl: "https://coding.dashscope.aliyuncs.com/v1",
    models: qwenCodingPlanModels(),
  },
  {
    name: "QwenCloud For Coding",
    baseUrl: "https://coding-intl.dashscope.aliyuncs.com/v1",
    models: qwenCodingPlanModels(),
  },
  {
    name: "StepFun API",
    providerKey: "cc-switch-step-fun-api",
    baseUrl: "https://api.stepfun.com/v1",
    models: stepFunApiModels(),
  },
  {
    name: "StepFun API en",
    providerKey: "cc-switch-step-fun-api-en",
    baseUrl: "https://api.stepfun.ai/v1",
    models: stepFunApiModels(),
  },
  {
    name: "Baidu Qianfan",
    providerKey: "cc-switch-qianfan",
    baseUrl: "https://qianfan.baidubce.com/v2",
    models: [model("deepseek-v4-flash", 1048576, { reasoning: true })],
  },
  {
    name: "Baidu Qianfan Coding Plan",
    providerKey: "cc-switch-qianfan-coding",
    baseUrl: "https://qianfan.baidubce.com/v2/coding",
    models: [model("qianfan-code-latest", 131072, { reasoning: true })],
  },
  {
    // 窗口和思考档位同 Codex 预设（也走 Chat）
    name: "Baidu Qianfan Token Plan",
    providerKey: "cc-switch-qianfan-token-plan",
    baseUrl: "https://qianfan.baidubce.com/v2/tokenplan/personal",
    models: [
      model("deepseek-v4-flash", 1048576, {
        reasoning: true,
        thinkingLevelMap: getPiThinkingProfile("deepseekV4").map,
      }),
      model("glm-5.2", 1048576, { reasoning: true }),
      model("glm-5.1", 198000, { reasoning: true }),
      model("kimi-k2.6", 262144, { reasoning: true }),
    ],
  },
  {
    // Chat 是 /v2，/v1 是 Responses
    name: "Astron Coding Plan",
    providerKey: "cc-switch-astron-coding",
    family: "astron",
    planKey: "codingPlan",
    baseUrl: "https://maas-coding-api.cn-huabei-1.xf-yun.com/v2",
    models: [model("astron-code-latest", 92160, { reasoning: true })],
  },
  {
    name: "Astron MaaS",
    providerKey: "cc-switch-astron-maas",
    baseUrl: "https://maas-api.cn-huabei-1.xf-yun.com/v2",
    // 窗口没核对，按 Claude 预设说明里 256K 的输入输出上限以内取 200K
    models: [model("spark-x2.6", 200000)],
  },
  {
    // 默认端口 b11521 起为 9931，更早的版本、Homebrew 与 Docker 仍是 8080
    name: "llama.cpp",
    providerKey: "cc-switch-llama-cpp",
    baseUrl: "http://127.0.0.1:9931/v1",
    models: [
      model("ggml-org/Qwen3-Coder-30B-A3B-Instruct-Q8_0-GGUF", 262144, {
        maxTokens: 65536,
      }),
    ],
  },
];

/** 展示信息的来源，按顺序找第一个同名的 */
const DISPLAY_SOURCES: Omit<
  PiProviderPreset,
  "settingsConfig" | "providerKey"
>[][] = [
  piProviderPresets,
  codexProviderPresets,
  providerPresets,
  hermesProviderPresets,
];

function toPiPreset(entry: ChatPreset): PiProviderPreset {
  const { name, baseUrl, models, providerKey, ...overrides } = entry;
  const source = DISPLAY_SOURCES.flatMap((presets) => presets).find(
    (preset) => preset.name === name,
  );
  const key =
    providerKey ??
    piProviderPresets.find((preset) => preset.name === name)?.providerKey;
  if (!source || !key) throw new Error(`No preset to describe ${name}`);
  return {
    name,
    nameKey: source.nameKey,
    providerKey: key,
    websiteUrl: source.websiteUrl,
    apiKeyUrl: source.apiKeyUrl,
    category: source.category,
    family: source.family,
    planKey: source.planKey,
    versionKey: source.versionKey,
    regionKey: source.regionKey,
    isPartner: source.isPartner,
    primePartner: source.primePartner,
    partnerPromotionKey: source.partnerPromotionKey,
    theme: source.theme,
    icon: source.icon,
    iconColor: source.iconColor,
    ...overrides,
    settingsConfig: {
      name,
      baseUrl,
      api: "openai-completions",
      apiKey: "",
      models,
    },
  };
}

export const workbuddyChatPresets: PiProviderPreset[] =
  CHAT_PRESETS.map(toPiPreset);
