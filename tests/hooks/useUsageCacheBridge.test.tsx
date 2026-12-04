import type { PropsWithChildren } from "react";
import { act, cleanup, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it } from "vitest";
import { useUsageCacheBridge } from "@/hooks/useUsageCacheBridge";
import type { AgyAccountQuota } from "@/types/subscription";
import { emitTauriEvent } from "../msw/tauriMocks";

describe("useUsageCacheBridge", () => {
  afterEach(() => {
    cleanup();
  });

  it("hydrates agy_oauth account quota cache only when payload succeeds", async () => {
    const client = new QueryClient();
    const wrapper = ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
    const { unmount } = renderHook(() => useUsageCacheBridge(), { wrapper });
    await act(async () => {});

    const successQuota: AgyAccountQuota = {
      tool: "agy",
      credentialStatus: "valid",
      credentialMessage: null,
      success: true,
      tiers: [{ name: "agy_gemini_five_hour", utilization: 15, resetsAt: null }],
      extraUsage: null,
      error: null,
      queriedAt: 123456,
    };

    act(() =>
      emitTauriEvent("usage-cache-updated", {
        kind: "agy_account",
        accountId: "alice",
        data: successQuota,
      }),
    );
    expect(client.getQueryData(["agy_oauth", "quota", "alice"])).toEqual(
      successQuota,
    );

    const failedQuota: AgyAccountQuota = {
      ...successQuota,
      success: false,
      tiers: [],
      error: "timeout",
    };
    act(() =>
      emitTauriEvent("usage-cache-updated", {
        kind: "agy_account",
        accountId: "alice",
        data: failedQuota,
      }),
    );
    expect(client.getQueryData(["agy_oauth", "quota", "alice"])).toEqual(
      successQuota,
    );

    unmount();
    client.clear();
  });
});
