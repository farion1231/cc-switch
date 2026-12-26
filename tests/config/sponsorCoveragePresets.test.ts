import { describe, expect, it } from "vitest";
import { codebuddyProviderPresets } from "@/config/codebuddyProviderPresets";
import { codexProviderPresets } from "@/config/codexProviderPresets";
import { providerPresets } from "@/config/claudeProviderPresets";
import { workbuddyProviderPresets } from "@/config/workbuddyProviderPresets";
import { zcodeProviderPresets } from "@/config/zcodeProviderPresets";

const sponsorKeys = (
  presets: { isPartner?: boolean; partnerPromotionKey?: string }[],
) =>
  new Set(
    presets.flatMap((preset) =>
      preset.isPartner && preset.partnerPromotionKey
        ? [preset.partnerPromotionKey]
        : [],
    ),
  );
const everySponsor = sponsorKeys([...providerPresets, ...codexProviderPresets]);

describe("sponsor presets in ZCode and CodeBuddy", () => {
  it("covers every sponsor that has an interface the app can use", () => {
    const missing = (presets: Parameters<typeof sponsorKeys>[0]) =>
      [...everySponsor].filter((key) => !sponsorKeys(presets).has(key));
    expect(missing(zcodeProviderPresets)).toEqual([]);
    // CodeBuddy 只支持 Chat Completions，OpenModel 没有这个接口
    expect(missing(codebuddyProviderPresets)).toEqual(["openmodel"]);
  });

  it.each([
    ["ZCode", zcodeProviderPresets],
    ["CodeBuddy", codebuddyProviderPresets],
  ])("lists each %s preset once", (_app, presets) => {
    const names = presets.map((preset) => preset.name);
    expect(names.filter((name, i) => names.indexOf(name) !== i)).toEqual([]);
  });

  it("uses the same Chat Completions endpoint and models as WorkBuddy", () => {
    // 手写的可以换型号，只比派生的
    const own = new Set(["ModelGo", "DeepRouter"]);
    const sponsors = workbuddyProviderPresets.filter(
      (preset) => preset.isPartner && !own.has(preset.name),
    );
    expect(sponsors.length).toBeGreaterThan(40);
    for (const { name, apiKeyUrl, settingsConfig } of sponsors) {
      const zcode = zcodeProviderPresets.find((p) => p.name === name)!;
      expect(zcode.apiKeyUrl).toBe(apiKeyUrl);
      expect(zcode.settingsConfig.kind).toBe("openai-compatible");
      expect(
        `${zcode.settingsConfig.options?.baseURL}/chat/completions`,
        name,
      ).toBe(settingsConfig.url);
      expect(Object.keys(zcode.settingsConfig.models ?? {})).toEqual(
        settingsConfig.models.map((model) => model.id),
      );
      for (const model of Object.values(zcode.settingsConfig.models ?? {})) {
        expect(model.name).toBeTruthy();
        // 不写上限 ZCode 会按 128000 输出去要
        expect(model.limit?.context).toBeGreaterThan(0);
        expect(model.limit?.output).toBeGreaterThan(0);
      }

      const codebuddy = codebuddyProviderPresets.find((p) => p.name === name)!;
      expect(codebuddy.apiKeyUrl).toBe(apiKeyUrl);
      expect(codebuddy.providerKey).toBe(settingsConfig.models[0].id);
      expect(codebuddy.settingsConfig).toMatchObject({
        vendor: name,
        url: settingsConfig.url,
        apiKey: "",
        maxInputTokens: settingsConfig.models[0].maxInputTokens,
        maxOutputTokens: settingsConfig.models[0].maxOutputTokens,
      });
    }
  });

  it("offers OpenModel to ZCode over Responses", () => {
    const preset = zcodeProviderPresets.find((p) => p.name === "OpenModel");
    expect(preset?.settingsConfig.kind).toBe("openai");
  });

  it("keeps the ZCode custom template last", () => {
    expect(zcodeProviderPresets.at(-1)?.isCustomTemplate).toBe(true);
  });
});
