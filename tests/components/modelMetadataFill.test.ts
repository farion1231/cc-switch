import { describe, expect, it } from "vitest";

import {
  fillClaudeStackModel,
  fillCodebuddyModel,
  fillCodexCatalogModel,
  fillHermesModel,
  fillKimiModel,
  fillOpenClawModel,
  fillOpenCodeModel,
  fillWorkBuddyModel,
  piPresetThinkingFor,
  piSendsReasoningEffort,
  piThinkingLevelMapFromEfforts,
  restrictPiThinkingToEfforts,
} from "@/components/providers/forms/modelMetadataFill";
import type { KnownModelMetadata } from "@/lib/modelMetadata";

const metadata: KnownModelMetadata = {
  contextWindow: 262144,
  maxOutputTokens: 32768,
  reasoning: true,
  reasoningEfforts: ["max", "low", "turbo", "high"],
  inputModalities: ["text", "image", "video"],
  outputModalities: ["text"],
  cost: { input: 1, output: 4 },
};

const CODEX_LEVELS = ["none", "low", "medium", "high", "xhigh", "max"];

describe("fillCodexCatalogModel", () => {
  it("fills blank fields in Codex's level order", () => {
    expect(
      fillCodexCatalogModel(
        { model: "kimi-k2.6", contextWindow: "" },
        metadata,
        CODEX_LEVELS,
      ),
    ).toEqual({
      model: "kimi-k2.6",
      contextWindow: "262144",
      reasoningLevels: ["low", "high", "max"],
      inputModalities: ["text", "image"],
    });
  });

  it("never overwrites what the user already set", () => {
    const row = {
      model: "kimi-k2.6",
      contextWindow: "128000",
      reasoningLevels: ["high"],
      inputModalities: ["text"],
    };
    expect(fillCodexCatalogModel(row, metadata, CODEX_LEVELS)).toEqual(row);
  });

  it("never turns image input off for a text-only lookup", () => {
    expect(
      fillCodexCatalogModel(
        { model: "deepseek-v4.1-flash-1017", contextWindow: "" },
        { contextWindow: 1_000_000, inputModalities: ["text"] },
        CODEX_LEVELS,
      ),
    ).toEqual({
      model: "deepseek-v4.1-flash-1017",
      contextWindow: "1000000",
    });
  });

  it("keeps audio input so Codex sends audio attachments as audio", () => {
    expect(
      fillCodexCatalogModel(
        { model: "gpt-6.3-astra", contextWindow: "" },
        { inputModalities: ["text", "image", "audio", "video"] },
        CODEX_LEVELS,
      ),
    ).toEqual({
      model: "gpt-6.3-astra",
      contextWindow: "",
      inputModalities: ["text", "image", "audio"],
    });
  });

  it("fills a blank display name or one still equal to the model id", () => {
    const named = { ...metadata, displayName: "Model M" };
    expect(
      fillCodexCatalogModel(
        { model: "m", displayName: "" },
        named,
        CODEX_LEVELS,
      ).displayName,
    ).toBe("Model M");
    expect(
      fillCodexCatalogModel(
        { model: "m", displayName: "m" },
        named,
        CODEX_LEVELS,
      ).displayName,
    ).toBe("Model M");
    expect(
      fillCodexCatalogModel(
        { model: "m", displayName: "Custom" },
        named,
        CODEX_LEVELS,
      ).displayName,
    ).toBe("Custom");
  });
});

describe("fillClaudeStackModel", () => {
  it("fills the display name and the 1M flag", () => {
    expect(
      fillClaudeStackModel(
        { model: "m" },
        { displayName: "Model M", contextWindow: 1_000_000 },
      ),
    ).toEqual({ model: "m", displayName: "Model M", oneM: true });
  });

  it("keeps user values", () => {
    const row = { model: "m", displayName: "Custom", oneM: false };
    expect(
      fillClaudeStackModel(row, {
        displayName: "Model M",
        contextWindow: 1_000_000,
      }),
    ).toEqual(row);
  });
});

