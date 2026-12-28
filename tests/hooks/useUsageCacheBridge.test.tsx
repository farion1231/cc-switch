import type { PropsWithChildren } from "react";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import {
  QueryClient,
  QueryClientProvider,
  useQuery,
} from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useUsageCacheBridge } from "@/hooks/useUsageCacheBridge";
import { useUsageQuery } from "@/lib/query/queries";
import { usageKeys } from "@/lib/query/usage";
import { usageApi } from "@/lib/api/usage";
import type { AgyAccountQuota, SubscriptionQuota } from "@/types/subscription";
import { emitTauriEvent } from "../msw/tauriMocks";

function makeQuota(overrides: Partial<AgyAccountQuota> = {}): AgyAccountQuota {
  return {
    tool: "agy",
    credentialStatus: "valid",
    credentialMessage: null,
    success: true,
    tiers: [{ name: "agy_gemini_five_hour", utilization: 15, resetsAt: null }],
    extraUsage: null,
    error: null,
    queriedAt: 123456,
    ...overrides,
  };
}

describe("useUsageCacheBridge", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("drops only the rotated card's pending read and last good quota before a transient failure", async () => {
    const client = new QueryClient();
    const wrapper = ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
    const key = usageKeys.script("plan", "codex");
    const siblings = [
      usageKeys.script("other", "codex"),
      usageKeys.script("plan", "claude"),
    ];
    const old = { success: true, data: [{ remaining: 71, unit: "%" }] };
    for (const card of [key, ...siblings]) client.setQueryData(card, old);
    let finish!: (result: typeof old) => void;
    vi.spyOn(usageApi, "query").mockReturnValueOnce(
      new Promise<typeof old>((resolve) => {
        finish = resolve;
      }),
    );
    const { result, unmount } = renderHook(
      () => {
        useUsageCacheBridge();
        return useUsageQuery("plan", "codex");
      },
      { wrapper },
    );
    expect(result.current.data).toEqual(old);
    let pending!: Promise<unknown>;
    await act(async () => {
      pending = result.current.refetch();
    });
    expect(usageApi.query).toHaveBeenCalledOnce();
    const card = { appType: "codex", providerId: "plan" };
    const failure = { success: false, error: "Network error: timed out" };
    act(() => {
      emitTauriEvent("usage-cache-updated", {
        kind: "script_invalidated",
        ...card,
      });
      expect(client.getQueryData(key)).toBeUndefined();
      emitTauriEvent("usage-cache-updated", {
        kind: "script",
        ...card,
        data: failure,
      });
    });
    await act(async () => {
      finish(old);
      await pending;
    });
    await waitFor(() => expect(result.current.data).toEqual(failure));
    expect(client.getQueryData(key)).toEqual(failure);
    for (const sibling of siblings)
      expect(client.getQueryData(sibling)).toEqual(old);
    unmount();
    client.clear();
  });

  it("hydrates agy_oauth account quota cache with queriedAt as updatedAt only when payload succeeds", async () => {
    const client = new QueryClient();
    const wrapper = ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
    const { unmount } = renderHook(() => useUsageCacheBridge(), { wrapper });
    await act(async () => {});

    const successQuota = makeQuota({ queriedAt: 123456 });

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
    expect(
      client.getQueryState(["agy_oauth", "quota", "alice"])?.dataUpdatedAt,
    ).toBe(123456);

    const failedQuota = makeQuota({
      success: false,
      tiers: [],
      error: "timeout",
      queriedAt: 223456,
    });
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

  it("preserves stale queriedAt so a >5m tray snapshot still triggers fresh query on mount", async () => {
    const client = new QueryClient();
    const wrapper = ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
    const bridge = renderHook(() => useUsageCacheBridge(), { wrapper });
    await act(async () => {});

    const staleAt = Date.now() - 6 * 60 * 1000;
    const staleSnapshot = makeQuota({ queriedAt: staleAt });
    act(() =>
      emitTauriEvent("usage-cache-updated", {
        kind: "agy_account",
        accountId: "alice",
        data: staleSnapshot,
      }),
    );
    expect(
      client.getQueryState(["agy_oauth", "quota", "alice"])?.dataUpdatedAt,
    ).toBe(staleAt);

    const freshSnapshot = makeQuota({
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 40, resetsAt: null },
      ],
      queriedAt: Date.now(),
    });
    const queryFn = vi.fn().mockResolvedValue(freshSnapshot);
    const observer = renderHook(
      () =>
        useQuery({
          queryKey: ["agy_oauth", "quota", "alice"],
          queryFn,
          staleTime: 5 * 60 * 1000,
        }),
      { wrapper },
    );

    await waitFor(() => expect(queryFn).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(observer.result.current.data).toEqual(freshSnapshot),
    );

    observer.unmount();
    bridge.unmount();
    client.clear();
  });

  it("skips equal or older snapshots and keeps invalidated state until a newer snapshot arrives", async () => {
    const client = new QueryClient();
    const wrapper = ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
    const { unmount } = renderHook(() => useUsageCacheBridge(), { wrapper });
    await act(async () => {});

    const current = makeQuota({ queriedAt: 1000 });
    client.setQueryData(["agy_oauth", "quota", "alice"], current, {
      updatedAt: 1000,
    });
    await client.invalidateQueries({
      queryKey: ["agy_oauth", "quota", "alice"],
    });
    expect(
      client.getQueryState(["agy_oauth", "quota", "alice"])?.isInvalidated,
    ).toBe(true);

    // 时间相同或更早的快照：直接跳过，不覆盖也不清除失效标记
    const sameTime = makeQuota({
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 99, resetsAt: null },
      ],
      queriedAt: 1000,
    });
    const olderTime = makeQuota({
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 88, resetsAt: null },
      ],
      queriedAt: 900,
    });
    act(() => {
      emitTauriEvent("usage-cache-updated", {
        kind: "agy_account",
        accountId: "alice",
        data: sameTime,
      });
      emitTauriEvent("usage-cache-updated", {
        kind: "agy_account",
        accountId: "alice",
        data: olderTime,
      });
    });

    expect(client.getQueryData(["agy_oauth", "quota", "alice"])).toEqual(
      current,
    );
    expect(
      client.getQueryState(["agy_oauth", "quota", "alice"])?.isInvalidated,
    ).toBe(true);

    // 严格更新的快照：写入并记录新的 updatedAt
    const newer = makeQuota({
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 55, resetsAt: null },
      ],
      queriedAt: 2000,
    });
    act(() =>
      emitTauriEvent("usage-cache-updated", {
        kind: "agy_account",
        accountId: "alice",
        data: newer,
      }),
    );

    expect(client.getQueryData(["agy_oauth", "quota", "alice"])).toEqual(newer);
    expect(
      client.getQueryState(["agy_oauth", "quota", "alice"])?.dataUpdatedAt,
    ).toBe(2000);
    expect(
      client.getQueryState(["agy_oauth", "quota", "alice"])?.isInvalidated,
    ).toBe(false);

    unmount();
    client.clear();
  });

  it("applies queriedAt ordering for successful agy subscription snapshots while forwarding deterministic failures", async () => {
    const client = new QueryClient();
    const wrapper = ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
    const { unmount } = renderHook(() => useUsageCacheBridge(), { wrapper });
    await act(async () => {});

    const first: SubscriptionQuota = makeQuota({ queriedAt: 5000 });
    act(() =>
      emitTauriEvent("usage-cache-updated", {
        kind: "subscription",
        appType: "agy",
        data: first,
      }),
    );
    expect(
      client.getQueryState(["subscription", "quota", "agy"])?.dataUpdatedAt,
    ).toBe(5000);

    const older: SubscriptionQuota = makeQuota({
      tiers: [
        { name: "agy_gemini_five_hour", utilization: 77, resetsAt: null },
      ],
      queriedAt: 4000,
    });
    act(() =>
      emitTauriEvent("usage-cache-updated", {
        kind: "subscription",
        appType: "agy",
        data: older,
      }),
    );
    expect(client.getQueryData(["subscription", "quota", "agy"])).toEqual(
      first,
    );

    const expired: SubscriptionQuota = makeQuota({
      credentialStatus: "expired",
      success: false,
      tiers: [],
      error: "Sign in with Antigravity before checking quota.",
      queriedAt: null,
    });
    act(() =>
      emitTauriEvent("usage-cache-updated", {
        kind: "subscription",
        appType: "agy",
        data: expired,
      }),
    );
    expect(client.getQueryData(["subscription", "quota", "agy"])).toEqual(
      expired,
    );

    unmount();
    client.clear();
  });
});
