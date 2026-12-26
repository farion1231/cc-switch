import { act, renderHook } from "@testing-library/react";
import { focusManager } from "@tanstack/react-query";
import { afterEach, expect, it, vi } from "vitest";
import { useVisibleMinuteTicker } from "@/hooks/useVisibleMinuteTicker";

afterEach(() => {
  focusManager.setFocused(undefined);
  vi.useRealTimers();
});
it("stops all display ticks while hidden, catches up on show and cleans up", () => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-12-16T02:00:00+08:00"));
  focusManager.setFocused(true);
  const hook = renderHook(() => useVisibleMinuteTicker());
  const first = hook.result.current;
  act(() => {
    vi.advanceTimersByTime(30_000);
  });
  expect(hook.result.current).toBe(first + 30_000);
  act(() => {
    focusManager.setFocused(false);
  });
  const hidden = hook.result.current;
  act(() => {
    vi.advanceTimersByTime(60 * 60_000);
  });
  expect(hook.result.current).toBe(hidden);
  act(() => {
    focusManager.setFocused(true);
  });
  expect(hook.result.current).toBe(Date.now());
  hook.unmount();
  expect(vi.getTimerCount()).toBe(0);
});

it("does not schedule an interval when mounted in a hidden window", () => {
  vi.useFakeTimers();
  focusManager.setFocused(false);
  const hook = renderHook(() => useVisibleMinuteTicker());
  expect(vi.getTimerCount()).toBe(0);
  const initial = hook.result.current;
  act(() => {
    vi.advanceTimersByTime(90_000);
  });
  expect(hook.result.current).toBe(initial);
  act(() => {
    focusManager.setFocused(true);
  });
  expect(vi.getTimerCount()).toBe(1);
  act(() => {
    focusManager.setFocused(false);
  });
  expect(vi.getTimerCount()).toBe(0);
  hook.unmount();
});
