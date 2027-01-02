import type { PropsWithChildren } from "react";
import { act, cleanup, renderHook } from "@testing-library/react";
import {
  focusManager,
  QueryClient,
  QueryClientProvider,
} from "@tanstack/react-query";
import {
  afterEach,
  beforeEach,
  describe,
  expect,
  it,
  vi,
  type MockInstance,
} from "vitest";
import { useAnnualReportData } from "@/components/usage/annual-report/useAnnualReport";
import { useUsageAutoRefresh } from "@/hooks/useUsageAutoRefresh";
import { usageApi } from "@/lib/api/usage";
import { usageKeys } from "@/lib/query/usage";
import type { SessionSyncResult } from "@/types/usage";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/lib/api/usage", () => ({
  usageApi: {
    syncSessionUsage: vi.fn(),
    getUsageSummaryByApp: vi.fn(async () => []),
    getUsageTrends: vi.fn(async () => []),
    getModelStats: vi.fn(async () => []),
    getProviderStats: vi.fn(async () => []),
    getUsageHourDistribution: vi.fn(async () => ({
      from: null,
      hours: [],
      nights: [],
    })),
    getAgentActivitySummary: vi.fn(),
  },
}));

const syncResult: SessionSyncResult = {
  imported: 1,
  skipped: 0,
  filesScanned: 1,
  suspectedDuplicates: 0,
  deferredFiles: 0,
  errors: [],
};
const lastSyncKey = [...usageKeys.all, "session-last-sync"];
const syncMock = vi.mocked(usageApi.syncSessionUsage);
const advance = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const flush = () => act(() => vi.advanceTimersByTimeAsync(0));

