import { createEvent, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  HEATMAP_RAW_RETENTION_DAYS,
  UsageHeatmap,
  buildHeatmapUsageSelection,
  isSingleDayArchived,
  normalizeHeatmapRange,
  resolveHeatmapDayClick,
  summarizeHeatmapRange,
} from "@/components/usage/UsageHeatmap";
import type { UsageTrendStatLike } from "@/components/usage/UsageTrendChart";

const hoisted = vi.hoisted(() => ({
  firstDate: "2026-09-01",
  trends: [] as UsageTrendStatLike[],
  lastTrendProps: null as null | {
    range: {
      preset: string;
      customStartDate?: number;
      customEndDate?: number;
      liveEndTime?: boolean;
    };
    metric: string;
    embedded?: boolean;
  },
}));

vi.mock("@/lib/query/usage", () => ({
  useUsageFirstDate: () => ({
    isSuccess: true,
    isPending: false,
    data: hoisted.firstDate,
  }),
  useUsageTrends: () => ({
    isLoading: false,
    data: hoisted.trends,
  }),
}));

vi.mock("@/hooks/useMoneyFormat", () => ({
  useMoneyFormat: () => ({
    money: (value: unknown, digits = 2) =>
      `$${Number(value ?? 0).toFixed(digits)}`,
    moneyTick: (value: unknown) => `$${Number(value ?? 0)}`,
    rate: 1,
    currency: "USD",
  }),
}));

vi.mock("@/components/usage/UsageTrendChart", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/components/usage/UsageTrendChart")>();
  return {
    ...actual,
    UsageTrendChart: (props: {
      range: {
        preset: string;
        customStartDate?: number;
        customEndDate?: number;
        liveEndTime?: boolean;
      };
      metric: string;
      embedded?: boolean;
    }) => {
      hoisted.lastTrendProps = props;
      return (
        <div
          data-testid="mock-heatmap-trend-chart"
          data-start={String(props.range.customStartDate ?? "")}
          data-end={String(props.range.customEndDate ?? "")}
          data-live-end={String(Boolean(props.range.liveEndTime))}
          data-embedded={String(Boolean(props.embedded))}
          data-metric={props.metric}
        />
      );
    },
  };
});

function localDay(daysAgo: number): Date {
  const now = new Date();
  return new Date(now.getFullYear(), now.getMonth(), now.getDate() - daysAgo);
}

function dayButtonKey(date: Date): string {
  return `${date.getFullYear()}-${date.getMonth() + 1}-${date.getDate()}`;
}

function localTimestampString(date: Date): string {
  const y = date.getFullYear();
  const m = String(date.getMonth() + 1).padStart(2, "0");
  const d = String(date.getDate()).padStart(2, "0");
  return `${y}-${m}-${d}T00:00:00`;
}

function makeStat(
  date: Date,
  overrides: Partial<UsageTrendStatLike> = {},
): UsageTrendStatLike {
  return {
    date: localTimestampString(date),
    requestCount: 10,
    totalInputTokens: 1_000,
    totalOutputTokens: 500,
    totalCacheCreationTokens: 200,
    totalCacheReadTokens: 8_800,
    totalCost: "1.25",
    ...overrides,
  };
}

function getDayCell(date: Date): HTMLElement {
  const key = dayButtonKey(date);
  const el = document.querySelector<HTMLElement>(`[data-day-key="${key}"]`);
  if (!el) {
    throw new Error(`Day cell not found for key: ${key}`);
  }
  return el;
}

