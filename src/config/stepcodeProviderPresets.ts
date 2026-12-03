import { mcodeOnlyPiPresets } from "./mcodeProviderPresets";
import {
  piProviderPresets,
  type PiApiFormat,
  type PiProviderPreset,
} from "./piProviderPresets";

/** Wire APIs accepted by Step Code's `~/.stepcode/models.json`. */
export const STEPCODE_API_FORMATS: readonly PiApiFormat[] = [
  "openai-completions",
  "openai-responses",
  "anthropic-messages",
];

/**
 * "Step Plan (Official Account)": not a models.json entry. The card binds one
 * Step Code account from the Auth Center (`meta.authBinding`, authProvider
 * `stepcode_oauth`); activating it switches Step Code's active login and sets
 * the built-in `step` provider as default.
 */
export const STEPCODE_OFFICIAL_AUTH_PROVIDER = "stepcode_oauth";
export const STEPCODE_OFFICIAL_ID_PREFIX = "stepcode-official-";

const STEPCODE_OFFICIAL_PRESET: PiProviderPreset = {
  name: "Step Plan Official",
  nameKey: "stepcode.official.presetName",
  providerKey: "",
  websiteUrl: "https://platform.stepfun.com",
  category: "official",
  icon: "stepfun",
  settingsConfig: {
    name: "",
    baseUrl: "",
    api: "openai-completions",
    apiKey: "",
    models: [],
  },
};

/**
 * Step Code provider catalog, derived from the Pi catalog plus the shared
 * OpenAI API (`openai-responses`) preset.
 *
 * Step Code reserves the `"step"` provider key for its built-in Step provider,
 * so presets must never use `"step"` (case-insensitive) and are filtered to
 * Step Code's 3 supported wire APIs.
 */
export const stepcodeProviderPresets: PiProviderPreset[] = [
  STEPCODE_OFFICIAL_PRESET,
  ...[...piProviderPresets, ...mcodeOnlyPiPresets].filter(
    (preset) =>
      STEPCODE_API_FORMATS.includes(preset.settingsConfig.api) &&
      preset.providerKey.trim().toLowerCase() !== "step",
  ),
];