describe("fillOpenClawModel", () => {
  it("fills numbers and cost, and upgrades the default text-only input", () => {
    expect(
      fillOpenClawModel({ id: "m", name: "m", input: ["text"] }, metadata),
    ).toEqual({
      id: "m",
      name: "m",
      contextWindow: 262144,
      maxTokens: 32768,
      reasoning: true,
      input: ["text", "image"],
      cost: { input: 1, output: 4 },
      compat: {
        supportsReasoningEffort: true,
        supportedReasoningEfforts: ["max", "low", "turbo", "high"],
      },
    });
  });

  it("keeps user values and never downgrades capabilities", () => {
    const model = {
      id: "m",
      name: "m",
      contextWindow: 1000,
      maxTokens: 10,
      reasoning: true,
      input: ["text", "image"],
      cost: { input: 9, output: 9 },
      compat: { supportsReasoningEffort: false },
    };
    expect(
      fillOpenClawModel(model, {
        ...metadata,
        reasoning: false,
        inputModalities: ["text"],
      }),
    ).toEqual(model);
  });

  it("fills the display name and reasoning effort list", () => {
    expect(
      fillOpenClawModel(
        { id: "m", name: "m" },
        { displayName: "Model M", reasoningEfforts: ["low", "high"] },
      ),
    ).toMatchObject({
      name: "Model M",
      compat: {
        supportsReasoningEffort: true,
        supportedReasoningEfforts: ["low", "high"],
      },
    });
  });
});

describe("fillHermesModel", () => {
  it("fills context_length and supports_vision only when blank", () => {
    expect(fillHermesModel({ id: "m" }, metadata)).toEqual({
      id: "m",
      context_length: 262144,
      supports_vision: true,
    });
    expect(
      fillHermesModel(
        { id: "m", context_length: 1, supports_vision: true },
        metadata,
      ),
    ).toEqual({ id: "m", context_length: 1, supports_vision: true });
  });

  it("only fills supports_vision towards true and keeps an explicit false", () => {
    expect(fillHermesModel({ id: "m" }, { inputModalities: ["text"] })).toEqual(
      { id: "m" },
    );
    expect(
      fillHermesModel({ id: "m", supports_vision: false }, metadata),
    ).toEqual({ id: "m", context_length: 262144, supports_vision: false });
  });

  it("fills the display name when it is blank or still the model id", () => {
    const named = { ...metadata, displayName: "Model M" };
    expect(fillHermesModel({ id: "m" }, named).name).toBe("Model M");
    expect(fillHermesModel({ id: "m", name: "m" }, named).name).toBe("Model M");
    expect(fillHermesModel({ id: "m", name: "Custom" }, named).name).toBe(
      "Custom",
    );
  });
});

