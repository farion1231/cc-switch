import { describe, expect, it } from "vitest";
import {
  chatCompletionsUrl,
  responsesBaseUrl,
  workbuddyProviderPresets,
  setWorkBuddyCanDisableThinking,
  setWorkBuddyEffort,
  workbuddyThinkingFields,
} from "./workbuddyProviderPresets";
import { piProviderPresets } from "./piProviderPresets";
import { workbuddyChatPresets } from "./workbuddyChatPresets";

const byName = (name: string) =>
  workbuddyProviderPresets.find((preset) => preset.name === name)!;

describe("workbuddyProviderPresets", () => {
  it("derives only Chat Completions Pi presets", () => {
    expect(workbuddyProviderPresets.length).toBeGreaterThan(0);
    const chatOnly = new Set(workbuddyChatPresets.map((p) => p.name));
    for (const preset of workbuddyProviderPresets) {
      const pi = (
        chatOnly.has(preset.name) ? workbuddyChatPresets : piProviderPresets
      ).find((p) => p.name === preset.name)!;
      // FastAIToken 在 Pi 里走 Responses，同一地址也支持 Chat Completions
      if (preset.name !== "FastAIToken")
        expect(pi.settingsConfig.api).toBe("openai-completions");
      expect(preset.settingsConfig).not.toHaveProperty("api");
      expect(preset.settingsConfig.apiKey).toBe("");
      expect(preset.settingsConfig.models.map((model) => model.id)).toEqual(
        pi.settingsConfig.models.map((model) => model.id),
      );
      // 菜单显示「厂商:模型 ID」，名字由写入时的厂商标签补上
      expect(preset.settingsConfig.vendor).toBe(preset.name);
      for (const model of preset.settingsConfig.models)
        expect(model).not.toHaveProperty("name");
    }
  });

  it("writes the full Chat Completions URL", () => {
    for (const preset of workbuddyProviderPresets) {
      expect(preset.settingsConfig.url).toMatch(
        /^https?:\/\/.+\/chat\/completions$/,
      );
    }
  });

  it("offers FastAIToken over Chat Completions", () => {
    const preset = workbuddyProviderPresets.find(
      (p) => p.name === "FastAIToken",
    )!;
    expect(preset.settingsConfig.url).toBe(
      "https://www.fastaitoken.com/v1/chat/completions",
    );
    expect(preset.settingsConfig.models.map((model) => model.id)).toEqual([
      "gpt-6.2-sol",
    ]);
    expect(preset.partnerPromotionKey).toBe("fastaitoken");
  });

  it("adds WorkBuddy-only Chat presets without repeating a Pi one", () => {
    for (const field of ["name", "providerKey"] as const) {
      const values = workbuddyProviderPresets.map((preset) => preset[field]);
      expect(values.filter((v, i) => values.indexOf(v) !== i)).toEqual([]);
    }
    for (const { name } of workbuddyChatPresets) {
      const preset = byName(name);
      expect(preset.providerKey).toMatch(/^[a-z0-9]+(-[a-z0-9]+)*$/);
      expect(preset.websiteUrl).toMatch(/^https:\/\//);
      // official 专指 WorkBuddy 登录卡，选中后表单会换成选账号
      expect(preset.category).toBeTruthy();
      expect(preset.category).not.toBe("official");
      expect(preset.settingsConfig.models.length).toBeGreaterThan(0);
    }
  });

  it("takes links and sponsor marks from the existing presets", () => {
    const packy = byName("PackyCode");
    const pi = piProviderPresets.find((p) => p.name === "PackyCode")!;
    expect(packy.settingsConfig.url).toBe(
      "https://www.packyapi.net/v1/chat/completions",
    );
    expect(packy.apiKeyUrl).toBe(pi.apiKeyUrl);
    expect(packy.partnerPromotionKey).toBe(pi.partnerPromotionKey);
    // Pi 里没有的从 Codex 预设取
    expect(byName("PatewayAI").partnerPromotionKey).toBe("patewayai");
  });

  it("labels every version of a vendor that has several", () => {
    const labels = new Map<string, string[]>();
    for (const { family, planKey, regionKey } of workbuddyProviderPresets) {
      if (!family) continue;
      const label = `${planKey ?? ""}/${regionKey ?? ""}`;
      labels.set(family, [...(labels.get(family) ?? []), label]);
    }
    for (const [family, list] of labels) {
      // SudoCode 两个站点用域名区分
      if (family === "sudocode") continue;
      expect(new Set(list).size, family).toBe(list.length);
    }
    expect(labels.get("opencode")).toHaveLength(2);
    expect(labels.get("stepfun")).toHaveLength(4);
  });

  it("turns Pi thinking maps into WorkBuddy effort choices", () => {
    // Kimi K3 系：off 不支持，low / high / max
    expect(
      workbuddyThinkingFields({
        off: null,
        minimal: null,
        low: "low",
        medium: null,
        high: "high",
        xhigh: null,
        max: "max",
      }).reasoning,
    ).toEqual({
      supportedEfforts: ["low", "high", "max"],
      defaultEffort: "high",
      canDisableThinking: false,
    });
    // DeepSeek V4：off 没写＝支持，只有 high / max
    const deepseek = workbuddyThinkingFields({
      minimal: null,
      low: null,
      medium: null,
      high: "high",
      max: "max",
    });
    expect(deepseek.reasoning).toEqual({
      supportedEfforts: ["high", "max"],
      defaultEffort: "high",
      canDisableThinking: true,
    });
    // CLI 用它翻译请求，原样带上
    expect(deepseek.thinkingLevelMap).toEqual({
      minimal: null,
      low: null,
      medium: null,
      high: "high",
      max: "max",
    });
    // 只有 max：默认取最高档
    expect(
      workbuddyThinkingFields({
        off: null,
        minimal: null,
        low: null,
        medium: null,
        high: null,
        max: "max",
      }).reasoning,
    ).toEqual({
      supportedEfforts: ["max"],
      defaultEffort: "max",
      canDisableThinking: false,
    });
    // 空映射＝Pi 运行时默认，没有核对过的档位，不生成
    expect(workbuddyThinkingFields({})).toEqual({});
    expect(workbuddyThinkingFields(undefined)).toEqual({});
    expect(workbuddyThinkingFields({ bogus: "x" })).toEqual({});
  });

  it("carries reviewed thinking maps onto preset models", () => {
    const kimi = workbuddyProviderPresets.find((p) => p.name === "Kimi")!;
    const k31 = kimi.settingsConfig.models.find(
      (model) => model.id === "kimi-k3.1-pro",
    )!;
    expect(k31.reasoning?.supportedEfforts).toEqual(["low", "high", "max"]);
    expect(k31.reasoning?.canDisableThinking).toBe(false);
    expect(k31.thinkingLevelMap?.max).toBe("max");

    for (const preset of workbuddyProviderPresets) {
      for (const model of preset.settingsConfig.models) {
        if (!model.supportsReasoning)
          expect(model).not.toHaveProperty("reasoning");
        if (model.reasoning) {
          expect(model.reasoning.supportedEfforts).toContain(
            model.reasoning.defaultEffort,
          );
        }
      }
    }
  });

  it("edits effort levels from the form", () => {
    // 只有开关的自定义模型：勾一个强度就只有这一档，默认可关闭思考
    const max = setWorkBuddyEffort(
      { id: "m", supportsReasoning: true },
      "max",
      true,
    );
    expect(max.reasoning).toEqual({
      supportedEfforts: ["max"],
      defaultEffort: "max",
      canDisableThinking: true,
    });
    expect(max.thinkingLevelMap).toEqual({
      minimal: null,
      low: null,
      medium: null,
      high: null,
      xhigh: null,
      max: "max",
    });
    const both = setWorkBuddyEffort(max, "high", true);
    expect(both.reasoning?.supportedEfforts).toEqual(["high", "max"]);
    // 用户选的默认档还在就保留
    expect(both.reasoning?.defaultEffort).toBe("max");
    const locked = setWorkBuddyCanDisableThinking(both, false);
    expect(locked.reasoning?.canDisableThinking).toBe(false);
    expect(locked.thinkingLevelMap?.off).toBeNull();
    expect(
      setWorkBuddyCanDisableThinking(locked, true).thinkingLevelMap,
    ).not.toHaveProperty("off");
    // 全部取消：回到只有开关
    const none = setWorkBuddyEffort(
      setWorkBuddyEffort(both, "high", false),
      "max",
      false,
    );
    expect(none).toEqual({ id: "m", supportsReasoning: true });
  });

  it("keeps reviewed upstream values when re-selecting a level", () => {
    const model = {
      id: "m",
      supportsReasoning: true,
      ...workbuddyThinkingFields({ low: null, high: "deep", max: "max" }),
    };
    const off = setWorkBuddyEffort(model, "high", false);
    expect(off.thinkingLevelMap?.high).toBeNull();
    // 映射里已经是 null，勾回来只能填同名值；没动过的档位原样保留
    expect(setWorkBuddyEffort(model, "xhigh", true).thinkingLevelMap).toEqual({
      low: null,
      high: "deep",
      xhigh: "xhigh",
      max: "max",
    });
    // 只手写了 reasoning、没有映射的，按列出的强度还原
    const handWritten = setWorkBuddyEffort(
      {
        id: "m",
        reasoning: {
          supportedEfforts: ["low", "medium"],
          defaultEffort: "medium",
          canDisableThinking: false,
        },
      },
      "high",
      true,
    );
    expect(handWritten.reasoning).toEqual({
      supportedEfforts: ["low", "medium", "high"],
      defaultEffort: "medium",
      canDisableThinking: false,
    });
  });

  it("keeps default levels when a bare off:null map allows turning off", () => {
    const code = workbuddyProviderPresets
      .flatMap((p) => p.settingsConfig.models)
      .find((model) => model.id === "kimi-k2.7-code")!;
    expect(code.thinkingLevelMap).toEqual({ off: null });
    const next = setWorkBuddyCanDisableThinking(code, true);
    expect(next.reasoning).toEqual({
      ...code.reasoning,
      canDisableThinking: true,
    });
  });

  it("normalizes base URLs", () => {
    expect(chatCompletionsUrl("https://a.test/v1/")).toBe(
      "https://a.test/v1/chat/completions",
    );
    expect(chatCompletionsUrl("https://a.test/v1/chat/completions")).toBe(
      "https://a.test/v1/chat/completions",
    );
  });

  it("converts endpoint URLs between the two formats, keeping the query", () => {
    const base = "https://a.test/v1";
    for (const suffix of ["", "/", "/responses", "/chat/completions/"]) {
      expect(responsesBaseUrl(`${base}${suffix}`)).toBe(base);
      expect(chatCompletionsUrl(`${base}${suffix}`)).toBe(
        `${base}/chat/completions`,
      );
    }
    expect(responsesBaseUrl(`${base}/chat/completions?k=a/b`)).toBe(
      `${base}?k=a/b`,
    );
    expect(chatCompletionsUrl(`${base}?k=a/b`)).toBe(
      `${base}/chat/completions?k=a/b`,
    );
  });
});
