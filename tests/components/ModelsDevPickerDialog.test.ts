import { describe, expect, it } from "vitest";

import { parseModelInfoDevPayload } from "@/lib/modelInfoDev";
import { normalizeModelsDevModelId } from "@/lib/modelsDev";
import {
  flattenModelInfoModels,
  flattenModels,
  formatPrice,
  formatPriceLabel,
  getCommonModelKeys,
  resolveModelsDevSelection,
  toModelPricing,
} from "@/lib/modelsDevPricing";

describe("normalizeModelsDevModelId", () => {
  it("keeps already-normalized ids unchanged", () => {
    expect(normalizeModelsDevModelId("claude-opus-4-5")).toBe(
      "claude-opus-4-5",
    );
  });

  it("strips the vendor prefix before the last slash", () => {
    expect(normalizeModelsDevModelId("z-ai/glm-4.7")).toBe("glm-4.7");
    expect(normalizeModelsDevModelId("clarifai/main/models/mm-poly-8b")).toBe(
      "mm-poly-8b",
    );
  });

  it("lowercases the id", () => {
    expect(normalizeModelsDevModelId("MiniMaxAI/MiniMax-M2.1")).toBe(
      "minimax-m2.1",
    );
  });

  it("truncates colon suffixes", () => {
    expect(normalizeModelsDevModelId("claude-sonnet-4-thinking:8192")).toBe(
      "claude-sonnet-4-thinking",
    );
  });

  it("maps @ to -", () => {
    expect(normalizeModelsDevModelId("claude-sonnet-4@20250514")).toBe(
      "claude-sonnet-4-20250514",
    );
  });

  it("strips the [1m] context marker", () => {
    expect(normalizeModelsDevModelId("claude-sonnet-4-5[1m]")).toBe(
      "claude-sonnet-4-5",
    );
  });

  it("combines all rules", () => {
    expect(normalizeModelsDevModelId("Vendor/Claude-Sonnet-4@2025:free")).toBe(
      "claude-sonnet-4-2025",
    );
  });
});

describe("formatPrice", () => {
  it("formats integers without a decimal point", () => {
    expect(formatPrice(5)).toBe("5");
    expect(formatPrice(25)).toBe("25");
  });

  it("trims trailing zeros", () => {
    expect(formatPrice(0.5)).toBe("0.5");
    expect(formatPrice(6.25)).toBe("6.25");
    expect(formatPrice(1.0395)).toBe("1.0395");
  });

  it("keeps up to six decimal places", () => {
    expect(formatPrice(0.000001)).toBe("0.000001");
    expect(formatPrice(0.0000004)).toBe("0");
  });

  it("returns 0 for zero, negative and non-finite values", () => {
    expect(formatPrice(0)).toBe("0");
    expect(formatPrice(-1)).toBe("0");
    expect(formatPrice(NaN)).toBe("0");
    expect(formatPrice(Infinity)).toBe("0");
  });

  it("never produces exponent notation", () => {
    // 后端 Decimal::from_str 不接受科学计数法
    expect(formatPrice(1e-8)).toBe("0");
    expect(formatPrice(1e21)).toBe("0");
    for (const value of [5, 0.5, 0.000123, 123456.789]) {
      expect(formatPrice(value)).toMatch(/^\d+(\.\d+)?$/);
    }
  });
});

