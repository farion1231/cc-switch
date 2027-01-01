import type { ProviderCategory } from "@/types";
import type { AgyPresetModel } from "./agyPresetModels";
import type { PresetFamilyFields } from "./presetFamilies";

/**
 * Gemini 预设供应商的视觉主题配置
 */
export interface GeminiPresetTheme {
  /** 图标类型：'gemini' | 'generic' */
  icon?: "gemini" | "generic";
  /** 背景色（选中状态），支持 hex 颜色 */
  backgroundColor?: string;
  /** 文字色（选中状态），支持 hex 颜色 */
  textColor?: string;
}

export interface GeminiProviderPreset extends PresetFamilyFields {
  name: string;
  nameKey?: string; // i18n key for localized display name
  websiteUrl: string;
  apiKeyUrl?: string;
  settingsConfig: object;
  baseURL?: string;
  model?: string;
  description?: string;
  category?: ProviderCategory;
  isPartner?: boolean;
  primePartner?: boolean; // 旧版的置顶合作伙伴标记；v7 起界面不再读取，新预设不写
  partnerPromotionKey?: string;
  endpointCandidates?: string[];
  /**
   * Antigravity 专用的模型表（Gemini CLI 不读），第一个是默认模型。写了以后 agy 只显示这几个，
   * 不再向上游取列表，所以只填这家公开资料里有、走 Gemini 原生协议、并且同一个 Key 分组
   * 都能用的型号（2026-12-07 逐家核对，没写出处的取自 `/api/pricing` 或模型广场）；只有一个型号或 ID 带 `google/` 前缀的不填。
   * Argon 已于 2026-12-15 停用（旧项目的请求转到 Carbon，新项目不能调用），不再填。
   * 例外：查不到公开列表的几家按维护者判断填了多数中转都有的三个，各自有注释。
   */
  agyModels?: AgyPresetModel[];
  /** 接口格式，不填是 Gemini 原生。Gemini CLI 只会发原生格式，填了 Chat 的只在 Antigravity 显示 */
  apiFormat?: "openai_chat";
  theme?: GeminiPresetTheme;
  // 图标配置
  icon?: string; // 图标名称
  iconColor?: string; // 图标颜色
}

