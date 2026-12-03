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
 * Step Code provider catalog, derived from the Pi catalog plus the shared
 * OpenAI API (`openai-responses`) preset.
 *
 * Step Code reserves the `"step"` provider key for its built-in Step provider,
 * so presets must never use `"step"` (case-insensitive) and are filtered to
 * Step Code's 3 supported wire APIs.
 */
export const stepcodeProviderPresets: PiProviderPreset[] = [
  ...piProviderPresets,
  ...mcodeOnlyPiPresets,
].filter(
  (preset) =>
    STEPCODE_API_FORMATS.includes(preset.settingsConfig.api) &&
    preset.providerKey.trim().toLowerCase() !== "step",
);
