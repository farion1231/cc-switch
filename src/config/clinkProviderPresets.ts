import type { ProviderCategory } from "@/types";
import type { PresetTheme } from "./claudeProviderPresets";
import type { PresetFamilyFields } from "./presetFamilies";

export type CLinkProviderId =
  | "openai"
  | "anthropic"
  | "gemini"
  | "deepseek"
  | "openrouter"
  | "qwen"
  | "qwen-cn"
  | "mimo"
  | "local"
  | "chatgpt"
  | "claude-code"
  | "gemini-cli"
  | "antigravity"
  | "opencode";

export type CLinkProviderGroup = "key" | "computer" | "account";

export interface CLinkProviderMeta {
  id: CLinkProviderId;
  name: string;
  group: CLinkProviderGroup;
  defaultModel: string;
  keyHint?: string;
  keyPage?: string;
  defaultBaseUrl?: string;
  icon?: string;
  iconColor?: string;
  programName?: string;
}

export const CLINK_PROVIDERS: readonly CLinkProviderMeta[] = [
  {
    id: "openai",
    name: "OpenAI",
    group: "key",
    defaultModel: "gpt-5-mini",
    keyHint: "sk-...",
    keyPage: "https://platform.openai.com/api-keys",
    icon: "openai",
  },
  {
    id: "anthropic",
    name: "Anthropic",
    group: "key",
    defaultModel: "claude-haiku-5-5",
    keyHint: "sk-ant-...",
    keyPage: "https://console.anthropic.com/settings/keys",
    icon: "anthropic",
  },
  {
    id: "gemini",
    name: "Gemini",
    group: "key",
    defaultModel: "gemini-3.8-flash",
    keyHint: "AIza...",
    keyPage: "https://aistudio.google.com/apikey",
    icon: "gemini",
  },
  {
    id: "deepseek",
    name: "DeepSeek",
    group: "key",
    defaultModel: "deepseek-flash",
    keyHint: "sk-...",
    keyPage: "https://platform.deepseek.com/api_keys",
    icon: "deepseek",
  },
  {
    id: "openrouter",
    name: "OpenRouter",
    group: "key",
    defaultModel: "openrouter/auto",
    keyHint: "sk-or-...",
    keyPage: "https://openrouter.ai/keys",
    icon: "openrouter",
  },
  {
    id: "qwen",
    name: "Qwen",
    group: "key",
    defaultModel: "qwen-plus",
    keyHint: "sk-...",
    keyPage: "https://dashscope.console.aliyun.com/apiKey",
    icon: "qwen",
  },
  {
    id: "qwen-cn",
    name: "Qwen (China)",
    group: "key",
    defaultModel: "qwen-plus",
    keyHint: "sk-...",
    keyPage: "https://dashscope.console.aliyun.com/apiKey",
    icon: "qwen",
  },
  {
    id: "mimo",
    name: "Xiaomi MiMo",
    group: "key",
    defaultModel: "mimo-v2.5-pro",
    keyHint: "sk-...",
    keyPage: "https://platform.xiaomimimo.com/",
    icon: "mimo",
  },
  {
    id: "local",
    name: "Custom / Local (OpenAI-Compatible)",
    group: "computer",
    defaultModel: "",
    defaultBaseUrl: "http://localhost:11434/v1",
    keyHint: "sk-... (optional)",
    icon: "clink",
  },
  {
    id: "chatgpt",
    name: "ChatGPT",
    group: "account",
    defaultModel: "",
    icon: "openai",
  },
  {
    id: "claude-code",
    name: "Claude Code",
    group: "account",
    defaultModel: "",
    icon: "claude",
    programName: "claude",
  },
  {
    id: "gemini-cli",
    name: "Gemini CLI",
    group: "account",
    defaultModel: "",
    icon: "gemini",
    programName: "gemini",
  },
  {
    id: "antigravity",
    name: "Antigravity",
    group: "account",
    defaultModel: "",
    icon: "antigravity",
    programName: "agy",
  },
  {
    id: "opencode",
    name: "OpenCode",
    group: "account",
    defaultModel: "",
    icon: "opencode",
    programName: "opencode",
  },
] as const;

export function getCLinkProviderMeta(
  id: string | undefined,
): CLinkProviderMeta | undefined {
  return CLINK_PROVIDERS.find((p) => p.id === id);
}

export interface CLinkProviderPreset extends PresetFamilyFields {
  id: string;
  name: string;
  nameKey?: string;
  theme?: PresetTheme;
  websiteUrl: string;
  apiKeyUrl?: string;
  category: ProviderCategory;
  icon?: string;
  iconColor?: string;
  settingsConfig: {
    provider: CLinkProviderId;
    model?: string;
    apiKey?: string;
    baseUrl?: string;
    effort?: string;
    program?: string;
  };
}

