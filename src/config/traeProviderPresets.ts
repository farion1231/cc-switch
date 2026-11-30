import type { ProviderCategory } from "@/types";
import type { PresetFamilyFields } from "./presetFamilies";
import type { PresetTheme } from "./claudeProviderPresets";

/**
 * One entry of Trae's `~/.trae/models.json` `models` array.
 * The model `id` is the CC Switch provider key, so it is not stored here.
 */
export interface TraeModelConfig {
  name?: string;
  vendor?: string;
  url?: string;
  apiKey?: string;
  maxInputTokens?: number;
  maxOutputTokens?: number;
  supportsToolCall?: boolean;
  supportsImages?: boolean;
  supportsReasoning?: boolean;
  [key: string]: unknown;
}

export interface TraeProviderPreset extends PresetFamilyFields {
  name: string;
  nameKey?: string;
  /** Model id written to models.json. */
  providerKey: string;
  websiteUrl: string;
  apiKeyUrl?: string;
  settingsConfig: TraeModelConfig;
  category?: ProviderCategory;
  isPartner?: boolean;
  partnerPromotionKey?: string;
  theme?: PresetTheme;
  icon?: string;
  iconColor?: string;
}

/**
 * 内置 Trae 预设：填入对应 API 地址与 Key 即可使用。
 * 字段结构与 CodeBuddy / WorkBuddy 的 `models.json` 一致（`url` 填完整
 * `/chat/completions` 地址，走 OpenAI Chat Completions 协议）。
 */
export const traeProviderPresets: TraeProviderPreset[] = [
  {
    name: "Trae",
    nameKey: "trae.official.presetName",
    providerKey: "",
    websiteUrl: "https://trae.ai",
    category: "official",
    icon: "trae",
    settingsConfig: {},
  },
  {
    name: "DeepSeek",
    providerKey: "deepseek-chat",
    websiteUrl: "https://platform.deepseek.com",
    apiKeyUrl: "https://platform.deepseek.com/api_keys",
    category: "cn_official",
    icon: "deepseek",
    settingsConfig: {
      name: "DeepSeek Chat",
      vendor: "DeepSeek",
      url: "https://api.deepseek.com/v1/chat/completions",
      apiKey: "",
      maxInputTokens: 128000,
      maxOutputTokens: 8192,
      supportsToolCall: true,
    },
  },
];

/** 编辑 Trae 预设时复用：把 base URL 规范成完整的 /chat/completions 地址。 */
export function chatCompletionsUrl(baseUrl: string): string {
  const trimmed = baseUrl.trim().replace(/\/+$/, "");
  return /\/chat\/completions$/.test(trimmed)
    ? trimmed
    : `${trimmed}/chat/completions`;
}

