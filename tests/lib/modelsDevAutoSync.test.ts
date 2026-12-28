import { beforeEach, describe, expect, it, vi } from "vitest";

const { getModelPricing, getModelsDevSyncConfig, recordModelsDevSyncResult } =
  vi.hoisted(() => ({
    getModelPricing: vi.fn(),
    getModelsDevSyncConfig: vi.fn(),
    recordModelsDevSyncResult: vi.fn(),
  }));

vi.mock("@/lib/api/usage", () => ({
  usageApi: {
    getModelPricing,
    getModelsDevSyncConfig,
    recordModelsDevSyncResult,
  },
}));

const invokeMock = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", () => ({
  invoke: invokeMock,
}));

import {
  MODELS_DEV_STARTUP_SYNC_INTERVAL_MS,
  syncModelsDevPricing,
} from "@/lib/modelsDevAutoSync";

const state = {
  configPath: "C:/Users/test/.cc-switch/model-pricing.json",
  config: {
    autoSyncEnabled: true,
    includeCommonModels: true,
    selectedModelKeys: ["relay/custom-model"],
    excludedCommonModelKeys: [],
    lastSyncAt: null,
    lastSyncError: null,
  },
};

describe("syncModelsDevPricing", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    getModelPricing.mockResolvedValue([]);
    recordModelsDevSyncResult.mockResolvedValue(2);
    invokeMock.mockImplementation(async (command: string) => {
      if (command !== "fetch_models_dev") {
        throw new Error(`Unexpected command: ${command}`);
      }
      return JSON.stringify({
        openai: {
          models: {
            "gpt-5": {
              name: "GPT-5",
              release_date: "2025-08-01",
              cost: { input: 1, output: 2 },
            },
          },
        },
        relay: {
          models: {
            "custom-model": {
              name: "Custom Model",
              release_date: "2025-07-01",
              cost: { input: 0.5, output: 1 },
            },
          },
        },
      });
    });
  });

  it("skips network access when automatic sync is disabled", async () => {
    getModelsDevSyncConfig.mockResolvedValue({
      ...state,
      config: { ...state.config, autoSyncEnabled: false },
    });

    const result = await syncModelsDevPricing();

    expect(result.skipped).toBe(true);
    expect(invokeMock).not.toHaveBeenCalled();
    expect(recordModelsDevSyncResult).not.toHaveBeenCalled();
  });

  it("skips startup network access when pricing synced within the interval", async () => {
    // Keep a meaningful margin inside the interval. A 1 ms margin races the
    // async mocked config lookup and makes this test depend on machine load.
    const lastSyncAt =
      Date.now() - MODELS_DEV_STARTUP_SYNC_INTERVAL_MS + 60_000;
    getModelsDevSyncConfig.mockResolvedValue({
      ...state,
      config: { ...state.config, lastSyncAt },
    });

    const result = await syncModelsDevPricing();

    expect(result).toEqual({
      skipped: true,
      selected: 0,
      imported: 0,
      changed: 0,
      syncedAt: lastSyncAt,
    });
    expect(invokeMock).not.toHaveBeenCalled();
    expect(recordModelsDevSyncResult).not.toHaveBeenCalled();
  });

  it("imports common and explicitly selected models in one batch", async () => {
    getModelsDevSyncConfig.mockResolvedValue(state);

    const result = await syncModelsDevPricing();

    expect(recordModelsDevSyncResult).toHaveBeenCalledTimes(1);
    expect(recordModelsDevSyncResult).toHaveBeenCalledWith(
      "models.dev",
      false,
      {
        status: "success",
        syncedAt: expect.any(Number),
        entries: [
          expect.objectContaining({
            modelId: "gpt-5",
            inputCostPerMillion: "1",
          }),
          expect.objectContaining({
            modelId: "custom-model",
            inputCostPerMillion: "0.5",
          }),
        ],
      },
    );
    expect(result).toMatchObject({
      skipped: false,
      selected: 2,
      imported: 2,
      changed: 2,
    });
    expect(invokeMock).toHaveBeenCalledWith("fetch_models_dev");
    expect(getModelPricing).not.toHaveBeenCalled();
  });

  it.each(["success", "failure"])(
    "skips a stale %s rejected during the write",
    async (status) => {
      getModelsDevSyncConfig.mockResolvedValue(state);
      if (status === "failure")
        invokeMock.mockRejectedValueOnce(new Error("offline"));
      recordModelsDevSyncResult.mockResolvedValueOnce(null);

      const result = await syncModelsDevPricing();

      expect(recordModelsDevSyncResult).toHaveBeenCalledTimes(1);
      expect(recordModelsDevSyncResult).toHaveBeenCalledWith(
        "models.dev",
        false,
        expect.objectContaining({ status }),
      );
      expect(result).toEqual({
        skipped: true,
        selected: 0,
        imported: 0,
        changed: 0,
        syncedAt: null,
      });
    },
  );

  it("stops a startup sync when automatic sync is disabled during download", async () => {
    getModelsDevSyncConfig.mockResolvedValueOnce(state).mockResolvedValueOnce({
      ...state,
      config: { ...state.config, autoSyncEnabled: false, lastSyncAt: 123 },
    });

    const result = await syncModelsDevPricing();

    expect(result).toEqual({
      skipped: true,
      selected: 0,
      imported: 0,
      changed: 0,
      syncedAt: 123,
    });
    expect(recordModelsDevSyncResult).not.toHaveBeenCalled();
  });

  it("uses the latest model selection after the download completes", async () => {
    getModelsDevSyncConfig.mockResolvedValueOnce(state).mockResolvedValueOnce({
      ...state,
      config: {
        ...state.config,
        includeCommonModels: false,
        selectedModelKeys: ["relay/custom-model"],
      },
    });

    await syncModelsDevPricing();

    expect(recordModelsDevSyncResult).toHaveBeenCalledWith(
      "models.dev",
      false,
      {
        status: "success",
        syncedAt: expect.any(Number),
        entries: [expect.objectContaining({ modelId: "custom-model" })],
      },
    );
  });

  it("uses the latest selection for a forced sync even when automatic sync is disabled", async () => {
    getModelsDevSyncConfig.mockResolvedValueOnce({
      ...state,
      config: {
        ...state.config,
        autoSyncEnabled: false,
        includeCommonModels: false,
        selectedModelKeys: ["relay/custom-model"],
        lastSyncAt: Date.now(),
      },
    });

    const result = await syncModelsDevPricing(state, true);

    expect(result.skipped).toBe(false);
    expect(recordModelsDevSyncResult).toHaveBeenCalledWith("models.dev", true, {
      status: "success",
      syncedAt: expect.any(Number),
      entries: [expect.objectContaining({ modelId: "custom-model" })],
    });
  });

  it("persists the last error without replacing the previous success time", async () => {
    const previous = { ...state, config: { ...state.config, lastSyncAt: 123 } };
    getModelsDevSyncConfig.mockResolvedValue(previous);
    invokeMock.mockRejectedValueOnce(new Error("offline"));

    await expect(syncModelsDevPricing()).rejects.toThrow("offline");
    expect(recordModelsDevSyncResult).toHaveBeenCalledWith(
      "models.dev",
      false,
      {
        status: "failure",
        error: "offline",
      },
    );
  });

  it("fetches and imports only modelinfo.dev when source is modelinfo.dev", async () => {
    const modelInfoState = {
      ...state,
      config: {
        ...state.config,
        source: "modelinfo.dev" as const,
        selectedModelKeys: ["modelinfo:relay/custom-info"],
      },
    };
    getModelsDevSyncConfig.mockResolvedValue(modelInfoState);
    getModelPricing.mockResolvedValue([
      {
        modelId: "glm-5",
        displayName: "GLM-5",
        inputCostPerMillion: "9",
        outputCostPerMillion: "9",
        cacheReadCostPerMillion: "0.2",
        cacheCreationCostPerMillion: "0.3",
      },
    ]);
    invokeMock.mockImplementation(async (command: string) => {
      if (command !== "fetch_modelinfo_dev") {
        throw new Error(`Unexpected command: ${command}`);
      }
      return {
        vendors: JSON.stringify({
          object: "list",
          data: [{ id: "zhipu", name: "Zhipu AI" }],
        }),
        models: JSON.stringify({
          object: "list",
          data: [
            {
              id: "glm-5",
              owned_by: "zhipu",
              name: "GLM-5",
              api: { types: ["chat"] },
              modalities: { output: ["text"] },
              info: { status: "active", release_date: "2026-02-12" },
              prices: [
                { currency: "USD", unit: "1M_tokens", input: 1, output: 3.2 },
              ],
            },
            {
              id: "custom-info",
              owned_by: "relay",
              name: "Custom Info",
              api: { types: ["chat"] },
              modalities: { output: ["text"] },
              info: { status: "active", release_date: "2026-01-01" },
              prices: [
                { currency: "USD", unit: "1M_tokens", input: 0.4, output: 0.8 },
              ],
            },
          ],
        }),
      };
    });

    const result = await syncModelsDevPricing();

    expect(invokeMock).toHaveBeenCalledTimes(1);
    expect(invokeMock).toHaveBeenCalledWith("fetch_modelinfo_dev");
    expect(recordModelsDevSyncResult).toHaveBeenCalledWith(
      "modelinfo.dev",
      false,
      {
        status: "success",
        syncedAt: expect.any(Number),
        entries: [
          expect.objectContaining({
            modelId: "glm-5",
            inputCostPerMillion: "1",
            // 数据源没公布缓存价：沿用已有的
            cacheReadCostPerMillion: "0.2",
            cacheCreationCostPerMillion: "0.3",
          }),
          expect.objectContaining({
            modelId: "custom-info",
            inputCostPerMillion: "0.4",
          }),
        ],
      },
    );
    expect(result).toMatchObject({ skipped: false, selected: 2, imported: 2 });
  });

  it("aborts startup sync if the user switches source while downloading", async () => {
    getModelsDevSyncConfig.mockResolvedValueOnce(state).mockResolvedValueOnce({
      ...state,
      config: {
        ...state.config,
        source: "modelinfo.dev",
        lastSyncAt: 999,
      },
    });

    const result = await syncModelsDevPricing();

    expect(result).toEqual({
      skipped: true,
      selected: 0,
      imported: 0,
      changed: 0,
      syncedAt: 999,
    });
    expect(recordModelsDevSyncResult).not.toHaveBeenCalled();
  });

  it("ignores a failed download if the user switched source in the meantime", async () => {
    getModelsDevSyncConfig.mockResolvedValueOnce(state).mockResolvedValueOnce({
      ...state,
      config: {
        ...state.config,
        source: "modelinfo.dev",
        lastSyncAt: 888,
      },
    });
    invokeMock.mockRejectedValueOnce(new Error("offline"));

    const result = await syncModelsDevPricing();

    expect(result).toEqual({
      skipped: true,
      selected: 0,
      imported: 0,
      changed: 0,
      syncedAt: 888,
    });
    expect(recordModelsDevSyncResult).not.toHaveBeenCalled();
  });
});