describe("fillOpenCodeModel", () => {
  it("fills missing limits, modalities and reasoning", () => {
    expect(fillOpenCodeModel({ name: "m" }, metadata)).toEqual({
      name: "m",
      limit: { context: 262144, output: 32768 },
      reasoning: true,
      modalities: { input: ["text", "image", "video"], output: ["text"] },
      cost: { input: 1, output: 4 },
      variants: {
        max: { reasoningEffort: "max" },
        low: { reasoningEffort: "low" },
        turbo: { reasoningEffort: "turbo" },
        high: { reasoningEffort: "high" },
      },
    });
  });

  it("only fills reasoning towards true and keeps an explicit value", () => {
    expect(fillOpenCodeModel({ name: "m" }, { reasoning: false })).toEqual({
      name: "m",
    });
    expect(
      fillOpenCodeModel({ name: "m", reasoning: false }, { reasoning: true }),
    ).toEqual({ name: "m", reasoning: false });
  });

  it("only fills the missing half of limit", () => {
    expect(
      fillOpenCodeModel(
        {
          name: "m",
          limit: { context: 1000 },
          modalities: { input: ["text"] },
        },
        metadata,
      ),
    ).toEqual({
      name: "m",
      limit: { context: 1000, output: 32768 },
      modalities: { input: ["text"] },
      reasoning: true,
      cost: { input: 1, output: 4 },
      variants: {
        max: { reasoningEffort: "max" },
        low: { reasoningEffort: "low" },
        turbo: { reasoningEffort: "turbo" },
        high: { reasoningEffort: "high" },
      },
    });
  });

  it("fills OpenCode cost and variants for the selected provider package", () => {
    expect(
      fillOpenCodeModel({ name: "m" }, metadata, {
        npm: "@ai-sdk/anthropic",
      }),
    ).toMatchObject({
      cost: { input: 1, output: 4 },
      variants: {
        low: { effort: "low" },
        high: { effort: "high" },
      },
    });
    expect(
      fillOpenCodeModel({ name: "m" }, metadata, { npm: "@ai-sdk/google" }),
    ).toMatchObject({
      variants: {
        low: {
          thinkingConfig: { includeThoughts: true, thinkingLevel: "low" },
        },
      },
    });
    expect(
      fillOpenCodeModel({ name: "m" }, metadata, {
        npm: "@ai-sdk/amazon-bedrock",
      }),
    ).not.toHaveProperty("variants");
  });

  it("skips none/off variants for Anthropic and Google packages", () => {
    const withOff = {
      ...metadata,
      reasoningEfforts: ["none", "off", "high"],
    };
    expect(
      fillOpenCodeModel({ name: "m" }, withOff, { npm: "@ai-sdk/google" }),
    ).toMatchObject({
      variants: {
        high: {
          thinkingConfig: { includeThoughts: true, thinkingLevel: "high" },
        },
      },
    });
    expect(
      fillOpenCodeModel({ name: "m" }, withOff, {
        npm: "@ai-sdk/anthropic",
      }),
    ).toMatchObject({ variants: { high: { effort: "high" } } });
    // 未知包按 OpenAI 兼容处理，none 是合法档位。
    expect(fillOpenCodeModel({ name: "m" }, withOff)).toMatchObject({
      variants: { none: { reasoningEffort: "none" } },
    });
  });

  it("keeps user cost and variants, and skips them for the DSH dialect", () => {
    const model = {
      name: "m",
      cost: { input: 9, output: 9 },
      variants: { fast: { disabled: true } },
    };
    expect(fillOpenCodeModel(model, metadata)).toEqual({
      ...model,
      limit: { context: 262144, output: 32768 },
      modalities: { input: ["text", "image", "video"], output: ["text"] },
      reasoning: true,
    });
    expect(
      fillOpenCodeModel({ name: "m" }, metadata, { dialect: "dsh" }),
    ).not.toHaveProperty("cost");
    expect(
      fillOpenCodeModel({ name: "m" }, metadata, { dialect: "dsh" }),
    ).not.toHaveProperty("variants");
  });

  it("fills DSH reasoningEfforts instead of OpenCode variants", () => {
    expect(
      fillOpenCodeModel(
        { name: "m" },
        {
          ...metadata,
          reasoningEfforts: ["none", "low", "high"],
        },
        { dialect: "dsh" },
      ),
    ).toMatchObject({
      reasoning: true,
      reasoningEfforts: { off: "none", low: "low", high: "high" },
    });
  });

  it("does not offer an off level when the model cannot disable thinking", () => {
    expect(
      fillOpenCodeModel(
        { name: "m" },
        { ...metadata, reasoningEfforts: ["low", "high"] },
        { dialect: "dsh" },
      ).reasoningEfforts,
    ).toEqual({ low: "low", high: "high" });
  });

  it("writes MiniMax Code effort options instead of OpenCode variants", () => {
    expect(
      fillOpenCodeModel(
        { name: "m" },
        { ...metadata, reasoningEfforts: ["none", "low", "high"] },
        { dialect: "mcode" },
      ),
    ).toMatchObject({
      reasoning: true,
      thinking: { effortOptions: ["low", "high"] },
    });
    expect(
      fillOpenCodeModel({ name: "m" }, metadata, { dialect: "mcode" }),
    ).not.toHaveProperty("variants");
  });

  it("fills the display name when it is blank or still the model id", () => {
    const named = { ...metadata, displayName: "Model M" };
    expect(fillOpenCodeModel({ name: "" }, named, { modelId: "m" }).name).toBe(
      "Model M",
    );
    expect(fillOpenCodeModel({ name: "m" }, named, { modelId: "m" }).name).toBe(
      "Model M",
    );
    expect(
      fillOpenCodeModel({ name: "Custom" }, named, { modelId: "m" }).name,
    ).toBe("Custom");
  });

  it("leaves the model untouched when nothing is known", () => {
    expect(fillOpenCodeModel({ name: "m" }, {})).toEqual({ name: "m" });
  });
});

