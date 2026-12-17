import type { ReactNode } from "react";
import { act, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useUpdateProviderMutation } from "@/lib/query/mutations";
import { PI_DEFAULT_MODEL_SYNC_FAILED_WARNING } from "@/lib/api/pi";
import { providerUsageKeys, usageKeys } from "@/lib/query/usage";
import type { Provider } from "@/types";
import { server } from "../msw/server";

const apiMocks = vi.hoisted(() => ({
  update: vi.fn(),
}));

const toastSuccess = vi.fn();
const toastWarning = vi.fn();

vi.mock("@/lib/api", () => ({
  providersApi: {
    update: (...args: unknown[]) => apiMocks.update(...args),
  },
  sessionsApi: {},
  settingsApi: {},
}));

vi.mock("@/hooks/useHermes", () => ({
  invalidateHermesProviderCaches: vi.fn(),
}));

vi.mock("@/hooks/useOpenClaw", () => ({
  openclawKeys: {
    health: ["openclaw", "health"],
  },
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (_key: string, options?: { defaultValue?: string }) =>
      options?.defaultValue ?? _key,
  }),
}));

vi.mock("sonner", () => ({
  toast: {
    success: (...args: unknown[]) => toastSuccess(...args),
    error: vi.fn(),
    warning: (...args: unknown[]) => toastWarning(...args),
  },
}));

function createWrapper() {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
  const invalidateSpy = vi.spyOn(queryClient, "invalidateQueries");

  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  );

  return { wrapper, invalidateSpy };
}

function createProvider(overrides: Partial<Provider> = {}): Provider {
  return {
    id: "provider-1",
    name: "Test Provider",
    settingsConfig: {},
    ...overrides,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  apiMocks.update.mockReset().mockResolvedValue({ clientConfigChanged: false, warnings: undefined });
  toastSuccess.mockReset();
  toastWarning.mockReset();
});

