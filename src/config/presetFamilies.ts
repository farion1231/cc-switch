/**
 * 预设的「厂商 / 版本」：同一家的国内站、海外站、各种套餐在添加供应商第 1 步合成一行，
 * 第 2 步的预设条里再选版本。只是显示用的分组，不影响请求和 `category`。
 *
 * 写法：预设上加 `family`（这里的 id），再按版本的实际差别写维度：
 * `planKey`（套餐，见 PRESET_PLAN_KEYS）、`versionKey`（端点版本，见 PRESET_VERSION_KEYS）
 * 和 `regionKey`（地区，见 PRESET_REGION_KEYS）。
 * 只在一个维度上有差别的只写那一个（例如智谱只有国内 / 海外，火山只有不同套餐）。
 * 只给在同一个应用里真有多个版本的厂商打；某个应用里只剩一个版本时不打，照旧单独一行。
 * 都没写的版本用它的域名当标签（例如 SudoCode 的 sudocode.chat / sudocode.us）。
 */
export interface PresetFamilyInfo {
  /** 合成那一行的名称 */
  name: string;
  /** 名称需要翻译时用的 i18n key */
  nameKey?: string;
  /** 套餐的显示顺序（设计稿顺序）；不写或没列到的套餐按预设文件里第一次出现的顺序排在后面 */
  planOrder?: readonly PresetPlanKey[];
  /** 端点版本的显示顺序；不写按预设文件里第一次出现的顺序 */
  versionOrder?: readonly PresetVersionKey[];
  /** 从厂商行进入表单时默认选中的版本 */
  defaultVersionKey?: PresetVersionKey;
}

export const PRESET_FAMILIES = {
  // 讯飞星辰：按量计费和 Coding Plan 的 Key、地址都不通用
  astron: { name: "Astron" },
  "aws-bedrock": { name: "AWS Bedrock" },
  "baidu-qianfan": { name: "Baidu Qianfan" },
  compshare: { name: "Compshare", nameKey: "providerForm.presets.ucloud" },
  kimi: {
    name: "Kimi",
    planOrder: ["payg", "coding"],
  },
  minimax: { name: "MiniMax", planOrder: ["tokenPlan", "payg"] },
  // Go 是编程订阅、Zen 是按量付费，同一个工作区 Key；V2 是官方 /inference
  // 网关（默认），V1 是旧 /zen 网关，公开保留给兼容选择
  opencode: {
    name: "OpenCode",
    planOrder: ["coding", "payg"],
    versionOrder: ["v1", "v2"],
    defaultVersionKey: "v2",
  },
  qianwen: { name: "千问AI平台" },
  qwencloud: { name: "QwenCloud" },
  siliconflow: { name: "SiliconFlow" },
  soruxgpt: {
    name: "SoruxGPT",
    planOrder: ["payg", "codingPlan"],
  },
  stepfun: { name: "StepFun" },
  streamlake: { name: "StreamLake" },
  sudocode: { name: "SudoCode" },
  tencent: {
    name: "Tencent Cloud",
    nameKey: "providerPreset.family.tencent",
    planOrder: ["tokenPlan", "enterpriseLite", "enterprisePro"],
  },
  // 同一个网关和 Key，Token Pass 是只包精选开源型号的月订阅
  vercel: {
    name: "Vercel AI Gateway",
    planOrder: ["payg", "tokenPass"],
  },
  volcengine: {
    name: "Volcengine",
    nameKey: "providerPreset.family.volcengine",
  },
  "xiaomi-mimo": { name: "Xiaomi MiMo" },
  zhipu: { name: "Zhipu GLM" },
} as const satisfies Record<string, PresetFamilyInfo>;

export type PresetFamilyId = keyof typeof PRESET_FAMILIES;

/**
 * 套餐，显示为 `providerPreset.plan.<key>`。AWS Bedrock 的 AKSK / API Key 是认证方式，
 * 也放在这一维（它只有这一维，界面上照旧叫「版本」）。
 */
export const PRESET_PLAN_KEYS = [
  "payg",
  "coding",
  "codingPlan",
  "agentPlan",
  "tokenPlan",
  "tokenPass",
  "enterpriseLite",
  "enterprisePro",
  "stepPlan",
  "aksk",
  "apiKey",
] as const;

export type PresetPlanKey = (typeof PRESET_PLAN_KEYS)[number];

/** 地区，显示为 `providerPreset.region.<key>`；数组顺序就是显示顺序（先国内后海外） */
export const PRESET_REGION_KEYS = ["cn", "intl"] as const;

export type PresetRegionKey = (typeof PRESET_REGION_KEYS)[number];

/** 端点版本，显示为 `providerPreset.version.<key>`（V1 旧网关 / V2 新网关） */
export const PRESET_VERSION_KEYS = ["v1", "v2"] as const;

export type PresetVersionKey = (typeof PRESET_VERSION_KEYS)[number];

/** 各应用预设接口共用的字段 */
export interface PresetFamilyFields {
  /** 厂商（同一家的多个版本合成一行），见 PRESET_FAMILIES */
  family?: PresetFamilyId;
  /** 套餐，见 PRESET_PLAN_KEYS */
  planKey?: PresetPlanKey;
  /** 地区，见 PRESET_REGION_KEYS */
  regionKey?: PresetRegionKey;
  /** 端点版本，见 PRESET_VERSION_KEYS */
  versionKey?: PresetVersionKey;
}
