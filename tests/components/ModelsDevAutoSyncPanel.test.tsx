import { QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { createTestQueryClient } from "../utils/testQueryClient";

const {
  getModelsDevSyncConfig,
  saveModelsDevSyncConfig,
  getModelPricing,
  openAppConfigFolder,
  syncModelsDevPricing,
} = vi.hoisted(() => ({
  getModelsDevSyncConfig: vi.fn(),
  saveModelsDevSyncConfig: vi.fn(),
  getModelPricing: vi.fn(),
  openAppConfigFolder: vi.fn(),
  syncModelsDevPricing: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (
      key: string,
      options?: { count?: number; status?: string; source?: string },
    ) =>
      options?.count != null
        ? `${key}:${options.count}`
        : options?.source != null && options?.status != null
          ? `${key}:${options.source}:${options.status}`
          : options?.source != null
            ? `${key}:${options.source}`
            : options?.status != null
              ? `${key}:${options.status}`
              : key,
    i18n: { resolvedLanguage: "en" },
  }),
}));

vi.mock("sonner", () => ({
  toast: { success: vi.fn(), error: vi.fn() },
}));

vi.mock("@/lib/api/usage", () => ({
  usageApi: {
    getModelsDevSyncConfig,
    saveModelsDevSyncConfig,
    getModelPricing,
  },
}));

vi.mock("@/lib/api/settings", () => ({
  settingsApi: { openAppConfigFolder },
}));

vi.mock("@/lib/modelsDevAutoSync", () => ({
  MODELS_DEV_SYNC_CONFIG_QUERY_KEY: ["models-dev-sync-config"],
  pricingSyncConfigQueryOptions: {
    queryKey: ["models-dev-sync-config"],
    queryFn: getModelsDevSyncConfig,
    staleTime: Number.POSITIVE_INFINITY,
  },
  syncModelsDevPricing,
}));

const invokeMock = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", () => ({
  invoke: invokeMock,
}));

import { ModelsDevAutoSyncPanel } from "@/components/usage/ModelsDevAutoSyncPanel";

const state = {
  configPath: "C:/Users/test/.cc-switch/model-pricing.json",
  config: {
    source: "models.dev" as const,
    autoSyncEnabled: false,
    includeCommonModels: true,
    selectedModelKeys: [],
    excludedCommonModelKeys: [],
    lastSyncAt: null,
    lastSyncError: null,
  },
};

function renderPanel() {
  const client = createTestQueryClient();
  return render(
    <QueryClientProvider client={client}>
      <ModelsDevAutoSyncPanel />
    </QueryClientProvider>,
  );
}

