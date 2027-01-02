import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { UsageDateRangePicker } from "@/components/usage/UsageDateRangePicker";

const firstDateQuery = vi.hoisted(() => ({
  current: {
    isSuccess: true,
    isError: false,
    data: "2025-06-01" as string | null | undefined,
  },
}));

vi.mock("@/lib/query/usage", () => ({
  useUsageFirstDate: () => firstDateQuery.current,
}));

function toTs(d: Date): number {
  return Math.floor(d.getTime() / 1000);
}

function openPicker(onApply = vi.fn()) {
  render(
    <UsageDateRangePicker
      selection={{ preset: "7d" }}
      onApply={onApply}
      triggerLabel="7d"
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: /7d/ }));
  return onApply;
}

describe("UsageDateRangePicker bounds", () => {
  beforeEach(() => {
    firstDateQuery.current = {
      isSuccess: true,
      isError: false,
      data: "2025-06-01",
    };
  });

  it("does not apply a custom range before the first usage date is known", () => {
    firstDateQuery.current = {
      isSuccess: false,
      isError: false,
      data: undefined,
    };
    const onApply = openPicker();
    const confirm = screen.getByRole("button", { name: "common.confirm" });
    expect(confirm).toBeDisabled();
    fireEvent.click(confirm);
    expect(onApply).not.toHaveBeenCalled();
  });

  it("still applies a custom range when the first usage date query fails", () => {
    firstDateQuery.current = {
      isSuccess: false,
      isError: true,
      data: undefined,
    };
    const onApply = openPicker();
    const [, endInput] =
      document.querySelectorAll<HTMLInputElement>('input[type="date"]');
    fireEvent.change(endInput, { target: { value: "9999-12-31" } });
    const confirm = screen.getByRole("button", { name: "common.confirm" });
    expect(confirm).toBeEnabled();
    fireEvent.click(confirm);

    expect(onApply).toHaveBeenCalledTimes(1);
    const now = new Date();
    expect(onApply.mock.calls[0][0].customEndDate).toBe(
      toTs(
        new Date(now.getFullYear(), now.getMonth(), now.getDate(), 23, 59, 59),
      ),
    );
  });

  // #9691：选到 1905 年会让趋势图按天画四万多根柱子，卡死界面
  it("clamps a start date typed before the first usage day", () => {
    const onApply = openPicker();
    const [startInput] =
      document.querySelectorAll<HTMLInputElement>('input[type="date"]');
    expect(startInput.min).toBe("2025-06-01");
    fireEvent.change(startInput, { target: { value: "1905-11-18" } });
    fireEvent.click(screen.getByRole("button", { name: "common.confirm" }));

    expect(onApply).toHaveBeenCalledTimes(1);
    const applied = onApply.mock.calls[0][0];
    expect(applied.preset).toBe("custom");
    expect(applied.customStartDate).toBe(toTs(new Date(2025, 5, 1)));
  });

  // #9699：逐位键入年份时浏览器先给出 0002、0020、0202 这样没打完的值，
  // 不能提交成 1902 / 1905，也不能把框里的值改掉打断输入
  it("keeps a year being typed digit by digit", () => {
    const onApply = openPicker();
    const [startInput] =
      document.querySelectorAll<HTMLInputElement>('input[type="date"]');
    for (const value of [
      "0002-11-18",
      "0020-11-18",
      "0202-11-18",
      "2025-11-18",
    ]) {
      fireEvent.change(startInput, { target: { value } });
      expect(startInput.value).toBe(value);
    }
    fireEvent.click(screen.getByRole("button", { name: "common.confirm" }));

    const applied = new Date(onApply.mock.calls[0][0].customStartDate * 1000);
    expect([
      applied.getFullYear(),
      applied.getMonth(),
      applied.getDate(),
    ]).toEqual([2025, 10, 18]);
  });

  it("drops an unfinished year on blur without changing the start", () => {
    const onApply = openPicker();
    const [startInput] =
      document.querySelectorAll<HTMLInputElement>('input[type="date"]');
    const original = startInput.value;
    fireEvent.focus(startInput);
    fireEvent.change(startInput, { target: { value: "0002-11-18" } });
    expect(startInput.value).toBe("0002-11-18");
    fireEvent.blur(startInput);
    expect(startInput.value).toBe(original);

    fireEvent.click(screen.getByRole("button", { name: "common.confirm" }));
    const applied = new Date(onApply.mock.calls[0][0].customStartDate * 1000);
    expect(applied.getFullYear()).toBe(Number(original.slice(0, 4)));
  });

  it("clamps an end date typed after today", () => {
    const onApply = openPicker();
    const [, endInput] =
      document.querySelectorAll<HTMLInputElement>('input[type="date"]');
    fireEvent.change(endInput, { target: { value: "9999-12-31" } });
    fireEvent.click(screen.getByRole("button", { name: "common.confirm" }));

    const now = new Date();
    const endOfToday = toTs(
      new Date(now.getFullYear(), now.getMonth(), now.getDate(), 23, 59, 59),
    );
    expect(onApply.mock.calls[0][0].customEndDate).toBe(endOfToday);
  });

  it("disables calendar days after today", () => {
    const now = new Date();
    const todayStart = toTs(
      new Date(now.getFullYear(), now.getMonth(), now.getDate()),
    );
    render(
      <UsageDateRangePicker
        selection={{
          preset: "custom",
          customStartDate: todayStart,
          customEndDate: toTs(now),
        }}
        onApply={vi.fn()}
        triggerLabel="custom"
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: /custom/ }));
    // 日历停在本月，42 格网格末尾总有下个月的几天
    const days = Array.from(
      document.querySelectorAll<HTMLButtonElement>("button[aria-pressed]"),
    ).filter((btn) => /^\d+$/.test(btn.textContent ?? ""));
    expect(days).toHaveLength(42);
    const todayBtn = days.find(
      (btn) => btn.getAttribute("aria-current") === "date",
    );
    expect(todayBtn).toBeDefined();
    expect(todayBtn).not.toBeDisabled();
    const todayIndex = days.indexOf(todayBtn!);
    days.forEach((btn, index) => {
      if (index > todayIndex) expect(btn).toBeDisabled();
      else expect(btn).not.toBeDisabled();
    });
  });
});

