import { describe, expect, it } from "vitest";

import { claudeDesktopProviderPresets } from "@/config/claudeDesktopProviderPresets";
import { providerPresets } from "@/config/claudeProviderPresets";
import { codexProviderPresets } from "@/config/codexProviderPresets";
import { dshProviderPresets } from "@/config/dshProviderPresets";
import { hermesProviderPresets } from "@/config/hermesProviderPresets";
import {
  kimiConfigSchema,
  kimiProviderPresets,
} from "@/config/kimiProviderPresets";
import { mcodeProviderPresets } from "@/config/mcodeProviderPresets";
import { ompProviderPresets } from "@/config/ompProviderPresets";
import { openclawProviderPresets } from "@/config/openclawProviderPresets";
import { opencodeProviderPresets } from "@/config/opencodeProviderPresets";
import { piProviderPresets } from "@/config/piProviderPresets";
import {
  getIconMetadata,
  getIconUrl,
  hasIcon,
  needsLightBacking,
} from "@/icons/extracted";
import type { Provider } from "@/types";
import { providerNeedsRouting } from "@/utils/providerCapabilities";

const WEBSITE_URL = "https://nodehelix.io";
const API_KEY_URL = "https://nodehelix.io/dashboard/ai";
const ANTHROPIC_BASE_URL = "https://nodehelix.io/api";
const OPENAI_BASE_URL = "https://nodehelix.io/api/v1";
const EXPECTED_MODELS = [
  "deepseek-v4.1-flash",
  "deepseek-v4-pro",
  "glm-5.4",
  "glm-5.3-flash",
] as const;

