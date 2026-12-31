import { describe, expect, it } from "vitest";
import {
  dshCatalogDefaults,
  dshCatalogPresets,
  dshOnlyPiPresets,
  dshProviderPresets,
} from "./dshProviderPresets";
import { piProviderPresets } from "./piProviderPresets";

const sourcePresets = [...piProviderPresets, ...dshOnlyPiPresets];

describe("DeepSeek Harness presets", () => {
  it("keeps built-in routes separate from API presets without suffixing names", () => {
    const ids = new Set(dshProviderPresets.map((p) => p.providerKey));
    for (const preset of dshCatalogPresets) {
      expect(ids.has(preset.providerKey)).toBe(false);
      ids.add(preset.providerKey);
      expect(preset.name).toBe(preset.settingsConfig.name);
      expect(new URL(preset.websiteUrl!).protocol).toBe("https:");
      const models = dshCatalogDefaults(preset.providerKey)!.models.map(
        ([id]) => id,
      );
      expect(models.every((id) => id.length > 0 && id.trim() === id)).toBe(
        true,
      );
      expect(new Set(models).size).toBe(models.length);
    }
    expect(dshCatalogPresets).toContainEqual(
      expect.objectContaining({
        providerKey: "opencode-go",
        name: "OpenCode Go",
        icon: "opencode",
      }),
    );
  });

  it("preserves provider metadata, model capacities, input types and compatibility", () => {
    expect(dshProviderPresets.length).toBeGreaterThan(0);
    for (const preset of dshProviderPresets) {
      const source = sourcePresets.find(
        (source) => source.providerKey === preset.providerKey,
      )!;
      expect(preset.settingsConfig.api).toMatch(
        /^(openai-completions|openai-responses|anthropic-messages)$/,
      );
      expect(preset.settingsConfig.options.baseURL).toBe(
        source.settingsConfig.baseUrl,
      );
      expect(preset.settingsConfig.options.headers).toEqual(
        source.settingsConfig.headers,
      );
      for (const model of source.settingsConfig.models) {
        const converted = preset.settingsConfig.models[model.id];
        const { context, output } = converted.limit!;
        expect(context).toBe(model.contextWindow);
        if (output !== undefined) expect(output).toBe(model.maxTokens);
        expect(converted.modalities).toEqual({
          input: model.input,
          output: ["text"],
        });
        for (const [key, value] of Object.entries(converted.compat ?? {})) {
          expect(model.compat).toHaveProperty(key, value);
        }
      }
    }
  });

  // Budget rule and defaults of dsh-compaction-basic: a session cannot switch to
  // a model that breaks it (#9330).
  it("only declares output limits that leave DSH room for messages", () => {
    const dropped: string[] = [];
    for (const preset of dshProviderPresets) {
      const source = sourcePresets.find(
        (source) => source.providerKey === preset.providerKey,
      )!;
      for (const model of source.settingsConfig.models) {
        const { context, output } =
          preset.settingsConfig.models[model.id].limit!;
        if (context === undefined || output === undefined) {
          if (model.maxTokens) dropped.push(model.id);
          continue;
        }
        const messages = context - output;
        const threshold = Math.min(context * 0.8, messages - 65_536);
        expect(
          Math.floor(messages * 0.16),
          `${preset.name}/${model.id}`,
        ).toBeLessThan(Math.floor(threshold));
      }
    }
    expect(dropped.length).toBeGreaterThan(0);
    // Ordinary limits stay.
    expect(dropped).not.toContain("deepseek-v4.1-flash");
  });

  it("gives reasoning models with an empty Pi map explicit default levels", () => {
    let checked = 0;
    for (const preset of dshProviderPresets) {
      const source = sourcePresets.find(
        (source) => source.providerKey === preset.providerKey,
      )!;
      for (const model of source.settingsConfig.models) {
        if (
          !model.reasoning ||
          Object.keys(model.thinkingLevelMap ?? {}).length > 0
        ) {
          continue;
        }
        expect(preset.settingsConfig.models[model.id].reasoningEfforts).toEqual(
          {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        );
        checked++;
      }
    }
    expect(checked).toBeGreaterThan(0);
  });

  it("preserves supported reasoning levels without emitting empty or null-only maps", () => {
    for (const preset of dshProviderPresets) {
      const source = sourcePresets.find(
        (source) => source.providerKey === preset.providerKey,
      )!;
      for (const model of source.settingsConfig.models) {
        const efforts = preset.settingsConfig.models[model.id].reasoningEfforts;
        if (!model.reasoning) {
          expect(efforts).toBe(false);
          continue;
        }
        expect(efforts).toBeTypeOf("object");
        expect(
          Object.entries(efforts as Record<string, string | null>).some(
            ([level, value]) => level !== "off" && typeof value === "string",
          ),
        ).toBe(true);
        for (const [level, value] of Object.entries(
          model.thinkingLevelMap ?? {},
        )) {
          if (value === null) {
            expect(efforts).not.toHaveProperty(level);
          } else {
            expect(efforts).toHaveProperty(level, value);
          }
        }
      }
    }
  });

  it("removes unsupported Kimi compat while retaining the supported wire options", () => {
    const kimiSources = piProviderPresets.filter((source) =>
      source.settingsConfig.models.some(
        (model) => model.compat?.deferredToolsMode === "kimi",
      ),
    );
    expect(kimiSources.length).toBeGreaterThanOrEqual(2);
    for (const source of kimiSources) {
      const preset = dshProviderPresets.find(
        (preset) => preset.providerKey === source.providerKey,
      )!;
      for (const model of source.settingsConfig.models) {
        if (model.compat?.deferredToolsMode !== "kimi") continue;
        const compat = preset.settingsConfig.models[model.id].compat;
        expect(compat).not.toHaveProperty("deferredToolsMode");
        expect(compat).toMatchObject({
          supportsStore: false,
          supportsDeveloperRole: false,
          supportsReasoningEffort: true,
          maxTokensField: "max_tokens",
          requiresReasoningContentOnAssistantMessages: true,
        });
      }
    }
  });

  it("only keeps protocol-specific compat on the protocols that offer it", () => {
    for (const preset of dshProviderPresets) {
      const api = preset.settingsConfig.api;
      const compatBlocks = [
        (preset.settingsConfig as { compat?: Record<string, unknown> }).compat,
        ...Object.values(preset.settingsConfig.models).map(
          (model) => model.compat,
        ),
      ];
      for (const compat of compatBlocks) {
        const fields = Object.keys(compat ?? {});
        expect(fields).not.toContain("deferredToolsMode");
        if (api !== "openai-completions") {
          expect(fields).not.toContain("supportsStore");
          expect(fields).not.toContain("maxTokensField");
          expect(fields).not.toContain("thinkingFormat");
        }
        if (api !== "anthropic-messages") {
          expect(fields).not.toContain("forceAdaptiveThinking");
        }
      }
    }
  });

  it("sends Command Code a session id and only its Chat Completions models", () => {
    const matches = dshProviderPresets.filter(
      (preset) => preset.name === "Command Code",
    );
    expect(matches).toHaveLength(1);
    const { api, options, models, ...rest } = matches[0].settingsConfig;
    expect(api).toBe("openai-completions");
    expect(options.baseURL).toBe("https://api.commandcode.ai/provider/v1");
    // Without it DSH sends no session id and plan requests get a 400.
    expect(rest).toMatchObject({ compat: { promptCacheKeyMode: "enabled" } });
    expect(Object.keys(models)[0]).toBe("deepseek/deepseek-v4.1-flash");
    for (const [id, model] of Object.entries(models)) {
      expect(id).not.toMatch(/claude/i);
      expect(model.reasoningEfforts).toEqual({
        low: "low",
        high: "high",
        max: "max",
      });
    }
  });

  it("does not advertise transports the native adapter cannot use", () => {
    const unsupported = piProviderPresets.filter((preset) =>
      [
        "google-generative-ai",
        "bedrock-converse-stream",
        "mistral-conversations",
      ].includes(preset.settingsConfig.api),
    );
    for (const preset of unsupported) {
      expect(
        dshProviderPresets.some(
          (candidate) => candidate.providerKey === preset.providerKey,
        ),
      ).toBe(false);
    }
  });
});
