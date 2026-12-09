import type { PresetFamilyFields } from "./presetFamilies";
import type { PresetTheme } from "./claudeProviderPresets";
import type { ProviderCategory } from "@/types";

/**
 * Mistral Vibe 的供应商配置（`settingsConfig`）。
 *
 * Vibe 把一个供应商写成「地址 + 一组模型别名 + 默认模型」：`provider.name` 既是它在 Vibe 里
 * 的身份，也是 CC Switch 里这一行的 id（自定义供应商的 id 就等于 `provider.name`），所以
 * 改名等于改 id（所以添加之后标识不能再改，见 `VibeProviderForm`）。
 *
 * 官方卡由后端在列表里直接给出（稳定 id `mistral`），它没有 `provider` 也没有 `models`：
 * 请求走 Vibe 自己的原生登录，`settingsConfig` 里只有一个 `defaultModel`（写在 Vibe 内置的
 * 模型别名上）。登录仍在 Vibe 里完成，CC Switch 只改这个别名。
 *
 * 其余字段（各家自己的 `extra_headers`、`timeout` 等）原样保留，编辑器底部的 JSON 就是整份配置。
 */
export interface VibeProviderSettings {
  provider?: {
    /** 供应商身份，等于这一行的 id */
    name: string;
    /** 上游地址，如 `https://api.mistral.ai/v1` */
    api_base: string;
    /** 预设使用的 OpenAI 兼容协议，默认值为 `VIBE_API_STYLE` */
    api_style: string;
    /** 取哪种后端实现；自定义供应商写的是 `VIBE_BACKEND` */
    backend: string;
    /** 从哪个环境变量读 Key（和 `apiKey` 二选一，通常只写一个） */
    api_key_env_var?: string;
    [key: string]: unknown;
  };
  /** 模型表。官方卡没有这一项（登录在 Vibe 里，模型走 Vibe 内置目录） */
  models?: VibeModel[];
  /** 默认模型，写的是模型的别名 */
  defaultModel: string;
  /** 明文 Key（写进配置时才存在；卡片上不显示） */
  apiKey?: string;
  [key: string]: unknown;
}

/** Vibe 的一个模型：`name` 是发给上游的模型名，`alias` 是 Vibe 里用的短名。 */
export interface VibeModel {
  name: string;
  alias: string;
  /** 归属供应商，等于这一行的 id */
  provider: string;
  [key: string]: unknown;
}

/** `vibeSettingsOf` 的输出：模型表总是数组，编辑器里好直接用 */
export interface NormalizedVibeSettings extends VibeProviderSettings {
  models: VibeModel[];
}

export interface VibeProviderPreset extends PresetFamilyFields {
  name: string;
  nameKey?: string;
  /** 自定义供应商的 id 就是 `settingsConfig.provider.name`，这里放同一份值 */
  providerKey: string;
  websiteUrl: string;
  apiKeyUrl?: string;
  settingsConfig: VibeProviderSettings;
  category?: ProviderCategory;
  isPartner?: boolean;
  partnerPromotionKey?: string;
  theme?: PresetTheme;
  icon?: string;
  iconColor?: string;
}

/** 后端在列表里直接提供的官方卡 id */
export const VIBE_OFFICIAL_PROVIDER_ID = "mistral";

/** 官方卡默认模型（后端给出） */
export const VIBE_OFFICIAL_DEFAULT_MODEL = "mistral-medium-3.5";

/** 自定义预设使用 OpenAI 兼容协议和 generic 后端 */
export const VIBE_API_STYLE = "openai" as const;
export const VIBE_BACKEND = "generic" as const;

/**
 * Vibe 原生登录用的环境变量。自定义卡不能占这个名字（后端会拒绝写入）——写了它，
 * Vibe 自己的登录就会被一张自定义卡的 Key 顶掉。
 */
export const VIBE_NATIVE_API_KEY_ENV_VAR = "MISTRAL_API_KEY";

/**
 * 添加列表里的预设：官方登录一张，OpenRouter 一张现成的（可选），其余走通用自定义。
 * 「通用自定义」不在这里，是选择器里的 `custom`（没有预设可用时的那一项）。
 */
export const vibeProviderPresets: VibeProviderPreset[] = [
  {
    // 后端已经种好这张卡（稳定 id `mistral`）：从这里「添加」只是把它写进 vibe 的配置，
    // 登录仍在 Vibe 里完成，所以不带地址和 Key
    name: "Mistral Vibe",
    nameKey: "vibe.officialPreset",
    providerKey: VIBE_OFFICIAL_PROVIDER_ID,
    websiteUrl: "https://mistral.ai",
    apiKeyUrl: "https://console.mistral.ai",
    category: "official",
    theme: { icon: "generic" },
    // 官方卡只写 `defaultModel`：登录在 Vibe 里，配置里不放地址、Key 和模型表
    // （后端 `vibe_config` 的官方卡校验只认这一个字段）
    settingsConfig: {
      defaultModel: VIBE_OFFICIAL_DEFAULT_MODEL,
    },
  },
  {
    // OpenRouter：OpenAI 兼容的聚合网关，带一份现成的模型和别名，地址与 Key 都能改
    name: "OpenRouter",
    providerKey: "openrouter",
    websiteUrl: "https://openrouter.ai",
    apiKeyUrl: "https://openrouter.ai/keys",
    category: "aggregator",
    theme: { icon: "generic" },
    settingsConfig: {
      provider: {
        name: "openrouter",
        api_base: "https://openrouter.ai/api/v1",
        api_style: VIBE_API_STYLE,
        backend: VIBE_BACKEND,
        api_key_env_var: "OPENROUTER_API_KEY",
      },
      models: [
        {
          name: "mistralai/mistral-medium-3.5",
          alias: "openrouter-medium",
          provider: "openrouter",
        },
      ],
      defaultModel: "openrouter-medium",
    },
  },
];

/** 通用自定义：名字、地址、Key、模型都自己填 */
export function emptyVibeProviderSettings(): NormalizedVibeSettings {
  return {
    provider: {
      name: "",
      api_base: "",
      api_style: VIBE_API_STYLE,
      backend: VIBE_BACKEND,
    },
    models: [],
    defaultModel: "",
  };
}
