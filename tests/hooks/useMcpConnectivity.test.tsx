import { StrictMode, type PropsWithChildren } from "react";
import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useMcpConnectivity } from "@/hooks/useMcpConnectivity";
import { mcpApi, type McpConnectivityResult } from "@/lib/api/mcp";
import type { McpServersMap } from "@/types";

vi.mock("@/lib/api/mcp", () => ({
  mcpApi: {
    startConnectivityChecks: vi.fn(),
    cancelConnectivityChecks: vi.fn(),
  },
}));

const servers = (enabled = true, command = "example"): McpServersMap => ({
  example: {
    id: "example",
    name: "Example",
    server: { command },
    apps: {
      claude: enabled,
      codex: false,
      gemini: false,
      opencode: false,
      openclaw: false,
      hermes: false,
    },
  },
});

const delivery = (call = 0) =>
  vi.mocked(mcpApi.startConnectivityChecks).mock.calls[call][1];

describe("MCP connectivity hook", () => {
  beforeEach(() => {
    sessionStorage.clear();
    vi.mocked(mcpApi.startConnectivityChecks)
      .mockReset()
      .mockResolvedValue("batch");
    vi.mocked(mcpApi.cancelConnectivityChecks).mockReset().mockResolvedValue();
  });

  it("auto-checks enabled servers on load while ignoring disabled ones", () => {
    const disabled = { ...servers(false).example, id: "disabled" };
    const { result, rerender } = renderHook(
      ({ data }) => useMcpConnectivity(data),
      { initialProps: { data: undefined as McpServersMap | undefined } },
    );
    expect(result.current.canCheck).toBe(false);
    expect(mcpApi.startConnectivityChecks).not.toHaveBeenCalled();

    rerender({ data: { ...servers(false), disabled } });
    expect(result.current.states).toEqual({});
    expect(result.current.canCheck).toBe(false);
    expect(mcpApi.startConnectivityChecks).not.toHaveBeenCalled();

    rerender({ data: { ...servers(), disabled } });
    expect(mcpApi.startConnectivityChecks).toHaveBeenCalledWith(
      ["example"],
      expect.any(Function),
    );
    expect(result.current.states.example).toBe("checking");
    expect(result.current.checking).toBe(true);
    expect(result.current.canCheck).toBe(true);

    act(() => delivery()({ serverId: "example", status: "connected" }));
    expect(result.current.states.example).toBe("connected");
    expect(result.current.checking).toBe(false);
  });

  it("persists hashed results across reloads without storing credentials and refreshes in background", () => {
    const secretServer: McpServersMap = {
      example: {
        id: "example",
        name: "Example",
        server: {
          type: "http",
          url: "https://secret.example.com/mcp?token=super-secret",
          headers: { Authorization: "Bearer top-secret-token" },
        },
        apps: {
          claude: true,
          codex: false,
          gemini: false,
          opencode: false,
          openclaw: false,
          hermes: false,
        },
      },
    };

    const first = renderHook(() => useMcpConnectivity(secretServer));
    expect(first.result.current.states.example).toBe("checking");
    act(() => delivery(0)({ serverId: "example", status: "connected" }));
    expect(first.result.current.states.example).toBe("connected");

    const stored =
      sessionStorage.getItem("cc-switch:mcp-connectivity:v1") ?? "";
    expect(stored).toContain('"state":"connected"');
    expect(stored).not.toContain("super-secret");
    expect(stored).not.toContain("top-secret-token");
    expect(stored).not.toContain("secret.example.com");

    first.unmount();

    const reloaded = renderHook(() => useMcpConnectivity(secretServer));
    // Shows cached status immediately without blocking the manual Check button.
    expect(reloaded.result.current.states.example).toBe("connected");
    expect(reloaded.result.current.checking).toBe(false);
    expect(mcpApi.startConnectivityChecks).toHaveBeenCalledTimes(2);

    // Background refresh updates promptly if live status changed.
    act(() => delivery(1)({ serverId: "example", status: "failed" }));
    expect(reloaded.result.current.states.example).toBe("disconnected");
    expect(reloaded.result.current.checking).toBe(false);
  });

  it("allows manual checkAll during silent background refresh and prunes deleted servers", () => {
    const other = { ...servers().example, id: "other" };
    const first = renderHook(() => useMcpConnectivity({ ...servers(), other }));
    act(() => {
      delivery(0)({ serverId: "example", status: "connected" });
      delivery(0)({ serverId: "other", status: "connected" });
    });
    expect(
      JSON.parse(
        sessionStorage.getItem("cc-switch:mcp-connectivity:v1") ?? "{}",
      ),
    ).toHaveProperty("example");
    first.unmount();

    const reloaded = renderHook(({ data }) => useMcpConnectivity(data), {
      initialProps: { data: { ...servers(), other } },
    });
    expect(reloaded.result.current.states.example).toBe("connected");
    expect(reloaded.result.current.checking).toBe(false);

    // Manual checkAll replaces the silent refresh with a visible foreground check.
    act(() => reloaded.result.current.checkAll());
    expect(reloaded.result.current.states.example).toBe("checking");
    expect(reloaded.result.current.checking).toBe(true);
    act(() => {
      delivery(2)({ serverId: "example", status: "connected" });
      delivery(2)({ serverId: "other", status: "connected" });
    });
    expect(reloaded.result.current.checking).toBe(false);

    // Removing a server prunes its cached entry from sessionStorage.
    reloaded.rerender({ data: { other } });
    const stored = JSON.parse(
      sessionStorage.getItem("cc-switch:mcp-connectivity:v1") ?? "{}",
    );
    expect(stored).not.toHaveProperty("example");
    expect(stored).toHaveProperty("other");
  });

  it("checks a single server manually and ignores disabled ones", () => {
    const { result, rerender } = renderHook(
      ({ data }) => useMcpConnectivity(data),
      { initialProps: { data: servers(false) } },
    );
    act(() => result.current.checkServer("example"));
    expect(mcpApi.startConnectivityChecks).not.toHaveBeenCalled();

    rerender({ data: servers() });
    expect(mcpApi.startConnectivityChecks).toHaveBeenCalledTimes(1);
    act(() => delivery(0)({ serverId: "example", status: "connected" }));

    act(() => result.current.checkServer("example"));
    expect(mcpApi.startConnectivityChecks).toHaveBeenCalledTimes(2);
    expect(result.current.states.example).toBe("checking");
    act(() => delivery(1)({ serverId: "example", status: "failed" }));
    expect(result.current.states.example).toBe("disconnected");
  });

  it("keeps a sign-in requirement apart from a failed connection", () => {
    const { result } = renderHook(() => useMcpConnectivity(servers()));
    act(() => delivery()({ serverId: "example", status: "authRequired" }));
    expect(result.current.states.example).toBe("authRequired");
    expect(result.current.checking).toBe(false);
  });

  it("keeps results on metadata changes and re-checks when config changes or server is re-enabled", () => {
    const { result, rerender } = renderHook(
      ({ data }) => useMcpConnectivity(data),
      { initialProps: { data: servers() } },
    );
    act(() => delivery(0)({ serverId: "example", status: "connected" }));
    const data = servers();
    data.example.name = "Renamed";
    data.example.apps.codex = true;
    rerender({ data });
    expect(result.current.states.example).toBe("connected");
    expect(mcpApi.startConnectivityChecks).toHaveBeenCalledTimes(1);

    rerender({ data: servers(true, "changed") });
    expect(result.current.states.example).toBe("checking");
    expect(mcpApi.startConnectivityChecks).toHaveBeenCalledTimes(2);
    act(() => delivery(1)({ serverId: "example", status: "connected" }));
    expect(result.current.states.example).toBe("connected");

    rerender({ data: servers(false, "changed") });
    expect(result.current.states.example).toBeUndefined();

    rerender({ data: servers(true, "changed") });
    expect(mcpApi.startConnectivityChecks).toHaveBeenCalledTimes(3);
  });

  it("replaces running checks and ignores their late results", async () => {
    let batch = 0;
    vi.mocked(mcpApi.startConnectivityChecks).mockImplementation(
      async () => `batch-${++batch}`,
    );
    const { result } = renderHook(() => useMcpConnectivity(servers()));
    act(() => result.current.checkAll());
    await waitFor(() =>
      expect(mcpApi.cancelConnectivityChecks).toHaveBeenCalledWith("batch-1"),
    );
    act(() => delivery(0)({ serverId: "example", status: "connected" }));
    expect(result.current.states.example).toBe("checking");
    act(() => delivery(1)({ serverId: "example", status: "failed" }));
    expect(result.current.states.example).toBe("disconnected");
  });

  it("does not start a second check for a server already being checked", () => {
    const { result } = renderHook(() => useMcpConnectivity(servers()));
    expect(mcpApi.startConnectivityChecks).toHaveBeenCalledTimes(1);
    act(() => result.current.checkServer("example"));
    expect(mcpApi.startConnectivityChecks).toHaveBeenCalledTimes(1);
    expect(result.current.states.example).toBe("checking");
    act(() => delivery()({ serverId: "example", status: "connected" }));
    expect(result.current.states.example).toBe("connected");
    act(() => result.current.checkServer("example"));
    expect(mcpApi.startConnectivityChecks).toHaveBeenCalledTimes(2);
  });

  it("lets a check of an edited config win over the older running one", () => {
    const { result, rerender } = renderHook(
      ({ data }) => useMcpConnectivity(data),
      { initialProps: { data: servers() } },
    );
    rerender({ data: servers(true, "changed") });
    expect(mcpApi.startConnectivityChecks).toHaveBeenCalledTimes(2);
    act(() => delivery(1)({ serverId: "example", status: "connected" }));
    act(() => delivery(0)({ serverId: "example", status: "failed" }));
    expect(result.current.states.example).toBe("connected");
  });

  it("does not leave a replaced check stuck when its server was disabled", () => {
    const other = { ...servers().example, id: "other" };
    const { result, rerender } = renderHook(
      ({ data }) => useMcpConnectivity(data),
      { initialProps: { data: { ...servers(), other } } },
    );
    rerender({ data: { ...servers(false), other } });
    act(() => result.current.checkAll());
    expect(vi.mocked(mcpApi.startConnectivityChecks).mock.calls[1][0]).toEqual([
      "other",
    ]);
    rerender({ data: { ...servers(), other } });
    expect(result.current.states.example).toBe("checking");
    act(() => delivery(0)({ serverId: "example", status: "failed" }));
    act(() => delivery(1)({ serverId: "other", status: "connected" }));
    expect(result.current.states.example).toBe("checking");
    act(() => delivery(2)({ serverId: "example", status: "connected" }));
    expect(result.current.states.example).toBe("connected");
    expect(result.current.checking).toBe(false);
  });

  it("cancels running checks when leaving, even before the backend registers them", async () => {
    let register!: (id: string) => void;
    vi.mocked(mcpApi.startConnectivityChecks).mockReturnValueOnce(
      new Promise((resolve) => {
        register = resolve;
      }),
    );
    const { unmount } = renderHook(() => useMcpConnectivity(servers()));
    unmount();
    await act(async () => register("late-batch"));
    expect(mcpApi.cancelConnectivityChecks).toHaveBeenCalledWith("late-batch");
  });

  it("does not cancel batches that already finished", async () => {
    const { unmount } = renderHook(() => useMcpConnectivity(servers()));
    act(() => delivery()({ serverId: "example", status: "connected" }));
    unmount();
    await Promise.resolve();
    expect(mcpApi.cancelConnectivityChecks).not.toHaveBeenCalled();
  });

  it("shows a failed start as disconnected without retrying", async () => {
    vi.mocked(mcpApi.startConnectivityChecks).mockRejectedValueOnce(
      new Error("IPC failed"),
    );
    const { result } = renderHook(() => useMcpConnectivity(servers()));
    await waitFor(() =>
      expect(result.current.states.example).toBe("disconnected"),
    );
    expect(mcpApi.startConnectivityChecks).toHaveBeenCalledTimes(1);
  });

  it("cancels StrictMode's first probe and settles the active mount", async () => {
    let batch = 0;
    const callbacks: ((result: McpConnectivityResult) => void)[] = [];
    vi.mocked(mcpApi.startConnectivityChecks).mockImplementation(
      async (_ids, onResult) => {
        callbacks.push(onResult);
        return `batch-${++batch}`;
      },
    );
    const { result } = renderHook(() => useMcpConnectivity(servers()), {
      wrapper: ({ children }: PropsWithChildren) => (
        <StrictMode>{children}</StrictMode>
      ),
    });
    await waitFor(() =>
      expect(mcpApi.cancelConnectivityChecks).toHaveBeenCalledWith("batch-1"),
    );
    expect(callbacks).toHaveLength(2);
    act(() => callbacks[1]({ serverId: "example", status: "connected" }));
    expect(result.current.states.example).toBe("connected");
  });
});
