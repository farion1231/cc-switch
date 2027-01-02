import type { ComponentProps, ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { render as rtlRender, screen } from "@testing-library/react";
import {
  createTestQueryClient,
  renderWithQueryClient as render,
} from "../utils/testQueryClient";
import { describe, expect, it, vi } from "vitest";
import { UsageTrendChart } from "@/components/usage/UsageTrendChart";
import { runtimeColor } from "@/components/usage/runtimePalette";

vi.mock("recharts", async (importOriginal) => {
  const recharts = await importOriginal<typeof import("recharts")>();
  return {
    ...recharts,
    // jsdom has no layout; keep the actual charts with fixed dimensions.
    AreaChart: (props: ComponentProps<typeof recharts.AreaChart>) => (
      <recharts.AreaChart
        {...props}
        responsive={false}
        width={640}
        height={132}
      />
    ),
    BarChart: (props: ComponentProps<typeof recharts.BarChart>) => (
      <recharts.BarChart
        {...props}
        responsive={false}
        width={640}
        height={132}
      />
    ),
  };
});

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string) => key,
    i18n: { resolvedLanguage: "en", language: "en" },
  }),
}));

const { fixture } = vi.hoisted(() => ({ fixture: { mixed: false, days: 1 } }));

vi.mock("@/lib/query/usage", () => ({
  useUsageTrends: () => ({
    data: Array.from({ length: fixture.days }, (_, day) => ({
      date: new Date(Date.UTC(2026, 8, day + 1)).toISOString(),
      requestCount: 12,
      totalInputTokens: fixture.mixed ? 25 : 100,
      totalOutputTokens: fixture.mixed ? 55 : 50,
      totalCacheCreationTokens: 0,
      totalCacheReadTokens: fixture.mixed ? 70 : 0,
      totalCost: "0.01",
      ...(fixture.mixed && {
        runtimeStats: [
          {
            appType: "claude",
            requestCount: 8,
            totalInputTokens: 15,
            totalOutputTokens: 45,
            totalCacheCreationTokens: 0,
            totalCacheReadTokens: 60,
            totalCost: "0.008",
          },
          {
            appType: "dsh",
            requestCount: 4,
            totalInputTokens: 10,
            totalOutputTokens: 10,
            totalCacheCreationTokens: 0,
            totalCacheReadTokens: 10,
            totalCost: "0.002",
          },
        ],
      }),
    })),
    isLoading: false,
  }),
}));

describe("UsageTrendChart (single metric)", () => {
  it("titles the chart with the metric picked on the metric strip", () => {
    const { rerender } = render(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="tokens"
        refreshIntervalMs={0}
      />,
    );
    // 图表自己不再有指标切换和单系列图例：指标由上方指标条选
    expect(
      screen.getByRole("heading", { name: "usage.trend.titleMetric" }),
    ).toBeInTheDocument();
    expect(screen.queryByTestId("usage-trend-legend")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "usage.trend.cost" }),
    ).not.toBeInTheDocument();

    rerender(
      <UsageTrendChart
        range={{ preset: "7d" }}
        metric="hitRate"
        refreshIntervalMs={0}
      />,
    );
    expect(
      screen.getByRole("heading", { name: "usage.trend.titleMetric" }),
    ).toBeInTheDocument();
  });
});

/** 颜色里有 calc()，jsdom 的属性选择器匹配不了，逐个比 */
function barOf(container: HTMLElement, color: string): Element {
  return Array.from(container.querySelectorAll(".recharts-rectangle")).find(
    (bar) => bar.getAttribute("fill") === color,
  )!;
}

describe("UsageTrendChart styles", () => {
  // 样式在用量「设置」里选，存在 settings.usageDisplay.trendChartType
  const renderWithChartType = (
    trendChartType?: string,
    metric: "cost" | "requests" | "tokens" | "hitRate" = "tokens",
  ) => {
    const props = {
      range: {
        preset: fixture.days === 30 ? ("30d" as const) : ("7d" as const),
      },
      metric,
      breakdown: "app" as const,
      refreshIntervalMs: 0,
    };
    const client = createTestQueryClient();
    // 不让挂载时的重新拉取用 mock 后端的默认设置覆盖掉这里给的值
    client.setDefaultOptions({
      queries: { retry: false, staleTime: Infinity },
    });
    client.setQueryData(["settings"], { usageDisplay: { trendChartType } });
    return rtlRender(<UsageTrendChart {...props} />, {
      wrapper: ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });
  };

  it("draws a bar chart by default without a style switch on the chart", () => {
    const { container } = renderWithChartType(undefined);
    expect(container.querySelector(".recharts-bar-rectangle")).not.toBeNull();
    expect(container.querySelector(".recharts-area")).toBeNull();
    expect(
      screen.queryByRole("button", {
        name: "usage.display.trendChartTypes.area",
      }),
    ).not.toBeInTheDocument();
  });

  it.each(["tokens", "requests", "cost", "hitRate"] as const)(
    "draws the saved area style for the %s metric",
    (metric) => {
      const { container } = renderWithChartType("area", metric);
      expect(container.querySelector(".recharts-area")).not.toBeNull();
      // A one-bucket range must still show a point in area mode.
      expect(container.querySelector(".recharts-area-dot")).not.toBeNull();
      expect(container.querySelector(".recharts-bar-rectangle")).toBeNull();
    },
  );

  it("stacks actual token contributions and labels the runtime colors", () => {
    fixture.mixed = true;
    try {
      const { container } = renderWithChartType();
      const legend = screen.getByTestId("usage-trend-legend");
      expect(legend).toHaveTextContent("Claude Code");
      expect(legend).toHaveTextContent("DeepSeek Harness");
      const colors = [runtimeColor("claude"), runtimeColor("dsh")];
      const bars = colors.map((color) => barOf(container, color));
      const [claude, dsh] = bars.map((bar) =>
        Number(bar.getAttribute("height")),
      );
      expect(dsh).toBeGreaterThan(0);
      expect(claude / dsh).toBeCloseTo(4);
      expect(bars[0].getAttribute("x")).toBe(bars[1].getAttribute("x"));
    } finally {
      fixture.mixed = false;
    }
  });

  it("compares individual cache hit rates without stacking percentages", () => {
    fixture.mixed = true;
    fixture.days = 30;
    try {
      const { container } = renderWithChartType(undefined, "hitRate");
      const claude = barOf(container, runtimeColor("claude"));
      const dsh = barOf(container, runtimeColor("dsh"));
      // Keep dense groups adjacent while sharing the same baseline.
      const claudeX = Number(claude.getAttribute("x"));
      const claudeWidth = Number(claude.getAttribute("width"));
      expect(claudeWidth).toBeGreaterThan(0);
      expect(Number(dsh.getAttribute("x"))).toBeCloseTo(claudeX + claudeWidth);
      const baseline = (bar: Element) =>
        Number(bar.getAttribute("y")) + Number(bar.getAttribute("height"));
      expect(baseline(claude)).toBeCloseTo(baseline(dsh));
    } finally {
      fixture.mixed = false;
      fixture.days = 1;
    }
  });

  it("falls back to a bar chart for an unknown saved style", () => {
    const { container } = renderWithChartType("unknown");
    expect(container.querySelector(".recharts-bar-rectangle")).not.toBeNull();
    expect(container.querySelector(".recharts-area")).toBeNull();
  });
});
