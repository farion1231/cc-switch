import { QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { expect, it, vi } from "vitest";
import { useTestProxy } from "@/hooks/useGlobalProxy";
import { toast } from "@/lib/toast";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@/lib/toast", () => ({ toast: { error: vi.fn() } }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: { error?: string }) =>
      key === "settings.globalProxy.testFailed"
        ? `连接失败：${options?.error}`
        : key,
  }),
}));

it("shows the backend error when the proxy URL has no scheme", async () => {
  const message = "Invalid proxy URL: relative URL without a base";
  vi.mocked(invoke).mockRejectedValueOnce(message);
  const client = createTestQueryClient();
  const { result } = renderHook(() => useTestProxy(), {
    wrapper: ({ children }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    ),
  });

  act(() => result.current.mutate("127.0.0.1:7890"));
  await waitFor(() =>
    expect(toast.error).toHaveBeenCalledWith(`连接失败：${message}`),
  );
});
