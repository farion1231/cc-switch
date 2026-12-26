import { describe, expect, it } from "vitest";
import { opencodeProviderPresets } from "@/config/opencodeProviderPresets";
import { openclawProviderPresets } from "@/config/openclawProviderPresets";

describe("Jarbird OpenCode and OpenClaw presets", () => {
  it("uses OpenAI-compatible config for OpenCode", () => {
    const preset = opencodeProviderPresets.find(
      (item) => item.name === "Jarbird",
    );
    const models = preset?.settingsConfig.models ?? {};

    expect(preset).toBeDefined();
    expect(preset?.websiteUrl).toBe("https://jarbird.com");
    expect(preset?.apiKeyUrl).toBe("https://jarbird.com/app/signup");
    expect(preset?.category).toBe("aggregator");
    expect(preset?.settingsConfig.npm).toBe("@ai-sdk/openai-compatible");
    expect(preset?.settingsConfig.options?.baseURL).toBe(
      "https://jarbird.com/api/v1",
    );
    expect(preset?.settingsConfig.options?.setCacheKey).toBe(true);
    expect(models).toHaveProperty("anthropic/claude-sonnet-5.6");
    expect(models).toHaveProperty("anthropic/claude-opus-5.6");
    expect(models).toHaveProperty("openai/gpt-6.1-sol");
    expect(models).toHaveProperty("openai/gpt-6.3-astra");
  });

  it("uses OpenAI completions config for OpenClaw", () => {
    const preset = openclawProviderPresets.find(
      (item) => item.name === "Jarbird",
    );
    const openClawModels = preset?.settingsConfig.models ?? [];
    const modelIds = openClawModels.map((model) => model.id);

    expect(preset).toBeDefined();
    expect(preset?.websiteUrl).toBe("https://jarbird.com");
    expect(preset?.apiKeyUrl).toBe("https://jarbird.com/app/signup");
    expect(preset?.category).toBe("aggregator");
    expect(preset?.settingsConfig.baseUrl).toBe("https://jarbird.com/api/v1");
    expect(preset?.settingsConfig.api).toBe("openai-completions");
    expect(modelIds).toEqual(
      expect.arrayContaining([
        "anthropic/claude-sonnet-5.6",
        "anthropic/claude-opus-5.6",
        "openai/gpt-6.1-sol",
        "openai/gpt-6.3-astra",
      ]),
    );
    expect(preset?.suggestedDefaults?.model).toEqual({
      primary: "jarbird/anthropic/claude-sonnet-5.6",
      fallbacks: [
        "jarbird/anthropic/claude-opus-5.6",
        "jarbird/openai/gpt-6.1-sol",
      ],
    });
  });
});