describe("NodeHelix provider presets", () => {
  it("uses native Anthropic Messages API for Claude Code", () => {
    const preset = providerPresets.find((item) => item.name === "NodeHelix");

    expect(preset).toBeDefined();
    expect(preset?.websiteUrl).toBe(WEBSITE_URL);
    expect(preset?.apiKeyUrl).toBe(API_KEY_URL);
    expect(preset?.category).toBe("aggregator");
    expect(preset?.endpointCandidates).toEqual([ANTHROPIC_BASE_URL]);
    expect(preset?.apiFormat).toBeUndefined();
    expect(preset?.icon).toBe("nodehelix");

    const env = (preset?.settingsConfig as { env: Record<string, string> }).env;
    expect(env).toEqual({
      ANTHROPIC_BASE_URL,
      ANTHROPIC_AUTH_TOKEN: "",
      ANTHROPIC_MODEL: "deepseek-v4.1-flash[1m]",
      ANTHROPIC_DEFAULT_HAIKU_MODEL: "glm-5.3-flash[1m]",
      ANTHROPIC_DEFAULT_SONNET_MODEL: "deepseek-v4.1-flash[1m]",
      ANTHROPIC_DEFAULT_OPUS_MODEL: "glm-5.4[1m]",
    });

    const provider: Provider = {
      id: "nodehelix",
      name: preset!.name,
      category: preset!.category,
      settingsConfig: preset!.settingsConfig as Record<string, any>,
      meta: { apiFormat: preset!.apiFormat },
    };
    expect(providerNeedsRouting("claude", provider)).toBe(false);
  });

  it("maps 1M routes over native Anthropic API for Claude Desktop", () => {
    const preset = claudeDesktopProviderPresets.find(
      (item) => item.name === "NodeHelix",
    );

    expect(preset).toBeDefined();
    expect(preset?.websiteUrl).toBe(WEBSITE_URL);
    expect(preset?.apiKeyUrl).toBe(API_KEY_URL);
    expect(preset?.category).toBe("aggregator");
    expect(preset?.baseUrl).toBe(ANTHROPIC_BASE_URL);
    expect(preset?.mode).toBe("proxy");
    expect(preset?.apiFormat).toBe("anthropic");
    expect(preset?.icon).toBe("nodehelix");
    expect(preset?.modelRoutes?.map((route) => route.upstreamModel)).toEqual([
      "deepseek-v4.1-flash",
      "glm-5.4",
      "glm-5.3-flash",
    ]);
    expect(preset?.modelRoutes?.every((route) => route.supports1m)).toBe(true);
  });

  it("routes Codex through the local Chat Completions translator", () => {
    const preset = codexProviderPresets.find(
      (item) => item.name === "NodeHelix",
    );

    expect(preset).toBeDefined();
    expect(preset?.websiteUrl).toBe(WEBSITE_URL);
    expect(preset?.apiKeyUrl).toBe(API_KEY_URL);
    expect(preset?.category).toBe("aggregator");
    expect(preset?.apiFormat).toBe("openai_chat");
    expect(preset?.endpointCandidates).toEqual([OPENAI_BASE_URL]);
    expect(preset?.auth).toEqual({ OPENAI_API_KEY: "" });
    expect(preset?.config).toContain('model = "deepseek-v4.1-flash"');
    expect(preset?.config).toContain(`base_url = "${OPENAI_BASE_URL}"`);
    expect(preset?.config).toContain('wire_api = "responses"');
    expect(preset?.config).not.toContain("model_reasoning_effort");
    expect(preset?.modelCatalog?.map((item) => item.model)).toEqual([
      ...EXPECTED_MODELS,
    ]);
    for (const model of preset?.modelCatalog ?? []) {
      expect(model.contextWindow).toBe(1024000);
    }
  });

  it("declares consistent limits and modalities for OpenCode and OpenClaw", () => {
    const opencode = opencodeProviderPresets.find(
      (item) => item.name === "NodeHelix",
    );
    const openclaw = openclawProviderPresets.find(
      (item) => item.name === "NodeHelix",
    );

    expect(opencode).toBeDefined();
    expect(openclaw).toBeDefined();
    expect(opencode?.settingsConfig.npm).toBe("@ai-sdk/openai-compatible");
    expect(opencode?.settingsConfig.options?.baseURL).toBe(OPENAI_BASE_URL);
    expect(openclaw?.settingsConfig.baseUrl).toBe(OPENAI_BASE_URL);
    expect(openclaw?.settingsConfig.api).toBe("openai-completions");

    const openclawById = new Map(
      (openclaw?.settingsConfig.models ?? []).map((model) => [model.id, model]),
    );
    const opencodeModels = opencode?.settingsConfig.models ?? {};
    expect(Object.keys(opencodeModels)).toEqual([...EXPECTED_MODELS]);

    for (const [id, model] of Object.entries(opencodeModels)) {
      const counterpart = openclawById.get(id);
      expect(counterpart, `${id} in OpenClaw`).toBeDefined();
      expect(model.reasoning).toBe(true);
      expect(model.limit).toEqual({
        context: counterpart?.contextWindow,
        output: counterpart?.maxTokens,
      });
    }

    expect(openclaw?.suggestedDefaults?.model).toEqual({
      primary: "nodehelix/deepseek-v4.1-flash",
      fallbacks: ["nodehelix/glm-5.4"],
    });
  });

  it("configures Hermes with chat_completions and vision metadata", () => {
    const preset = hermesProviderPresets.find(
      (item) => item.name === "NodeHelix",
    );

    expect(preset).toBeDefined();
    expect(preset?.settingsConfig.base_url).toBe(OPENAI_BASE_URL);
    expect(preset?.settingsConfig.api_mode).toBe("chat_completions");
    expect(preset?.settingsConfig.models?.map((model) => model.id)).toEqual([
      ...EXPECTED_MODELS,
    ]);
    expect(preset?.suggestedDefaults?.model).toEqual({
      default: "deepseek-v4.1-flash",
      provider: "nodehelix",
    });
  });

  it("configures Pi and inherits cleanly in Pi-based clients", () => {
    const pi = piProviderPresets.find((item) => item.name === "NodeHelix");
    expect(pi).toBeDefined();
    expect(pi?.providerKey).toBe("cc-switch-nodehelix");
    expect(pi?.settingsConfig.baseUrl).toBe(OPENAI_BASE_URL);
    expect(pi?.settingsConfig.api).toBe("openai-completions");
    expect(pi?.settingsConfig.models.map((model) => model.id)).toEqual([
      ...EXPECTED_MODELS,
    ]);

    for (const presets of [
      ompProviderPresets,
      mcodeProviderPresets,
      dshProviderPresets,
      kimiProviderPresets,
    ]) {
      const derived = presets.find((item) => item.name === "NodeHelix");
      expect(derived).toBeDefined();
      expect(derived?.icon).toBe("nodehelix");
      expect(derived?.apiKeyUrl).toBe(API_KEY_URL);
    }

    const kimiConfig = kimiProviderPresets.find(
      (item) => item.name === "NodeHelix",
    )?.settingsConfig;
    expect(kimiConfigSchema.safeParse(kimiConfig).success).toBe(true);
    expect(Object.keys(kimiConfig?.models ?? {})).toHaveLength(
      EXPECTED_MODELS.length,
    );
  });

  it("registers the NodeHelix icon asset and metadata", () => {
    expect(hasIcon("nodehelix")).toBe(true);
    expect(getIconUrl("nodehelix")).toBeTruthy();
    expect(getIconMetadata("nodehelix")?.displayName).toBe("NodeHelix");
    expect(needsLightBacking("nodehelix")).toBe(true);
  });
});
