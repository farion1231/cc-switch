import type { ReactNode } from "react";
import { act, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import { useSaveSettingsMutation } from "@/lib/query/mutations";
import type { Settings } from "@/types";
import { quotaViewScenario } from "../utils/quotaView";

function setup(saved: Partial<Settings>) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  queryClient.setQueryData(["settings"], saved as Settings);
  const invalidate = vi.spyOn(queryClient, "invalidateQueries");
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  );
  const { result } = renderHook(() => useSaveSettingsMutation(), { wrapper });
  const qoderInvalidated = () =>
    invalidate.mock.calls.some(
      ([filters]) =>
        JSON.stringify(filters?.queryKey) ===
        JSON.stringify(["providers", "qoder"]),
    );
  // 一份缓存着的额度展示模型（Qoder 自定义卡的余额），看它有没有被标成过期
  const quotaKey = ["usage", "qoder", "relay"];
  queryClient.setQueryData(quotaKey, quotaViewScenario("scriptBalance"));
  const quotaInvalidated = () =>
    queryClient.getQueryState(quotaKey)?.isInvalidated === true;
  return { result, qoderInvalidated, quotaInvalidated };
}

describe("useSaveSettingsMutation", () => {
  it("re-reads the Qoder provider list when the edition changes", async () => {
    const { result, qoderInvalidated, quotaInvalidated } = setup({
      qoderEdition: "global",
    });
    await act(() =>
      result.current.mutateAsync({ qoderEdition: "cn" } as Settings),
    );
    expect(qoderInvalidated()).toBe(true);
    // 后端清掉了照上个版本查的快照：卡片上缓存着的余额也要重新问
    expect(quotaInvalidated()).toBe(true);
  });

  it("re-reads the provider list and the quota when the selected edition's config dir changes", async () => {
    const { result, qoderInvalidated, quotaInvalidated } = setup({
      qoderEdition: "cn",
      qoderCnConfigDir: "/a",
      qoderConfigDir: "/g",
    });
    await act(() =>
      result.current.mutateAsync({
        qoderEdition: "cn",
        qoderCnConfigDir: "/b",
        qoderConfigDir: "/g",
      } as Settings),
    );
    expect(qoderInvalidated()).toBe(true);
    expect(quotaInvalidated()).toBe(true);
  });

  it("ignores a config dir change of the edition that is not selected", async () => {
    const { result, qoderInvalidated, quotaInvalidated } = setup({
      qoderEdition: "cn",
      qoderConfigDir: "/g",
    });
    await act(() =>
      result.current.mutateAsync({
        qoderEdition: "cn",
        qoderConfigDir: "/other",
      } as Settings),
    );
    expect(qoderInvalidated()).toBe(false);
    expect(quotaInvalidated()).toBe(false);
  });

  it("treats a language change as an edition change when no edition was chosen", async () => {
    const { result, qoderInvalidated } = setup({ language: "zh" });
    await act(() => result.current.mutateAsync({ language: "en" } as Settings));
    expect(qoderInvalidated()).toBe(true);
  });

  it("leaves the Qoder provider list alone when the edition stays the same", async () => {
    const { result, qoderInvalidated, quotaInvalidated } = setup({
      qoderEdition: "cn",
      language: "zh",
    });
    await act(() =>
      result.current.mutateAsync({
        qoderEdition: "cn",
        language: "en",
      } as Settings),
    );
    expect(qoderInvalidated()).toBe(false);
    expect(quotaInvalidated()).toBe(false);
  });
});