export const geminiProviderPresets: GeminiProviderPreset[] = [
  {
    name: "Google Official",
    websiteUrl: "https://ai.google.dev/",
    apiKeyUrl: "https://aistudio.google.com/apikey",
    settingsConfig: {
      env: {},
    },
    // Gemini CLI 已于 2026-06-18 对个人账号停服，OAuth 只剩 Code Assist 企业版能用；agy 的官方登录不受影响
    description: "Google 官方 OAuth（Gemini CLI 仅限 Code Assist 企业版）",
    category: "official",
    partnerPromotionKey: "google-official",
    theme: {
      icon: "gemini",
      backgroundColor: "#4285F4",
      textColor: "#FFFFFF",
    },
    icon: "gemini",
    iconColor: "#4285F4",
  },
  // ===== 赞助商预设：文件顺序与 README 赞助商表对齐（仅维护约定；应用内一律按显示名排序，不置顶）=====
  {
    name: "PackyCode",
    websiteUrl: "https://www.packyapi.net",
    apiKeyUrl: "https://www.packyapi.net/register?aff=cc-switch",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://www.packyapi.net",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://www.packyapi.net",
    model: "gemini-3.8-flash",
    // gemini 分组有这三个（2026-12-07 定价接口）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "PackyCode",
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "packycode",
    endpointCandidates: [
      "https://www.packyapi.net",
      "https://www.packyapi.ai",
      "https://cf.api.fan",
      "https://slb-v1.api.fan",
      "https://www.packyapi.com",
    ],
    icon: "packycode",
  },
  {
    name: "APINebula",
    websiteUrl: "https://apinebula.cc",
    apiKeyUrl: "https://apinebula.cc/VjM74M",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://apinebula.cc",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://apinebula.cc",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "APINebula",
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "apinebula",
    endpointCandidates: ["https://apinebula.cc", "https://apinebula.ai"],
    icon: "apinebula",
  },
  {
    name: "AICodeMirror",
    websiteUrl: "https://www.aicodemirror.net",
    apiKeyUrl: "https://www.aicodemirror.net/register?invitecode=9915W3",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.aicodemirror.net",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.aicodemirror.net",
    model: "gemini-3.8-flash",
    // 型号查不到公开列表，按多数中转都有的三个填，未用真 Key 验证（2026-12-07）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "AICodeMirror",
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "aicodemirror",
    endpointCandidates: [
      "https://api.aicodemirror.net",
      "https://api.claudecode.net.cn",
      "https://api.aicodemirror.ai",
    ],
    icon: "aicodemirror",
    iconColor: "#000000",
  },
  {
    name: "PatewayAI",
    websiteUrl: "https://pateway.ai",
    apiKeyUrl: "https://pateway.ai/?ch=etzpm8&aff=WB6M6F67#/",
    // /v1beta 用假 Key 探测为 401、乱写路径 404（2026-10-31）；模型列表要登录才能看，模型 ID 按官方最新填写，未用真 Key 验证
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.pateway.ai",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.pateway.ai",
    model: "gemini-3.8-flash",
    // 型号查不到公开列表，按多数中转都有的三个填，未用真 Key 验证（2026-12-07）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "PatewayAI",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "patewayai",
    icon: "pateway",
  },
  {
    name: "hao.ai",
    websiteUrl: "https://hao.ai",
    apiKeyUrl: "https://hao.ai/invite/DTBZS3OR",
    // Gemini 原生接口在 /gemini 前缀下（2026-10-31 假 Key 探测：/gemini/v1beta 401、
    // 乱写路径 404）。目录里的 ID 带 provider/ 前缀，原生路由用不带前缀的 ID，未用真 Key 验证
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.hao.ai/gemini",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.hao.ai/gemini",
    model: "gemini-3.8-flash",
    // 型号查不到公开列表，按多数中转都有的三个填，未用真 Key 验证（2026-12-07）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "hao.ai",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "haoai",
    icon: "haoai",
  },
  {
    name: "StringAI",
    websiteUrl: "https://www.string.ink",
    apiKeyUrl: "https://www.string.ink/register?ref=661AE533A60AF110",
    // 原生 /v1beta 回 Google 格式的 401（2026-11-23）；可用的 Gemini 型号随
    // Key 所属分组而定，未用真 Key 验证
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://www.string.ink",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://www.string.ink",
    model: "gemini-3.8-flash",
    // 型号查不到公开列表，按多数中转都有的三个填，未用真 Key 验证（2026-12-07）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "StringAI",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "stringai",
    icon: "stringai",
  },
  {
    name: "FennoAI",
    websiteUrl: "https://api.fenno.ai",
    apiKeyUrl:
      "https://api.fenno.ai/register?redirect=/purchase?tab=subscription%26group=16&aff=P9MR3D3PLCNL",
    // /v1beta 回 Google 格式的 401（2026-10-31）；当天定价接口里最新的 Flash 是
    // gemini-3-flash-preview，没有 3.8，未用真 Key 验证
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.fenno.ai",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3-flash-preview",
      },
    },
    baseURL: "https://api.fenno.ai",
    model: "gemini-3-flash-preview",
    // 型号查不到公开列表，按多数中转都有的三个填，未用真 Key 验证（2026-12-07）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "FennoAI",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "fenno",
    icon: "fenno",
  },
  {
    name: "RunAPI",
    websiteUrl: "https://runapi.site",
    apiKeyUrl: "https://runapi.site/register?aff=iOKB",
    // runapi.host/api/pricing（2026-10-31）：Gemini 模型带 gemini 端点类型，原生 /v1beta 在站点根
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://runapi.site",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://runapi.site",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "RunAPI",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "runapi",
    endpointCandidates: [
      "https://runapi.site",
      "https://runapi.host",
      "https://runapi.co",
    ],
    icon: "runapi",
  },
  {
    name: "LAYSO AI",
    websiteUrl: "https://layso.ai",
    apiKeyUrl: "https://www.layso.ai/?aff=ccswitch",
    // 三个 Gemini 4 型号 Gemini-4 分组都有，且带 gemini 端点类型；Hydrogen 覆盖的分组最多
    // （layso.ai/api/pricing，2026-12-26），未用真 Key 验证
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.layso.ai",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-4-hydrogen",
      },
    },
    baseURL: "https://api.layso.ai",
    model: "gemini-4-hydrogen",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "LAYSO AI",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "layso",
    icon: "layso",
  },
  {
    name: "ModelGo",
    websiteUrl: "https://modelgo.ai",
    apiKeyUrl:
      "https://modelgo.ai/?utm_source=cc-switch&utm_medium=sponsorship&utm_content=app&campaign_id=cc-switch&ad_group_id=app",
    // 未用真 Key 验证：多轮工具调用时 thought_signature 是否由上游补回未知
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.modelgo.ai",
        GEMINI_API_KEY: "",
      },
    },
    baseURL: "https://api.modelgo.ai",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    apiFormat: "openai_chat",
    description: "ModelGo",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "modelgo",
    icon: "modelgo",
  },
  {
    name: "WahoAI",
    websiteUrl: "https://www.wahoai.com",
    apiKeyUrl: "https://www.wahoai.com/s/5",
    // 官网「使用密钥」：Gemini CLI 用根地址，/v1beta 用假 Key 探测为 401、编造路径 404。模型市场未登录时
    // 能看到的 Gemini 4 只有 Argon（wahoai.com/market，2026-12-28），所以不写 agyModels，由 agy 向上游取；
    // 未用真 Key 验证
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://www.wahoai.com",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-4-argon",
      },
    },
    baseURL: "https://www.wahoai.com",
    model: "gemini-4-argon",
    description: "WahoAI",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "wahoai",
    icon: "wahoai",
  },
  {
    name: "OpenModel",
    websiteUrl: "https://www.openmodel.ai",
    apiKeyUrl: "https://www.openmodel.ai?ref=cc-switch",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.openmodel.ai",
        GEMINI_MODEL: "gemini-4-carbon",
      },
    },
    baseURL: "https://api.openmodel.ai",
    model: "gemini-4-carbon",
    // api.openmodel.ai/web/v1/models（2026-12-20）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "OpenModel",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "openmodel",
    icon: "openmodel",
  },
  {
    name: "GrooRoute Pro",
    websiteUrl: "https://grooroute.pro",
    apiKeyUrl: "https://grooroute.pro/sign-up?aff=qqm9",
    // grooroute.pro/api/pricing（2026-12-20）：下面三个 Gemini 4 型号都带 gemini 端点类型，
    // 已没有 gemini-3.8-flash
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://grooroute.pro",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-4-hydrogen",
      },
    },
    baseURL: "https://grooroute.pro",
    model: "gemini-4-hydrogen",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "GrooRoute Pro",
    category: "aggregator",
    endpointCandidates: ["https://grooroute.pro", "https://grooroute.xyz"],
    icon: "grooroute",
  },
  {
    name: "BuyToken",
    websiteUrl: "https://buytoken.work",
    apiKeyUrl: "https://buytoken.work/sign-up?aff=cc-switch",
    // 官网定价页列出 gemini-3.8-flash / gemini-4-argon；/v1beta 用假 Key 探测为 401、乱写路径 404
    // （2026-10-31）。Key 按分组发，要用 Gemini 分组的 Key
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.buytoken.work",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.buytoken.work",
    model: "gemini-3.8-flash",
    // 官网价目：Hydrogen、Neon 在同一个分组，Carbon 要单独分组的 Key（2026-12-07）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon"],
    description: "BuyToken",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "buytoken",
    icon: "buytoken",
  },
  {
    name: "Shengsuanyun",
    nameKey: "providerForm.presets.shengsuanyun",
    websiteUrl: "https://www.shengsuanyun.com/?from=CH_4HHXMRYF",
    apiKeyUrl: "https://www.shengsuanyun.com/?from=CH_4HHXMRYF",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://router.shengsuanyun.com/api",
        GEMINI_MODEL: "google/gemini-3.8-flash",
      },
    },
    baseURL: "https://router.shengsuanyun.com/api",
    model: "google/gemini-3.8-flash",
    description: "Shengsuanyun",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "shengsuanyun",
    icon: "shengsuanyun",
  },
  {
    name: "SudoCode.chat",
    websiteUrl: "https://sudocode.chat",
    apiKeyUrl: "https://links.sudocode.chat/cc-switch-app",
    // /v1beta 用假 Key 探测为 401、乱写路径 404（2026-10-31）；模型列表要登录才能看，模型 ID 按官方最新填写，未用真 Key 验证
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.sudocode.chat",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.sudocode.chat",
    model: "gemini-3.8-flash",
    description: "SudoCode.chat",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "sudocode",
    endpointCandidates: [
      "https://api.sudocode.chat",
      "https://api.sudorelay.com",
    ],
    icon: "sudocode",
  },
  {
    name: "SudoCode.us",
    websiteUrl: "https://sudocode.us",
    apiKeyUrl: "https://sudocode.us",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://sudocode.us",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://sudocode.us",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "SudoCode.us",
    category: "third_party",
    isPartner: true,
    endpointCandidates: ["https://sudocode.us", "https://sudocode.run"],
    icon: "sudocode-us",
  },
  {
    name: "AIGoCode",
    websiteUrl: "https://aigocode.net",
    apiKeyUrl: "https://aigocode.net/invite/CC-SWITCH",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.aigocode.dev",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.aigocode.dev",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "AIGoCode",
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "aigocode",
    endpointCandidates: [
      "https://api.aigocode.dev",
      "https://api.aigocode.app",
    ],
    icon: "aigocode",
    iconColor: "#5B7FFF",
  },
  {
    name: "Qiniu",
    nameKey: "providerForm.presets.qiniu",
    websiteUrl: "https://s.qiniu.com/nMvAvy",
    apiKeyUrl: "https://s.qiniu.com/nMvAvy",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.qnaigc.com/bypass/vertex",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.qnaigc.com/bypass/vertex",
    model: "gemini-3.8-flash",
    // 没有 GET /v1beta/models（404），不写表 agy 取不到模型；型号取自 api.modelink.ai/v1/models
    // （2026-12-20），原生路由用不带 google/ 前缀的 ID，未用真 Key 验证
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "Qiniu",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "qiniu",
    endpointCandidates: [
      "https://api.qnaigc.com/bypass/vertex",
      "https://api.modelink.ai/bypass/vertex",
    ],
    icon: "qiniu",
  },
  {
    name: "AICoding",
    websiteUrl: "https://aicoding.inc",
    apiKeyUrl: "https://aicoding.inc/i/CCSWITCH",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.aicoding.inc",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.aicoding.inc",
    model: "gemini-3.8-flash",
    // aicoding.inc/api/v1/models（2026-12-20）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "AICoding",
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "aicoding",
    endpointCandidates: ["https://api.aicoding.inc"],
    icon: "aicoding",
    iconColor: "#000000",
  },
  {
    name: "SubRouter",
    websiteUrl: "https://subrouter.ai",
    apiKeyUrl: "https://subrouter.ai/register?aff=l3ri",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://subrouter.ai/v1beta",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://subrouter.ai/v1beta",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "SubRouter",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "subrouter",
    endpointCandidates: ["https://subrouter.ai/v1beta"],
    icon: "subrouter",
  },
  {
    name: "88API",
    websiteUrl: "https://88api.net",
    apiKeyUrl: "https://88api.net/sign-up?aff=HSGY",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.88api.net",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.88api.net",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "88API",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "88api",
    endpointCandidates: ["https://api.88api.net", "https://88api.net"],
    icon: "88api",
  },
  {
    name: "APIKEY.FUN",
    websiteUrl: "https://apikey.fan",
    apiKeyUrl: "https://apikey.fan/register?aff=CCSwitch",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://ai.api.tm",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://ai.api.tm",
    model: "gemini-3.8-flash",
    // apikey.fan/api/v1/pricing/groups：特价渠道和企业版分组都有这三个（2026-12-20）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "APIKEY.FUN",
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "apikeyfun",
    endpointCandidates: ["https://ai.api.tm", "https://slb.api.tm"],
    icon: "apikeyfun",
  },
  {
    name: "9527CODE",
    websiteUrl: "https://9527code.fun/register?channel=ccs",
    apiKeyUrl: "https://9527code.fun/register?channel=ccs",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://9527code.fun",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://9527code.fun",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "9527CODE",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "9527code",
    endpointCandidates: [
      "https://9527code.fun",
      "https://9527code.fit",
      "https://9527.codes",
      "https://api.9527.codes",
      "https://cdn.9527.codes",
    ],
    icon: "9527code",
  },
  {
    name: "TeamoRouter",
    websiteUrl: "https://teamorouter.com",
    apiKeyUrl:
      "https://teamorouter.com/?utm_source=cc_switch&utm_medium=referral&utm_campaign=ai_directory",
    // 接入文档 teamorouter.com/zh/docs/install-gemini-cli（2026-10-31）：Key 以 Bearer 发送
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.teamorouter.com",
        GEMINI_API_KEY: "",
        GEMINI_API_KEY_AUTH_MECHANISM: "bearer",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.teamorouter.com",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "TeamoRouter",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "teamorouter",
    endpointCandidates: ["https://api.teamorouter.com"],
    icon: "teamorouter",
  },
  {
    name: "Code0",
    websiteUrl: "https://code0.ai",
    apiKeyUrl: "https://code0.ai/agent/register/B2XHxGjGmRvqgznY",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://code0.ai",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://code0.ai",
    model: "gemini-3.8-flash",
    description: "Code0",
    category: "aggregator",
    icon: "code0",
  },
  {
    name: "A6API",
    websiteUrl: "https://www.a6api.vip",
    apiKeyUrl: "https://a6api.vip/register?aff=AqNr",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.a6api.vip",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.a6api.vip",
    model: "gemini-3.8-flash",
    description: "A6API",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "a6api",
    icon: "a6api",
  },
  {
    name: "Compshare",
    nameKey: "providerForm.presets.ucloud",
    websiteUrl: "https://www.compshare.cn",
    apiKeyUrl:
      "https://www.compshare.cn/coding-plan?ytag=GPU_YY_YX_git_cc-switch",
    // api.modelverse.cn/v1beta/models（2026-10-31）公开列出 gemini-3.8-flash 等原生模型；
    // 编程套餐地址 cp.compshare.cn 没有 /v1beta，所以只收按量版
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.modelverse.cn",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.modelverse.cn",
    model: "gemini-3.8-flash",
    // 型号查不到公开列表，按多数中转都有的三个填，未用真 Key 验证（2026-12-07）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "Compshare",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "ucloud",
    endpointCandidates: ["https://api.modelverse.cn"],
    icon: "ucloud",
    iconColor: "#000000",
  },
  {
    name: "CCSub",
    websiteUrl: "https://www.ccsub.net",
    apiKeyUrl: "https://www.ccsub.net/register?ref=Y6Z8DXEA",
    // www.ccsub.net/v1/models（2026-10-31）：Gemini 最新只有 gemini-3.5-flash；/v1beta 回 Google 格式的 401
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://www.ccsub.net",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.5-flash",
      },
    },
    baseURL: "https://www.ccsub.net",
    model: "gemini-3.5-flash",
    description: "CCSub",
    category: "aggregator",
    icon: "ccsub",
  },
  {
    name: "SSSAiCode",
    websiteUrl: "https://sssaicodeapi.com",
    apiKeyUrl: "https://sssaicodeapi.com/register?ref=DCP0SM",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://node-hk.sssaicodeapi.com/api",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://node-hk.sssaicodeapi.com/api",
    model: "gemini-3.8-flash",
    // 没有 GET /v1beta/models（404），不写表 agy 取不到模型；型号查不到公开列表，
    // 按多数中转都有的三个填，未用真 Key 验证（2026-12-07）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "SSSAiCode",
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "sssaicode",
    endpointCandidates: [
      "https://node-hk.sssaicodeapi.com/api",
      "https://node-hk.sssaiapi.com/api",
      "https://node-cf.sssaicodeapi.com/api",
    ],
    icon: "sssaicode",
    iconColor: "#000000",
  },
  {
    name: "SoleAPI",
    websiteUrl: "https://soleapi.com",
    apiKeyUrl: "https://soleapi.com/r/ccswitch",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://soleapi.com",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://soleapi.com",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "SoleAPI",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "soleapi",
    endpointCandidates: ["https://soleapi.com"],
    icon: "soleapi",
  },
  {
    name: "Micu",
    websiteUrl: "https://www.micuapi.ai",
    apiKeyUrl: "https://www.micuapi.ai/register?aff=aOYQ",
    // /v1beta 用假 Key 探测为 401、乱写路径 404（2026-10-31）；模型列表要登录才能看，模型 ID 按官方最新填写，未用真 Key 验证
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://www.micuapi.ai",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://www.micuapi.ai",
    model: "gemini-3.8-flash",
    // docs.micuapi.ai/ai/antigravity-macos.md：vip_3_anti 分组，教程就用这三个型号（2026-12-07）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "Micu",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "micu",
    endpointCandidates: ["https://www.micuapi.ai"],
    icon: "micu",
    iconColor: "#000000",
  },
  {
    name: "Cubence",
    websiteUrl: "https://cubence.com",
    apiKeyUrl: "https://cubence.com/signup?code=CCSWITCH&source=ccs",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.cubence.com",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.cubence.com",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "Cubence",
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "cubence",
    endpointCandidates: [
      "https://api.cubence.com/v1",
      "https://api-cf.cubence.com/v1",
      "https://api-dmit.cubence.com/v1",
      "https://api-bwg.cubence.com/v1",
    ],
    icon: "cubence",
    iconColor: "#000000",
  },
  {
    name: "CrazyRouter",
    websiteUrl: "https://www.crazyrouter.com",
    apiKeyUrl: "https://www.crazyrouter.com/register?aff=OZcm&ref=cc-switch",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://cn.crazyrouter.com",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://cn.crazyrouter.com",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "CrazyRouter",
    category: "third_party",
    isPartner: true,
    partnerPromotionKey: "crazyrouter",
    endpointCandidates: ["https://cn.crazyrouter.com"],
    icon: "crazyrouter",
    iconColor: "#000000",
  },
  {
    name: "DMXAPI",
    websiteUrl: "https://www.dmxapi.cn",
    apiKeyUrl: "https://www.dmxapi.cn",
    // /v1beta 用假 Key 探测为 401、乱写路径 404（2026-10-31）；模型列表要登录才能看，模型 ID 按官方最新填写，未用真 Key 验证
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://www.dmxapi.cn",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://www.dmxapi.cn",
    model: "gemini-3.8-flash",
    // 型号查不到公开列表，按多数中转都有的三个填，未用真 Key 验证（2026-12-07）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "DMXAPI",
    category: "aggregator",
    endpointCandidates: ["https://www.dmxapi.cn", "https://api.dmxapi.cn"],
    icon: "dmxapi",
  },
  {
    name: "XycAi",
    websiteUrl: "https://xycai.us",
    apiKeyUrl: "https://xycai.us/register?aff=Uhu9",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://apicdn.xycai.us",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://apicdn.xycai.us",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "XycAi",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "xycai",
    endpointCandidates: ["https://apicdn.xycai.us", "https://apicdn.xyc.ai"],
    icon: "xycai",
  },
  {
    name: "Modelflare",
    websiteUrl: "https://modelflare.dev",
    apiKeyUrl:
      "https://modelflare.dev/sign-up?utm_medium=referral&utm_source=ccswitch",
    // 官方 Gemini CLI 文档（docs.modelflare.dev/guides/clients/gemini-cli，
    // 2026-10-15 核对）：base 用站点根。Gemini CLI 走 /v1beta，只有
    // modelflare.dev 提供，origin 子域不提供，故不加备用端点
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://modelflare.dev",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://modelflare.dev",
    model: "gemini-3.8-flash",
    // 不写 agyModels：Gemini 4 里只有 Hydrogen 标了 gemini 端点，Carbon / Neon 只标 openai（2026-12-20 定价接口）
    description: "Modelflare",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "modelflare",
    icon: "modelflare",
  },
  {
    name: "AllTokens",
    websiteUrl: "https://alltokens.cc",
    apiKeyUrl: "https://alltokens.cc/register",
    // Sub2API 网关：Key 绑定单个分组，须用 Gemini 分组的 Key（分组与模型见
    // alltokens.cc/api/v1/model-plaza，2026-10-17 核对）
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://alltokens.cc",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://alltokens.cc",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "AllTokens",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "alltokens",
    icon: "alltokens",
  },
  {
    name: "AllTokens SI",
    websiteUrl: "https://alltokens.si",
    // 站点关闭了个人注册（/api/status 的 register_enabled=false），只能企业注册
    apiKeyUrl: "https://alltokens.si/enterprise-register",
    // Gemini 分组不在默认自动分组里，须用 Gemini 分组的 Key；目录里唯一
    // 规范的 3.8 Flash ID 是 gemini-3.8-flash-high（alltokens.si/api/pricing，
    // 2026-10-19 核对）
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://alltokens.si",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash-high",
      },
    },
    baseURL: "https://alltokens.si",
    model: "gemini-3.8-flash-high",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "AllTokens SI",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "alltokens_si",
    icon: "alltokens-si",
  },
  {
    name: "APIONE",
    websiteUrl: "https://apione.ai",
    apiKeyUrl: "https://apione.ai/zh?source=ccswitch",
    // 文档 apione.ai/docs/guides/gemini-cli.md：GOOGLE_GEMINI_BASE_URL 填根域名（CLI 自己拼 /v1beta）；
    // gemini-3.8-flash 见模型广场 apione.ai/zh/models（2026-11-28），未用真 Key 验证
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.apione.ai",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.apione.ai",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "APIONE",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "apione",
    icon: "apione",
  },
  {
    name: "DeepRouter",
    websiteUrl: "https://deeprouter.top",
    apiKeyUrl: "https://deeprouter.top/?from=ccswitch",
    // 三个 Gemini 4 型号 default 和 Gemini 分组都有，且带 gemini 端点类型
    // （deeprouter.top/api/pricing，2026-12-25）
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://deeprouter.top",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-4-hydrogen",
      },
    },
    baseURL: "https://deeprouter.top",
    model: "gemini-4-hydrogen",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "DeepRouter",
    category: "aggregator",
    endpointCandidates: [
      "https://deeprouter.top",
      "https://www.deeprouter.top",
      "https://us.deeprouter.top",
      "https://www.henapi.top",
    ],
    isPartner: true,
    partnerPromotionKey: "deeprouter",
    icon: "deeprouter",
  },
  {
    name: "FastAIToken",
    websiteUrl: "https://www.fastaitoken.com",
    apiKeyUrl: "https://www.fastaitoken.com/register?promo=CC-SWITCH&utm=ccs",
    // 需 Gemini 分组的 Key，Gemini 原生格式走站点根的 /v1beta（docs.fastaitoken.com/docs/api-manual）；
    // 模型列表要登录才能看，模型 ID 按官方最新填写，未用真 Key 验证
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://www.fastaitoken.com",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://www.fastaitoken.com",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "FastAIToken",
    category: "aggregator",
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
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.tu-zi.com",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.tu-zi.com",
    model: "gemini-3.8-flash",
    // Hydrogen 只标了 OpenAI 端点，走不了原生协议（2026-12-07 定价接口）
    agyModels: ["gemini-4-neon", "gemini-4-carbon"],
    description: "Tu-zi",
    category: "aggregator",
    endpointCandidates: [
      "https://api.tu-zi.com",
      "https://api.ourzhishi.top",
      "https://api.sydney-ai.com",
      "https://apicdn.tu-zi.com",
    ],
    icon: "tuzi",
  },
  {
    name: "E-FlowCode",
    websiteUrl: "https://e-flowcode.cc",
    apiKeyUrl: "https://e-flowcode.cc",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://e-flowcode.cc",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
      config: {
        general: {
          previewFeatures: true,
          sessionRetention: {
            enabled: true,
            maxAge: "30d",
            warningAcknowledged: true,
          },
        },
        mcpServers: {},
        security: {
          auth: {
            selectedType: "gemini-api-key",
          },
        },
      },
    },
    baseURL: "https://e-flowcode.cc",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "E-FlowCode",
    category: "third_party",
    endpointCandidates: ["https://e-flowcode.cc"],
    icon: "eflowcode",
    iconColor: "#000000",
  },
  {
    name: "CherryIN",
    websiteUrl: "https://open.cherryin.ai",
    apiKeyUrl: "https://open.cherryin.ai/console/token",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://open.cherryin.net",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "google/gemini-3.8-flash",
      },
    },
    baseURL: "https://open.cherryin.net",
    model: "google/gemini-3.8-flash",
    description: "CherryIN",
    category: "aggregator",
    endpointCandidates: ["https://open.cherryin.net"],
    icon: "cherryin",
  },
  {
    name: "OpenRouter",
    websiteUrl: "https://openrouter.ai",
    apiKeyUrl: "https://openrouter.ai/keys",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://openrouter.ai/api",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://openrouter.ai/api",
    model: "gemini-3.8-flash",
    description: "OpenRouter",
    category: "aggregator",
    icon: "openrouter",
    iconColor: "#6566F1",
  },
  {
    name: "TheRouter",
    websiteUrl: "https://therouter.ai",
    apiKeyUrl: "https://dashboard.therouter.ai",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.therouter.ai",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.therouter.ai",
    model: "gemini-3.8-flash",
    description: "TheRouter",
    category: "aggregator",
    endpointCandidates: ["https://api.therouter.ai"],
    icon: "therouter",
  },
  {
    name: "AICodeWith",
    websiteUrl: "https://aicodewith.ai",
    apiKeyUrl: "https://aicodewith.ai/login?tab=register",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.aicodewith.ai/gemini_cli",
        GEMINI_MODEL: "gemini-4-carbon",
      },
    },
    baseURL: "https://api.aicodewith.ai/gemini_cli",
    model: "gemini-4-carbon",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "AICodeWith",
    category: "aggregator",
    endpointCandidates: ["https://api.aicodewith.ai/gemini_cli"],
    icon: "aicodewith",
    iconColor: "#3A3B40",
  },
  {
    name: "SoruxGPT",
    websiteUrl: "https://ai.soruxgpt.com",
    apiKeyUrl: "https://ai.soruxgpt.com/console/token",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://ai.soruxgpt.com",
        GEMINI_MODEL: "gemini-4-carbon",
      },
    },
    baseURL: "https://ai.soruxgpt.com",
    model: "gemini-4-carbon",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "SoruxGPT",
    category: "aggregator",
    endpointCandidates: [
      "https://ai.soruxgpt.com",
      "https://api-cf.soruxgpt.com",
      "https://api-host.soruxgpt.com",
      "https://api-node6.soruxgpt.com",
      "https://api-node3.soruxgpt.com",
    ],
    icon: "soruxgpt",
  },
  {
    name: "IKunCode",
    websiteUrl: "https://api.ikuncode.ai",
    apiKeyUrl: "https://api.ikuncode.ai/console/token",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.ikuncode.ai",
        GEMINI_MODEL: "gemini-4-carbon",
      },
    },
    baseURL: "https://api.ikuncode.ai",
    model: "gemini-4-carbon",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "IKunCode",
    category: "aggregator",
    endpointCandidates: ["https://api.ikuncode.ai", "https://api.ikuncode.cc"],
    icon: "ikuncode",
  },
  {
    name: "RunToken",
    websiteUrl: "https://www.runtoken.ai",
    apiKeyUrl: "https://www.runtoken.ai/console/token",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://www.runtoken.ai",
        GEMINI_MODEL: "gemini-4-carbon",
      },
    },
    baseURL: "https://www.runtoken.ai",
    model: "gemini-4-carbon",
    // 模型列表要登录，型号取自 /api/status 的上线公告，Carbon / Hydrogen / Neon 都有（2026-12-20）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "RunToken",
    category: "aggregator",
    endpointCandidates: ["https://www.runtoken.ai", "https://fast.runtoken.ai"],
    icon: "runtoken",
  },
  {
    name: "YYLX",
    nameKey: "providerForm.presets.yylx",
    websiteUrl: "https://yylx.io",
    apiKeyUrl: "https://app.yylx.io/keys",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://app.yylx.io",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://app.yylx.io",
    model: "gemini-3.8-flash",
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "YYLX",
    category: "aggregator",
    endpointCandidates: [
      "https://app.yylx.io",
      "https://global.yylx.io",
      "https://cn.yylx.io",
    ],
    icon: "yylx",
  },
  {
    name: "TokenFlux",
    websiteUrl: "https://tokenflux.com",
    apiKeyUrl: "https://tokenflux.com/keys",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://tokenflux.com",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://tokenflux.com",
    model: "gemini-3.8-flash",
    // tokenflux.com/api/v1/marketplace/models（2026-12-07）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "TokenFlux",
    category: "aggregator",
    endpointCandidates: ["https://tokenflux.com", "https://tokenflux.dev"],
    icon: "tokenflux",
  },
  {
    name: "AIComing",
    websiteUrl: "https://aicoming.top",
    apiKeyUrl: "https://aicoming.top/console#keys",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.aicoming.top",
        GEMINI_MODEL: "gemini-4-carbon",
      },
    },
    baseURL: "https://api.aicoming.top",
    model: "gemini-4-carbon",
    // aicoming.top/api/v1/models（2026-12-20）
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    description: "AIComing",
    category: "aggregator",
    icon: "aicoming",
  },
  {
    name: "OλiV",
    websiteUrl: "https://oaiv.top",
    apiKeyUrl: "https://oaiv.top/register",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://api.oaiv.top",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-3.8-flash",
      },
    },
    baseURL: "https://api.oaiv.top",
    model: "gemini-3.8-flash",
    description: "OλiV",
    category: "aggregator",
    endpointCandidates: ["https://api.oaiv.top"],
    icon: "oaiv",
  },
  {
    // 后端将以 "Google " 开头的名称识别为 OAuth 登录，API Key 卡用 Gemini API。
    name: "Gemini API",
    websiteUrl: "https://ai.google.dev/gemini-api",
    apiKeyUrl: "https://aistudio.google.com/apikey",
    settingsConfig: {
      env: {
        GOOGLE_GEMINI_BASE_URL: "https://generativelanguage.googleapis.com",
        GEMINI_API_KEY: "",
        GEMINI_MODEL: "gemini-helium",
      },
    },
    baseURL: "https://generativelanguage.googleapis.com",
    model: "gemini-helium",
    // 官方模型页 2026-12-20 仍可用的三个 Gemini 4；Argon 已停用，新项目不能调用（docs/deprecations）。
    // Helium 在 Antigravity 直连下能不能调思考强度还没实测，先不列。
    agyModels: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
    endpointCandidates: ["https://generativelanguage.googleapis.com"],
    description: "Gemini API",
    category: "cn_official",
    icon: "gemini",
    iconColor: "#4285F4",
  },
];