export const clinkProviderPresets: CLinkProviderPreset[] = [
  {
    id: "clink-openai",
    name: "OpenAI",
    websiteUrl: "https://platform.openai.com/",
    apiKeyUrl: "https://platform.openai.com/api-keys",
    category: "official",
    icon: "openai",
    settingsConfig: {
      provider: "openai",
      model: "gpt-5-mini",
    },
  },
  {
    id: "clink-anthropic",
    name: "Anthropic",
    websiteUrl: "https://console.anthropic.com/",
    apiKeyUrl: "https://console.anthropic.com/settings/keys",
    category: "official",
    icon: "anthropic",
    settingsConfig: {
      provider: "anthropic",
      model: "claude-haiku-5-5",
    },
  },
  {
    id: "clink-gemini",
    name: "Gemini",
    websiteUrl: "https://aistudio.google.com/",
    apiKeyUrl: "https://aistudio.google.com/apikey",
    category: "official",
    icon: "gemini",
    settingsConfig: {
      provider: "gemini",
      model: "gemini-3.8-flash",
    },
  },
  {
    id: "clink-deepseek",
    name: "DeepSeek",
    websiteUrl: "https://platform.deepseek.com/",
    apiKeyUrl: "https://platform.deepseek.com/api_keys",
    category: "cn_official",
    icon: "deepseek",
    settingsConfig: {
      provider: "deepseek",
      model: "deepseek-flash",
    },
  },
  {
    id: "clink-openrouter",
    name: "OpenRouter",
    websiteUrl: "https://openrouter.ai/",
    apiKeyUrl: "https://openrouter.ai/keys",
    category: "aggregator",
    icon: "openrouter",
    settingsConfig: {
      provider: "openrouter",
      model: "openrouter/auto",
    },
  },
  {
    id: "clink-qwen",
    name: "Qwen",
    websiteUrl: "https://www.alibabacloud.com/en/product/modelstudio",
    category: "official",
    icon: "qwen",
    settingsConfig: {
      provider: "qwen",
      model: "qwen-plus",
    },
  },
  {
    id: "clink-qwen-cn",
    name: "Qwen (China)",
    websiteUrl: "https://dashscope.console.aliyun.com/",
    apiKeyUrl: "https://dashscope.console.aliyun.com/apiKey",
    category: "cn_official",
    icon: "qwen",
    settingsConfig: {
      provider: "qwen-cn",
      model: "qwen-plus",
    },
  },
  {
    id: "clink-mimo",
    name: "Xiaomi MiMo",
    websiteUrl: "https://platform.xiaomimimo.com/",
    category: "cn_official",
    icon: "mimo",
    settingsConfig: {
      provider: "mimo",
      model: "mimo-v2.5-pro",
    },
  },
  {
    id: "clink-ollama",
    name: "Ollama (Local)",
    websiteUrl: "https://ollama.com/",
    category: "custom",
    icon: "ollama",
    settingsConfig: {
      provider: "local",
      baseUrl: "http://localhost:11434/v1",
      model: "",
    },
  },
  {
    id: "clink-lmstudio",
    name: "LM Studio (Local)",
    websiteUrl: "https://lmstudio.ai/",
    category: "custom",
    icon: "clink",
    settingsConfig: {
      provider: "local",
      baseUrl: "http://localhost:1234/v1",
      model: "",
    },
  },
  {
    id: "clink-custom-openai",
    name: "Custom OpenAI-Compatible",
    websiteUrl: "",
    category: "third_party",
    icon: "clink",
    settingsConfig: {
      provider: "local",
      baseUrl: "https://api.example.com/v1",
      model: "",
    },
  },
  {
    id: "clink-claude-code",
    name: "Claude Code (CLI)",
    websiteUrl: "https://claude.com/product/claude-code",
    category: "official",
    icon: "claude",
    settingsConfig: {
      provider: "claude-code",
      model: "",
    },
  },
  {
    id: "clink-chatgpt",
    name: "ChatGPT (Account)",
    websiteUrl: "https://chatgpt.com/",
    category: "official",
    icon: "openai",
    settingsConfig: {
      provider: "chatgpt",
      model: "",
    },
  },
  {
    id: "clink-gemini-cli",
    name: "Gemini CLI",
    websiteUrl: "https://geminicli.com/",
    category: "official",
    icon: "gemini",
    settingsConfig: {
      provider: "gemini-cli",
      model: "",
    },
  },
  {
    id: "clink-antigravity",
    name: "Antigravity (CLI)",
    websiteUrl: "https://antigravity.google/",
    category: "official",
    icon: "antigravity",
    settingsConfig: {
      provider: "antigravity",
      model: "",
    },
  },
  {
    id: "clink-opencode",
    name: "OpenCode (CLI)",
    websiteUrl: "https://opencode.ai/",
    category: "official",
    icon: "opencode",
    settingsConfig: {
      provider: "opencode",
      model: "",
    },
  },
];