describe("unpublished cache prices", () => {
  const modelInfoEntry = (cache_read: number | null) =>
    flattenModelInfoModels({
      vendors: {},
      models: [
        {
          id: "qwen4-max",
          owned_by: "alibaba",
          prices: [
            {
              currency: "USD",
              unit: "1M_tokens",
              input: 1.413,
              output: 4.24,
              cache_read,
              cache_write: null,
            },
          ],
        },
      ],
    });
  const current = [
    {
      modelId: "qwen4-max",
      displayName: "Qwen4 Max",
      inputCostPerMillion: "1.50",
      outputCostPerMillion: "4.50",
      cacheReadCostPerMillion: "0.075",
      cacheCreationCostPerMillion: "1.875",
    },
  ];

  it("keeps the stored cache prices while updating the published ones", () => {
    expect(toModelPricing(modelInfoEntry(null), current)).toEqual([
      expect.objectContaining({
        inputCostPerMillion: "1.413",
        outputCostPerMillion: "4.24",
        cacheReadCostPerMillion: "0.075",
        cacheCreationCostPerMillion: "1.875",
      }),
    ]);
  });

  it("writes 0 when the source says free or there is no stored row", () => {
    expect(toModelPricing(modelInfoEntry(0), current)[0]).toMatchObject({
      cacheReadCostPerMillion: "0",
    });
    expect(toModelPricing(modelInfoEntry(null))[0]).toMatchObject({
      cacheReadCostPerMillion: "0",
      cacheCreationCostPerMillion: "0",
    });
  });

  it("does not display an unpublished price as $0", () => {
    expect(formatPriceLabel(null)).toBe("—");
    expect(formatPriceLabel(0)).toBe("$0");
    expect(formatPriceLabel(0.075)).toBe("$0.075");
  });
});

describe("excluded common models", () => {
  const modelsDev = flattenModels({
    deepseek: {
      models: { "deepseek-v4-pro": { cost: { input: 0.66, output: 1.98 } } },
    },
  });
  const modelInfo = flattenModelInfoModels({
    vendors: {},
    models: [
      {
        id: "deepseek-v4-pro",
        owned_by: "deepseek",
        prices: [
          { currency: "USD", unit: "1M_tokens", input: 1.32, output: 3.96 },
        ],
      },
    ],
  });
  const config = {
    autoSyncEnabled: true,
    includeCommonModels: true,
    selectedModelKeys: [] as string[],
    excludedCommonModelKeys: [] as string[],
    lastSyncAt: null,
    lastSyncError: null,
  };

  it.each([
    ["models.dev", "deepseek/deepseek-v4-pro"],
    ["modelinfo.dev", "modelinfo:deepseek/deepseek-v4-pro"],
  ])("applies an exclusion made under %s to both sources", (_, key) => {
    const excluded = { ...config, excludedCommonModelKeys: [key] };
    expect(
      resolveModelsDevSelection(modelsDev, excluded, "models.dev"),
    ).toEqual([]);
    expect(
      resolveModelsDevSelection(modelInfo, excluded, "modelinfo.dev"),
    ).toEqual([]);
  });

  it("still syncs a model the user explicitly selected in the active source", () => {
    expect(
      resolveModelsDevSelection(
        modelInfo,
        {
          ...config,
          selectedModelKeys: ["modelinfo:deepseek/deepseek-v4-pro"],
          excludedCommonModelKeys: ["deepseek/deepseek-v4-pro"],
        },
        "modelinfo.dev",
      ),
    ).toHaveLength(1);
  });
});

