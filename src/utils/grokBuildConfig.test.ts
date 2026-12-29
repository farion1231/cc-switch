import { describe, expect, it } from "vitest";
import { parse as parseToml } from "smol-toml";
import {
  buildGrokBuildConfig,
  extractGrokBuildBaseUrl,
  hasDefaultGrokModelTable,
  parseGrokBuildConfig,
  supportsGrokDesktopSync,
  updateGrokBuildConfig,
  validateGrokBuildConfigSyntax,
} from "./grokBuildConfig";

describe("Grok Build config", () => {
  it("builds the expected provider TOML", () => {
    const config = buildGrokBuildConfig({
      model: "grok-4.5",
      baseUrl: "https://relay.example.com/v1",
      name: 'Relay "A"',
      apiKey: "secret",
      apiBackend: "responses",
      contextWindow: 500000,
    });
    const parsed = parseToml(config) as any;

    expect(parsed.models.default).toBe("grok-4.5");
    expect(parsed.model["grok-4.5"]).toEqual({
      model: "grok-4.5",
      base_url: "https://relay.example.com/v1",
      name: 'Relay "A"',
      api_key: "secret",
      api_backend: "responses",
      context_window: 500000,
    });
    expect(config).toContain('[model."grok-4.5"]');
  });

  it("reads values back from a generated config", () => {
    const config = buildGrokBuildConfig({
      model: "custom-model",
      upstreamModel: "upstream-model",
      baseUrl: "https://api.example.com",
      name: "Custom",
      apiKey: "key",
      envKey: "",
      apiBackend: "responses",
      contextWindow: 320000,
    });

    expect(parseGrokBuildConfig(config)).toEqual({
      model: "custom-model",
      upstreamModel: "upstream-model",
      baseUrl: "https://api.example.com",
      name: "Custom",
      apiKey: "key",
      envKey: "",
      apiBackend: "responses",
      contextWindow: 320000,
    });
    expect(extractGrokBuildBaseUrl(config)).toBe("https://api.example.com");
  });

  it("accepts env_key credentials without adding an empty api_key", () => {
    const config = `[models]
default = "env-profile"

[model."env-profile"]
model = "grok-4.5"
base_url = "https://api.example.com/v1"
name = "Env Relay"
env_key = "XAI_API_KEY"
api_backend = "responses"
context_window = 500000
`;

    expect(parseGrokBuildConfig(config).envKey).toBe("XAI_API_KEY");

    const updated = updateGrokBuildConfig(config, {
      ...parseGrokBuildConfig(config),
      baseUrl: "https://updated.example.com/v1",
    });
    const parsed = parseToml(updated) as any;
    expect(parsed.model["env-profile"].env_key).toBe("XAI_API_KEY");
    expect(parsed.model["env-profile"]).not.toHaveProperty("api_key");
  });

  it("finds the default model table only when it is really there", () => {
    expect(hasDefaultGrokModelTable("")).toBe(false);
    expect(hasDefaultGrokModelTable("[models")).toBe(false);
    expect(hasDefaultGrokModelTable('[models]\ndefault = "missing"\n')).toBe(
      false,
    );
    expect(
      hasDefaultGrokModelTable('[models]\ndefault = "a"\n\n[model.a]\n'),
    ).toBe(true);
  });

  it("leaves a config it cannot parse untouched", () => {
    const broken = '[ui]\ntheme = "dark"\n[models';
    expect(
      updateGrokBuildConfig(broken, {
        ...parseGrokBuildConfig(undefined),
        baseUrl: "https://api.example.com/v1",
      }),
    ).toBe(broken);
  });

  it("renames the selected profile without leaving the old table behind", () => {
    const original = buildGrokBuildConfig({
      model: "old-profile",
      upstreamModel: "grok-upstream",
      baseUrl: "https://api.example.com/v1",
      name: "Relay",
      apiKey: "secret",
      apiBackend: "responses",
      contextWindow: 500000,
    });

    const renamed = updateGrokBuildConfig(original, {
      ...parseGrokBuildConfig(original),
      model: "new-profile",
    });
    const parsed = parseToml(renamed) as any;

    expect(parsed.models.default).toBe("new-profile");
    expect(parsed.model["new-profile"].model).toBe("grok-upstream");
    expect(parsed.model).not.toHaveProperty("old-profile");
  });

  // #7724：官方条目的 config 走 Grok 自带 OAuth，没有自定义模型表也合法，
  // 只做语法校验（与后端 validate_config_toml_syntax 同语义）。
  it("validates official configs by syntax only", () => {
    expect(validateGrokBuildConfigSyntax("")).toBeNull();
    expect(validateGrokBuildConfigSyntax('[ui]\ntheme = "dark"\n')).toBeNull();
    expect(validateGrokBuildConfigSyntax("[models")).not.toBeNull();
    expect(validateGrokBuildConfigSyntax("not = [valid")).not.toBeNull();
  });

  it("knows which cards Grok Build Desktop can use", () => {
    const card = {
      baseUrl: "https://relay.example.com/v1",
      model: "grok-4.7",
      apiFormat: "openai_responses" as const,
      isFullUrl: false,
    };
    const can = (
      overrides: Partial<Parameters<typeof supportsGrokDesktopSync>[0]>,
    ) => supportsGrokDesktopSync({ ...card, ...overrides });
    expect(can({})).toBe(true);
    expect(can({ apiFormat: "openai_chat" })).toBe(true);
    // 还没填地址时不提前报
    expect(can({ baseUrl: "" })).toBe(true);
    expect(can({ apiFormat: "anthropic" })).toBe(false);
    expect(can({ apiFormat: "gemini_native" })).toBe(false);
    expect(can({ isFullUrl: true })).toBe(false);
    expect(can({ model: "claude-opus-5-6" })).toBe(false);
    expect(can({ model: "gemini-helium" })).toBe(false);
    for (const host of [
      "localhost:8080",
      "127.0.0.1",
      "[::1]:3000",
      "api.localhost",
    ]) {
      expect(can({ baseUrl: `http://${host}/v1` }), host).toBe(false);
    }
  });
});
