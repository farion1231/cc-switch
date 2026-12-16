import { render, waitFor, act, fireEvent } from "@testing-library/react";
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { ThemeProvider, useTheme } from "@/components/theme-provider";
import { invoke } from "@tauri-apps/api/core";
import * as platform from "@/lib/platform";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@/lib/platform", () => ({
  isLinux: vi.fn(() => true),
}));

function ThemeConsumer() {
  const { theme, setTheme } = useTheme();
  return (
    <div>
      <span data-testid="theme-value">{theme}</span>
      <button onClick={() => setTheme("light")}>Set Light</button>
      <button onClick={() => setTheme("dark")}>Set Dark</button>
      <button onClick={() => setTheme("system")}>Set System</button>
    </div>
  );
}

const originalMatchMediaDescriptor = Object.getOwnPropertyDescriptor(
  window,
  "matchMedia",
);

function setupMatchMedia(initialMatches: boolean) {
  let matches = initialMatches;
  const listeners = new Set<(event: MediaQueryListEvent) => void>();

  const mql = {
    media: "(prefers-color-scheme: dark)",
    get matches() {
      return matches;
    },
    onchange: null,
    addEventListener: vi.fn(
      (event: string, listener: EventListenerOrEventListenerObject) => {
        if (event === "change" && typeof listener === "function") {
          listeners.add(listener as (event: MediaQueryListEvent) => void);
        }
      },
    ),
    removeEventListener: vi.fn(
      (event: string, listener: EventListenerOrEventListenerObject) => {
        if (event === "change" && typeof listener === "function") {
          listeners.delete(listener as (event: MediaQueryListEvent) => void);
        }
      },
    ),
    addListener: vi.fn(),
    removeListener: vi.fn(),
    dispatchEvent: vi.fn(),
  } as unknown as MediaQueryList;

  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn().mockImplementation(() => mql),
  });

  return {
    dispatchChange(nextMatches: boolean) {
      matches = nextMatches;
      const event = {
        matches: nextMatches,
        media: mql.media,
      } as MediaQueryListEvent;
      for (const listener of [...listeners]) {
        listener(event);
      }
    },
    listenerCount() {
      return listeners.size;
    },
  };
}