describe("flattenModels", () => {
  it("flattens providers, fills defaults and sorts by release date desc", () => {
    const entries = flattenModels({
      acme: {
        id: "acme",
        name: "Acme AI",
        models: {
          "old-model": {
            id: "old-model",
            name: "Old Model",
            release_date: "2024-01-01",
            cost: { input: 1, output: 2 },
          },
          "new-model": {
            id: "new-model",
            name: "New Model",
            release_date: "2025-06-01",
            cost: { input: 3, output: 6, cache_read: 0.3, cache_write: 3.75 },
          },
          "free-model": {
            id: "free-model",
            name: "No Cost Model",
          },
        },
      },
      bare: {
        models: {
          "Vendor/Some-Model:free": {
            release_date: "2025-01",
            cost: { input: 0.1 },
          },
        },
      },
    });

    expect(entries.map((e) => e.key)).toEqual([
      "acme/new-model",
      "bare/Vendor/Some-Model:free",
      "acme/old-model",
    ]);

    const newModel = entries[0];
    expect(newModel.normalizedId).toBe("new-model");
    expect(newModel.cacheRead).toBe(0.3);
    expect(newModel.cacheWrite).toBe(3.75);

    // 没有 name 的 provider 用 id 兜底；缺失的成本字段补 0
    const bareModel = entries[1];
    expect(bareModel.providerName).toBe("bare");
    expect(bareModel.normalizedId).toBe("some-model");
    expect(bareModel.output).toBe(0);
    expect(bareModel.cacheRead).toBe(0);

    // 完全没有定价的模型被过滤
    expect(entries.some((e) => e.modelId === "free-model")).toBe(false);
  });

  it("filters deprecated and non-text output models while keeping multimodal input models", () => {
    const entries = flattenModels({
      acme: {
        models: {
          "multimodal-chat": {
            name: "Multimodal Chat",
            modalities: {
              input: ["text", "image", "audio", "video"],
              output: ["text"],
            },
            cost: { input: 1, output: 2 },
          },
          "legacy-chat": {
            status: "deprecated",
            modalities: { output: ["text"] },
            cost: { input: 1, output: 2 },
          },
          "speech-model": {
            modalities: { output: ["audio"] },
            cost: { input: 1, output: 2 },
          },
          "mixed-output-model": {
            modalities: { output: ["text", "audio"] },
            cost: { input: 1, output: 2 },
          },
          "movie-generator": {
            modalities: { output: ["video"] },
            cost: { input: 1, output: 2 },
          },
          "fallback-video-model": {
            cost: { input: 1, output: 2 },
          },
        },
      },
    });

    expect(entries.map((entry) => entry.modelId)).toEqual(["multimodal-chat"]);
  });

  it("selects a bounded canonical set of common model families", () => {
    const openAiModels = Object.fromEntries(
      Array.from({ length: 7 }, (_, index) => {
        const version = index + 1;
        return [
          `gpt-${version}`,
          {
            name: `GPT ${version}`,
            release_date: `2025-0${version}-01`,
            cost: { input: version, output: version * 2 },
          },
        ];
      }),
    );
    const entries = flattenModels({
      openai: {
        name: "OpenAI",
        models: {
          ...openAiModels,
          "gpt-image-1": {
            release_date: "2026-01-01",
            cost: { input: 1, output: 2 },
          },
        },
      },
      aggregator: {
        name: "Aggregator",
        models: {
          "gpt-7": {
            release_date: "2026-02-01",
            cost: { input: 9, output: 18 },
          },
        },
      },
      anthropic: {
        name: "Anthropic",
        models: {
          "claude-sonnet-5": {
            release_date: "2026-06-01",
            cost: { input: 3, output: 15 },
          },
        },
      },
      deepseek: {
        name: "DeepSeek",
        models: {
          "deepseek-chat": {
            release_date: "2025-12-01",
            cost: { input: 0.3, output: 1.2 },
          },
        },
      },
      xiaomi: {
        name: "Xiaomi",
        models: {
          "mimo-v2.5": {
            release_date: "2026-04-01",
            cost: { input: 0.2, output: 1 },
          },
          "mimo-v2.5-tts": {
            release_date: "2026-05-01",
            cost: { input: 0.1, output: 0.5 },
          },
        },
      },
      longcat: {
        name: "LongCat",
        models: {
          "LongCat-2.0": {
            release_date: "2026-03-01",
            cost: { input: 0.4, output: 1.6 },
          },
        },
      },
    });

    const common = getCommonModelKeys(entries);
    expect(common.has("openai/gpt-image-1")).toBe(false);
    expect(common.has("aggregator/gpt-7")).toBe(false);
    expect(common.has("openai/gpt-7")).toBe(true);
    expect(common.has("openai/gpt-1")).toBe(false);
    expect(common.has("anthropic/claude-sonnet-5")).toBe(true);
    expect(common.has("deepseek/deepseek-chat")).toBe(true);
    expect(common.has("xiaomi/mimo-v2.5")).toBe(true);
    expect(common.has("xiaomi/mimo-v2.5-tts")).toBe(false);
    expect(common.has("longcat/LongCat-2.0")).toBe(true);
  });

  it("keeps industry editions from using up a family's common slots", () => {
    const cost = { input: 1, output: 2 };
    const entries = flattenModels({
      openai: {
        models: {
          ...Object.fromEntries(
            Array.from({ length: 6 }, (_, index) => [
              `gpt-${index + 1}-healthcare`,
              { release_date: "2026-12-11", cost },
            ]),
          ),
          "gpt-6": { release_date: "2026-11-17", cost },
        },
      },
      zai: {
        models: {
          "glm-5-legal": { release_date: "2026-11-02", cost },
          "glm-5": { release_date: "2026-08-14", cost },
        },
      },
    });

    expect([...getCommonModelKeys(entries)].sort()).toEqual([
      "openai/gpt-6",
      "zai/glm-5",
    ]);

    // 手动勾选的仍然会同步
    const selected = resolveModelsDevSelection(entries, {
      autoSyncEnabled: true,
      includeCommonModels: true,
      selectedModelKeys: ["openai/gpt-1-healthcare"],
      excludedCommonModelKeys: [],
      lastSyncAt: null,
      lastSyncError: null,
    });
    expect(selected.map((entry) => entry.key)).toContain(
      "openai/gpt-1-healthcare",
    );
  });

  it("combines common and explicit selections and deduplicates normalized ids", () => {
    const entries = flattenModels({
      openai: {
        models: {
          "gpt-5": {
            name: "GPT-5 Official",
            release_date: "2025-08-01",
            cost: { input: 1, output: 2 },
          },
        },
      },
      relay: {
        models: {
          "vendor/GPT-5": {
            name: "GPT-5 Relay",
            release_date: "2025-07-01",
            cost: { input: 9, output: 18 },
          },
          "custom-model": {
            name: "Custom",
            release_date: "2025-06-01",
            cost: { input: 0.5, output: 1 },
          },
        },
      },
    });
    const selected = resolveModelsDevSelection(entries, {
      autoSyncEnabled: true,
      includeCommonModels: true,
      selectedModelKeys: ["relay/vendor/GPT-5", "relay/custom-model"],
      excludedCommonModelKeys: ["openai/gpt-5"],
      lastSyncAt: null,
      lastSyncError: null,
    });

    expect(selected.map((entry) => entry.key)).toEqual([
      "relay/vendor/GPT-5",
      "relay/custom-model",
    ]);

    const pricing = toModelPricing([
      entries.find((entry) => entry.key === "openai/gpt-5")!,
      entries.find((entry) => entry.key === "relay/vendor/GPT-5")!,
    ]);
    expect(pricing).toHaveLength(1);
    expect(pricing[0]).toMatchObject({
      modelId: "gpt-5",
      displayName: "GPT-5 Official",
      inputCostPerMillion: "1",
    });
  });
});

