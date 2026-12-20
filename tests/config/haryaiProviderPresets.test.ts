import { describe, expect, it } from "vitest";
import { providerPresets } from "@/config/claudeProviderPresets";
import { claudeDesktopProviderPresets } from "@/config/claudeDesktopProviderPresets";
import { codexProviderPresets } from "@/config/codexProviderPresets";
import { hermesProviderPresets } from "@/config/hermesProviderPresets";
import { openclawProviderPresets } from "@/config/openclawProviderPresets";
import { opencodeProviderPresets } from "@/config/opencodeProviderPresets";
import { piProviderPresets } from "@/config/piProviderPresets";
import { zcodeProviderPresets } from "@/config/zcodeProviderPresets";
import { codebuddyProviderPresets } from "@/config/codebuddyProviderPresets";
import zh from "@/i18n/locales/zh.json";

// HaryAI 在各应用里卖的是同一组对话模型，各应用的型号清单必须一致
const MODELS = [
  "deepseek-flash",
  "deepseek-v4-pro",
  "deepseek-v4.1-flash-1214",
  "MiniMax-M4",
  "claude-opus-5-5",
  "claude-fable-5-2",
  "claude-sonnet-5-5",
  "claude-haiku-5-5",
  "gpt-6.2-sol",
  "gpt-6.2-astra",
  "gpt-6.1-terra",
  "gpt-6-luna",
];

const find = <T extends { name: string }>(presets: T[]) =>
  presets.find((p) => p.name === "HaryAI")!;

describe("HaryAI presets", () => {
  it.each(
    Object.entries({
      claude: providerPresets,
      desktop: claudeDesktopProviderPresets,
      codex: codexProviderPresets,
      hermes: hermesProviderPresets,
      openclaw: openclawProviderPresets,
      opencode: opencodeProviderPresets,
      pi: piProviderPresets,
      zcode: zcodeProviderPresets,
      codebuddy: codebuddyProviderPresets,
    }) as [string, { name: string }[]][],
  )("%s has a branded third-party preset", (_app, presets) => {
    const preset = find(presets) as {
      icon?: string;
      category?: string;
      partnerPromotionKey?: string;
      isPartner?: boolean;
    };
    expect(preset.icon).toBe("haryai");
    expect(preset.category).toBe("aggregator");
    expect(preset.partnerPromotionKey).toBe("haryai");
    expect(preset.isPartner).toBeUndefined();
  });

  it("points Claude Code at the bare host with the tested slots", () => {
    const env = (
      find(providerPresets).settingsConfig as { env: Record<string, string> }
    ).env;
    expect(env.ANTHROPIC_BASE_URL).toBe("https://api.haryai.com");
    expect(env.ANTHROPIC_MODEL).toBe("deepseek-v4.1-flash-1214[1m]");
    expect(env.ANTHROPIC_DEFAULT_OPUS_MODEL).toBe("MiniMax-M4[1m]");
    expect(env.ANTHROPIC_DEFAULT_HAIKU_MODEL).toBe("deepseek-flash");
  });

  it("lists the same models in every multi-model app", () => {
    const codex = find(codexProviderPresets);
    expect(codex.apiFormat).toBe("openai_responses");
    expect(codex.modelCatalog?.map((m) => m.model)).toEqual(MODELS);
    expect(
      find(hermesProviderPresets).settingsConfig.models?.map((m) => m.id),
    ).toEqual(MODELS);
    expect(
      find(openclawProviderPresets).settingsConfig.models?.map((m) => m.id),
    ).toEqual(MODELS);
    expect(
      Object.keys(find(opencodeProviderPresets).settingsConfig.models),
    ).toEqual(MODELS);
    expect(
      Object.keys(
        (find(zcodeProviderPresets).settingsConfig as { models: object })
          .models,
      ),
    ).toEqual(MODELS);
    expect(
      find(piProviderPresets).settingsConfig.models.map((m) => m.id),
    ).toEqual(MODELS);
  });

  it("has an introduction", () => {
    expect(zh.providerForm.partnerPromotion.haryai).toContain("HaryAI");
  });
});
