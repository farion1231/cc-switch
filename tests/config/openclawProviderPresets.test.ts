import { describe, expect, it } from "vitest";
import {
  openclawProviderPresets,
  rebaseOpenClawSuggestedDefaults,
  savedOpenClawModelIds,
} from "@/config/openclawProviderPresets";

describe("rebaseOpenClawSuggestedDefaults", () => {
  it("registers the models saved in the form, keeping preset aliases", () => {
    const preset = openclawProviderPresets.find(
      (item) => item.name === "OpenRouter",
    );

    const defaults = rebaseOpenClawSuggestedDefaults(
      preset!.suggestedDefaults!,
      "my-or",
      ["anthropic/claude-sonnet-5.5", "stealth/ox-alpha"],
    );

    expect(defaults.modelCatalog).toEqual({
      "my-or/anthropic/claude-sonnet-5.5": { alias: "Sonnet" },
      "my-or/stealth/ox-alpha": {},
    });
    expect(defaults.model).toEqual({
      primary: "my-or/anthropic/claude-sonnet-5.5",
      fallbacks: [],
    });

    const kept = rebaseOpenClawSuggestedDefaults(
      preset!.suggestedDefaults!,
      "my-or",
      [
        "stealth/ox-alpha",
        "anthropic/claude-sonnet-5.5",
        "anthropic/claude-opus-5.5",
      ],
    );
    expect(kept.model).toEqual({
      primary: "my-or/anthropic/claude-opus-5.5",
      fallbacks: ["my-or/anthropic/claude-sonnet-5.5"],
    });
  });
});

describe("savedOpenClawModelIds", () => {
  it("keeps only the non-empty model ids that were saved", () => {
    expect(
      savedOpenClawModelIds(
        JSON.stringify({ models: [{ id: "a" }, { id: " " }, { name: "b" }] }),
      ),
    ).toEqual(["a"]);
    expect(savedOpenClawModelIds("{}")).toEqual([]);
    expect(savedOpenClawModelIds("null")).toEqual([]);
  });
});

describe("千问AI平台 Token Plan preset", () => {
  // #10542：/apps/anthropic 在 OpenClaw 里 404，改走 OpenAI 兼容层
  it("uses the OpenAI-compatible endpoint with chat completions", () => {
    const preset = openclawProviderPresets.find(
      (p) => p.name === "千问AI平台 Token Plan",
    );
    expect(preset).toBeDefined();
    const url = "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1";
    expect(preset!.settingsConfig.baseUrl).toBe(url);
    expect(preset!.settingsConfig.api).toBe("openai-completions");
    expect(preset!.templateValues?.baseUrl?.defaultValue).toBe(url);
    expect(preset!.templateValues?.baseUrl?.placeholder).toBe(url);
    for (const model of preset!.settingsConfig.models ?? []) {
      // qwen4-max 的中间档是 high，qwen3.8 系是 medium
      expect(model.compat?.supportedReasoningEfforts).toEqual(
        model.id === "qwen4-max"
          ? ["low", "high", "xhigh"]
          : ["low", "medium", "xhigh"],
      );
    }
  });
});

describe("Kimi For Coding presets", () => {
  it.each(["Kimi For Coding", "Kimi For Coding Global"])(
    "declares the 1M window on %s",
    (name) => {
      const preset = openclawProviderPresets.find((item) => item.name === name);
      expect(preset?.settingsConfig.models).toEqual([
        expect.objectContaining({
          id: "k3.2-flash",
          contextWindow: 1048576,
        }),
        expect.objectContaining({
          id: "kimi-for-coding",
          contextWindow: 1048576,
        }),
      ]);
    },
  );
});
