import { describe, expect, it } from "vitest";
import { providerPresets } from "@/config/claudeProviderPresets";
import { codexProviderPresets } from "@/config/codexProviderPresets";
import { isOAuthProviderType } from "@/config/constants";
import { providerNeedsRouting } from "@/utils/providerCapabilities";
import {
  extractCodexBaseUrl,
  extractCodexModelName,
  extractCodexWireApi,
} from "@/utils/codexConfigUtils";

describe("Raccoon OAuth provider presets", () => {
  it("registers raccoon_oauth as a managed OAuth type that requires local routing", () => {
    expect(isOAuthProviderType("raccoon_oauth")).toBe(true);
  });

  it("pins the Claude Code preset to managed Chat Completions without API key", () => {
    const preset = providerPresets.find(
      (entry) => entry.name === "小浣熊 (Raccoon)",
    );
    expect(preset).toBeDefined();
    expect(preset).toMatchObject({
      category: "third_party",
      apiFormat: "openai_chat",
      providerType: "raccoon_oauth",
      requiresOAuth: true,
      icon: "raccoon",
    });
    const env = (preset!.settingsConfig as { env: Record<string, string> }).env;
    expect(env).toMatchObject({
      ANTHROPIC_BASE_URL: "https://xiaohuanxiong.com/api/web/llm/v2",
      ANTHROPIC_MODEL: "sn-sensenova-6-9-flash",
      ANTHROPIC_DEFAULT_HAIKU_MODEL: "sn-sensenova-6-9-flash",
      ANTHROPIC_DEFAULT_SONNET_MODEL: "sn-sensenova-6-9-flash",
      ANTHROPIC_DEFAULT_OPUS_MODEL: "sn-sensenova-6-9-flash",
    });
    expect(env).not.toHaveProperty("ANTHROPIC_API_KEY");
    expect(env).not.toHaveProperty("ANTHROPIC_AUTH_TOKEN");

    const provider = {
      id: "raccoon-claude",
      name: preset!.name,
      category: preset!.category,
      settingsConfig: preset!.settingsConfig,
      meta: {
        providerType: preset!.providerType,
        apiFormat: preset!.apiFormat,
        authBinding: {
          source: "managed_account" as const,
          authProvider: "raccoon_oauth",
        },
      },
      createdAt: 0,
      sortIndex: 0,
      inFailoverQueue: false,
    };
    expect(providerNeedsRouting("claude", provider)).toBe(true);
  });

  it("pins the Codex preset to Chat Completions wire_api and keyless auth", () => {
    const preset = codexProviderPresets.find(
      (entry) => entry.name === "小浣熊 (Raccoon)",
    );
    expect(preset).toBeDefined();
    expect(preset).toMatchObject({
      category: "third_party",
      apiFormat: "openai_chat",
      providerType: "raccoon_oauth",
      requiresOAuth: true,
      icon: "raccoon",
      auth: { OPENAI_API_KEY: "" },
    });
    expect(preset!.config).toContain("requires_openai_auth = false");
    expect(extractCodexBaseUrl(preset!.config)).toBe(
      "https://xiaohuanxiong.com/api/web/llm/v2",
    );
    expect(extractCodexWireApi(preset!.config)).toBe("chat");
    expect(extractCodexModelName(preset!.config)).toBe(
      preset!.modelCatalog?.[0]?.model,
    );
    expect((preset!.modelCatalog ?? []).length).toBeGreaterThan(0);
  });
});
