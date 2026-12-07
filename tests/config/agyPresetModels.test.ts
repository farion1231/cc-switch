import { describe, expect, it } from "vitest";
import {
  agyGatewayFromSettings,
  agyGatewayIssue,
  agyGatewayToSettings,
} from "@/components/providers/forms/AgyGatewayFields";
import { agyPresetSettings } from "@/config/agyPresetModels";
import { geminiProviderPresets } from "@/config/geminiProviderPresets";

const withModels = geminiProviderPresets.filter((preset) => preset.agyModels);

describe("Antigravity preset models", () => {
  it("adds a gateway model table with thinking levels, default model first", () => {
    const packy = geminiProviderPresets.find(
      (preset) => preset.name === "PackyCode",
    )!;
    expect(agyPresetSettings(packy)).toMatchObject({
      env: { GOOGLE_GEMINI_BASE_URL: "https://www.packyapi.ai" },
      gateway: {
        models: ["gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon"],
        defaultModel: "gemini-4-hydrogen",
        modelOptions: {
          "gemini-4-hydrogen": {
            effortVariants: ["low", "medium", "high", "xhigh"],
          },
          "gemini-4-carbon": { effortVariants: ["low", "medium", "high"] },
        },
      },
    });
    // Gemini CLI 用的设置里不能混进网关
    expect(packy.settingsConfig).not.toHaveProperty("gateway");
  });

  it("leaves presets without a verified list to agy's own discovery", () => {
    const preset = geminiProviderPresets.find((item) => !item.agyModels)!;
    expect(agyPresetSettings(preset)).toBe(preset.settingsConfig);
  });

  it.each(withModels.map((preset) => [preset.name, preset] as const))(
    "%s survives the form round trip",
    (_name, preset) => {
      // 写了模型表 agy 就不再向上游取列表：只有一个型号的不写
      expect(preset.agyModels!.length).toBeGreaterThan(1);
      expect(new Set(preset.agyModels).size).toBe(preset.agyModels!.length);
      const settings = agyPresetSettings(preset) as { gateway: unknown };
      const draft = agyGatewayFromSettings(settings);
      expect(agyGatewayIssue(draft)).toBeNull();
      expect(agyGatewayToSettings(draft)).toEqual(settings.gateway);
    },
  );
});
