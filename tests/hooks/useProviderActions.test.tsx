import type { ReactNode } from "react";
import { renderHook, act } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { useProviderActions } from "@/hooks/useProviderActions";
import { desktopAppApi } from "@/lib/api/desktopApp";
import { setAutoRestartCodex } from "@/utils/codexAccountRestart";
import type { Provider, UsageScript } from "@/types";

const toastSuccessMock = vi.fn();
const toastErrorMock = vi.fn();
const toastInfoMock = vi.fn();
const toastWarningMock = vi.fn();

vi.mock("sonner", () => ({
  toast: {
    success: (...args: unknown[]) => toastSuccessMock(...args),
    error: (...args: unknown[]) => toastErrorMock(...args),
    info: (...args: unknown[]) => toastInfoMock(...args),
    warning: (...args: unknown[]) => toastWarningMock(...args),
  },
}));

const addProviderMutateAsync = vi.fn();
const updateProviderMutateAsync = vi.fn();
const deleteProviderMutateAsync = vi.fn();
const switchProviderMutateAsync = vi.fn();

const addProviderMutation = {
  mutateAsync: addProviderMutateAsync,
};
const updateProviderMutation = {
  mutateAsync: updateProviderMutateAsync,
};
const deleteProviderMutation = {
  mutateAsync: deleteProviderMutateAsync,
};
const switchProviderMutation = {
  mutateAsync: switchProviderMutateAsync,
};

const useAddProviderMutationMock = vi.fn(() => addProviderMutation);
const useUpdateProviderMutationMock = vi.fn(() => updateProviderMutation);
const useDeleteProviderMutationMock = vi.fn(() => deleteProviderMutation);
const useSwitchProviderMutationMock = vi.fn(() => switchProviderMutation);

vi.mock("@/lib/query", () => ({
  useAddProviderMutation: () => useAddProviderMutationMock(),
  useUpdateProviderMutation: () => useUpdateProviderMutationMock(),
  useDeleteProviderMutation: () => useDeleteProviderMutationMock(),
  useSwitchProviderMutation: () => useSwitchProviderMutationMock(),
}));

const providersApiUpdateMock = vi.fn();
const getCurrent = vi.fn();
const providersApiUpdateTrayMenuMock = vi.fn();
const piApiUpdateProviderUsageScriptMock = vi.fn();
const settingsApiGetMock = vi.fn();
const settingsApiApplyMock = vi.fn();
const openclawApiGetModelCatalogMock = vi.fn();
const openclawApiSetModelCatalogMock = vi.fn();
const openclawApiGetDefaultModelMock = vi.fn();
const openclawApiSetDefaultModelMock = vi.fn();
const openclawApiGetLiveProviderMock = vi.fn();

vi.mock("@/lib/api", () => ({
  piApi: {
    updateProviderUsageScript: (...args: unknown[]) =>
      piApiUpdateProviderUsageScriptMock(...args),
  },
  providersApi: {
    getCurrent: (app: string) => getCurrent(app),
    update: (...args: unknown[]) => providersApiUpdateMock(...args),
    updateTrayMenu: (...args: unknown[]) =>
      providersApiUpdateTrayMenuMock(...args),
  },
  settingsApi: {
    get: (...args: unknown[]) => settingsApiGetMock(...args),
    applyClaudePluginConfig: (...args: unknown[]) =>
      settingsApiApplyMock(...args),
  },
  openclawApi: {
    getModelCatalog: (...args: unknown[]) =>
      openclawApiGetModelCatalogMock(...args),
    setModelCatalog: (...args: unknown[]) =>
      openclawApiSetModelCatalogMock(...args),
    getDefaultModel: (...args: unknown[]) =>
      openclawApiGetDefaultModelMock(...args),
    setDefaultModel: (...args: unknown[]) =>
      openclawApiSetDefaultModelMock(...args),
    getLiveProvider: (...args: unknown[]) =>
      openclawApiGetLiveProviderMock(...args),
  },
}));

interface WrapperProps {
  children: ReactNode;
}

function createWrapper() {
  const queryClient = new QueryClient();

  const wrapper = ({ children }: WrapperProps) => (
    <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  );

  return { wrapper, queryClient };
}

function createProvider(overrides: Partial<Provider> = {}): Provider {
  return {
    id: "provider-1",
    name: "Test Provider",
    settingsConfig: {},
    category: "official",
    ...overrides,
  };
}

