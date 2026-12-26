import { renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { http, HttpResponse } from "msw";
import type { ReactNode } from "react";
import { describe, expect, it, vi } from "vitest";

import { useModelMetadataFill } from "@/hooks/useModelMetadataFill";
import { modelsDevQueryOptions } from "@/lib/modelsDev";
import {
  MODELS_DEV_SYNC_CONFIG_QUERY_KEY,
  pricingSyncConfigQueryOptions,
} from "@/lib/modelsDevAutoSync";
import type { PresetModelSource } from "@/lib/modelMetadata";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";

const toastInfo = vi.hoisted(() => vi.fn());
vi.mock("sonner", () => ({ toast: { info: toastInfo } }));

const presets = (): PresetModelSource[] => [
  {
    baseUrl: "https://api.example.com/v1",
    models: new Map([
      ["model-x", { contextWindow: 500000 }],
      ["model-y", { contextWindow: 1000 }],
    ]),
  },
];

const renderFill = (
  input:
    | QueryClient
    | {
        baseUrl?: string;
        fetchedModels?: Parameters<
          typeof useModelMetadataFill
        >[0]["fetchedModels"];
        fetchedFrom?: string;
      } = {},
) => {
  const options = input instanceof QueryClient ? {} : input;
  const client = input instanceof QueryClient ? input : createTestQueryClient();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  return renderHook(
    () =>
      useModelMetadataFill({
        baseUrl: options.baseUrl ?? "https://api.example.com/v1",
        presets,
        prefetch: false,
        fetchedModels: options.fetchedModels,
        fetchedFrom: options.fetchedFrom,
      }),
    { wrapper },
  );
};

describe("useModelMetadataFill", () => {
  it("applies preset values at once and models.dev values when they arrive", async () => {
    server.use(
      http.post("http://tauri.local/fetch_models_dev", () =>
        HttpResponse.json(
          JSON.stringify({
            example: {
              api: "https://api.example.com/v1",
              models: {
                "model-x": { limit: { context: 1000000, output: 64000 } },
              },
            },
          }),
        ),
      ),
    );
    const { result } = renderFill();
    const apply = vi.fn(() => true);

    result.current("model-x", apply);

    expect(apply).toHaveBeenCalledTimes(1);
    expect(apply).toHaveBeenCalledWith({
      contextWindow: 500000,
      sources: ["preset"],
    });
    await waitFor(() =>
      expect(apply).toHaveBeenLastCalledWith({
        contextWindow: 500000,
        maxOutputTokens: 64000,
        sources: ["preset", "models-dev"],
      }),
    );
  });

  it("keeps the source config cached while no one subscribes to it", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    try {
      const client = createTestQueryClient();
      await client.fetchQuery({
        ...pricingSyncConfigQueryOptions,
        queryFn: async () => ({
          configPath: "/x",
          config: {
            source: "models.dev" as const,
            autoSyncEnabled: true,
            includeCommonModels: true,
            selectedModelKeys: [],
            excludedCommonModelKeys: [],
            lastSyncAt: null,
            lastSyncError: null,
          },
        }),
      });
      vi.advanceTimersByTime(6 * 60 * 1000);
      expect(
        client.getQueryData(MODELS_DEV_SYNC_CONFIG_QUERY_KEY),
      ).toBeDefined();
    } finally {
      vi.useRealTimers();
    }
  });

  it("ignores metadata that arrives after a catalog switch", async () => {
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const started = vi.fn();
    server.use(
      http.post("http://tauri.local/fetch_models_dev", async () => {
        started();
        await gate;
        return HttpResponse.json(
          JSON.stringify({
            example: {
              api: "https://api.example.com/v1",
              models: {
                "model-x": { limit: { context: 1000000, output: 64000 } },
              },
            },
          }),
        );
      }),
    );
    const client = createTestQueryClient();
    client.setQueryData(MODELS_DEV_SYNC_CONFIG_QUERY_KEY, {
      config: { source: "models.dev" },
    });
    const { result } = renderFill(client);
    const apply = vi.fn(() => true);
    result.current("model-x", apply, { silent: true });
    await waitFor(() => expect(started).toHaveBeenCalled());
    client.setQueryData(MODELS_DEV_SYNC_CONFIG_QUERY_KEY, {
      config: { source: "modelinfo.dev" },
    });
    release();
    await waitFor(() =>
      expect(client.getQueryData(modelsDevQueryOptions.queryKey)).toBeDefined(),
    );
    expect(apply).toHaveBeenCalledTimes(1);
    expect(apply).toHaveBeenCalledWith({
      contextWindow: 500000,
      sources: ["preset"],
    });
  });

  it("looks a row up by its own address when it overrides the form's", () => {
    server.use(
      http.post("http://tauri.local/fetch_models_dev", () =>
        HttpResponse.error(),
      ),
    );
    const { result } = renderFill();
    const apply = vi.fn(() => true);

    result.current("model-x", apply, {
      baseUrl: "https://other.example.com/v1",
    });
    expect(apply).not.toHaveBeenCalled();
  });

  it("uses gateway metadata only when the list came from the same endpoint", () => {
    server.use(
      http.post("http://tauri.local/fetch_models_dev", () =>
        HttpResponse.error(),
      ),
    );
    const gatewayModels = [
      {
        id: "model-x",
        ownedBy: null,
        metadata: { meta: { models_dev: { limit: { context: 123456 } } } },
      },
    ];
    const applyFrom = (baseUrl: string, fetchedFrom: string) =>
      renderFill({ baseUrl, fetchedModels: gatewayModels, fetchedFrom });

    const matching = applyFrom(
      "https://api.example.com/v1",
      "https://api.example.com/v1",
    );
    const matchingApply = vi.fn(() => true);
    matching.result.current("model-x", matchingApply);
    expect(matchingApply).toHaveBeenCalledWith({
      contextWindow: 123456,
      sources: ["gateway"],
    });

    const mismatched = applyFrom(
      "https://api.example.com/v1",
      "https://api.example.com/v1",
    );
    const mismatchedApply = vi.fn(() => true);
    // 行单独指向别的地址时，不使用供应商级列表的元数据。
    mismatched.result.current("model-x", mismatchedApply, {
      baseUrl: "https://other.example.com/v1",
    });
    expect(mismatchedApply).not.toHaveBeenCalled();
  });

  it("treats a different port on the same host as another endpoint", () => {
    server.use(
      http.post("http://tauri.local/fetch_models_dev", () =>
        HttpResponse.error(),
      ),
    );
    const { result } = renderFill({
      baseUrl: "http://127.0.0.1:11434/v1",
      fetchedModels: [
        {
          id: "model-x",
          ownedBy: null,
          metadata: { meta: { models_dev: { limit: { context: 123456 } } } },
        },
      ],
      fetchedFrom: "http://127.0.0.1:8787/v1",
    });
    const apply = vi.fn(() => true);

    result.current("model-x", apply);
    expect(apply).not.toHaveBeenCalled();
  });

  it("keeps preset values and stays quiet when models.dev is unreachable", async () => {
    server.use(
      http.post("http://tauri.local/fetch_models_dev", () =>
        HttpResponse.error(),
      ),
    );
    const { result } = renderFill();
    const apply = vi.fn(() => true);

    result.current("unknown", apply);
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(apply).not.toHaveBeenCalled();
  });

  it("merges fills that changed something into one reminder", async () => {
    server.use(
      http.post("http://tauri.local/fetch_models_dev", () =>
        HttpResponse.error(),
      ),
    );
    toastInfo.mockClear();
    const { result } = renderFill();

    result.current("model-x", () => true);
    result.current("model-y", () => true);
    result.current("model-x", () => false);
    await waitFor(() => expect(toastInfo).toHaveBeenCalledTimes(1));
    expect(toastInfo).toHaveBeenCalledWith(
      "已补全 2 个模型的上下文等参数（来源：预设），请核对",
      { id: "model-metadata-filled" },
    );

    toastInfo.mockClear();
    result.current("model-y", () => false);
    await new Promise((resolve) => setTimeout(resolve, 80));
    expect(toastInfo).not.toHaveBeenCalled();
  });
  it("fills without a reminder when asked to stay silent", async () => {
    server.use(
      http.post("http://tauri.local/fetch_models_dev", () =>
        HttpResponse.error(),
      ),
    );
    toastInfo.mockClear();
    const { result } = renderFill();
    const apply = vi.fn(() => true);

    result.current("model-x", apply, { silent: true });
    expect(apply).toHaveBeenCalledTimes(1);
    await new Promise((resolve) => setTimeout(resolve, 80));
    expect(toastInfo).not.toHaveBeenCalled();
  });

  it("fetches only modelinfo.dev when the active catalog source is modelinfo.dev", async () => {
    let calledModelsDev = false;
    let calledModelInfoDev = false;
    server.use(
      http.post("http://tauri.local/get_models_dev_sync_config", () =>
        HttpResponse.json({
          configPath: "/x",
          config: {
            source: "modelinfo.dev",
            autoSyncEnabled: true,
            includeCommonModels: true,
            selectedModelKeys: [],
            excludedCommonModelKeys: [],
            lastSyncAt: null,
            lastSyncError: null,
          },
        }),
      ),
      http.post("http://tauri.local/fetch_models_dev", () => {
        calledModelsDev = true;
        return HttpResponse.error();
      }),
      http.post("http://tauri.local/fetch_modelinfo_dev", () => {
        calledModelInfoDev = true;
        return HttpResponse.json({
          models: JSON.stringify({
            object: "list",
            data: [
              {
                id: "model-x",
                owned_by: "example",
                limits: { context: 1000000, output: 64000 },
                info: { status: "active" },
              },
            ],
          }),
          vendors: null,
        });
      }),
    );

    toastInfo.mockClear();
    const { result } = renderFill();
    const apply = vi.fn(() => true);

    result.current("model-x", apply);

    await waitFor(() =>
      expect(apply).toHaveBeenLastCalledWith({
        contextWindow: 500000,
        maxOutputTokens: 64000,
        sources: ["preset", "modelinfo-dev"],
      }),
    );
    await waitFor(() => expect(toastInfo).toHaveBeenCalledTimes(1));
    expect(toastInfo).toHaveBeenCalledWith(
      "已补全 model-x 的上下文等参数（来源：预设和 modelinfo.dev），请核对",
      { id: "model-metadata-filled" },
    );
    expect(calledModelInfoDev).toBe(true);
    expect(calledModelsDev).toBe(false);
  });

  it("does not leak pre-cached models.dev metadata before sync config loads when source is modelinfo.dev", async () => {
    server.use(
      http.post("http://tauri.local/get_models_dev_sync_config", () =>
        HttpResponse.json({
          configPath: "/x",
          config: {
            source: "modelinfo.dev",
            autoSyncEnabled: true,
            includeCommonModels: true,
            selectedModelKeys: [],
            excludedCommonModelKeys: [],
            lastSyncAt: null,
            lastSyncError: null,
          },
        }),
      ),
      http.post("http://tauri.local/fetch_modelinfo_dev", () =>
        HttpResponse.json({
          models: JSON.stringify({
            object: "list",
            data: [
              {
                id: "model-x",
                owned_by: "example",
                limits: { context: 1000000, output: 128000 },
                info: { status: "active" },
              },
            ],
          }),
          vendors: null,
        }),
      ),
    );

    const client = createTestQueryClient();
    client.setQueryData(modelsDevQueryOptions.queryKey, {
      example: {
        api: "https://api.example.com/v1",
        models: {
          "model-x": { limit: { context: 1000000, output: 32000 } },
        },
      },
    });
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(
      () =>
        useModelMetadataFill({
          baseUrl: "https://api.example.com/v1",
          presets,
          prefetch: false,
        }),
      { wrapper },
    );

    const apply = vi.fn(() => true);
    result.current("model-x", apply);

    // 同步阶段未拿到 sync config，只能用预设，不能泄漏已缓存的 models.dev
    expect(apply).toHaveBeenCalledTimes(1);
    expect(apply).toHaveBeenCalledWith({
      contextWindow: 500000,
      sources: ["preset"],
    });

    await waitFor(() =>
      expect(apply).toHaveBeenLastCalledWith({
        contextWindow: 500000,
        maxOutputTokens: 128000,
        sources: ["preset", "modelinfo-dev"],
      }),
    );
    for (const call of apply.mock.calls as unknown[][]) {
      const arg = call[0] as { sources?: string[] } | undefined;
      expect(arg?.sources).not.toContain("models-dev");
    }
  });
});