describe("useUsageAutoRefresh", () => {
  let client: QueryClient;
  let invalidate: MockInstance<QueryClient["invalidateQueries"]>;

  function wrapper({ children }: PropsWithChildren) {
    return (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
  }

  // 同步还会让年度报告过期，这里只数「上次同步」的刷新
  const lastSyncRefreshes = () =>
    invalidate.mock.calls.filter(
      ([filters]) =>
        JSON.stringify(filters?.queryKey) === JSON.stringify(lastSyncKey),
    ).length;

  beforeEach(() => {
    vi.useFakeTimers();
    focusManager.setFocused(true);
    client = createTestQueryClient();
    invalidate = vi.spyOn(client, "invalidateQueries");
    syncMock.mockReset().mockResolvedValue(syncResult);
  });

  afterEach(() => {
    cleanup();
    client.clear();
    focusManager.setFocused(undefined);
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  it.each([5000, 10000, 30000, 60000])(
    "scans on open, then every %i ms",
    async (refreshIntervalMs) => {
      renderHook(
        () =>
          useUsageAutoRefresh({
            refreshIntervalMs,
            sessionAutoSyncEnabled: true,
          }),
        { wrapper },
      );
      await flush();
      expect(syncMock).toHaveBeenCalledTimes(1);
      // 新用量由后端事件刷新，这里只刷新「上次同步」时间
      expect(lastSyncRefreshes()).toBe(1);
      await advance(refreshIntervalMs - 1);
      expect(syncMock).toHaveBeenCalledTimes(1);
      await advance(1);
      expect(syncMock).toHaveBeenCalledTimes(2);
      await advance(refreshIntervalMs);
      expect(syncMock).toHaveBeenCalledTimes(3);
    },
  );

  it("scans right away and reschedules when the interval changes", async () => {
    const { rerender } = renderHook(
      ({ interval }) =>
        useUsageAutoRefresh({
          refreshIntervalMs: interval,
          sessionAutoSyncEnabled: true,
        }),
      { wrapper, initialProps: { interval: 60000 } },
    );
    await flush();
    expect(syncMock).toHaveBeenCalledTimes(1);
    await advance(1000);
    rerender({ interval: 5000 });
    await flush();
    expect(syncMock).toHaveBeenCalledTimes(2);
    await advance(5000);
    expect(syncMock).toHaveBeenCalledTimes(3);
  });

  it("never scans while session auto-sync is off", async () => {
    const { rerender } = renderHook(
      ({ enabled }) =>
        useUsageAutoRefresh({
          refreshIntervalMs: 5000,
          sessionAutoSyncEnabled: enabled,
        }),
      { wrapper, initialProps: { enabled: false } },
    );
    await advance(20000);
    expect(syncMock).not.toHaveBeenCalled();
    expect(invalidate).not.toHaveBeenCalled();
    rerender({ enabled: true });
    await flush();
    expect(syncMock).toHaveBeenCalledTimes(1);
    rerender({ enabled: false });
    await advance(20000);
    expect(syncMock).toHaveBeenCalledTimes(1);
  });

  it("waits for a slow scan and shares it with manual sync without queueing more scans", async () => {
    let finish!: (result: SessionSyncResult) => void;
    syncMock.mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    const { result } = renderHook(
      () =>
        useUsageAutoRefresh({
          refreshIntervalMs: 5000,
          sessionAutoSyncEnabled: true,
        }),
      { wrapper },
    );
    await flush();
    const manualSync = result.current.syncSessionUsage();
    await advance(20000);
    expect(syncMock).toHaveBeenCalledTimes(1);
    expect(invalidate).not.toHaveBeenCalled();
    await act(async () => {
      finish(syncResult);
      await manualSync;
    });
    expect(lastSyncRefreshes()).toBe(1);
    await advance(5000);
    expect(syncMock).toHaveBeenCalledTimes(2);
  });

  it("skips hidden windows, rescans once visible, and pauses during a rebuild", async () => {
    focusManager.setFocused(false);
    const { rerender } = renderHook(
      ({ paused }) =>
        useUsageAutoRefresh({
          refreshIntervalMs: 5000,
          sessionAutoSyncEnabled: true,
          paused,
        }),
      { wrapper, initialProps: { paused: false } },
    );
    await advance(10000);
    expect(syncMock).not.toHaveBeenCalled();
    act(() => focusManager.setFocused(true));
    await flush();
    expect(syncMock).toHaveBeenCalledTimes(1);
    rerender({ paused: true });
    await advance(10000);
    expect(syncMock).toHaveBeenCalledTimes(1);
    rerender({ paused: false });
    await flush();
    expect(syncMock).toHaveBeenCalledTimes(2);
  });

  it.each(["disable", "unmount"] as const)(
    "ignores a pending scan after %s",
    async (action) => {
      let finish!: (result: SessionSyncResult) => void;
      syncMock.mockReturnValueOnce(
        new Promise((resolve) => {
          finish = resolve;
        }),
      );
      const { rerender, unmount } = renderHook(
        ({ enabled }) =>
          useUsageAutoRefresh({
            refreshIntervalMs: 5000,
            sessionAutoSyncEnabled: enabled,
          }),
        { wrapper, initialProps: { enabled: true } },
      );
      await flush();
      if (action === "disable") rerender({ enabled: false });
      else unmount();
      await act(async () => {
        finish(syncResult);
      });
      await advance(60000);
      expect(lastSyncRefreshes()).toBe(0);
      expect(syncMock).toHaveBeenCalledTimes(1);
    },
  );

  it("re-runs usage queries every minute for rolling ranges, even with scanning off", async () => {
    const { rerender } = renderHook(
      ({ rolling }) =>
        useUsageAutoRefresh({
          refreshIntervalMs: 5000,
          sessionAutoSyncEnabled: false,
          rollingRange: rolling,
        }),
      { wrapper, initialProps: { rolling: true } },
    );
    await advance(59_999);
    expect(invalidate).not.toHaveBeenCalled();
    await advance(1);
    expect(invalidate).toHaveBeenCalledWith({ queryKey: usageKeys.all });
    focusManager.setFocused(false);
    await advance(60_000);
    expect(invalidate).toHaveBeenCalledTimes(1);
    focusManager.setFocused(true);
    rerender({ rolling: false });
    await advance(120_000);
    expect(invalidate).toHaveBeenCalledTimes(1);
    expect(syncMock).not.toHaveBeenCalled();
  });

  it("still updates the last sync time after a scan error and retries next time", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    syncMock.mockRejectedValueOnce(new Error("scan failed"));
    renderHook(
      () =>
        useUsageAutoRefresh({
          refreshIntervalMs: 5000,
          sessionAutoSyncEnabled: true,
        }),
      { wrapper },
    );
    await flush();
    expect(warn).toHaveBeenCalledTimes(1);
    expect(lastSyncRefreshes()).toBe(1);
    await advance(5000);
    expect(syncMock).toHaveBeenCalledTimes(2);
    expect(lastSyncRefreshes()).toBe(2);
  });

  it("refetches the annual report on reopen after a successful sync only", async () => {
    const activity = vi.mocked(usageApi.getAgentActivitySummary);
    activity.mockReset().mockResolvedValue({
      from: null,
      totals: [],
      mcpServers: 0,
      mcpTotal: 0,
      skills: 0,
      skillsUsedOnceOrTwice: 0,
      scanning: false,
    });
    const { result, rerender } = renderHook(
      ({ open }) => ({
        report: useAnnualReportData(2025, open),
        sync: useUsageAutoRefresh({
          refreshIntervalMs: 5000,
          sessionAutoSyncEnabled: false,
        }).syncSessionUsage,
      }),
      { wrapper, initialProps: { open: true } },
    );
    await flush();
    expect(activity).toHaveBeenCalledTimes(1);

    syncMock.mockRejectedValueOnce(new Error("scan failed"));
    rerender({ open: false });
    await act(async () => {
      await result.current.sync().catch(() => {});
    });
    rerender({ open: true });
    await flush();
    expect(activity).toHaveBeenCalledTimes(1);

    // 报告开着时只标记过期，不跟着每轮扫描重查
    await act(async () => {
      await result.current.sync();
    });
    await flush();
    expect(activity).toHaveBeenCalledTimes(1);
    rerender({ open: false });
    rerender({ open: true });
    await flush();
    expect(activity).toHaveBeenCalledTimes(2);
  });

  it("pauses rolling-range queries during a usage rebuild", async () => {
    const { rerender } = renderHook(
      ({ paused }) =>
        useUsageAutoRefresh({
          refreshIntervalMs: 5000,
          sessionAutoSyncEnabled: false,
          rollingRange: true,
          paused,
        }),
      { wrapper, initialProps: { paused: true } },
    );
    await advance(120_000);
    expect(invalidate).not.toHaveBeenCalled();
    rerender({ paused: false });
    await advance(60_000);
    expect(invalidate).toHaveBeenCalledTimes(1);
  });
});