beforeEach(() => {
  getCurrent.mockReset();
  addProviderMutateAsync.mockReset();
  updateProviderMutateAsync.mockReset();
  deleteProviderMutateAsync.mockReset();
  switchProviderMutateAsync.mockReset();
  providersApiUpdateMock.mockReset();
  providersApiUpdateTrayMenuMock.mockReset();
  piApiUpdateProviderUsageScriptMock.mockReset();
  settingsApiGetMock.mockReset();
  settingsApiApplyMock.mockReset();
  openclawApiGetModelCatalogMock.mockReset();
  openclawApiSetModelCatalogMock.mockReset();
  openclawApiGetDefaultModelMock.mockReset();
  openclawApiSetDefaultModelMock.mockReset();
  openclawApiGetLiveProviderMock.mockReset();
  toastSuccessMock.mockReset();
  toastErrorMock.mockReset();
  toastInfoMock.mockReset();
  toastWarningMock.mockReset();

  useAddProviderMutationMock.mockClear();
  useUpdateProviderMutationMock.mockClear();
  useDeleteProviderMutationMock.mockClear();
  useSwitchProviderMutationMock.mockClear();
});

describe("useProviderActions", () => {
  it.each([
    { enabled: true, running: true, account: "b", expected: 1 },
    { enabled: false, running: true, account: "b", expected: 0 },
    { enabled: true, running: false, account: "b", expected: 0 },
    { enabled: true, running: true, account: "a", expected: 0 },
  ])(
    "restarts only a running desktop on an opted-in Codex account change ($enabled, $running, $account)",
    async ({ enabled, running, account, expected }) => {
      const ua = vi
        .spyOn(navigator, "userAgent", "get")
        .mockReturnValue("Windows");
      const status = vi.spyOn(desktopAppApi, "getStatus").mockResolvedValue({
        installed: true,
        supported: true,
        running,
      });
      const restart = vi.spyOn(desktopAppApi, "restart").mockResolvedValue();
      const card = (id: string, accountId: string) =>
        createProvider({
          id,
          settingsConfig: { auth: {} },
          meta: {
            authBinding: {
              source: "managed_account",
              authProvider: "codex_oauth",
              accountId,
            },
          },
        });
      try {
        setAutoRestartCodex(enabled);
        const { wrapper, queryClient } = createWrapper();
        queryClient.setQueryData(["providers", "codex"], {
          currentProviderId: "old",
          providers: { old: card("old", "a") },
        });
        getCurrent.mockResolvedValueOnce("old").mockResolvedValueOnce("new");
        switchProviderMutateAsync.mockResolvedValueOnce({ warnings: [] });
        const { result } = renderHook(() => useProviderActions("codex"), {
          wrapper,
        });
        await act(async () =>
          result.current.switchProvider(card("new", account)),
        );
        expect(switchProviderMutateAsync).toHaveBeenCalledWith("new");
        expect(restart).toHaveBeenCalledTimes(expected);
      } finally {
        setAutoRestartCodex(false);
        restart.mockRestore();
        status.mockRestore();
        ua.mockRestore();
      }
    },
  );

  it("enables the balance query when an 88API provider is added", async () => {
    addProviderMutateAsync.mockResolvedValueOnce(undefined);
    const { wrapper } = createWrapper();
    const providerInput = {
      name: "88API",
      settingsConfig: {
        env: {
          ANTHROPIC_BASE_URL: "https://api.88api.net",
          ANTHROPIC_AUTH_TOKEN: "sk-test",
        },
      },
    } as Omit<Provider, "id">;

    const { result } = renderHook(() => useProviderActions("claude"), {
      wrapper,
    });

    await act(async () => {
      await result.current.addProvider(providerInput);
    });

    expect(addProviderMutateAsync).toHaveBeenCalledWith(
      expect.objectContaining({
        meta: expect.objectContaining({
          usage_script: expect.objectContaining({
            enabled: true,
            templateType: "balance",
          }),
        }),
      }),
    );
  });

  it("should update tray menu when calling updateProvider", async () => {
    updateProviderMutateAsync.mockResolvedValueOnce(undefined);
    providersApiUpdateTrayMenuMock.mockResolvedValueOnce(true);
    const { wrapper } = createWrapper();
    const provider = createProvider();

    const { result } = renderHook(() => useProviderActions("claude"), {
      wrapper,
    });

    await act(async () => {
      await result.current.updateProvider(provider);
    });

    expect(updateProviderMutateAsync).toHaveBeenCalledWith({
      provider,
      originalId: undefined,
    });
    expect(providersApiUpdateTrayMenuMock).toHaveBeenCalledTimes(1);
  });

  it("should not request plugin sync when switching non-Claude provider", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce(undefined);
    const { wrapper } = createWrapper();
    const provider = createProvider({ category: "custom" });

    const { result } = renderHook(() => useProviderActions("codex"), {
      wrapper,
    });

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(switchProviderMutateAsync).toHaveBeenCalledWith(provider.id);
    expect(settingsApiGetMock).not.toHaveBeenCalled();
    expect(settingsApiApplyMock).not.toHaveBeenCalled();
    expect(toastSuccessMock).toHaveBeenCalledWith(
      "切换成功，请重启客户端以生效",
      { closeButton: true },
    );
  });

  it.each(["opencode", "mcode", "dsh", "zcode", "codebuddy"] as const)(
    "says added to config when adding a %s provider",
    async (app) => {
      switchProviderMutateAsync.mockResolvedValueOnce(undefined);
      const { wrapper } = createWrapper();
      const { result } = renderHook(() => useProviderActions(app), {
        wrapper,
      });
      await act(async () => {
        await result.current.switchProvider(
          createProvider({ category: "custom" }),
        );
      });
      expect(toastSuccessMock).toHaveBeenCalledWith("已添加到配置", {
        closeButton: true,
      });
    },
  );

  it.each(["hermes", "kimi"] as const)(
    "keeps the switch wording when %s sets its default provider",
    async (app) => {
      switchProviderMutateAsync.mockResolvedValueOnce(undefined);
      const { wrapper } = createWrapper();
      const { result } = renderHook(() => useProviderActions(app), {
        wrapper,
      });
      await act(async () => {
        await result.current.switchProvider(
          createProvider({ category: "custom" }),
        );
      });
      expect(toastSuccessMock).toHaveBeenCalledWith("切换成功！", {
        closeButton: true,
      });
    },
  );

  it.each(["codex", "gemini", "grokbuild", "claude-desktop"] as const)(
    "reports a %s route switch without a restart when the client config is unchanged",
    async (app) => {
      switchProviderMutateAsync.mockResolvedValueOnce({
        warnings: [],
        route: { kind: "route", clientConfigChanged: false },
      });
      const { wrapper } = createWrapper();
      const { result } = renderHook(() => useProviderActions(app, true), {
        wrapper,
      });
      await act(async () => {
        await result.current.switchProvider(
          createProvider({ category: "custom" }),
        );
      });
      expect(toastSuccessMock).toHaveBeenCalledWith(
        "路由已切换至 Test Provider，后续新请求将使用该供应商。",
        { closeButton: true },
      );
    },
  );

  it("keeps a client reload hint when a routed switch rewrites Codex configuration", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce({
      warnings: [],
      route: { kind: "route", clientConfigChanged: true },
    });
    const { wrapper } = createWrapper();
    const { result } = renderHook(() => useProviderActions("codex", true), {
      wrapper,
    });
    await act(async () => {
      await result.current.switchProvider(
        createProvider({ category: "custom" }),
      );
    });
    expect(toastSuccessMock).toHaveBeenCalledWith(
      "路由目标已设为 Test Provider。客户端配置也已更新；重启 Codex 以加载更新后的配置。",
      { closeButton: true },
    );
  });

  it("describes the aggregation default without claiming to reroute selected aggregated models", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce({
      warnings: [],
      route: { kind: "stack", clientConfigChanged: false },
    });
    const { wrapper } = createWrapper();
    const { result } = renderHook(() => useProviderActions("codex", true), {
      wrapper,
    });
    await act(async () => {
      await result.current.switchProvider(
        createProvider({ category: "custom" }),
      );
    });
    expect(toastSuccessMock).toHaveBeenCalledWith(
      "聚合默认供应商已设为 Test Provider；已选聚合模型仍使用各自的供应商。",
      { closeButton: true },
    );
  });

  it("uses the operation result even if the UI takeover status is stale", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce({
      warnings: [],
      route: { kind: "route", clientConfigChanged: false },
    });
    const { wrapper } = createWrapper();
    const { result } = renderHook(() => useProviderActions("codex", false), {
      wrapper,
    });
    await act(async () => {
      await result.current.switchProvider(
        createProvider({ category: "custom" }),
      );
    });
    expect(toastSuccessMock).toHaveBeenCalledWith(
      "路由已切换至 Test Provider，后续新请求将使用该供应商。",
      { closeButton: true },
    );
  });

  it("names a failed OMO variant cleanup instead of blaming a backfill", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce({
      warnings: ["omo_variant_cleanup_failed:omo-a"],
    });
    const { wrapper } = createWrapper();
    const { result } = renderHook(() => useProviderActions("opencode"), {
      wrapper,
    });
    await act(async () => {
      await result.current.switchProvider(
        createProvider({ id: "omo-a", category: "omo" }),
      );
    });
    expect(toastWarningMock.mock.calls.map(([message]) => message)).toEqual([
      "切换成功，但未能删除另一个 OMO 变体（OMO / OMO Slim）的配置文件，OpenCode 可能同时加载两者；请在 OpenCode 配置目录中手动删除它",
    ]);
  });

  it("still reports an uncoded warning as a failed backfill", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce({
      warnings: ["omo_variant_cleanup_failed:omo-a", "backfill: boom"],
    });
    const { wrapper } = createWrapper();
    const { result } = renderHook(() => useProviderActions("opencode"), {
      wrapper,
    });
    await act(async () => {
      await result.current.switchProvider(
        createProvider({ id: "omo-a", category: "omo" }),
      );
    });
    expect(toastWarningMock.mock.calls.map(([message]) => message)).toEqual([
      "切换成功，但未能删除另一个 OMO 变体（OMO / OMO Slim）的配置文件，OpenCode 可能同时加载两者；请在 OpenCode 配置目录中手动删除它",
      "切换成功，但旧供应商配置回填失败，您手动修改的配置可能未保存",
    ]);
  });

  it("does not infer a hot switch solely from the UI takeover flag", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce({ warnings: [] });
    const { wrapper } = createWrapper();
    const { result } = renderHook(() => useProviderActions("codex", true), {
      wrapper,
    });
    await act(async () => {
      await result.current.switchProvider(
        createProvider({ category: "custom" }),
      );
    });
    expect(toastSuccessMock).toHaveBeenCalledWith(
      "切换成功，请重启客户端以生效",
      { closeButton: true },
    );
  });

  it("asks for a Gemini CLI restart after switching, since it reads .env only at startup", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce(undefined);
    const { wrapper } = createWrapper();
    const provider = createProvider({ category: "custom" });

    const { result } = renderHook(() => useProviderActions("gemini"), {
      wrapper,
    });

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(toastSuccessMock).toHaveBeenCalledWith(
      "切换成功，请重启 Gemini CLI 以生效",
      { closeButton: true },
    );
  });

  it("warns but still switches providers that require proxy when proxy is not running", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce(undefined);
    const { wrapper } = createWrapper();
    const provider = createProvider({
      category: "custom",
      meta: {
        apiFormat: "openai_chat",
      },
    });

    const { result } = renderHook(() => useProviderActions("claude"), {
      wrapper,
    });

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(toastWarningMock).toHaveBeenCalledTimes(1);
    expect(switchProviderMutateAsync).toHaveBeenCalledWith(provider.id);
  });

  it("warns but still switches Codex full URL providers when proxy is not running", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce(undefined);
    const { wrapper } = createWrapper();
    const provider = createProvider({
      category: "custom",
      meta: {
        isFullUrl: true,
      },
    });

    const { result } = renderHook(() => useProviderActions("codex"), {
      wrapper,
    });

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(toastWarningMock).toHaveBeenCalledTimes(1);
    expect(switchProviderMutateAsync).toHaveBeenCalledWith(provider.id);
  });

  it("warns when switching a Codex Anthropic-format provider without proxy", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce(undefined);
    const { wrapper } = createWrapper();
    const provider = createProvider({
      category: "custom",
      meta: { apiFormat: "anthropic" },
    });

    const { result } = renderHook(() => useProviderActions("codex"), {
      wrapper,
    });

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(toastWarningMock).toHaveBeenCalledWith(
      expect.stringContaining("Anthropic Messages"),
    );
    expect(switchProviderMutateAsync).toHaveBeenCalledWith(provider.id);
  });

  it("warns for Grok providers that require the Responses router", async () => {
    switchProviderMutateAsync.mockResolvedValue(undefined);
    const { wrapper } = createWrapper();
    const providers = [
      createProvider({
        id: "grok-chat",
        category: "custom",
        meta: { apiFormat: "openai_chat" },
      }),
      createProvider({
        id: "grok-anthropic",
        category: "custom",
        meta: { apiFormat: "anthropic" },
      }),
      createProvider({
        id: "grok-full-url",
        category: "custom",
        meta: { isFullUrl: true },
      }),
    ];

    const { result } = renderHook(() => useProviderActions("grokbuild"), {
      wrapper,
    });

    for (const provider of providers) {
      await act(async () => {
        await result.current.switchProvider(provider);
      });
    }

    expect(toastWarningMock).toHaveBeenCalledTimes(3);
    expect(switchProviderMutateAsync).toHaveBeenCalledTimes(3);
  });

  it("warns for managed OAuth until the current Code app is taken over", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce(undefined);
    const { wrapper } = createWrapper();
    const provider = createProvider({
      category: "custom",
      meta: {
        providerType: "codex_oauth",
        apiFormat: "openai_responses",
      },
    });

    const { result } = renderHook(() => useProviderActions("codex", false), {
      wrapper,
    });

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(toastWarningMock).toHaveBeenCalledWith(
      expect.stringContaining("托管 OAuth"),
    );
    expect(switchProviderMutateAsync).toHaveBeenCalledWith(provider.id);
  });

  it("does not warn for managed OAuth after the current Code app is taken over", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce(undefined);
    const { wrapper } = createWrapper();
    const provider = createProvider({
      category: "custom",
      meta: {
        providerType: "codex_oauth",
        apiFormat: "openai_responses",
      },
    });

    const { result } = renderHook(() => useProviderActions("codex", true), {
      wrapper,
    });

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(toastWarningMock).not.toHaveBeenCalled();
    expect(switchProviderMutateAsync).toHaveBeenCalledWith(provider.id);
  });

  it("does not warn for a Claude Desktop mapping card while Desktop is in route mode", async () => {
    switchProviderMutateAsync.mockResolvedValue(undefined);
    const { wrapper } = createWrapper();
    const provider = createProvider({
      category: "custom",
      meta: { claudeDesktopMode: "proxy" },
    });

    const { result } = renderHook(
      () => useProviderActions("claude-desktop", true),
      { wrapper },
    );

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(toastWarningMock).not.toHaveBeenCalled();
    expect(switchProviderMutateAsync).toHaveBeenCalledWith(provider.id);
  });

  it("warns for a Claude Desktop mapping card in direct mode", async () => {
    switchProviderMutateAsync.mockResolvedValue(undefined);
    const { wrapper } = createWrapper();
    const provider = createProvider({
      category: "custom",
      meta: { claudeDesktopMode: "proxy" },
    });

    const { result } = renderHook(
      () => useProviderActions("claude-desktop", false),
      { wrapper },
    );

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(toastWarningMock).toHaveBeenCalled();
  });

  it("allows the native Codex official provider during takeover", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce(undefined);
    const { wrapper } = createWrapper();
    const provider = createProvider({
      id: "codex-official",
      category: "official",
    });

    const { result } = renderHook(() => useProviderActions("codex", true), {
      wrapper,
    });

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(switchProviderMutateAsync).toHaveBeenCalledWith("codex-official");
    expect(toastErrorMock).not.toHaveBeenCalled();
  });

  it("continues blocking other official providers during takeover", async () => {
    const { wrapper } = createWrapper();
    const provider = createProvider({
      id: "claude-official",
      category: "official",
    });

    const { result } = renderHook(() => useProviderActions("claude", true), {
      wrapper,
    });

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(switchProviderMutateAsync).not.toHaveBeenCalled();
    expect(toastErrorMock).toHaveBeenCalledTimes(1);
  });

  it("allows a managed Codex Official card during takeover", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce(undefined);
    const { wrapper } = createWrapper();
    const provider = createProvider({
      id: "generated-uuid",
      category: "official",
      settingsConfig: { auth: {}, config: "" },
      meta: {
        providerType: "codex_oauth",
        authBinding: {
          source: "managed_account",
          authProvider: "codex_oauth",
          accountId: "acct-managed",
        },
      },
    });
    const { result } = renderHook(() => useProviderActions("codex", true), {
      wrapper,
    });

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(switchProviderMutateAsync).toHaveBeenCalledWith("generated-uuid");
    expect(toastErrorMock).not.toHaveBeenCalled();
  });

  it("should sync plugin config when switching Claude provider with integration enabled", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce(undefined);
    settingsApiGetMock.mockResolvedValueOnce({
      enableClaudePluginIntegration: true,
    });
    settingsApiApplyMock.mockResolvedValueOnce(true);
    const { wrapper } = createWrapper();
    const provider = createProvider({ category: "official" });

    const { result } = renderHook(() => useProviderActions("claude"), {
      wrapper,
    });

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(switchProviderMutateAsync).toHaveBeenCalledWith(provider.id);
    expect(settingsApiGetMock).toHaveBeenCalledTimes(1);
    expect(settingsApiApplyMock).toHaveBeenCalledWith({ official: true });
  });

  it("should not call applyClaudePluginConfig when integration is disabled", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce(undefined);
    settingsApiGetMock.mockResolvedValueOnce({
      enableClaudePluginIntegration: false,
    });
    const { wrapper } = createWrapper();
    const provider = createProvider();

    const { result } = renderHook(() => useProviderActions("claude"), {
      wrapper,
    });

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(settingsApiGetMock).toHaveBeenCalledTimes(1);
    expect(settingsApiApplyMock).not.toHaveBeenCalled();
  });

  it("should show error toast when plugin sync fails with error message", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce(undefined);
    settingsApiGetMock.mockResolvedValueOnce({
      enableClaudePluginIntegration: true,
    });
    settingsApiApplyMock.mockRejectedValueOnce(new Error("Sync failed"));
    const { wrapper } = createWrapper();
    const provider = createProvider();

    const { result } = renderHook(() => useProviderActions("claude"), {
      wrapper,
    });

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(toastErrorMock).toHaveBeenCalledTimes(1);
    expect(toastErrorMock.mock.calls[0]?.[0]).toBe("Sync failed");
  });

  it("propagates updateProvider errors", async () => {
    updateProviderMutateAsync.mockRejectedValueOnce(new Error("update failed"));
    const { wrapper } = createWrapper();
    const provider = createProvider();

    const { result } = renderHook(() => useProviderActions("claude"), {
      wrapper,
    });

    await expect(
      act(async () => {
        await result.current.updateProvider(provider);
      }),
    ).rejects.toThrow("update failed");
  });

  it("should use default error message when plugin sync fails without error message", async () => {
    switchProviderMutateAsync.mockResolvedValueOnce(undefined);
    settingsApiGetMock.mockResolvedValueOnce({
      enableClaudePluginIntegration: true,
    });
    settingsApiApplyMock.mockRejectedValueOnce(new Error(""));
    const { wrapper } = createWrapper();
    const provider = createProvider();

    const { result } = renderHook(() => useProviderActions("claude"), {
      wrapper,
    });

    await act(async () => {
      await result.current.switchProvider(provider);
    });

    expect(toastErrorMock).toHaveBeenCalledTimes(1);
    expect(toastErrorMock.mock.calls[0]?.[0]).toBe("同步 Claude 插件失败");
  });

  it("handles mutation errors when plugin sync is skipped", async () => {
    switchProviderMutateAsync.mockRejectedValueOnce(new Error("switch failed"));
    const { wrapper } = createWrapper();
    const provider = createProvider();

    const { result } = renderHook(() => useProviderActions("codex"), {
      wrapper,
    });

    await expect(
      result.current.switchProvider(provider),
    ).resolves.toBeUndefined();
    expect(settingsApiGetMock).not.toHaveBeenCalled();
    expect(settingsApiApplyMock).not.toHaveBeenCalled();
  });

  it("should call delete mutation when calling deleteProvider", async () => {
    deleteProviderMutateAsync.mockResolvedValueOnce(undefined);
    const { wrapper } = createWrapper();

    const { result } = renderHook(() => useProviderActions("claude"), {
      wrapper,
    });

    await act(async () => {
      await result.current.deleteProvider("provider-2");
    });

    expect(deleteProviderMutateAsync).toHaveBeenCalledWith("provider-2");
  });

  it("should update provider and refresh cache when saveUsageScript succeeds", async () => {
    providersApiUpdateMock.mockResolvedValueOnce(true);
    const { wrapper, queryClient } = createWrapper();
    const invalidateSpy = vi.spyOn(queryClient, "invalidateQueries");

    const provider = createProvider({
      meta: {
        usage_script: {
          enabled: false,
          language: "javascript",
          code: "",
        },
      },
    });

    const script: UsageScript = {
      enabled: true,
      language: "javascript",
      code: "return { success: true };",
      timeout: 5,
    };

    const { result } = renderHook(() => useProviderActions("claude"), {
      wrapper,
    });

    await act(async () => {
      await result.current.saveUsageScript(provider, script);
    });

    expect(providersApiUpdateMock).toHaveBeenCalledWith(
      {
        ...provider,
        meta: {
          ...provider.meta,
          usage_script: script,
        },
      },
      "claude",
    );
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: ["providers", "claude"],
    });
    expect(toastSuccessMock).toHaveBeenCalledTimes(1);
  });

  it("should show error toast when saveUsageScript fails with error message", async () => {
    providersApiUpdateMock.mockRejectedValueOnce(new Error("Save failed"));
    const { wrapper } = createWrapper();
    const provider = createProvider();
    const script: UsageScript = {
      enabled: true,
      language: "javascript",
      code: "return {}",
    };

    const { result } = renderHook(() => useProviderActions("claude"), {
      wrapper,
    });

    await act(async () => {
      await result.current.saveUsageScript(provider, script);
    });

    expect(toastErrorMock).toHaveBeenCalledTimes(1);
    expect(toastErrorMock.mock.calls[0]?.[0]).toBe("Save failed");
  });

  it("saves Pi usage metadata without updating the native provider config", async () => {
    piApiUpdateProviderUsageScriptMock.mockResolvedValueOnce(true);
    const { wrapper } = createWrapper();
    const provider = createProvider({
      settingsConfig: {
        name: "Pi provider",
        futureField: { preserve: true },
      },
    });
    const script: UsageScript = {
      enabled: true,
      language: "javascript",
      code: "return {}",
    };

    const { result } = renderHook(() => useProviderActions("pi"), {
      wrapper,
    });

    await act(async () => {
      await result.current.saveUsageScript(provider, script);
    });

    expect(piApiUpdateProviderUsageScriptMock).toHaveBeenCalledWith(
      provider.id,
      script,
      "pi",
    );
    expect(providersApiUpdateMock).not.toHaveBeenCalled();
  });

  it("should use default error message when saveUsageScript fails without error message", async () => {
    providersApiUpdateMock.mockRejectedValueOnce(new Error(""));
    const { wrapper } = createWrapper();
    const provider = createProvider();
    const script: UsageScript = {
      enabled: true,
      language: "javascript",
      code: "return {}",
    };

    const { result } = renderHook(() => useProviderActions("claude"), {
      wrapper,
    });

    await act(async () => {
      await result.current.saveUsageScript(provider, script);
    });

    expect(toastErrorMock).toHaveBeenCalledTimes(1);
    expect(toastErrorMock.mock.calls[0]?.[0]).toBe("用量查询配置保存失败");
  });

  it("propagates addProvider errors to caller", async () => {
    addProviderMutateAsync.mockRejectedValueOnce(new Error("add failed"));
    const { wrapper } = createWrapper();

    const { result } = renderHook(() => useProviderActions("claude"), {
      wrapper,
    });

    await expect(
      act(async () => {
        await result.current.addProvider({
          name: "temp",
          settingsConfig: {},
        } as Omit<Provider, "id">);
      }),
    ).rejects.toThrow("add failed");
  });

  it("propagates deleteProvider errors to caller", async () => {
    deleteProviderMutateAsync.mockRejectedValueOnce(new Error("delete failed"));
    const { wrapper } = createWrapper();

    const { result } = renderHook(() => useProviderActions("claude"), {
      wrapper,
    });

    await expect(
      act(async () => {
        await result.current.deleteProvider("provider-2");
      }),
    ).rejects.toThrow("delete failed");
  });

  it("handles switch mutation errors silently", async () => {
    switchProviderMutateAsync.mockRejectedValueOnce(new Error("switch failed"));
    const { wrapper } = createWrapper();
    const provider = createProvider();

    const { result } = renderHook(() => useProviderActions("claude"), {
      wrapper,
    });

    await result.current.switchProvider(provider);

    expect(settingsApiGetMock).not.toHaveBeenCalled();
    expect(settingsApiApplyMock).not.toHaveBeenCalled();
  });

  it("keeps existing OpenClaw catalog entries when registering a new provider's models", async () => {
    openclawApiGetModelCatalogMock.mockResolvedValueOnce({
      "my-or/kept": { alias: "Mine" },
      "my-or/preset": { alias: "Old" },
    });
    const { wrapper } = createWrapper();
    const { result } = renderHook(() => useProviderActions("openclaw"), {
      wrapper,
    });

    await act(async () => {
      await result.current.addProvider({
        ...createProvider(),
        suggestedDefaults: {
          modelCatalog: {
            "my-or/kept": {},
            "my-or/preset": { alias: "Opus" },
            "my-or/new": {},
          },
        },
      });
    });

    expect(openclawApiSetModelCatalogMock).toHaveBeenCalledWith({
      "my-or/kept": { alias: "Mine" },
      "my-or/preset": { alias: "Opus" },
      "my-or/new": {},
    });
  });

  it("registers models added while editing an OpenClaw provider, keeping existing entries", async () => {
    openclawApiGetLiveProviderMock.mockResolvedValueOnce({
      models: [{ id: "kept" }, { id: "new" }],
    });
    openclawApiGetModelCatalogMock.mockResolvedValueOnce({
      "my-or/kept": { alias: "Opus", custom: true },
      "other/x": {},
    });
    const { wrapper } = createWrapper();
    const { result } = renderHook(() => useProviderActions("openclaw"), {
      wrapper,
    });

    await act(async () => {
      await result.current.updateProvider(
        createProvider({
          id: "my-or",
          settingsConfig: { models: [{ id: "kept" }, { id: "new" }] },
        }),
      );
    });

    expect(openclawApiSetModelCatalogMock).toHaveBeenCalledWith({
      "my-or/kept": { alias: "Opus", custom: true },
      "other/x": {},
      "my-or/new": {},
    });
  });

  it.each([
    ["the provider is not in the live config", null, {}],
    ["no model catalog is set", { models: [{ id: "new" }] }, null],
  ])(
    "leaves the OpenClaw catalog alone after an edit when %s",
    async (_case, live, catalog) => {
      openclawApiGetLiveProviderMock.mockResolvedValueOnce(live);
      openclawApiGetModelCatalogMock.mockResolvedValueOnce(catalog);
      const { wrapper } = createWrapper();
      const { result } = renderHook(() => useProviderActions("openclaw"), {
        wrapper,
      });

      await act(async () => {
        await result.current.updateProvider(
          createProvider({
            id: "my-or",
            settingsConfig: { models: [{ id: "kept" }, { id: "new" }] },
          }),
        );
      });

      expect(openclawApiSetModelCatalogMock).not.toHaveBeenCalled();
    },
  );

  it("sets the first OpenClaw model without inventing a fallback chain", async () => {
    openclawApiSetDefaultModelMock.mockResolvedValueOnce({
      backupPath: "/tmp/openclaw-backup.json5",
      warnings: [],
    });

    const { wrapper } = createWrapper();
    const provider = createProvider({
      settingsConfig: {
        models: [{ id: "gpt-4.1" }, { id: "gpt-4.1-mini" }],
      },
    });

    const { result } = renderHook(() => useProviderActions("openclaw"), {
      wrapper,
    });

    await act(async () => {
      await result.current.setAsDefaultModel(provider);
    });

    expect(openclawApiSetDefaultModelMock).toHaveBeenCalledWith({
      primary: "provider-1/gpt-4.1",
    });
    expect(toastSuccessMock).toHaveBeenCalledTimes(1);
    expect(toastSuccessMock.mock.calls[0]?.[1]).toEqual({ closeButton: true });
  });

  it("sets the explicitly selected OpenClaw model and preserves existing fallbacks", async () => {
    openclawApiGetDefaultModelMock.mockResolvedValueOnce({
      primary: "other/old-primary",
      fallbacks: ["provider-1/gpt-4.1-mini", "other/fallback"],
      customPolicy: "preserve-me",
    });
    openclawApiSetDefaultModelMock.mockResolvedValueOnce({
      warnings: [],
    });

    const { wrapper } = createWrapper();
    const provider = createProvider({
      settingsConfig: {
        models: [{ id: "gpt-4.1" }, { id: "gpt-4.1-mini" }],
      },
    });

    const { result } = renderHook(() => useProviderActions("openclaw"), {
      wrapper,
    });

    await act(async () => {
      await result.current.setAsDefaultModel(provider, "gpt-4.1-mini");
    });

    expect(openclawApiSetDefaultModelMock).toHaveBeenCalledWith({
      primary: "provider-1/gpt-4.1-mini",
      fallbacks: ["other/fallback"],
      customPolicy: "preserve-me",
    });
  });
});
