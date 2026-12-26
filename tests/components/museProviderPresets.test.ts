import { describe, expect, it } from "vitest";
import { museProviderPresets } from "@/config/museProviderPresets";
import {
  parseMuseFields,
  syncMuseCatalog,
} from "@/components/providers/forms/helpers/museFormUtils";

describe("Muse Code presets", () => {
  it("offers Meta's own sign-in without an endpoint", () => {
    const [official] = museProviderPresets;
    expect(official.category).toBe("official");
    expect(official.settingsConfig).toEqual({ provider: "meta" });
  });

  it("builds every other preset as a direct Responses endpoint", () => {
    const presets = museProviderPresets.slice(1);
    expect(presets.length).toBeGreaterThan(20);
    for (const preset of presets) {
      const fields = parseMuseFields(preset.settingsConfig);
      expect(fields.baseUrl, preset.name).toMatch(/^https?:\/\//);
      expect(fields.baseUrl, preset.name).not.toContain("YOUR_");
      expect(preset.settingsConfig.endpoint_transport?.auth, preset.name).toBe(
        "command",
      );
      expect(fields.model, preset.name).not.toBe("");
    }
    const names = presets.map((preset) => preset.name);
    expect(names).toContain("Meta Model API");
    // Chat Completions only: Muse cannot call it without a converter.
    expect(names).not.toContain("SiliconFlow");
  });

  it("keeps the model catalog in step with the default model", () => {
    const catalog = [{ model_id: "a", is_default: true }, { model_id: "b" }];
    expect(syncMuseCatalog(catalog, "b")).toEqual([
      { model_id: "a", is_default: false },
      { model_id: "b", is_default: true },
    ]);
    expect(syncMuseCatalog(catalog, "c")).toHaveLength(3);
    expect(syncMuseCatalog(undefined, "c")).toBeUndefined();
  });
});
