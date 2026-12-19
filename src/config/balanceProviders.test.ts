import { describe, it, expect } from "vitest";
import {
  detectBalanceProvider,
  injectBalanceUsageScript,
  injectLinkEasyUsageScript,
} from "./balanceProviders";
import { providerPresets } from "./claudeProviderPresets";
import { codexProviderPresets } from "./codexProviderPresets";
import { claudeDesktopProviderPresets } from "./claudeDesktopProviderPresets";

type TestProvider = {
  settingsConfig?: Record<string, any>;
  meta?: Record<string, any>;
};

function expectBalanceEnabled(provider: TestProvider) {
  expect(provider.meta?.usage_script).toMatchObject({
    enabled: true,
    templateType: "balance",
    code: "",
  });
}

describe("detectBalanceProvider (88API)", () => {
  it("matches 88api.ai and 88api.net hosts with or without /v1", () => {
    for (const url of [
      "https://api.88api.ai",
      "https://api.88api.ai/v1",
      "https://88api.ai/v1/",
      "https://api.88api.net",
      "https://api.88api.net/v1",
      "https://88api.net/v1/",
      "HTTPS://API.88API.NET:443/v1",
    ]) {
      expect(detectBalanceProvider(url)?.id).toBe("88api");
    }
  });

  it("ignores lookalike hosts, paths and plain HTTP", () => {
    for (const url of [
      "https://88api.ai.example.com",
      "https://example.com/88api.ai",
      "https://not88api.ai",
      "http://api.88api.ai",
      "https://88api.net.example.com/v1",
      "https://example.com/88api.net/v1",
      "http://api.88api.net/v1",
    ]) {
      expect(detectBalanceProvider(url)).toBeUndefined();
    }
  });
});

describe("injectBalanceUsageScript", () => {
  it("enables the balance query when the 88API preset is added to Claude Code", () => {
    const preset = providerPresets.find((p) => p.name === "88API");
    expect(preset).toBeDefined();
    expectBalanceEnabled(
      injectBalanceUsageScript("claude", {
        settingsConfig: preset!.settingsConfig as Record<string, any>,
      }),
    );
  });

  it("enables the balance query when the 88API preset is added to Codex", () => {
    const preset = codexProviderPresets.find((p) => p.name === "88API");
    expect(preset).toBeDefined();
    expectBalanceEnabled(
      injectBalanceUsageScript("codex", {
        settingsConfig: { auth: preset!.auth, config: preset!.config },
      }),
    );
  });

  it("enables the balance query when the 88API preset is added to Claude Desktop", () => {
    const preset = claudeDesktopProviderPresets.find((p) => p.name === "88API");
    expect(preset).toBeDefined();
    expectBalanceEnabled(
      injectBalanceUsageScript("claude-desktop", {
        settingsConfig: { env: { ANTHROPIC_BASE_URL: preset!.baseUrl } },
      }),
    );
  });

  it("enables the balance query for an 88api.ai address", () => {
    expectBalanceEnabled(
      injectBalanceUsageScript("claude", {
        settingsConfig: { env: { ANTHROPIC_BASE_URL: "https://api.88api.ai" } },
      }),
    );
  });

  it("keeps a usage script the provider already has", () => {
    const existing = { enabled: true, templateType: "custom", code: "({})" };
    const provider = injectBalanceUsageScript("claude", {
      settingsConfig: { env: { ANTHROPIC_BASE_URL: "https://api.88api.ai" } },
      meta: { usage_script: existing },
    });
    expect(provider.meta?.usage_script).toBe(existing);
  });

  it("leaves other balance providers for the user to enable", () => {
    const provider: TestProvider = injectBalanceUsageScript("claude", {
      settingsConfig: {
        env: { ANTHROPIC_BASE_URL: "https://api.deepseek.com/anthropic" },
      },
    });
    expect(provider.meta?.usage_script).toBeUndefined();
  });
});

describe("injectLinkEasyUsageScript", () => {
  const origin = "https://ai.lyai-tech.com";
  const add = (app: string, settingsConfig: TestProvider["settingsConfig"]) =>
    injectLinkEasyUsageScript<TestProvider>(
      app,
      { settingsConfig },
      "Query failed",
    );

  it.each(["", "/", "/v1", "/v1/", ":443/v1"])(
    "uses the Sub2API template at %s",
    (suffix) => {
      const result = add("claude", {
        env: { ANTHROPIC_BASE_URL: origin + suffix },
      });
      expect(result.meta?.usage_script).toMatchObject({
        enabled: true,
        templateType: "sub2api",
        code: expect.stringContaining("/v1/usage"),
      });
      expect(result.meta?.usage_script.code).toContain("{{apiKey}}");
      expect(result.meta?.usage_script).not.toHaveProperty("apiKey");
    },
  );

  it("uses the selected Codex provider", () => {
    const config =
      'model_provider = "work"\n[model_providers.work]\nbase_url = "https://ai.lyai-tech.com/v1"';
    expect(add("codex", { config }).meta?.usage_script.enabled).toBe(true);
  });

  it.each([
    undefined,
    "http://ai.lyai-tech.com",
    origin + ".example.com",
    origin + "@example.com",
    origin + ":8080",
    origin + "/other",
    "https://example.com/?next=" + origin,
  ])("ignores unrelated endpoints (%s)", (baseUrl) => {
    expect(
      add("gemini", { env: { GOOGLE_GEMINI_BASE_URL: baseUrl } }).meta,
    ).toBeUndefined();
  });

  it.each([true, false])(
    "preserves existing settings (enabled=%s)",
    (enabled) => {
      const existing = {
        settingsConfig: { env: { ANTHROPIC_BASE_URL: origin } },
        meta: { usage_script: { enabled, code: "existing" } },
      };
      expect(
        injectLinkEasyUsageScript("claude", existing, "Query failed"),
      ).toBe(existing);
    },
  );
});