describe("UsageHeatmap selection & range helpers", () => {
  it("normalizes arbitrary endpoint order to [start, end] at local midnight", () => {
    const earlier = new Date(2026, 9, 10, 15, 30);
    const later = new Date(2026, 9, 14, 9, 15);
    const normalized = normalizeHeatmapRange(later, earlier);
    expect(normalized.start).toEqual(new Date(2026, 9, 10, 0, 0, 0, 0));
    expect(normalized.end).toEqual(new Date(2026, 9, 14, 0, 0, 0, 0));
  });

  it("builds local 00:00:00–23:59:59 custom range with liveEndTime false", () => {
    const start = new Date(2026, 10, 20);
    const end = new Date(2026, 10, 22);
    const selection = buildHeatmapUsageSelection({ start, end });
    expect(selection).toEqual({
      preset: "custom",
      customStartDate: Math.floor(
        new Date(2026, 10, 20, 0, 0, 0).getTime() / 1000,
      ),
      customEndDate: Math.floor(
        new Date(2026, 10, 22, 23, 59, 59).getTime() / 1000,
      ),
      liveEndTime: false,
    });
  });

  it("flags single-day selections at or beyond retention days as archived, but allows multi-day", () => {
    const today = new Date(2026, 10, 26);
    const recent = new Date(2026, 10, 26 - (HEATMAP_RAW_RETENTION_DAYS - 1));
    const archived = new Date(2026, 10, 26 - HEATMAP_RAW_RETENTION_DAYS);

    expect(isSingleDayArchived({ start: recent, end: recent }, today)).toBe(
      false,
    );
    expect(isSingleDayArchived({ start: archived, end: archived }, today)).toBe(
      true,
    );
    expect(isSingleDayArchived({ start: archived, end: recent }, today)).toBe(
      false,
    );
  });

  it("summarizes weighted cache hit rate and totals across days", () => {
    const d1 = new Date(2026, 10, 20);
    const d3 = new Date(2026, 10, 22);
    const today = new Date(2026, 10, 26);

    const byDay = new Map<string, UsageTrendStatLike>([
      [
        dayButtonKey(d1),
        makeStat(d1, {
          requestCount: 4,
          totalInputTokens: 100,
          totalOutputTokens: 50,
          totalCacheCreationTokens: 0,
          totalCacheReadTokens: 900,
          totalCost: "1.5",
        }),
      ],
      // d2 故意留空，验证空日计入总天数但不算活跃天
      [
        dayButtonKey(d3),
        makeStat(d3, {
          requestCount: 6,
          totalInputTokens: 500,
          totalOutputTokens: 100,
          totalCacheCreationTokens: 0,
          totalCacheReadTokens: 500,
          totalCost: "2.5",
        }),
      ],
    ]);

    const summary = summarizeHeatmapRange({ start: d1, end: d3 }, byDay, today);
    expect(summary.days).toBe(3);
    expect(summary.activeDays).toBe(2);
    expect(summary.requests).toBe(10);
    // d1: 1050, d3: 1100
    expect(summary.tokens).toBe(2150);
    expect(summary.cost).toBeCloseTo(4.0);
    // 加权命中率 = (900 + 500) / ((100 + 900) + (500 + 500)) = 1400 / 2000 = 0.7
    expect(summary.hitRate).toBeCloseTo(0.7);
  });

  it("resolves plain clicks, Shift+click ranges, re-adjustment around anchor, and collapsing back to a single day", () => {
    const d1 = new Date(2026, 10, 20);
    const d2 = new Date(2026, 10, 22);
    const d3 = new Date(2026, 10, 25);

    // 1. Plain click from empty opens single day and sets anchor
    const s1 = resolveHeatmapDayClick(
      { selectedRange: null, rangeAnchor: null },
      d2,
      false,
    );
    expect(s1).toEqual({
      selectedRange: { start: d2, end: d2 },
      rangeAnchor: d2,
    });

    // 2. Second plain click on same day toggles closed
    expect(resolveHeatmapDayClick(s1, d2, false)).toEqual({
      selectedRange: null,
      rangeAnchor: null,
    });

    // 3. Plain click on different day switches single day and updates anchor
    const s2 = resolveHeatmapDayClick(s1, d3, false);
    expect(s2).toEqual({
      selectedRange: { start: d3, end: d3 },
      rangeAnchor: d3,
    });

    // 4. Shift+click in reverse order normalizes [d1, d3] while keeping anchor d3
    const s3 = resolveHeatmapDayClick(s2, d1, true);
    expect(s3).toEqual({
      selectedRange: { start: d1, end: d3 },
      rangeAnchor: d3,
    });

    // 5. Subsequent Shift+click re-adjusts range around preserved anchor d3
    const s4 = resolveHeatmapDayClick(s3, d2, true);
    expect(s4).toEqual({
      selectedRange: { start: d2, end: d3 },
      rangeAnchor: d3,
    });

    // 6. Plain click while multi-day range is active collapses to clicked single day
    const s5 = resolveHeatmapDayClick(s4, d1, false);
    expect(s5).toEqual({
      selectedRange: { start: d1, end: d1 },
      rangeAnchor: d1,
    });

    // 7. Shift+click from empty state sets anchor & single day so a second Shift+click completes range
    const fromEmpty = resolveHeatmapDayClick(
      { selectedRange: null, rangeAnchor: null },
      d1,
      true,
    );
    expect(fromEmpty).toEqual({
      selectedRange: { start: d1, end: d1 },
      rangeAnchor: d1,
    });
    expect(resolveHeatmapDayClick(fromEmpty, d3, true)).toEqual({
      selectedRange: { start: d1, end: d3 },
      rangeAnchor: d1,
    });
  });
});