describe("fillKimiModel", () => {
  it("replaces a placeholder window and adds supported capabilities", () => {
    expect(
      fillKimiModel(
        { model: "m", max_context_size: 1, capabilities: ["tool_use"] },
        metadata,
        { replaceContext: true },
      ),
    ).toEqual({
      model: "m",
      max_context_size: 262144,
      capabilities: ["tool_use", "image_in", "thinking"],
    });
  });

  it("keeps a window the user set and never removes capabilities", () => {
    const model = {
      model: "m",
      max_context_size: 1000,
      capabilities: ["thinking", "video_in"],
    };
    expect(
      fillKimiModel(
        model,
        { contextWindow: 9, inputModalities: ["text"], reasoning: false },
        { replaceContext: false },
      ),
    ).toEqual(model);
  });

  it("fills display_name when it is blank or still the model id", () => {
    const named = { ...metadata, displayName: "Model M" };
    expect(
      fillKimiModel({ model: "m", max_context_size: 1 }, named, {
        replaceContext: true,
      }).display_name,
    ).toBe("Model M");
    expect(
      fillKimiModel(
        { model: "m", max_context_size: 1, display_name: "m" },
        named,
        { replaceContext: true },
      ).display_name,
    ).toBe("Model M");
    expect(
      fillKimiModel(
        { model: "m", max_context_size: 1, display_name: "Custom" },
        named,
        { replaceContext: true },
      ).display_name,
    ).toBe("Custom");
  });
});

describe("piThinkingLevelMapFromEfforts", () => {
  it("follows Pi's own models.dev rule", () => {
    expect(piThinkingLevelMapFromEfforts(["high", "max"])).toEqual({
      off: null,
      minimal: null,
      low: null,
      medium: null,
      high: "high",
      xhigh: null,
      max: "max",
    });
    expect(piThinkingLevelMapFromEfforts(["none", "low"])).toMatchObject({
      off: "none",
      low: "low",
      high: null,
    });
  });

  it("generates nothing without a Pi level", () => {
    expect(piThinkingLevelMapFromEfforts(undefined)).toBeUndefined();
    expect(piThinkingLevelMapFromEfforts(["default"])).toBeUndefined();
  });
});

describe("restrictPiThinkingToEfforts", () => {
  it("hides preset levels the gateway does not declare", () => {
    expect(
      restrictPiThinkingToEfforts(
        { off: "none", low: "low", medium: "medium", high: "high", max: "max" },
        ["low", "high"],
      ),
    ).toEqual({
      off: null,
      low: "low",
      medium: null,
      high: "high",
      max: null,
    });
  });

  it("matches preset values case-insensitively", () => {
    expect(
      restrictPiThinkingToEfforts(
        { off: null, low: "LOW", medium: null, high: "HIGH" },
        ["low", "high"],
      ),
    ).toEqual({ off: null, low: "LOW", medium: null, high: "HIGH" });
  });
});

describe("piSendsReasoningEffort", () => {
  const base = {
    api: "openai-completions",
    baseUrl: "https://relay.example.com/v1",
    providerId: "relay",
    compat: {},
  };

  it("accepts Responses and plain Chat Completions endpoints", () => {
    expect(piSendsReasoningEffort({ ...base, api: "openai-responses" })).toBe(
      true,
    );
    expect(piSendsReasoningEffort(base)).toBe(true);
  });

  it("accepts Pi's native Mistral protocol", () => {
    expect(
      piSendsReasoningEffort({
        ...base,
        api: "mistral-conversations",
        baseUrl: "https://api.mistral.ai",
      }),
    ).toBe(true);
  });

  it("rejects protocols and endpoints with their own thinking format", () => {
    expect(piSendsReasoningEffort({ ...base, api: "anthropic-messages" })).toBe(
      false,
    );
    for (const baseUrl of [
      "https://api.deepseek.com",
      "https://open.bigmodel.cn/api/paas/v4",
      "https://openrouter.ai/api/v1",
      "https://api.moonshot.cn/v1",
    ]) {
      expect(piSendsReasoningEffort({ ...base, baseUrl })).toBe(false);
    }
    expect(piSendsReasoningEffort({ ...base, providerId: "zai" })).toBe(false);
  });

  it("lets explicit compat override the detection", () => {
    expect(
      piSendsReasoningEffort({
        ...base,
        baseUrl: "https://api.deepseek.com",
        compat: { thinkingFormat: "openai" },
      }),
    ).toBe(true);
    expect(
      piSendsReasoningEffort({
        ...base,
        compat: { supportsReasoningEffort: false },
      }),
    ).toBe(false);
  });
});

