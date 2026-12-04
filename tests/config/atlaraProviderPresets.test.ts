import { describe, expect, it } from "vitest";
import { claudeDesktopProviderPresets } from "@/config/claudeDesktopProviderPresets";
import { providerPresets } from "@/config/claudeProviderPresets";
import { codexProviderPresets } from "@/config/codexProviderPresets";
import { hermesProviderPresets } from "@/config/hermesProviderPresets";
import { openclawProviderPresets } from "@/config/openclawProviderPresets";
import { opencodeProviderPresets } from "@/config/opencodeProviderPresets";
import { piProviderPresets } from "@/config/piProviderPresets";
import { iconList } from "@/icons/extracted";

const find = <T extends { name: string }>(items: T[]) =>
  items.find((item) => item.name === "Atlara");

describe("Atlara presets", () => {
  it("uses the native Anthropic Messages API for Claude Code", () => {
    const preset = find(providerPresets);
    expect(preset?.apiFormat).toBe("anthropic");
    expect(preset?.apiKeyUrl).toBe("https://cloud.atlara.ai");
    expect((preset!.settingsConfig as any).env).toMatchObject({
      ANTHROPIC_BASE_URL: "https://api.atlara.ai",
      ANTHROPIC_AUTH_TOKEN: "",
      ANTHROPIC_MODEL: "DeepSeek-V4.1-Flash",
    });
  });

  it("uses native Responses for Codex", () => {
    const preset = find(codexProviderPresets);
    expect(preset?.apiFormat).toBe("openai_responses");
    expect(preset?.config).toContain('base_url = "https://api.atlara.ai/v1"');
    expect(preset?.config).toContain('wire_api = "responses"');
    expect(preset?.config).toMatch(/^model\s*=\s*"DeepSeek-V4.1-Flash"$/m);
    expect(preset?.modelCatalog?.map((model) => model.model)).toEqual([
      "DeepSeek-V4.1-Flash",
    ]);
  });

  it("does not advertise unverified client presets", () => {
    for (const catalog of [
      claudeDesktopProviderPresets,
      opencodeProviderPresets,
      openclawProviderPresets,
      hermesProviderPresets,
      piProviderPresets,
    ]) {
      expect(catalog.some((preset) => preset.name === "Atlara")).toBe(false);
    }
  });

  it("ships its icon", () => {
    expect(iconList).toContain("atlara");
  });
});
