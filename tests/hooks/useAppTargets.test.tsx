import { act, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import {
  APP_TARGETS_QUERY_KEY,
  useAppTargetsEvents,
  useAppTargetsOverview,
  WSL_ROUTE_INFO_QUERY_KEY,
} from "@/hooks/useAppTargets";
import type { AppTargetsOverview } from "@/lib/api/appTargets";

const overviewMock = vi.fn<() => Promise<AppTargetsOverview>>();
let registeredHandler: ((payload: string) => void) | undefined;

vi.mock("@/lib/api/appTargets", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api/appTargets")>();
  return {
    ...actual,
    appTargetsApi: {
      ...actual.appTargetsApi,
      overview: () => overviewMock(),
    },
  };
});

vi.mock("@/hooks/useTauriEvent", () => ({
  useTauriEvent: (eventName: string, handler: (payload: string) => void) => {
    if (eventName === "app-targets-updated") {
      registeredHandler = handler;
    }
  },
}));

function makeOverview(
  hostWindows: boolean,
  wslEnabled: boolean,
): AppTargetsOverview {
  return {
    inventory: {
      hostWindows,
      wslAvailable: hostWindows,
      distros: hostWindows
        ? [{ distro: "Ubuntu", available: true, running: true, cached: false }]
        : [],
    },
    multiEnv: hostWindows && wslEnabled,
    apps: wslEnabled
      ? [
          {
            app: "claude",
            source: "saved",
            config: {
              primary: "windows",
              windows: { enabled: true },
              wsl: [{ distro: "Ubuntu", enabled: true }],
            },
            resolvedDirs: {},
            records: {},
          },
        ]
      : [],
  };
}

describe("useAppTargets", () => {
  beforeEach(() => {
    overviewMock.mockReset();
    registeredHandler = undefined;
  });

  it("disables background polling on non-Windows hosts", async () => {
    overviewMock.mockResolvedValue(makeOverview(false, false));
    const client = new QueryClient();
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(() => useAppTargetsOverview(true), {
      wrapper,
    });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    const query = client
      .getQueryCache()
      .find({ queryKey: APP_TARGETS_QUERY_KEY });
    const observer = (query as any)?.observers?.[0];
    expect(observer.options.refetchInterval(query)).toBe(false);
    expect(observer.options.staleTime(query)).toBe(Infinity);
    expect(observer.options.refetchOnWindowFocus(query)).toBe(false);
  });

  it("only polls on Windows when watching settings or when a WSL target is enabled", async () => {
    overviewMock.mockResolvedValue(makeOverview(true, false));
    const client = new QueryClient();
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );

    const idleHook = renderHook(() => useAppTargetsOverview(true), { wrapper });
    await waitFor(() => expect(idleHook.result.current.isSuccess).toBe(true));
    const query = client
      .getQueryCache()
      .find({ queryKey: APP_TARGETS_QUERY_KEY });
    const idleObserver = (query as any)?.observers?.[0];
    expect(idleObserver.options.refetchInterval(query)).toBe(false);

    const watchHook = renderHook(
      () => useAppTargetsOverview(true, { watchRunning: true }),
      { wrapper },
    );
    const watchObserver = (query as any)?.observers?.[1];
    expect(watchObserver.options.refetchInterval(query)).toBe(15_000);
    watchHook.unmount();

    client.setQueryData(APP_TARGETS_QUERY_KEY, makeOverview(true, true));
    expect(idleObserver.options.refetchInterval(query)).toBe(15_000);
  });

  it("invalidates app targets and route info queries on app-targets-updated event", async () => {
    const client = new QueryClient();
    const invalidateSpy = vi.spyOn(client, "invalidateQueries");
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );

    renderHook(() => useAppTargetsEvents(), { wrapper });
    expect(registeredHandler).toBeDefined();

    await act(async () => {
      registeredHandler?.("claude");
    });

    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: APP_TARGETS_QUERY_KEY,
    });
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: WSL_ROUTE_INFO_QUERY_KEY,
    });
  });
});