describe("UsageHeatmap inline drawer & Shift+click range selection", () => {
  const recentA = localDay(5);
  const recentMid = localDay(4);
  const recentB = localDay(3);
  const archivedDay = localDay(40);

  beforeEach(() => {
    hoisted.lastTrendProps = null;
    hoisted.firstDate = "2026-01-01";
    hoisted.trends = [
      makeStat(recentA, { requestCount: 12, totalCost: "2.00" }),
      makeStat(recentMid, { requestCount: 8, totalCost: "1.50" }),
      makeStat(recentB, { requestCount: 20, totalCost: "4.00" }),
      makeStat(archivedDay, { requestCount: 30, totalCost: "6.00" }),
    ];
  });

  it("explains Shift+click in the help tip without any range-select switch", () => {
    render(<UsageHeatmap metric="tokens" refreshIntervalMs={0} />);

    expect(screen.queryByRole("switch")).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "usage.heatmap.title" }),
    ).toHaveAccessibleDescription("usage.heatmap.help");
  });

  it("shows small USD costs consistently in the tooltip and drawer", () => {
    hoisted.trends = [makeStat(recentA, { totalCost: "0.000012" })];
    render(<UsageHeatmap metric="cost" refreshIntervalMs={0} />);

    const cell = getDayCell(recentA);
    fireEvent.mouseEnter(cell);
    expect(screen.getByRole("tooltip")).toHaveTextContent("$0.000012");
    fireEvent.click(cell);
    expect(screen.getByTestId("usage-heatmap-drawer")).toHaveTextContent(
      "$0.000012",
    );
  });

  it("expands inline drawer on day click and toggles closed on second click", () => {
    render(<UsageHeatmap metric="tokens" refreshIntervalMs={0} />);

    const drawer = screen.getByTestId("usage-heatmap-drawer");
    expect(drawer).toHaveAttribute("data-state", "closed");
    expect(drawer).toHaveAttribute("aria-hidden", "true");
    expect(
      screen.queryByTestId("mock-heatmap-trend-chart"),
    ).not.toBeInTheDocument();

    const cellA = getDayCell(recentA);
    fireEvent.click(cellA);

    expect(drawer).toHaveAttribute("data-state", "open");
    expect(drawer).toHaveAttribute("aria-hidden", "false");
    expect(cellA).toHaveAttribute("aria-pressed", "true");

    const chart = screen.getByTestId("mock-heatmap-trend-chart");
    expect(chart).toHaveAttribute("data-embedded", "true");
    expect(chart).toHaveAttribute("data-live-end", "false");
    expect(hoisted.lastTrendProps?.range).toEqual(
      buildHeatmapUsageSelection({ start: recentA, end: recentA }),
    );

    // 再次点击同一天：收起抽屉
    fireEvent.click(cellA);
    expect(drawer).toHaveAttribute("data-state", "closed");
    expect(cellA).toHaveAttribute("aria-pressed", "false");
  });

  it("supports Shift+click range selection in reverse order, re-adjustment, collapse, and onApplyRange", () => {
    const onApplyRange = vi.fn();
    render(
      <UsageHeatmap
        metric="cost"
        refreshIntervalMs={0}
        onApplyRange={onApplyRange}
      />,
    );

    // 先点较晚的 B，再按住 Shift 点击较早的 A（验证逆序自动归一化为 [A, B]）
    fireEvent.click(getDayCell(recentB));
    fireEvent.click(getDayCell(recentA), { shiftKey: true });

    expect(screen.getByText("usage.heatmap.dayCount")).toBeInTheDocument();

    // 起止与中间格子均处于选中态
    expect(getDayCell(recentA)).toHaveAttribute("aria-pressed", "true");
    expect(getDayCell(recentMid)).toHaveAttribute("aria-pressed", "true");
    expect(getDayCell(recentB)).toHaveAttribute("aria-pressed", "true");

    const expectedRange = buildHeatmapUsageSelection({
      start: recentA,
      end: recentB,
    });
    expect(hoisted.lastTrendProps?.range).toEqual(expectedRange);

    // 再次 Shift+点击 Mid，保持原锚点 B 重新调整为 [Mid, B]
    fireEvent.click(getDayCell(recentMid), { shiftKey: true });
    expect(getDayCell(recentA)).toHaveAttribute("aria-pressed", "false");
    expect(getDayCell(recentMid)).toHaveAttribute("aria-pressed", "true");
    expect(getDayCell(recentB)).toHaveAttribute("aria-pressed", "true");

    // 恢复 [A, B] 后验证应用到主筛选
    fireEvent.click(getDayCell(recentA), { shiftKey: true });
    fireEvent.click(
      screen.getByRole("button", { name: "usage.heatmap.applyRange" }),
    );
    expect(onApplyRange).toHaveBeenCalledTimes(1);
    expect(onApplyRange).toHaveBeenCalledWith(expectedRange);

    // 普通点击收拢回单日
    fireEvent.click(getDayCell(recentA));
    expect(getDayCell(recentA)).toHaveAttribute("aria-pressed", "true");
    expect(getDayCell(recentMid)).toHaveAttribute("aria-pressed", "false");
    expect(getDayCell(recentB)).toHaveAttribute("aria-pressed", "false");
    expect(
      screen.queryByText("usage.heatmap.dayCount"),
    ).not.toBeInTheDocument();
  });

  it("allows starting a Shift+click range directly from an empty selection", () => {
    render(<UsageHeatmap metric="tokens" refreshIntervalMs={0} />);

    fireEvent.click(getDayCell(recentB), { shiftKey: true });
    expect(getDayCell(recentB)).toHaveAttribute("aria-pressed", "true");
    expect(
      screen.queryByText("usage.heatmap.dayCount"),
    ).not.toBeInTheDocument();

    fireEvent.click(getDayCell(recentA), { shiftKey: true });
    expect(getDayCell(recentA)).toHaveAttribute("aria-pressed", "true");
    expect(getDayCell(recentMid)).toHaveAttribute("aria-pressed", "true");
    expect(getDayCell(recentB)).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByText("usage.heatmap.dayCount")).toBeInTheDocument();
  });

  it("shows daily rollup notice for archived single day and extends into multi-day trend on Shift+click", () => {
    render(<UsageHeatmap metric="requests" refreshIntervalMs={0} />);

    fireEvent.click(getDayCell(archivedDay));
    expect(screen.getByText("usage.heatmap.archivedTitle")).toBeInTheDocument();
    expect(
      screen.queryByTestId("mock-heatmap-trend-chart"),
    ).not.toBeInTheDocument();

    // 按住 Shift 点击另一天：直接由归档单日扩展为多日趋势图
    fireEvent.click(getDayCell(recentB), { shiftKey: true });
    expect(
      screen.queryByText("usage.heatmap.archivedTitle"),
    ).not.toBeInTheDocument();
    expect(screen.getByTestId("mock-heatmap-trend-chart")).toBeInTheDocument();
  });

  it("prevents native text selection on Shift+mouseDown and handles Shift released before click across WebViews", () => {
    render(<UsageHeatmap metric="tokens" refreshIntervalMs={0} />);

    fireEvent.click(getDayCell(recentB));

    const cellA = getDayCell(recentA);
    const downEvent = createEvent.mouseDown(cellA, {
      button: 0,
      shiftKey: true,
    });
    fireEvent(cellA, downEvent);
    expect(downEvent.defaultPrevented).toBe(true);

    // 即使在 mouseup/click 之前松开了 Shift 键，仍应基于 mousedown 时的修饰键完成区间选择
    fireEvent.click(cellA, { shiftKey: false });
    expect(getDayCell(recentA)).toHaveAttribute("aria-pressed", "true");
    expect(getDayCell(recentMid)).toHaveAttribute("aria-pressed", "true");
    expect(getDayCell(recentB)).toHaveAttribute("aria-pressed", "true");
  });

  it("shows preview while holding Shift and resets on Linux-style keyUp or window blur", () => {
    render(<UsageHeatmap metric="tokens" refreshIntervalMs={0} />);

    fireEvent.click(getDayCell(recentB));
    fireEvent.keyDown(window, {
      key: "Shift",
      code: "ShiftLeft",
      shiftKey: true,
    });
    fireEvent.mouseEnter(getDayCell(recentA), { shiftKey: true });

    expect(getDayCell(recentA)).toHaveAttribute("data-preview", "true");
    expect(getDayCell(recentMid)).toHaveAttribute("data-preview", "true");

    // 模拟 Linux X11 / WebKitGTK 下 keyUp 仍携带 shiftKey=true 的场景
    fireEvent.keyUp(window, {
      key: "Shift",
      code: "ShiftLeft",
      shiftKey: true,
    });
    expect(getDayCell(recentA)).not.toHaveAttribute("data-preview");
    expect(getDayCell(recentMid)).not.toHaveAttribute("data-preview");

    // 再次按下 Shift 悬停预览后，窗口失焦也应重置预览状态
    fireEvent.keyDown(window, {
      key: "Shift",
      code: "ShiftRight",
      shiftKey: true,
    });
    fireEvent.mouseEnter(getDayCell(recentA), { shiftKey: true });
    expect(getDayCell(recentA)).toHaveAttribute("data-preview", "true");

    fireEvent.blur(window);
    expect(getDayCell(recentA)).not.toHaveAttribute("data-preview");
  });

  it("supports keyboard activation while holding Shift", () => {
    render(<UsageHeatmap metric="tokens" refreshIntervalMs={0} />);

    fireEvent.click(getDayCell(recentB));
    fireEvent.keyDown(window, {
      key: "Shift",
      code: "ShiftLeft",
      shiftKey: true,
    });
    // 键盘 Enter/Space 触发按钮 click 时 detail === 0，且某些 WebView click 上不带 shiftKey
    fireEvent.click(getDayCell(recentA), { detail: 0, shiftKey: false });

    expect(getDayCell(recentA)).toHaveAttribute("aria-pressed", "true");
    expect(getDayCell(recentMid)).toHaveAttribute("aria-pressed", "true");
    expect(getDayCell(recentB)).toHaveAttribute("aria-pressed", "true");
  });

  it("closes drawer via close button and Escape key", () => {
    render(<UsageHeatmap metric="tokens" refreshIntervalMs={0} />);

    fireEvent.click(getDayCell(recentA));
    const drawer = screen.getByTestId("usage-heatmap-drawer");
    expect(drawer).toHaveAttribute("data-state", "open");

    fireEvent.click(
      screen.getByRole("button", { name: "usage.heatmap.closeDetail" }),
    );
    expect(drawer).toHaveAttribute("data-state", "closed");

    fireEvent.click(getDayCell(recentB));
    expect(drawer).toHaveAttribute("data-state", "open");
    fireEvent.keyDown(getDayCell(recentB), { key: "Escape" });
    expect(drawer).toHaveAttribute("data-state", "closed");
  });
});
