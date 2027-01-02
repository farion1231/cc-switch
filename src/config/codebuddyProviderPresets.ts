import type { ProviderCategory } from "@/types";
import type { PresetTheme } from "./claudeProviderPresets";
import type { PresetFamilyFields } from "./presetFamilies";
import {
  chatCompletionsPresets,
  chatCompletionsUrl,
} from "./workbuddyProviderPresets";

/**
 * One entry of CodeBuddy's `~/.codebuddy/models.json` `models` array.
 * See https://www.codebuddy.ai/docs/cli/models — the model `id` is the CC Switch
 * provider key, so it is not stored here.
 */
export interface CodebuddyModelConfig {
  name?: string;
  vendor?: string;
  url?: string;
  apiKey?: string;
  /**
   * Not edited by the form: CC Switch only targets OpenAI Chat Completions (full
   * `/chat/completions` URL). Kept as-is when an existing entry carries it.
   */
  api?: string;
  maxInputTokens?: number;
  maxOutputTokens?: number;
  supportsToolCall?: boolean;
  supportsImages?: boolean;
  supportsReasoning?: boolean;
  [key: string]: unknown;
}

export interface CodebuddyProviderPreset extends PresetFamilyFields {
  name: string;
  nameKey?: string;
  /** Model id written to models.json. */
  providerKey: string;
  websiteUrl: string;
  apiKeyUrl?: string;
  settingsConfig: CodebuddyModelConfig;
  category?: ProviderCategory;
  isPartner?: boolean;
  partnerPromotionKey?: string;
  theme?: PresetTheme;
  icon?: string;
  iconColor?: string;
}

/**
 * "CodeBuddy official sign-in": not a models.json entry. The card binds one CodeBuddy
 * account from the Auth Center (`meta.authBinding`, authProvider `codebuddy_oauth`);
 * Switch on the card replaces CodeBuddy's global sign-in with that account.
 */
export const CODEBUDDY_OFFICIAL_AUTH_PROVIDER = "codebuddy_oauth";
export const CODEBUDDY_OFFICIAL_ID_PREFIX = "codebuddy-official-";

