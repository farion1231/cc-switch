import {
  codexProviderPresets,
  type CodexProviderPreset,
} from "./codexProviderPresets";
import type { MuseSettingsConfig } from "@/components/providers/forms/helpers/museFormUtils";
import {
  extractCodexBaseUrl,
  extractCodexModelName,
} from "@/utils/codexConfigUtils";

export interface MuseProviderPreset
  extends Omit<
    CodexProviderPreset,
    "auth" | "config" | "modelCatalog" | "apiFormat"
  > {
  settingsConfig: MuseSettingsConfig;
}

/** 不写端点，用 `muse login` / `muse auth` 存的凭据 */
const officialPreset: MuseProviderPreset = {
  name: "Meta Official",
  websiteUrl: "https://dev.meta.ai",
  category: "official",
  icon: "meta",
  settingsConfig: { provider: "meta" },
};

/**
 * Muse Code 只会说 Responses API，又没有本地路由可以转格式，所以复用 Codex 里原生
 * Responses 直连的预设。托管账号、地址要手填占位符、要带 query 参数的不收。
 */
const isDirectResponses = (preset: CodexProviderPreset) =>
  !preset.hidden &&
  !preset.requiresOAuth &&
  !preset.providerType &&
  !preset.isCustomTemplate &&
  (!preset.apiFormat || preset.apiFormat === "openai_responses") &&
  !preset.config.includes("query_params") &&
  !preset.config.includes("YOUR_");

export const museProviderPresets: MuseProviderPreset[] = [
  officialPreset,
  ...codexProviderPresets.filter(isDirectResponses).flatMap((source) => {
    const {
      auth,
      config,
      modelCatalog,
      apiFormat: _apiFormat,
      ...preset
    } = source;
    const baseUrl = extractCodexBaseUrl(config);
    const model = extractCodexModelName(config);
    if (!baseUrl || !model) return [];
    const models = modelCatalog?.length ? modelCatalog : [{ model }];
    const settingsConfig: MuseSettingsConfig = {
      provider: "meta",
      model,
      model_catalog: models.map((entry) => ({
        provider_id: "meta",
        profile_id: "muse",
        model_id: entry.model,
        display_label: entry.displayName ?? entry.model,
        ...(entry.contextWindow
          ? { context_limit: Number(entry.contextWindow) }
          : {}),
        is_default: entry.model === model,
        ...(entry.reasoningLevels?.length
          ? {
              reasoning_effort_variants: entry.reasoningLevels.map((tier) => ({
                tier,
              })),
            }
          : {}),
      })),
      endpoint_transport: {
        base_url: baseUrl,
        auth: "command",
        bearer_command: ["printf", "%s", String(auth.OPENAI_API_KEY ?? "")],
      },
    };
    return [{ ...preset, settingsConfig }];
  }),
];
