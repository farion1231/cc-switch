import { describe, expect, it } from "vitest";
import en from "@/i18n/locales/en.json";
import {
  VIBE_OFFICIAL_DEFAULT_MODEL,
  VIBE_OFFICIAL_PROVIDER_ID,
  emptyVibeProviderSettings,
  vibeProviderPresets,
} from "@/config/vibeProviderPresets";
import {
  buildVibeSettingsConfig,
  copyVibeSettings,
  isReservedVibeKeyEnvVar,
  isVibeSettingsReady,
  normalizeVibeProviderKey,
  vibeSettingsOf,
} from "@/components/providers/forms/helpers/vibeFormUtils";

const official = vibeProviderPresets.find(
  (preset) => preset.category === "official",
);

describe("Vibe provider presets", () => {
  it("resolves the Vibe app name used in provider section hints", () => {
    expect(en.apps.vibe).toBe("Mistral Vibe");
  });

  it("ships the built-in official card with only a default model alias", () => {
    expect(official).toBeDefined();
    expect(official?.providerKey).toBe(VIBE_OFFICIAL_PROVIDER_ID);
    // 后端 `vibe_config` 的官方卡校验会拒绝 provider / models
    expect(official?.settingsConfig).toEqual({
      defaultModel: VIBE_OFFICIAL_DEFAULT_MODEL,
    });
  });

  it("keeps every custom preset's id equal to provider.name", () => {
    for (const preset of vibeProviderPresets) {
      if (preset.category === "official") continue;
      const config = preset.settingsConfig;
      expect(config.provider?.name).toBe(preset.providerKey);
      expect(config.provider?.api_style).toBe("openai");
      expect(config.provider?.backend).toBe("generic");
      expect(config.provider?.api_base).toMatch(/^https:\/\//);
      const models = config.models ?? [];
      expect(models.length).toBeGreaterThan(0);
      for (const model of models)
        expect(model.provider).toBe(preset.providerKey);
      const aliases = models.map((model) => model.alias);
      expect(aliases).toContain(config.defaultModel);
    }
  });
});

describe("Vibe settings helpers", () => {
  it("gives a new provider an empty but saveable shape", () => {
    const empty = emptyVibeProviderSettings();
    expect(empty.models).toEqual([]);
    expect(empty.defaultModel).toBe("");
    expect(isVibeSettingsReady(empty, { official: false })).toBe(false);
  });

  it("rewrites the provider identity and model ownership on save", () => {
    const settings = vibeSettingsOf({
      provider: {
        name: "relay",
        api_base: "https://relay.example/v1",
        api_style: "openai",
        backend: "generic",
        request_timeout: 30,
      },
      models: [
        { name: "mistral-large", alias: "fast", provider: "relay" },
        { name: "", alias: "" },
      ],
      defaultModel: "fast",
      apiKey: "  ",
      advanced: true,
    });

    const saved = buildVibeSettingsConfig({
      settings,
      providerKey: "relay",
      official: false,
    });

    expect(saved.provider).toMatchObject({
      name: "relay",
      api_base: "https://relay.example/v1",
      request_timeout: 30,
    });
    expect(saved.models).toEqual([
      { name: "mistral-large", alias: "fast", provider: "relay" },
    ]);
    expect(saved.defaultModel).toBe("fast");
    // 空 Key 不落盘，免得盖住环境变量
    expect(saved.apiKey).toBeUndefined();
    expect(saved.advanced).toBe(true);
    // 空模型行保存时被丢掉，但它还在表单里时不许提交（先填完或删掉）
    expect(isVibeSettingsReady(settings, { official: false })).toBe(false);
    expect(
      isVibeSettingsReady(
        { ...settings, models: settings.models.slice(0, 1) },
        { official: false },
      ),
    ).toBe(true);
  });

  it("turns down duplicate aliases, which Vibe requires to be unique", () => {
    const settings = vibeSettingsOf({
      provider: { name: "relay", api_base: "https://relay.example/v1" },
      models: [
        { name: "m1", alias: "same", provider: "relay" },
        { name: "m2", alias: "same", provider: "relay" },
      ],
      defaultModel: "same",
    });

    expect(isVibeSettingsReady(settings, { official: false })).toBe(false);
  });

  it("drops custom fields and the key when the official card is saved", () => {
    const saved = buildVibeSettingsConfig({
      settings: {
        defaultModel: "mistral-large",
        provider: { name: "mistral", api_base: "https://api.mistral.ai" },
        models: [{ name: "m", alias: "mistral-large", provider: "mistral" }],
        apiKey: "sk-leak",
      },
      providerKey: VIBE_OFFICIAL_PROVIDER_ID,
      official: true,
    });

    expect(saved).toEqual({ defaultModel: "mistral-large" });
  });

  it("refuses the env var Vibe's own sign-in owns", () => {
    const settings = vibeSettingsOf({
      provider: {
        name: "relay",
        api_base: "https://relay.example/v1",
        api_key_env_var: "MISTRAL_API_KEY",
      },
      models: [{ name: "m", alias: "a", provider: "relay" }],
      defaultModel: "a",
    });

    expect(isReservedVibeKeyEnvVar("MISTRAL_API_KEY")).toBe(true);
    expect(isVibeSettingsReady(settings, { official: false })).toBe(false);
  });

  it("blocks a default model that is not one of the aliases", () => {
    const settings = vibeSettingsOf({
      provider: { name: "relay", api_base: "https://relay.example/v1" },
      models: [{ name: "m", alias: "a", provider: "relay" }],
      defaultModel: "missing",
    });

    expect(isVibeSettingsReady(settings, { official: false })).toBe(false);
  });

  it("keeps provider keys to letters, digits and separators", () => {
    expect(normalizeVibeProviderKey(" my relay ")).toBe("my-relay");
    expect(normalizeVibeProviderKey("rel/ay!")).toBe("relay");
  });
});

it("copies model aliases and keeps managed keys independent across cards", () => {
  const source = {
    provider: {
      name: "first",
      api_base: "http://localhost",
      api_key_env_var: "FIRST_KEY",
    },
    models: [{ name: "upstream-model", alias: "fast", provider: "first" }],
    defaultModel: "fast",
    apiKey: "test-key",
  };
  const copy = copyVibeSettings(source, "second", (alias) => alias + "-copy");
  expect(copy.models?.[0]).toMatchObject({
    name: "upstream-model",
    provider: "second",
    alias: "fast-copy",
  });
  expect(copy.defaultModel).toBe("fast-copy");
  expect(copy.provider?.api_key_env_var).toBeUndefined();
  expect(source.provider.api_key_env_var).toBe("FIRST_KEY");
});