// Vendor values follow each vendor's own CodeBuddy integration guide. Sponsors that serve
// Chat Completions don't need an entry here, see `chatSponsorPresets`.
const handWrittenPresets: CodebuddyProviderPreset[] = [
  {
    name: "WorkBuddy Code Official",
    nameKey: "codebuddy.official.presetName",
    providerKey: "",
    websiteUrl: "https://www.codebuddy.ai",
    category: "official",
    icon: "codebuddy",
    settingsConfig: {},
  },
  {
    // https://api-docs.deepseek.com/quick_start/agent_integrations/workbuddy/
    name: "DeepSeek",
    providerKey: "deepseek-flash",
    websiteUrl: "https://platform.deepseek.com",
    apiKeyUrl: "https://platform.deepseek.com/api_keys",
    category: "cn_official",
    icon: "deepseek",
    settingsConfig: {
      name: "DeepSeek Flash",
      vendor: "DeepSeek",
      url: "https://api.deepseek.com/v1/chat/completions",
      apiKey: "",
      maxInputTokens: 128000,
      maxOutputTokens: 8192,
      supportsToolCall: true,
      supportsImages: true,
    },
  },
  {
    // https://mimo.mi.com/docs/en-US/tokenplan/integration/codebuddy
    name: "Xiaomi MiMo",
    providerKey: "mimo-v2.6-pro",
    websiteUrl: "https://platform.xiaomimimo.com",
    category: "cn_official",
    icon: "xiaomimimo",
    settingsConfig: {
      name: "mimo-v2.6-pro",
      vendor: "MiMo",
      url: "https://api.xiaomimimo.com/v1/chat/completions",
      apiKey: "",
      supportsToolCall: true,
      supportsImages: true,
    },
  },
  {
    // https://longcat.chat/platform/docs/code-buddy
    name: "LongCat",
    providerKey: "LongCat-2.5",
    websiteUrl: "https://longcat.chat/platform",
    category: "cn_official",
    icon: "longcat",
    settingsConfig: {
      name: "LongCat-2.5",
      vendor: "LongCat",
      url: "https://api.longcat.chat/openai/v1/chat/completions",
      apiKey: "",
      supportsToolCall: true,
      supportsImages: true,
      supportsReasoning: true,
    },
  },
  {
    // https://modelgo.ai/docs/agents/codebuddy
    name: "ModelGo",
    providerKey: "gpt-6.2-sol",
    websiteUrl: "https://modelgo.ai",
    apiKeyUrl:
      "https://modelgo.ai/?utm_source=cc-switch&utm_medium=sponsorship&utm_content=app&campaign_id=cc-switch&ad_group_id=app",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "modelgo",
    icon: "modelgo",
    settingsConfig: {
      name: "GPT-6.2 Sol",
      vendor: "ModelGo",
      url: "https://api.modelgo.ai/v1/chat/completions",
      apiKey: "",
      maxInputTokens: 272000,
      maxOutputTokens: 128000,
      supportsToolCall: true,
      supportsImages: true,
      supportsReasoning: true,
    },
  },
  {
    // https://deeprouter.top. gpt-6.3-astra rather than gpt-6.2-sol: the model id
    // is the entry's key and most other sponsors use the latter.
    name: "DeepRouter",
    providerKey: "gpt-6.3-astra",
    websiteUrl: "https://deeprouter.top",
    apiKeyUrl: "https://deeprouter.top/?from=ccswitch",
    category: "aggregator",
    isPartner: true,
    partnerPromotionKey: "deeprouter",
    icon: "deeprouter",
    settingsConfig: {
      name: "GPT-6.3 Astra",
      vendor: "DeepRouter",
      url: "https://deeprouter.top/v1/chat/completions",
      apiKey: "",
      maxInputTokens: 272000,
      maxOutputTokens: 128000,
      supportsToolCall: true,
      supportsImages: true,
      supportsReasoning: true,
    },
  },
  {
    // https://openkodo.ai/docs/api
    name: "OpenKodo",
    providerKey: "deepseek-v4.1-flash-1214",
    websiteUrl: "https://openkodo.ai",
    apiKeyUrl: "https://openkodo.ai/dashboard/keys",
    category: "third_party",
    icon: "openkodo",
    settingsConfig: {
      name: "DeepSeek V4.1 Flash",
      vendor: "OpenKodo",
      url: "https://api.openkodo.ai/v1/chat/completions",
      apiKey: "",
      maxInputTokens: 1000000,
      maxOutputTokens: 65536,
      supportsToolCall: true,
      supportsImages: true,
      supportsReasoning: true,
    },
  },
  {
    // https://router.open-design.ai/models/deepseek-v4-1-flash/
    name: "OpenDesign",
    providerKey: "deepseek-v4.1-flash",
    websiteUrl: "https://open-design.ai",
    apiKeyUrl: "https://open-design.ai/cloud/api-keys",
    category: "third_party",
    icon: "opendesign",
    settingsConfig: {
      name: "DeepSeek V4.1 Flash",
      vendor: "OpenDesign",
      url: "https://amr-link.open-design.ai/v1/chat/completions",
      apiKey: "",
      maxInputTokens: 1000000,
      maxOutputTokens: 65536,
      supportsToolCall: true,
      supportsImages: true,
      supportsReasoning: true,
    },
  },
];

// An entry is one model, so each sponsor offers its default (first) one. Many share an id
// such as `gpt-6.2-sol`: the id is also the model name sent upstream, so it can't be made
// unique. The form reports it when the user already has a model with that id.
const chatSponsorPresets: CodebuddyProviderPreset[] = chatCompletionsPresets
  .filter(
    ({ name, isPartner }) =>
      isPartner && !handWrittenPresets.some((preset) => preset.name === name),
  )
  .map(({ settingsConfig: source, ...identity }) => {
    const model = source.models[0];
    return {
      ...identity,
      providerKey: model.id,
      settingsConfig: {
        name: model.name,
        vendor: identity.name,
        url: chatCompletionsUrl(source.baseUrl),
        apiKey: "",
        maxInputTokens: model.contextWindow,
        maxOutputTokens: model.maxTokens,
        supportsToolCall: true,
        supportsImages: model.input.includes("image"),
        supportsReasoning: Boolean(model.reasoning),
      },
    };
  });

export const codebuddyProviderPresets: CodebuddyProviderPreset[] = [
  ...handWrittenPresets,
  ...chatSponsorPresets,
];