describe("piPresetThinkingFor", () => {
  const piThinking = {
    thinkingLevelMap: { low: "low", high: "high" },
    api: "openai-completions",
    baseUrl: "https://api.moonshot.cn/v1",
    compat: { supportsReasoningEffort: true, thinkingFormat: "openai" },
  };
  const effective = {
    api: "openai-completions",
    baseUrl: "https://api.moonshot.cn/v1",
    providerId: "my-moonshot",
    compat: {},
  };

  it("returns the map with the compat it still needs", () => {
    expect(
      piPresetThinkingFor(piThinking, {
        ...effective,
        compat: { thinkingFormat: "openai" },
      }),
    ).toEqual({
      map: { low: "low", high: "high" },
      missingCompat: { supportsReasoningEffort: true },
    });
  });

  it("skips the map under another protocol or conflicting compat", () => {
    expect(
      piPresetThinkingFor(piThinking, {
        ...effective,
        api: "anthropic-messages",
      }),
    ).toBeNull();
    expect(
      piPresetThinkingFor(piThinking, {
        ...effective,
        compat: { supportsReasoningEffort: false },
      }),
    ).toBeNull();
    expect(piPresetThinkingFor(undefined, effective)).toBeNull();
  });

  it("checks the behavior a preset relies on through Pi's own detection", () => {
    // OpenCode Go 的预设没写 compat，靠 Pi 按地址探测出会发 reasoning_effort。
    const relying = {
      thinkingLevelMap: { high: "high", max: "max" },
      api: "openai-completions",
      baseUrl: "https://opencode.ai/zen/go/v1",
    };
    const goEndpoint = {
      ...effective,
      baseUrl: "https://opencode.ai/zen/go/v1",
    };
    expect(piPresetThinkingFor(relying, goEndpoint)?.map).toEqual({
      high: "high",
      max: "max",
    });
    expect(
      piPresetThinkingFor(relying, {
        ...goEndpoint,
        compat: { supportsReasoningEffort: false },
      }),
    ).toBeNull();
  });

  it("fills blank CodeBuddy token limits and only turns capabilities on", () => {
    expect(
      fillCodebuddyModel(
        { url: "https://e.example", maxOutputTokens: 4096 },
        metadata,
      ),
    ).toEqual({
      url: "https://e.example",
      maxInputTokens: 262144,
      maxOutputTokens: 4096,
      supportsImages: true,
      supportsReasoning: true,
    });
    expect(
      fillCodebuddyModel(
        { supportsImages: true, supportsReasoning: true },
        { reasoning: false, inputModalities: ["text"] },
      ),
    ).toEqual({ supportsImages: true, supportsReasoning: true });
  });
});

describe("fillWorkBuddyModel", () => {
  const url = "https://api.example.test/v1";
  const efforts = {
    reasoning: {
      supportedEfforts: ["low", "high", "max"],
      defaultEffort: "high",
      canDisableThinking: false,
    },
    thinkingLevelMap: {
      off: null,
      minimal: null,
      low: "low",
      medium: null,
      high: "high",
      xhigh: null,
      max: "max",
    },
  };

  it("fills blank limits and only turns capabilities on", () => {
    expect(
      fillWorkBuddyModel(
        { id: "m", supportsToolCall: true, supportsImages: false },
        metadata,
        url,
      ),
    ).toEqual({
      id: "m",
      supportsToolCall: true,
      supportsImages: true,
      supportsReasoning: true,
      maxInputTokens: 262144,
      maxOutputTokens: 32768,
      ...efforts,
    });
    expect(
      fillWorkBuddyModel(
        { id: "m", maxInputTokens: 1000, supportsReasoning: true },
        { reasoning: false, contextWindow: 2000 },
        url,
      ),
    ).toEqual({ id: "m", maxInputTokens: 1000, supportsReasoning: true });
  });

  it("derives effort levels only where they reach the upstream", () => {
    // Moonshot 不认 reasoning_effort（Pi 的探测规则），不列强度
    expect(
      fillWorkBuddyModel({ id: "m" }, metadata, "https://api.moonshot.cn/v1"),
    ).not.toHaveProperty("reasoning");
    // 已有的强度或映射不动
    const kept = {
      id: "m",
      supportsReasoning: true,
      thinkingLevelMap: { max: "max" },
    };
    expect(fillWorkBuddyModel(kept, metadata, url)).toEqual({
      ...kept,
      supportsImages: true,
      maxInputTokens: 262144,
      maxOutputTokens: 32768,
    });
  });
});