describe("useUpdateProviderMutation", () => {
  it("invalidates the updated provider usage query", async () => {
    const { wrapper, invalidateSpy } = createWrapper();
    const provider = createProvider({ id: "provider-b" });
    const { result } = renderHook(() => useUpdateProviderMutation("codex"), {
      wrapper,
    });

    await act(async () => {
      await result.current.mutateAsync({ provider });
    });

    expect(apiMocks.update).toHaveBeenCalledWith(
      provider,
      "codex",
      undefined,
      undefined,
    );
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: ["providers", "codex"],
    });
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: providerUsageKeys.script("provider-b", "codex"),
    });
    expect(invalidateSpy).not.toHaveBeenCalledWith({
      queryKey: usageKeys.all,
    });
  });

  it("also invalidates the previous usage query when provider id changes", async () => {
    const { wrapper, invalidateSpy } = createWrapper();
    const provider = createProvider({ id: "provider-new" });
    const { result } = renderHook(() => useUpdateProviderMutation("openclaw"), {
      wrapper,
    });

    await act(async () => {
      await result.current.mutateAsync({
        provider,
        originalId: "provider-old",
      });
    });

    expect(apiMocks.update).toHaveBeenCalledWith(
      provider,
      "openclaw",
      "provider-old",
      undefined,
    );
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: providerUsageKeys.script("provider-new", "openclaw"),
    });
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: providerUsageKeys.script("provider-old", "openclaw"),
    });
    expect(invalidateSpy).not.toHaveBeenCalledWith({
      queryKey: usageKeys.all,
    });
  });

  it("refreshes Pi provider caches even when an update fails", async () => {
    apiMocks.update.mockRejectedValueOnce(new Error("conflict"));
    const { wrapper, invalidateSpy } = createWrapper();
    const provider = createProvider({ id: "pi-provider" });
    const { result } = renderHook(() => useUpdateProviderMutation("pi"), {
      wrapper,
    });

    await act(async () => {
      await expect(result.current.mutateAsync({ provider })).rejects.toThrow(
        "conflict",
      );
    });

    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: ["pi", "currentState"],
    });
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: ["providers", "pi"],
    });
    expect(toastSuccess).not.toHaveBeenCalled();
    expect(toastWarning).not.toHaveBeenCalled();
  });

  // 保存已经成功，只是 Pi 默认模型没写进 settings.json：后端把失败放在保存结果的
  // warnings 里（一次保存只同步一次），前端提示但不把保存算作失败。
  it("shows a Pi default-model sync failure as a warning after the save succeeds", async () => {
    apiMocks.update.mockResolvedValue({
      warnings: [PI_DEFAULT_MODEL_SYNC_FAILED_WARNING],
    });
    const { wrapper } = createWrapper();
    const provider = createProvider({ id: "pi-provider" });
    const { result } = renderHook(() => useUpdateProviderMutation("pi"), {
      wrapper,
    });

    await act(async () => {
      await result.current.mutateAsync({ provider });
    });

    expect(toastSuccess).toHaveBeenCalledWith("供应商更新成功", {
      closeButton: true,
    });
    expect(toastWarning).toHaveBeenCalledWith(
      "pi.form.defaultModelSyncFailed",
      {
        description: "pi.form.defaultModelSyncFailedHint",
        closeButton: true,
      },
    );
  });

  it.each([true, { warnings: [] }])(
    "shows no sync warning when the save reports none (%j)",
    async (saved) => {
      apiMocks.update.mockResolvedValue(saved);
      const { wrapper } = createWrapper();
      const { result } = renderHook(() => useUpdateProviderMutation("pi"), {
        wrapper,
      });

      await act(async () => {
        await result.current.mutateAsync({ provider: createProvider() });
      });

      expect(toastSuccess).toHaveBeenCalledTimes(1);
      expect(toastWarning).not.toHaveBeenCalled();
    },
  );

  // 保存当前绑号的 Grok 官方卡可能改写 CLI 登录：成功失败都重读授权中心和 CLI 额度
  it.each([false, true])(
    "invalidates the xAI account list and Grok CLI quota after a grokbuild update (failed=%s)",
    async (fails) => {
      if (fails) apiMocks.update.mockRejectedValue(new Error("boom"));
      const { wrapper, invalidateSpy } = createWrapper();
      const { result } = renderHook(
        () => useUpdateProviderMutation("grokbuild"),
        { wrapper },
      );

      await act(async () => {
        await result.current
          .mutateAsync({ provider: createProvider() })
          .catch(() => undefined);
      });

      expect(invalidateSpy).toHaveBeenCalledWith({
        queryKey: ["managed-auth-status", "xai_oauth"],
      });
      expect(invalidateSpy).toHaveBeenCalledWith({
        queryKey: ["subscription", "quota", "grokbuild"],
      });
    },
  );

  it("leaves the Grok caches alone for other apps", async () => {
    const { wrapper, invalidateSpy } = createWrapper();
    const { result } = renderHook(() => useUpdateProviderMutation("claude"), {
      wrapper,
    });

    await act(async () => {
      await result.current.mutateAsync({ provider: createProvider() });
    });

    expect(invalidateSpy).not.toHaveBeenCalledWith({
      queryKey: ["managed-auth-status", "xai_oauth"],
    });
  });

  it("attaches desktop restart action only when the config of an app with a desktop client changed", async () => {
    server.use(
      http.post("http://tauri.local/get_desktop_app_status", () =>
        HttpResponse.json({
          supported: true,
          installed: true,
          running: false,
          displayName: "Codex",
        }),
      ),
    );

    const { wrapper } = createWrapper();
    const { result } = renderHook(() => useUpdateProviderMutation("codex"), {
      wrapper,
    });

    await act(async () => {
      await result.current.mutateAsync({ provider: createProvider() });
    });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(toast.success).toHaveBeenCalledTimes(1);

    vi.mocked(toast.success).mockClear();
    apiMocks.update.mockResolvedValueOnce({ clientConfigChanged: true });

    await act(async () => {
      await result.current.mutateAsync({ provider: createProvider() });
    });

    await waitFor(() => expect(toast.success).toHaveBeenCalledTimes(2));
    expect(toast.success).toHaveBeenNthCalledWith(
      2,
      "供应商更新成功",
      expect.objectContaining({
        description: "mode.toast.restartHint",
        action: expect.objectContaining({
          label: "appPage.desktopApp.restartApp",
        }),
      }),
    );

    vi.mocked(toast.success).mockClear();
    apiMocks.update.mockResolvedValueOnce({ clientConfigChanged: true });
    const { result: geminiResult } = renderHook(
      () => useUpdateProviderMutation("gemini"),
      { wrapper },
    );

    await act(async () => {
      await geminiResult.current.mutateAsync({ provider: createProvider() });
    });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(toast.success).toHaveBeenCalledTimes(1);
  });
});