describe("flattenModelInfoModels", () => {
  it("extracts USD 1M_tokens pricing, maps vendor names, and filters retired/non-text models", () => {
    const entries = flattenModelInfoModels({
      vendors: {
        openai: { id: "openai", name: "OpenAI" },
        zhipu: { id: "zhipu", name: "Zhipu AI" },
      },
      models: [
        {
          id: "gpt-5",
          owned_by: "openai",
          name: "GPT-5",
          api: { types: ["chat", "responses"] },
          modalities: { input: ["text", "image"], output: ["text"] },
          info: { status: "active", release_date: "2026-08-01" },
          prices: [
            {
              currency: "USD",
              unit: "1M_tokens",
              input: 1.25,
              output: 10,
              cache_read: 0.125,
              cache_write: null,
            },
          ],
        },
        {
          id: "glm-5",
          owned_by: "zhipu",
          name: "GLM-5",
          api: { types: ["chat"] },
          modalities: { input: ["text"], output: ["text"] },
          info: { status: "active", release_date: "2026-02-12" },
          prices: [
            { currency: "CNY", unit: "1M_tokens", input: 4, output: 18 },
            {
              currency: "USD",
              unit: "1M_tokens",
              input: 1,
              output: 3.2,
              cache_read: 0.2,
            },
          ],
        },
        {
          id: "cny-only-model",
          owned_by: "zhipu",
          api: { types: ["chat"] },
          modalities: { output: ["text"] },
          info: { status: "active", release_date: "2026-09-01" },
          prices: [{ currency: "CNY", unit: "1M_tokens", input: 2, output: 6 }],
        },
        {
          id: "retired-model",
          owned_by: "openai",
          api: { types: ["chat"] },
          modalities: { output: ["text"] },
          info: { status: "retired", release_date: "2025-01-01" },
          prices: [{ currency: "USD", unit: "1M_tokens", input: 1, output: 2 }],
        },
        {
          id: "glm-ocr",
          owned_by: "zhipu",
          api: { types: ["ocr"] },
          modalities: { output: ["text"] },
          info: { status: "active", release_date: "2026-09-01" },
          prices: [
            { currency: "USD", unit: "1M_tokens", input: 0.1, output: 0.2 },
          ],
        },
        {
          id: "per-request-model",
          owned_by: "google",
          api: { types: ["generate"] },
          modalities: { output: ["text"] },
          info: { status: "active", release_date: "2026-09-01" },
          prices: [{ currency: "USD", unit: "request", input: 0.1 }],
        },
        {
          id: "score-output-model",
          owned_by: "google",
          api: { types: ["generate"] },
          modalities: { output: ["text", "score"] },
          info: { status: "active", release_date: "2026-09-01" },
          prices: [
            { currency: "USD", unit: "1M_tokens", input: 0.1, output: 0.2 },
          ],
        },
      ],
    });

    expect(entries.map((entry) => entry.key)).toEqual([
      "modelinfo:openai/gpt-5",
      "modelinfo:zhipu/glm-5",
    ]);
    expect(entries[0]).toMatchObject({
      providerId: "openai",
      providerName: "OpenAI",
      normalizedId: "gpt-5",
      input: 1.25,
      output: 10,
      cacheRead: 0.125,
      // null 是「没公布」，不能当成免费
      cacheWrite: null,
    });
    expect(entries[1]).toMatchObject({
      providerId: "zhipu",
      providerName: "Zhipu AI",
      input: 1,
      output: 3.2,
    });
  });

  it("uses modelinfo.dev vendor mapping for common model families", () => {
    const entries = flattenModelInfoModels({
      vendors: {},
      models: [
        {
          id: "longcat-2.0",
          owned_by: "meituan",
          api: { types: ["chat"] },
          modalities: { output: ["text"] },
          info: { status: "active", release_date: "2026-05-01" },
          prices: [
            { currency: "USD", unit: "1M_tokens", input: 0.75, output: 2.95 },
          ],
        },
        {
          id: "kimi-k3",
          owned_by: "moonshot",
          api: { types: ["chat"] },
          modalities: { output: ["text"] },
          info: { status: "active", release_date: "2026-05-01" },
          prices: [
            { currency: "USD", unit: "1M_tokens", input: 3, output: 15 },
          ],
        },
        {
          id: "minimax-m4",
          owned_by: "minimax",
          api: { types: ["chat"] },
          modalities: { output: ["text"] },
          info: { status: "active", release_date: "2026-05-01" },
          prices: [
            { currency: "USD", unit: "1M_tokens", input: 0.8, output: 3.1 },
          ],
        },
        {
          id: "glm-5.4",
          owned_by: "zhipu",
          api: { types: ["chat"] },
          modalities: { output: ["text"] },
          info: { status: "active", release_date: "2026-05-01" },
          prices: [
            { currency: "USD", unit: "1M_tokens", input: 1.4, output: 4.4 },
          ],
        },
      ],
    });

    const common = getCommonModelKeys(entries, "modelinfo.dev");
    expect(common).toEqual(
      new Set([
        "modelinfo:meituan/longcat-2.0",
        "modelinfo:moonshot/kimi-k3",
        "modelinfo:minimax/minimax-m4",
        "modelinfo:zhipu/glm-5.4",
      ]),
    );
    expect(getCommonModelKeys(entries, "models.dev").size).toBe(0);
  });

  it("throws when modelinfo.dev models payload lacks a data array", () => {
    expect(() =>
      parseModelInfoDevPayload({
        models: JSON.stringify({ error: "upstream error" }),
        vendors: null,
      }),
    ).toThrow(/missing data array/);
  });
});