describe("ModelsDevAutoSyncPanel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    // jsdom has no scrollIntoView, which the open Radix Select calls.
    Element.prototype.scrollIntoView = vi.fn();
    getModelsDevSyncConfig.mockResolvedValue(state);
    saveModelsDevSyncConfig.mockResolvedValue(undefined);
    getModelPricing.mockResolvedValue([]);
    openAppConfigFolder.mockResolvedValue(undefined);
    syncModelsDevPricing.mockResolvedValue({
      skipped: false,
      selected: 2,
      imported: 2,
      changed: 1,
      syncedAt: Date.now(),
    });
    invokeMock.mockImplementation(async (command: string) => {
      if (command !== "fetch_models_dev") {
        throw new Error(`Unexpected command: ${command}`);
      }
      return JSON.stringify({
        openai: {
          name: "OpenAI",
          models: {
            "gpt-5": {
              name: "GPT-5",
              release_date: "2025-08-01",
              cost: { input: 1, output: 2 },
            },
          },
        },
        deepseek: {
          name: "DeepSeek",
          models: {
            "deepseek-chat": {
              name: "DeepSeek Chat",
              release_date: "2025-12-01",
              cost: { input: 0.3, output: 1.2 },
            },
          },
        },
      });
    });
  });

  it("loads automatic sync as disabled by default", async () => {
    const user = userEvent.setup();
    renderPanel();

    expect(
      await screen.findByText(
        "usage.pricing.modelsDevTitle:models.dev:usage.modelsDevAutoSync.disabled",
      ),
    ).toBeInTheDocument();
    expect(screen.getByRole("switch")).not.toBeChecked();
    // 本地定价文件路径在 ⋯ 菜单里
    await user.click(
      screen.getByRole("button", { name: "usage.pricing.moreActions" }),
    );
    expect(await screen.findByText(state.configPath)).toBeInTheDocument();
    expect(saveModelsDevSyncConfig).not.toHaveBeenCalled();
  });

  it("persists disabling without showing the overwrite warning", async () => {
    const enabledState = {
      ...state,
      config: { ...state.config, autoSyncEnabled: true },
    };
    getModelsDevSyncConfig.mockResolvedValue(enabledState);
    renderPanel();

    fireEvent.click(await screen.findByRole("switch"));
    await waitFor(() =>
      expect(saveModelsDevSyncConfig).toHaveBeenCalledWith({
        ...enabledState.config,
        autoSyncEnabled: false,
      }),
    );
    expect(
      screen.queryByText("usage.modelsDevAutoSync.enableConfirmTitle"),
    ).not.toBeInTheDocument();
  });

  it("warns about price overwrites before enabling automatic sync", async () => {
    renderPanel();

    fireEvent.click(await screen.findByRole("switch"));

    expect(saveModelsDevSyncConfig).not.toHaveBeenCalled();
    expect(
      await screen.findByText("usage.modelsDevAutoSync.enableConfirmTitle"),
    ).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", {
        name: "usage.modelsDevAutoSync.enableConfirmAction",
      }),
    );

    await waitFor(() =>
      expect(saveModelsDevSyncConfig).toHaveBeenCalledWith({
        ...state.config,
        autoSyncEnabled: true,
      }),
    );
  });

  it("keeps automatic sync disabled when the overwrite warning is cancelled", async () => {
    renderPanel();

    fireEvent.click(await screen.findByRole("switch"));
    fireEvent.click(
      await screen.findByRole("button", { name: "common.cancel" }),
    );

    expect(saveModelsDevSyncConfig).not.toHaveBeenCalled();
    expect(screen.getByRole("switch")).not.toBeChecked();
  });

  it("reloads the automatic sync config after reading the local pricing file", async () => {
    const initialState = {
      ...state,
      config: { ...state.config, autoSyncEnabled: true },
    };
    getModelsDevSyncConfig
      .mockResolvedValueOnce(initialState)
      .mockResolvedValue(state);
    const user = userEvent.setup();
    renderPanel();

    await user.click(
      await screen.findByRole("button", { name: "usage.pricing.moreActions" }),
    );
    await user.click(
      await screen.findByRole("menuitem", {
        name: "usage.modelsDevAutoSync.reloadLocalFile",
      }),
    );

    await waitFor(() =>
      expect(getModelsDevSyncConfig).toHaveBeenCalledTimes(2),
    );
    expect(getModelPricing).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(screen.getByRole("switch")).not.toBeChecked());
  });

  it("opens the searchable multi-select dialog with common models selected", async () => {
    renderPanel();
    fireEvent.click(
      await screen.findByRole("button", {
        name: "usage.modelsDevAutoSync.configure",
      }),
    );

    expect(
      await screen.findByText("usage.modelsDevAutoSync.configureTitle"),
    ).toBeInTheDocument();
    expect(await screen.findByText("GPT-5")).toBeInTheDocument();
    expect(screen.getByText("DeepSeek Chat")).toBeInTheDocument();
    expect(
      screen.getByText("usage.modelsDevAutoSync.selectedCount:2"),
    ).toBeInTheDocument();
    expect(
      screen.getAllByText("usage.modelsDevAutoSync.commonBadge"),
    ).toHaveLength(2);
  });

  it("switches pricing source via dropdown and loads modelinfo.dev exclusively", async () => {
    const user = userEvent.setup();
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
          ],
        }),
      };
    });

    renderPanel();

    const trigger = await screen.findByRole("combobox", {
      name: "usage.pricing.sourceLabel",
    });
    await user.click(trigger);
    await user.click(
      await screen.findByRole("option", { name: "modelinfo.dev" }),
    );

    await waitFor(() =>
      expect(saveModelsDevSyncConfig).toHaveBeenCalledWith({
        ...state.config,
        source: "modelinfo.dev",
        lastSyncAt: null,
        lastSyncError: null,
      }),
    );

    expect(
      await screen.findByText(
        "usage.pricing.modelsDevTitle:modelinfo.dev:usage.modelsDevAutoSync.disabled",
      ),
    ).toBeInTheDocument();

    await user.click(
      screen.getByRole("button", { name: "usage.modelsDevAutoSync.configure" }),
    );
    expect(await screen.findByText("GLM-5")).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith("fetch_modelinfo_dev");
    expect(invokeMock).not.toHaveBeenCalledWith("fetch_models_dev");
  });

  it("preserves the other source's saved selections when configuring the active source", async () => {
    const user = userEvent.setup();
    getModelsDevSyncConfig.mockResolvedValue({
      ...state,
      config: {
        ...state.config,
        source: "modelinfo.dev",
        includeCommonModels: false,
        selectedModelKeys: ["openai/gpt-5", "modelinfo:zhipu/glm-5"],
        excludedCommonModelKeys: ["openai/gpt-4o"],
      },
    });
    invokeMock.mockImplementation(async (command: string) => {
      if (command !== "fetch_modelinfo_dev") {
        throw new Error(`Unexpected command: ${command}`);
      }
      return {
        vendors: JSON.stringify({ object: "list", data: [] }),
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
          ],
        }),
      };
    });

    renderPanel();
    await user.click(
      await screen.findByRole("button", {
        name: "usage.modelsDevAutoSync.configure",
      }),
    );
    expect(await screen.findByText("GLM-5")).toBeInTheDocument();
    expect(
      screen.getByText("usage.modelsDevAutoSync.selectedCount:1"),
    ).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "common.save" }));
    await waitFor(() =>
      expect(saveModelsDevSyncConfig).toHaveBeenCalledWith(
        expect.objectContaining({
          source: "modelinfo.dev",
          selectedModelKeys: ["modelinfo:zhipu/glm-5", "openai/gpt-5"],
          excludedCommonModelKeys: ["openai/gpt-4o"],
        }),
      ),
    );
  });

  it("shows a model excluded under the other source as not selected", async () => {
    const user = userEvent.setup();
    getModelsDevSyncConfig.mockResolvedValue({
      ...state,
      config: {
        ...state.config,
        excludedCommonModelKeys: ["modelinfo:deepseek/deepseek-chat"],
      },
    });
    renderPanel();
    await user.click(
      await screen.findByRole("button", {
        name: "usage.modelsDevAutoSync.configure",
      }),
    );
    const row = await screen.findByRole("button", { name: /DeepSeek Chat/ });
    expect(row).toHaveAttribute("aria-pressed", "false");

    // 重新勾选只作用于当前数据源，另一家的排除记录保留
    await user.click(row);
    expect(row).toHaveAttribute("aria-pressed", "true");
    await user.click(screen.getByRole("button", { name: "common.save" }));
    await waitFor(() =>
      expect(saveModelsDevSyncConfig).toHaveBeenCalledWith(
        expect.objectContaining({
          selectedModelKeys: ["deepseek/deepseek-chat"],
          excludedCommonModelKeys: ["modelinfo:deepseek/deepseek-chat"],
        }),
      ),
    );
  });

  it.each([
    ["models.dev", 0],
    ["modelinfo.dev", 1],
  ])("credits ModelInfo only when %s is active", async (source, count) => {
    getModelsDevSyncConfig.mockResolvedValue({
      ...state,
      config: { ...state.config, source },
    });
    renderPanel();
    await screen.findByRole("switch");
    expect(
      screen.queryAllByText("usage.pricing.modelInfoAttribution"),
    ).toHaveLength(count);
  });
});
