import { describe, it, expect } from "vitest";
import {
  detectBalanceProvider,
  injectBalanceUsageScript,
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
  it("only enables 88API for DSH catalog entries with API credentials", () => {
    const balance = (
      apiKey: string,
      apiKeyEnv?: string,
      providerKey = "openai",
    ): TestProvider =>
      injectBalanceUsageScript("dsh", {
        providerKey,
        settingsConfig: {
          kind: "dsh-catalog",
          profile: { baseURL: "https://api.88api.ai/v1", apiKeyEnv },
          options: { apiKey },
        },
      });

    expectBalanceEnabled(balance("fixture"));
    expectBalanceEnabled(balance("", "API_KEY"));
    expect(balance(" ").meta?.usage_script?.enabled).toBe(false);
    expect(
      balance("", "API_KEY", "openai-codex").meta?.usage_script?.enabled,
    ).toBe(false);
  });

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
