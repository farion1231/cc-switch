import { describe, expect, it } from "vitest";
import {
  STEPCODE_API_FORMATS,
  stepcodeProviderPresets,
} from "./stepcodeProviderPresets";

describe("stepcodeProviderPresets", () => {
  it("only offers Step Code's 3 supported wire APIs", () => {
    expect(STEPCODE_API_FORMATS).toEqual([
      "openai-completions",
      "openai-responses",
      "anthropic-messages",
    ]);
    expect(stepcodeProviderPresets.length).toBeGreaterThanOrEqual(50);

    for (const preset of stepcodeProviderPresets) {
      expect(STEPCODE_API_FORMATS).toContain(preset.settingsConfig.api);
    }

    for (const format of STEPCODE_API_FORMATS) {
      expect(
        stepcodeProviderPresets.some(
          (preset) => preset.settingsConfig.api === format,
        ),
      ).toBe(true);
    }

    expect(
      stepcodeProviderPresets.some(
        (preset) => preset.settingsConfig.api === "google-generative-ai",
      ),
    ).toBe(false);
    expect(
      stepcodeProviderPresets.some(
        (preset) => preset.settingsConfig.api === "bedrock-converse-stream",
      ),
    ).toBe(false);
    expect(
      stepcodeProviderPresets.some(
        (preset) => preset.settingsConfig.api === "mistral-conversations",
      ),
    ).toBe(false);
  });

  it("includes OpenAI API (openai-responses)", () => {
    const openai = stepcodeProviderPresets.find(
      (preset) => preset.name === "OpenAI API",
    );
    expect(openai).toBeDefined();
    expect(openai?.settingsConfig.api).toBe("openai-responses");
    expect(openai?.settingsConfig.baseUrl).toBe("https://api.openai.com/v1");
  });

  it("never uses the reserved 'step' provider key and keeps StepFun presets distinct", () => {
    const keys = new Set<string>();
    for (const preset of stepcodeProviderPresets) {
      const normalized = preset.providerKey.trim().toLowerCase();
      expect(normalized).not.toBe("step");
      expect(keys.has(normalized)).toBe(false);
      keys.add(normalized);
    }

    const stepfunPresets = stepcodeProviderPresets.filter(
      (preset) => preset.icon === "stepfun",
    );
    expect(stepfunPresets.length).toBeGreaterThanOrEqual(2);
    for (const preset of stepfunPresets) {
      expect(preset.providerKey.toLowerCase()).not.toBe("step");
    }

    for (const [name, providerKey] of [
      ["StepFun", "cc-switch-step-fun"],
      ["StepFun en", "cc-switch-step-fun-en"],
      ["StepFun Step Plan", "cc-switch-step-fun-step-plan"],
      ["OpenAI API", "cc-switch-openai-api"],
      ["Kimi", "cc-switch-kimi"],
      ["Kimi For Coding", "cc-switch-kimi-for-coding"],
    ] as const) {
      expect(
        stepcodeProviderPresets.some(
          (preset) =>
            preset.name === name && preset.providerKey === providerKey,
        ),
      ).toBe(true);
    }
  });
});
