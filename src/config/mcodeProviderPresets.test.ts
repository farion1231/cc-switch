import { describe, expect, it } from "vitest";
import {
  mcodeOnlyPiPresets,
  mcodeProviderPresets,
} from "./mcodeProviderPresets";
import { piProviderPresets } from "./piProviderPresets";

const mcodePreset = (name: string) =>
  mcodeProviderPresets.find((preset) => preset.name === name);
const piPreset = (name: string) =>
  [...piProviderPresets, ...mcodeOnlyPiPresets].find(
    (preset) => preset.name === name,
  )!;

describe("mcodeProviderPresets", () => {
  it("prefills unique keys without Pi's cc-switch- prefix", () => {
    const keys = mcodeProviderPresets.map((preset) => preset.providerKey);
    for (const key of keys) {
      expect(key).not.toMatch(/^cc-switch-/);
      expect(key).toMatch(/^[a-z0-9]+(-[a-z0-9]+)*$/);
    }
    expect(new Set(keys).size).toBe(keys.length);
    expect(mcodePreset("Kimi For Coding")?.providerKey).toBe("kimi-for-coding");
  });

  it("passes Pi's model compat through, minus deferredToolsMode, but never its thinkingLevelMap", () => {
    for (const preset of mcodeProviderPresets) {
      const piModels = piPreset(preset.name).settingsConfig.models;
      for (const [id, model] of Object.entries(preset.settingsConfig.models)) {
        const piModel = piModels.find((candidate) => candidate.id === id)!;
        // toEqual 把值为 undefined 的键当作不存在
        expect(model.compat, `${preset.name}/${id}`).toEqual(
          piModel.compat && { ...piModel.compat, deferredToolsMode: undefined },
        );
        expect(model, `${preset.name}/${id}`).not.toHaveProperty(
          "thinkingLevelMap",
        );
      }
    }
  });

  it("gives adaptive-thinking Claude models effort options alongside their compat", () => {
    const pi = piPreset("PackyCode");
    const mcode = mcodePreset("PackyCode");
    expect(mcode).toBeDefined();
    expect(Object.keys(mcode!.settingsConfig.models)).toEqual(
      pi.settingsConfig.models.map((model) => model.id),
    );
    const opus = mcode!.settingsConfig.models["claude-opus-5-5"];
    expect(opus.compat).toEqual({ forceAdaptiveThinking: true });
    expect(opus.thinking).toEqual({
      effortOptions: ["low", "medium", "high", "xhigh", "max"],
    });
  });

  it("keeps dialect presets, relying on compat instead of effort options", () => {
    const deepseek = Object.values(mcodePreset("PPIO")!.settingsConfig.models);
    expect(deepseek[0].compat).toMatchObject({
      thinkingFormat: "deepseek",
      requiresReasoningContentOnAssistantMessages: true,
    });
    expect(deepseek[0]).not.toHaveProperty("thinking");

    const qwen =
      mcodePreset("千问AI平台")!.settingsConfig.models["qwen3.8-max"];
    expect(qwen.compat).toEqual({
      thinkingFormat: "qwen",
      supportsDeveloperRole: false,
    });
  });

  it("keeps Kimi K3 models without the deferred tools key MCode cannot read", () => {
    for (const name of ["Kimi", "Kimi Global"]) {
      const models = mcodePreset(name)!.settingsConfig.models;
      const source = piPreset(name).settingsConfig.models;
      expect(Object.keys(models)).toEqual(source.map((model) => model.id));
      for (const model of source) {
        const { deferredToolsMode, ...compat } = model.compat!;
        expect(deferredToolsMode).toBe("kimi");
        expect(models[model.id].compat).toEqual(compat);
      }
    }
  });

  it("inherits both Volcengine plans with their own endpoints", () => {
    const baseUrl = (name: string) =>
      mcodePreset(name)?.settingsConfig.options.baseURL;
    expect(baseUrl("火山 Agent Plan")).toBe(
      "https://ark.cn-beijing.volces.com/api/plan/v3",
    );
    expect(baseUrl("火山 Coding Plan")).toBe(
      "https://ark.cn-beijing.volces.com/api/coding/v3",
    );
  });

  it("excludes presets on APIs MCode does not support", () => {
    expect(mcodePreset("AWS Bedrock")).toBeUndefined();
  });
});