// #4501：从日历或日期框选日期就是选整天，不沿用草稿里原来的时分
describe("UsageDateRangePicker full-day selection", () => {
  beforeEach(() => {
    firstDateQuery.current = {
      isSuccess: true,
      isError: false,
      data: "2025-06-01",
    };
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 5, 22, 11, 23, 45));
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  function renderOpen(
    selection: Parameters<typeof UsageDateRangePicker>[0]["selection"],
    onApply = vi.fn(),
  ) {
    render(
      <UsageDateRangePicker
        selection={selection}
        onApply={onApply}
        triggerLabel="range"
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: /range/ }));
    return onApply;
  }

  // 日历停在 2026 年 6 月：网格开头是 5 月 31 日，结尾的 7 月几天都晚于今天、不可点
  function clickJuneDay(day: number) {
    const button = Array.from(
      document.querySelectorAll<HTMLButtonElement>("button[aria-pressed]"),
    ).find((btn) => btn.textContent === String(day) && !btn.disabled);
    expect(button).toBeDefined();
    fireEvent.click(button!);
  }

  // 6 月 22 日是模拟的今天，也应包含最后 59 秒。
  it.each([1, 22])("uses the full local day when selecting June %i", (day) => {
    const onApply = renderOpen({ preset: "1d" });
    clickJuneDay(day);
    fireEvent.click(screen.getByRole("button", { name: "common.confirm" }));

    expect(onApply).toHaveBeenCalledWith({
      preset: "custom",
      customStartDate: toTs(new Date(2026, 5, day, 0, 0, 0)),
      customEndDate: toTs(new Date(2026, 5, day, 23, 59, 59)),
      liveEndTime: false,
    });
  });

  it("defaults an edited end date to the end of that local day", () => {
    const start = toTs(new Date(2026, 5, 1, 0, 0, 0));
    const onApply = renderOpen({
      preset: "custom",
      customStartDate: start,
      customEndDate: toTs(new Date(2026, 5, 1, 23, 59, 59)),
    });
    const [, endInput] =
      document.querySelectorAll<HTMLInputElement>('input[type="date"]');
    fireEvent.change(endInput, { target: { value: "2026-06-03" } });
    fireEvent.click(screen.getByRole("button", { name: "common.confirm" }));

    expect(onApply).toHaveBeenCalledWith({
      preset: "custom",
      customStartDate: start,
      customEndDate: toTs(new Date(2026, 5, 3, 23, 59, 59)),
      liveEndTime: false,
    });
  });

  it("preserves a drafted end date when refining the start date", () => {
    const onApply = renderOpen({ preset: "1d" });
    clickJuneDay(1);
    clickJuneDay(3);
    const [startInput] =
      document.querySelectorAll<HTMLInputElement>('input[type="date"]');
    fireEvent.focus(startInput);
    clickJuneDay(2);
    fireEvent.click(screen.getByRole("button", { name: "common.confirm" }));

    expect(onApply).toHaveBeenCalledWith({
      preset: "custom",
      customStartDate: toTs(new Date(2026, 5, 2, 0, 0, 0)),
      customEndDate: toTs(new Date(2026, 5, 3, 23, 59, 59)),
      liveEndTime: false,
    });
  });

  it("treats an end date picked before the start as a new single day", () => {
    const onApply = renderOpen({
      preset: "custom",
      customStartDate: toTs(new Date(2026, 5, 10, 0, 0, 0)),
      customEndDate: toTs(new Date(2026, 5, 12, 23, 59, 59)),
    });
    const [, endInput] =
      document.querySelectorAll<HTMLInputElement>('input[type="date"]');
    fireEvent.focus(endInput);
    clickJuneDay(5);
    fireEvent.click(screen.getByRole("button", { name: "common.confirm" }));

    expect(onApply).toHaveBeenCalledWith({
      preset: "custom",
      customStartDate: toTs(new Date(2026, 5, 5, 0, 0, 0)),
      customEndDate: toTs(new Date(2026, 5, 5, 23, 59, 59)),
      liveEndTime: false,
    });
  });
});
