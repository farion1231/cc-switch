import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { settingsApi } from "@/lib/api/settings";
import { useSystemPromptSettings } from "@/components/settings/system-prompt/useSystemPromptSettings";

vi.mock("@/lib/api/settings", () => ({
  settingsApi: {
    getSystemPromptConfig: vi.fn(),
    setSystemPromptConfig: vi.fn(),
    getCapturedSystemPrompts: vi.fn(),
    clearCapturedSystemPrompts: vi.fn(),
  },
}));
vi.mock("@/lib/toast", () => ({ toast: { error: vi.fn() } }));

const api = vi.mocked(settingsApi);
const config = { enabled: false, captureEnabled: true, rules: [] };
const snapshot = {
  revision: "42",
  entries: [
    {
      id: "one",
      text: "demo",
      blockEnds: [4],
      truncated: false,
      apps: ["claude"],
      models: [],
      count: 1,
      firstSeen: 1,
      lastSeen: 1,
    },
  ],
};

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

async function setup() {
  const hook = renderHook((open: boolean) => useSystemPromptSettings(open), {
    initialProps: false,
  });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(0);
  });
  return hook;
}

describe("useSystemPromptSettings", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    api.getSystemPromptConfig.mockResolvedValue(config);
    api.setSystemPromptConfig.mockResolvedValue(true);
    api.getCapturedSystemPrompts.mockResolvedValue(null);
    api.clearCapturedSystemPrompts.mockResolvedValue(undefined);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.resetAllMocks();
  });

  it("keeps the previous snapshot on unchanged revisions and skips hidden polls", async () => {
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    api.getCapturedSystemPrompts.mockResolvedValueOnce(snapshot);
    const { result } = await setup();
    expect(result.current.captures).toBe(snapshot.entries);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2500);
    });
    expect(api.getCapturedSystemPrompts).toHaveBeenLastCalledWith("42");
    expect(result.current.captures).toBe(snapshot.entries);
    hidden.mockReturnValue(true);
    document.dispatchEvent(new Event("visibilitychange"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
    });
    expect(api.getCapturedSystemPrompts).toHaveBeenCalledTimes(2);
    hidden.mockReturnValue(false);
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(api.getCapturedSystemPrompts).toHaveBeenCalledTimes(3);
  });

  it("does not overlap reads or accept a stale response after a dialog opens", async () => {
    const slow = deferred<typeof snapshot>();
    api.getCapturedSystemPrompts.mockReturnValueOnce(slow.promise);
    const { result, rerender } = await setup();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(7500);
    });
    expect(api.getCapturedSystemPrompts).toHaveBeenCalledTimes(1);
    rerender(true);
    await act(async () => {
      slow.resolve(snapshot);
    });
    expect(result.current.captures).toEqual([]);
    rerender(false);
    expect(api.getCapturedSystemPrompts).toHaveBeenLastCalledWith(undefined);
    expect(api.getCapturedSystemPrompts).toHaveBeenCalledTimes(2);
  });

  it("cannot repopulate a cleared list from a late response", async () => {
    const slow = deferred<typeof snapshot>();
    api.getCapturedSystemPrompts
      .mockResolvedValueOnce(snapshot)
      .mockReturnValueOnce(slow.promise);
    const { result } = await setup();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2500);
    });
    await act(() => result.current.clearCaptures());
    await act(async () => {
      slow.resolve(snapshot);
    });
    expect(result.current.captures).toEqual([]);
    await act(() => result.current.refreshCaptures());
    expect(api.getCapturedSystemPrompts).toHaveBeenLastCalledWith(undefined);
  });

  it("serializes edits against the last successful config", async () => {
    const slow = deferred<boolean>();
    api.setSystemPromptConfig
      .mockReturnValueOnce(slow.promise)
      .mockRejectedValueOnce(new Error("test"));
    const { result } = await setup();
    await act(async () => {
      result.current.updateConfig({ enabled: true });
      result.current.updateConfig({ captureEnabled: false });
      result.current.deleteRule("unknown");
    });
    expect(api.setSystemPromptConfig).toHaveBeenCalledTimes(1);
    expect(result.current.saving).toBe(true);
    await act(async () => {
      slow.resolve(true);
    });
    expect(api.setSystemPromptConfig).toHaveBeenNthCalledWith(2, {
      ...config,
      enabled: true,
      captureEnabled: false,
    });
    expect(api.setSystemPromptConfig).toHaveBeenLastCalledWith({
      ...config,
      enabled: true,
    });
    expect(result.current.config).toEqual({ ...config, enabled: true });
    expect(result.current.saving).toBe(false);
  });

  it("prevents writing defaults until a failed load is retried", async () => {
    api.getSystemPromptConfig.mockRejectedValueOnce(new Error("test"));
    const { result } = await setup();
    expect(result.current.loadFailed).toBe(true);
    await act(async () => {
      result.current.updateConfig({ enabled: true });
    });
    expect(api.setSystemPromptConfig).not.toHaveBeenCalled();
    await act(async () => {
      result.current.retryLoad();
    });
    expect(result.current.loadFailed).toBe(false);
    expect(result.current.config).toEqual(config);
  });
});
