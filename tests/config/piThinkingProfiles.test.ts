import { describe, expect, it } from "vitest";

import {
  getPiModelCatalogReference,
  piModelCatalog,
} from "@/config/piModelCatalog";
import { piProviderPresets } from "@/config/piProviderPresets";
import {
  isPiThinkingLevelMap,
  PI_THINKING_LEVELS,
  piThinkingBindings,
  piThinkingProfiles,
  resolvePiThinkingProfile,
} from "@/config/piThinkingProfiles";

describe("Pi thinking profiles", () => {
  it("keeps valid, non-empty native maps", () => {
    for (const profile of Object.values(piThinkingProfiles)) {
      expect(isPiThinkingLevelMap(profile.map)).toBe(true);
      expect(Object.keys(profile.map).length).toBeGreaterThan(0);
      expect(
        Object.keys(profile.map).every((key) =>
          PI_THINKING_LEVELS.includes(
            key as (typeof PI_THINKING_LEVELS)[number],
          ),
        ),
      ).toBe(true);
    }
  });

  it("uses only explicit catalog and API bindings", () => {
    for (const binding of piThinkingBindings) {
      expect(resolvePiThinkingProfile(binding)).toEqual({
        profileId: binding.profileId,
        map: { ...piThinkingProfiles[binding.profileId].map },
        ...(binding.modelCompat
          ? { modelCompat: { ...binding.modelCompat } }
          : {}),
      });
      expect(
        resolvePiThinkingProfile({
          ...binding,
          api:
            binding.api === "openai-responses"
              ? "openai-completions"
              : "openai-responses",
        }),
      ).toBeUndefined();
    }
  });

  it("materializes preset-local profiles without serializing references", () => {
    const materialized = [];
    for (const preset of piProviderPresets) {
      for (const model of preset.settingsConfig.models) {
        if (!model.thinkingLevelMap) continue;
        const reference = getPiModelCatalogReference(model);
        materialized.push({
          preset: preset.name,
          modelId: model.id,
          profileId: reference?.presetThinkingProfileId,
          map: model.thinkingLevelMap,
        });
        expect(reference).toBeDefined();
        expect(piModelCatalog).toHaveProperty(reference!.catalogKey);
        expect(JSON.parse(JSON.stringify(model))).not.toHaveProperty(
          "presetThinkingProfileId",
        );
      }
    }

    expect(materialized).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          preset: "Tencent Token Plan Enterprise Pro",
          modelId: "kimi-k2.7-code",
          profileId: "offUnsupported",
        }),
        expect.objectContaining({
          preset: "DeepSeek",
          modelId: "deepseek-flash",
          profileId: "deepseekV4",
        }),
        expect.objectContaining({
          preset: "OpenCode Go",
          modelId: "glm-5.3",
          profileId: "openCodeGoGlm52",
        }),
        expect.objectContaining({
          preset: "AWS Bedrock",
          modelId: "global.anthropic.claude-opus-5",
          profileId: "xhighAndMax",
        }),
      ]),
    );
  });

  it("gives every reasoning preset an explicit map", () => {
    for (const preset of piProviderPresets) {
      for (const model of preset.settingsConfig.models) {
        if (!model.reasoning) continue;
        expect(model).toHaveProperty("thinkingLevelMap");
        expect(isPiThinkingLevelMap(model.thinkingLevelMap)).toBe(true);
      }
    }
  });

  it("pairs Anthropic adaptive maps with Pi's required compatibility flag", () => {
    const adaptiveModels = piProviderPresets.flatMap((preset) =>
      preset.settingsConfig.api === "anthropic-messages"
        ? preset.settingsConfig.models.filter(
            (model) =>
              model.compat?.forceAdaptiveThinking === true &&
              Object.keys(model.thinkingLevelMap ?? {}).length > 0,
          )
        : [],
    );

    expect(adaptiveModels.length).toBeGreaterThan(0);
    for (const model of adaptiveModels) {
      expect(model.compat).toMatchObject({ forceAdaptiveThinking: true });
    }
  });

  // Claude 4.7 及以后拒绝旧的 `thinking: enabled` + budget_tokens（返回 400）。Pi 不会给
  // 自定义供应商自动补自适应标记，所以新型号进预设时漏了绑定，默认设置下就发不出请求。
  it("marks every Claude 4.7+ preset model as adaptive", () => {
    const missing = piProviderPresets.flatMap((preset) =>
      preset.settingsConfig.api !== "anthropic-messages"
        ? []
        : preset.settingsConfig.models
            .filter((model) => {
              const version = getPiModelCatalogReference(
                model,
              )?.catalogKey.match(
                /^anthropic\/claude-[a-z]+-(\d+)(?:\.(\d+))?/,
              );
              if (!version || !model.reasoning) return false;
              const [major, minor] = [+version[1], +(version[2] ?? 0)];
              return (
                (major > 4 || (major === 4 && minor >= 7)) &&
                model.compat?.forceAdaptiveThinking !== true
              );
            })
            .map((model) => `${preset.name}: ${model.id}`),
    );
    expect(missing).toEqual([]);
  });

  it("offers all five effort levels for Sonnet 5.5 and Haiku 5.5", () => {
    const resolve = (catalogKey: keyof typeof piModelCatalog) =>
      resolvePiThinkingProfile({ catalogKey, api: "anthropic-messages" })?.map;
    const levels = {
      low: "low",
      medium: "medium",
      high: "high",
      xhigh: "xhigh",
      max: "max",
    };
    expect(resolve("anthropic/claude-sonnet-5.5")).toEqual({
      off: null,
      minimal: null,
      ...levels,
    });
    // 没有 off：Haiku 5.5 可以关掉思考
    expect(resolve("anthropic/claude-haiku-5.5")).toEqual({
      minimal: null,
      ...levels,
    });
  });

  it("does not add a generic binding for host-sensitive model families", () => {
    expect(
      piThinkingBindings.some((binding) =>
        /^(deepseek|zai|moonshotai)\//.test(binding.catalogKey),
      ),
    ).toBe(false);
  });
});