describe("ThemeProvider", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(platform.isLinux).mockReturnValue(true);
    window.localStorage.clear();
    document.documentElement.classList.remove(
      "light",
      "dark",
      "theme-switching",
    );
  });

  afterEach(() => {
    vi.useRealTimers();
    if (originalMatchMediaDescriptor) {
      Object.defineProperty(window, "matchMedia", originalMatchMediaDescriptor);
    } else {
      delete (window as unknown as Record<string, unknown>).matchMedia;
    }
    vi.restoreAllMocks();
  });

  it("syncs system dark theme using get_system_theme command", async () => {
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "get_system_theme") return "dark";
      return undefined;
    });

    render(
      <ThemeProvider defaultTheme="system" storageKey="test-theme">
        <ThemeConsumer />
      </ThemeProvider>,
    );

    await waitFor(() => {
      expect(document.documentElement.classList.contains("dark")).toBe(true);
      expect(document.documentElement.classList.contains("light")).toBe(false);
    });

    expect(invoke).toHaveBeenCalledWith("get_system_theme");
  });

  it("syncs system light theme using get_system_theme command", async () => {
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "get_system_theme") return "light";
      return undefined;
    });

    render(
      <ThemeProvider defaultTheme="system" storageKey="test-theme">
        <ThemeConsumer />
      </ThemeProvider>,
    );

    await waitFor(() => {
      expect(document.documentElement.classList.contains("light")).toBe(true);
      expect(document.documentElement.classList.contains("dark")).toBe(false);
    });
  });

  it("applies fixed theme when set to light or dark", async () => {
    render(
      <ThemeProvider defaultTheme="dark" storageKey="test-theme">
        <ThemeConsumer />
      </ThemeProvider>,
    );

    await waitFor(() => {
      expect(document.documentElement.classList.contains("dark")).toBe(true);
    });

    expect(invoke).toHaveBeenCalledWith("set_window_theme", { theme: "dark" });
    expect(invoke).not.toHaveBeenCalledWith("get_system_theme");
  });

  it("polls periodically every 2s on Linux", async () => {
    vi.useFakeTimers();
    vi.mocked(platform.isLinux).mockReturnValue(true);
    let themeValue = "dark";
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "get_system_theme") return themeValue;
      return undefined;
    });

    render(
      <ThemeProvider defaultTheme="system" storageKey="test-theme">
        <ThemeConsumer />
      </ThemeProvider>,
    );

    const getSystemThemeCalls = () =>
      vi
        .mocked(invoke)
        .mock.calls.filter(([cmd]) => cmd === "get_system_theme");

    // Initial mount sync
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(getSystemThemeCalls()).toHaveLength(1);
    expect(document.documentElement.classList.contains("dark")).toBe(true);

    // Theme changes on system
    themeValue = "light";
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });

    expect(getSystemThemeCalls()).toHaveLength(2);
    expect(document.documentElement.classList.contains("light")).toBe(true);
    expect(document.documentElement.classList.contains("dark")).toBe(false);
  });

  it("follows matchMedia directly without polling or IPC on non-Linux platforms", async () => {
    vi.useFakeTimers();
    vi.mocked(platform.isLinux).mockReturnValue(false);
    const media = setupMatchMedia(false);

    const { unmount } = render(
      <ThemeProvider defaultTheme="system" storageKey="test-theme">
        <ThemeConsumer />
      </ThemeProvider>,
    );

    const getSystemThemeCalls = () =>
      vi
        .mocked(invoke)
        .mock.calls.filter(([cmd]) => cmd === "get_system_theme");

    expect(document.documentElement.classList.contains("light")).toBe(true);
    expect(document.documentElement.classList.contains("dark")).toBe(false);
    expect(getSystemThemeCalls()).toHaveLength(0);
    expect(media.listenerCount()).toBe(1);

    // Advance timers - on non-Linux, setInterval was not scheduled
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
    });
    expect(getSystemThemeCalls()).toHaveLength(0);

    // Live matchMedia change updates immediately without IPC
    act(() => {
      media.dispatchChange(true);
    });
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(document.documentElement.classList.contains("light")).toBe(false);

    act(() => {
      media.dispatchChange(false);
    });
    expect(document.documentElement.classList.contains("light")).toBe(true);
    expect(document.documentElement.classList.contains("dark")).toBe(false);
    expect(getSystemThemeCalls()).toHaveLength(0);

    unmount();
    expect(media.listenerCount()).toBe(0);
  });

  it("prevents overlapping concurrent get_system_theme calls via in-flight guard", async () => {
    vi.useFakeTimers();
    vi.mocked(platform.isLinux).mockReturnValue(true);

    let resolveFirstCall: (val: string) => void;
    const firstCallPromise = new Promise<string>((resolve) => {
      resolveFirstCall = resolve;
    });

    let callCount = 0;
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "get_system_theme") {
        callCount++;
        if (callCount === 1) {
          return firstCallPromise;
        }
        return "light";
      }
      return undefined;
    });

    render(
      <ThemeProvider defaultTheme="system" storageKey="test-theme">
        <ThemeConsumer />
      </ThemeProvider>,
    );

    // First call started but hasn't resolved
    expect(callCount).toBe(1);

    // Advance 2s while first call is still in flight
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });

    // in-flight guard should have skipped the tick without queueing a retry
    expect(callCount).toBe(1);

    // Resolve first call
    await act(async () => {
      resolveFirstCall!("dark");
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(callCount).toBe(1);
    expect(document.documentElement.classList.contains("dark")).toBe(true);

    // Now that in-flight is cleared, next 2s tick should proceed
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(callCount).toBe(2);
    expect(document.documentElement.classList.contains("light")).toBe(true);
  });

  it("re-probes immediately on Linux when a media change arrives while get_system_theme is in flight", async () => {
    vi.useFakeTimers();
    vi.mocked(platform.isLinux).mockReturnValue(true);
    const media = setupMatchMedia(false);

    let resolveFirstCall!: (val: string) => void;
    const firstCallPromise = new Promise<string>((resolve) => {
      resolveFirstCall = resolve;
    });
    let resolveSecondCall!: (val: string) => void;
    const secondCallPromise = new Promise<string>((resolve) => {
      resolveSecondCall = resolve;
    });

    let callCount = 0;
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "get_system_theme") {
        callCount++;
        if (callCount === 1) return firstCallPromise;
        return secondCallPromise;
      }
      return undefined;
    });

    render(
      <ThemeProvider defaultTheme="system" storageKey="test-theme">
        <ThemeConsumer />
      </ThemeProvider>,
    );

    expect(callCount).toBe(1);

    // System theme flips while initial probe is still pending; must queue a resync
    // instead of spawning a concurrent call.
    act(() => {
      media.dispatchChange(true);
    });
    expect(callCount).toBe(1);

    // First probe returns stale "light"; must be discarded and immediately re-probe.
    await act(async () => {
      resolveFirstCall("light");
      await Promise.resolve();
    });
    expect(callCount).toBe(2);
    expect(document.documentElement.classList.contains("light")).toBe(false);

    // Second probe resolves with updated "dark".
    await act(async () => {
      resolveSecondCall("dark");
      await Promise.resolve();
    });
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(document.documentElement.classList.contains("light")).toBe(false);
  });

  it("falls back to matchMedia on Linux when get_system_theme returns null or rejects", async () => {
    vi.useFakeTimers();
    vi.mocked(platform.isLinux).mockReturnValue(true);
    const media = setupMatchMedia(true);

    let mode: "null" | "reject" = "null";
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "get_system_theme") {
        if (mode === "reject") throw new Error("portal unavailable");
        return null;
      }
      return undefined;
    });

    render(
      <ThemeProvider defaultTheme="system" storageKey="test-theme">
        <ThemeConsumer />
      </ThemeProvider>,
    );

    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(document.documentElement.classList.contains("dark")).toBe(true);

    mode = "reject";
    const debugSpy = vi.spyOn(console, "debug").mockImplementation(() => {});
    act(() => {
      media.dispatchChange(false);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(document.documentElement.classList.contains("light")).toBe(true);
    expect(debugSpy).toHaveBeenCalled();
  });

  it("ignores stale in-flight get_system_theme resolution after switching away from system mode", async () => {
    vi.mocked(platform.isLinux).mockReturnValue(true);

    let resolveProbe!: (val: string) => void;
    const probePromise = new Promise<string>((resolve) => {
      resolveProbe = resolve;
    });

    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "get_system_theme") return probePromise;
      return undefined;
    });

    const { getByText } = render(
      <ThemeProvider defaultTheme="system" storageKey="test-theme">
        <ThemeConsumer />
      </ThemeProvider>,
    );

    fireEvent.click(getByText("Set Light"));
    expect(document.documentElement.classList.contains("light")).toBe(true);

    await act(async () => {
      resolveProbe("dark");
      await Promise.resolve();
    });

    expect(document.documentElement.classList.contains("light")).toBe(true);
    expect(document.documentElement.classList.contains("dark")).toBe(false);
  });
});
