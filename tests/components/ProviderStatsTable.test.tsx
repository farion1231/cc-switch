import { fireEvent, screen, within } from "@testing-library/react";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import { describe, expect, it, vi } from "vitest";
import { ProviderStatsTable } from "@/components/usage/ProviderStatsTable";
import {
  getStatsEstimatedSpeed,
  getStatsSpeed,
} from "@/components/usage/statsColumns";
import type { ProviderStats } from "@/types/usage";

const useProviderStatsMock = vi.hoisted(() => vi.fn());

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string) => key,
    i18n: { resolvedLanguage: "en", language: "en" },
  }),
}));

vi.mock("@/lib/query/usage", () => ({
  useProviderStats: (...args: unknown[]) => useProviderStatsMock(...args),
}));

const stat = (overrides: Partial<ProviderStats>): ProviderStats => ({
  providerId: "p",
  appType: "claude",
  providerName: "P",
  requestCount: 1,
  totalTokens: 1_000,
  totalCost: "1",
  successRate: 100,
  avgLatencyMs: 1_000,
  cacheReadTokens: 0,
  cacheableInputTokens: 0,
  ...overrides,
});

// 列顺序：…Tokens、命中率、成功率、速度、首字
const hitRateCell = (row: HTMLElement) => row.children[row.children.length - 4];
const speedCell = (row: HTMLElement) => row.children[row.children.length - 2];
const firstTokenCell = (row: HTMLElement) => row.lastElementChild;

describe("ProviderStatsTable", () => {
  it("resets pagination for sorting and project scope changes", () => {
    useProviderStatsMock.mockReturnValue({
      isLoading: false,
      data: Array.from({ length: 25 }, (_, i) =>
        stat({
          providerId: `p-${i}`,
          providerName: `Provider ${i + 1}`,
          requestCount: 100 - i,
        }),
      ),
    });
    const { rerender } = render(
      <ProviderStatsTable
        range={{ preset: "7d" }}
        projectKeys={["first"]}
        refreshIntervalMs={0}
      />,
    );
    const first = () =>
      screen.getAllByRole("row")[1].firstElementChild?.textContent;
    fireEvent.click(screen.getByRole("button", { name: "usage.nextPage" }));
    expect(first()).toBe("Provider 21");
    fireEvent.click(
      within(
        screen.getByRole("columnheader", { name: "usage.requests" }),
      ).getByRole("button", { name: "usage.requests" }),
    );
    expect(first()).toBe("Provider 25");
    fireEvent.click(screen.getByRole("button", { name: "usage.nextPage" }));
    expect(first()).toBe("Provider 5");
    rerender(
      <ProviderStatsTable
        range={{ preset: "7d" }}
        projectKeys={["second"]}
        refreshIntervalMs={0}
      />,
    );
    expect(first()).toBe("Provider 25");
    expect(useProviderStatsMock.mock.calls.at(-1)?.[1].projectKeys).toEqual([
      "second",
    ]);
  });

  it("computes speed as total output over total generation time", () => {
    expect(
      getStatsSpeed(
        stat({ speedOutputTokens: 1_200, speedGenerationMs: 10_500 }),
      ),
    ).toBe("114");
    expect(
      getStatsSpeed(stat({ speedOutputTokens: 0, speedGenerationMs: 0 })),
    ).toBeNull();
    // 老后端没有这两个字段
    expect(getStatsSpeed(stat({}))).toBeNull();
  });

  it("falls back to the estimated speed, marked with ≈, when there is no exact one", () => {
    expect(
      getStatsEstimatedSpeed(
        stat({ estSpeedOutputTokens: 2_500, estSpeedDurationMs: 25_000 }),
      ),
    ).toBe("100");
    expect(getStatsEstimatedSpeed(stat({}))).toBeNull();

    useProviderStatsMock.mockReturnValue({
      isLoading: false,
      data: [
        stat({
          providerId: "_session",
          providerName: "Claude session",
          requestCount: 9,
          estSpeedOutputTokens: 2_500,
          estSpeedDurationMs: 25_000,
        }),
        // 两种都有时用精确的，不带 ≈
        stat({
          providerId: "mixed",
          providerName: "Mixed",
          requestCount: 3,
          speedOutputTokens: 9_200,
          speedGenerationMs: 100_000,
          estSpeedOutputTokens: 2_500,
          estSpeedDurationMs: 25_000,
        }),
      ],
    });

    render(
      <ProviderStatsTable range={{ preset: "7d" }} refreshIntervalMs={0} />,
    );

    const rows = screen.getAllByRole("row").slice(1);
    expect(speedCell(rows[0])).toHaveTextContent("≈100tok/s");
    expect(speedCell(rows[1])).toHaveTextContent("92tok/s");
    expect(speedCell(rows[1])).not.toHaveTextContent("≈");
  });

  it("sorts by requests and replaces average latency with speed", () => {
    useProviderStatsMock.mockReturnValue({
      isLoading: false,
      data: [
        stat({
          providerId: "a",
          providerName: "Kimi For Coding",
          requestCount: 3,
        }),
        stat({
          providerId: "b",
          providerName: "DeepSeek",
          requestCount: 9,
          speedOutputTokens: 9_200,
          speedGenerationMs: 100_000,
        }),
      ],
    });

    render(
      <ProviderStatsTable range={{ preset: "7d" }} refreshIntervalMs={0} />,
    );

    expect(screen.queryByText("usage.avgLatency")).not.toBeInTheDocument();
    expect(
      screen.getByRole("columnheader", { name: /usage.speed/ }),
    ).toBeInTheDocument();
    const rows = screen.getAllByRole("row").slice(1);
    expect(rows[0]).toHaveTextContent("DeepSeek");
    expect(speedCell(rows[0])).toHaveTextContent("92tok/s");
    expect(rows[1]).toHaveTextContent("Kimi For Coding");
    expect(speedCell(rows[1])).toHaveTextContent("—");
  });

  it("sorts by a clicked header like the model table, keeping — rows last", () => {
    useProviderStatsMock.mockReturnValue({
      isLoading: false,
      data: [
        stat({
          providerId: "a",
          providerName: "Kimi For Coding",
          requestCount: 30,
        }),
        stat({
          providerId: "b",
          providerName: "DeepSeek",
          requestCount: 2,
          speedOutputTokens: 9_200,
          speedGenerationMs: 100_000,
        }),
        stat({
          providerId: "c",
          providerName: "anyrouter",
          requestCount: 9,
          speedOutputTokens: 1_000,
          speedGenerationMs: 100_000,
        }),
      ],
    });

    render(
      <ProviderStatsTable range={{ preset: "7d" }} refreshIntervalMs={0} />,
    );

    const header = (label: string) =>
      screen.getByRole("columnheader", { name: new RegExp(label) });
    const click = (label: string) =>
      fireEvent.click(
        within(header(label)).getByRole("button", { name: label }),
      );
    const order = () =>
      screen
        .getAllByRole("row")
        .slice(1)
        .map((row) => row.firstElementChild?.textContent);

    expect(header("usage.requests")).toHaveAttribute("aria-sort", "descending");
    expect(order()).toEqual(["Kimi For Coding", "anyrouter", "DeepSeek"]);

    click("usage.speed");
    expect(order()).toEqual(["DeepSeek", "anyrouter", "Kimi For Coding"]);
    click("usage.speed");
    expect(order()).toEqual(["anyrouter", "DeepSeek", "Kimi For Coding"]);
    expect(header("usage.speed")).toHaveAttribute("aria-sort", "ascending");

    // 名称不分大小写
    click("usage.provider");
    expect(order()).toEqual(["anyrouter", "DeepSeek", "Kimi For Coding"]);
    click("usage.provider");
    expect(order()).toEqual(["Kimi For Coding", "DeepSeek", "anyrouter"]);
  });

  it("shows the cache hit rate from summed counts, or — without cacheable input", () => {
    useProviderStatsMock.mockReturnValue({
      isLoading: false,
      data: [
        stat({
          providerId: "a",
          requestCount: 5,
          cacheReadTokens: 873,
          cacheableInputTokens: 1_000,
        }),
        stat({ providerId: "b", requestCount: 3 }),
      ],
    });

    render(
      <ProviderStatsTable range={{ preset: "7d" }} refreshIntervalMs={0} />,
    );

    expect(
      screen.getByRole("columnheader", { name: /usage.logColumns.hitRate/ }),
    ).toBeInTheDocument();
    const rows = screen.getAllByRole("row").slice(1);
    expect(hitRateCell(rows[0])).toHaveTextContent("87.3%");
    expect(hitRateCell(rows[0])).toHaveAttribute(
      "title",
      "usage.logColumns.hitRateTip",
    );
    expect(hitRateCell(rows[1])).toHaveTextContent("—");
  });

  it("shows the first-token median in seconds, or — without routed streams", () => {
    useProviderStatsMock.mockReturnValue({
      isLoading: false,
      data: [
        stat({ providerId: "a", requestCount: 5, firstTokenMedianMs: 2_640 }),
        stat({ providerId: "b", requestCount: 3, firstTokenMedianMs: null }),
        // 老后端没有这个字段
        stat({ providerId: "c", requestCount: 1 }),
        // 只有会话日志推出来的首字：带 ≈
        stat({
          providerId: "d",
          requestCount: 0,
          firstTokenMedianMs: null,
          estFirstTokenMedianMs: 3_300,
        }),
        // 两种都有时用精确的
        stat({
          providerId: "e",
          requestCount: 0,
          firstTokenMedianMs: 1_200,
          estFirstTokenMedianMs: 3_300,
        }),
      ],
    });

    render(
      <ProviderStatsTable range={{ preset: "7d" }} refreshIntervalMs={0} />,
    );

    expect(
      screen.getByRole("columnheader", { name: /usage.firstToken/ }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "usage.speedSumHelpTitle" }),
    ).toHaveAccessibleDescription(
      "usage.speedSumHelp usage.metricHelpRoutedLabel usage.speedSumHelpRouted usage.metricHelpEstimatedLabel usage.speedSumHelpEstimated",
    );
    expect(
      screen.getByRole("button", { name: "usage.firstTokenSumHelpTitle" }),
    ).toHaveAccessibleDescription(
      "usage.firstTokenSumHelp usage.metricHelpRoutedLabel usage.firstTokenSumHelpRouted usage.metricHelpEstimatedLabel usage.firstTokenSumHelpEstimated",
    );
    const rows = screen.getAllByRole("row").slice(1);
    expect(firstTokenCell(rows[0])).toHaveTextContent("2.6s");
    expect(firstTokenCell(rows[1])).toHaveTextContent("—");
    expect(firstTokenCell(rows[2])).toHaveTextContent("—");
    expect(firstTokenCell(rows[3])).toHaveTextContent("≈3.3s");
    expect(firstTokenCell(rows[4])).toHaveTextContent("1.2s");
    expect(firstTokenCell(rows[4])).not.toHaveTextContent("≈");
  });

  it.each([false, true])(
    "removes cross-app rows after repeated switches (empty target: %s)",
    (emptyTarget) => {
      const consoleError = vi.spyOn(console, "error");
      const claudeStats = [
        stat({
          providerId: "shared-provider",
          appType: "claude-desktop",
          providerName: "Shared Provider",
          requestCount: 42,
        }),
        stat({
          providerId: "shared-provider",
          appType: "claude",
          providerName: "Shared Provider",
          requestCount: 7,
        }),
        stat({ providerId: "other", providerName: "Other" }),
      ];
      const targetStats = emptyTarget
        ? []
        : [
            stat({
              providerId: "codex-only",
              appType: "codex",
              providerName: "Codex only",
              requestCount: 10,
            }),
            stat({
              providerId: "other",
              appType: "codex",
              providerName: "Other",
            }),
          ];
      const table = (appType: string) => (
        <ProviderStatsTable
          range={{ preset: "7d" }}
          appType={appType}
          refreshIntervalMs={0}
        />
      );

      try {
        useProviderStatsMock.mockReturnValue({
          isLoading: false,
          data: claudeStats,
        });
        const { rerender } = render(table("claude"));

        for (let cycle = 0; cycle < 2; cycle++) {
          if (cycle > 0) {
            useProviderStatsMock.mockReturnValue({
              isLoading: false,
              data: claudeStats,
            });
            rerender(table("claude"));
          }
          const claudeRows = screen.getAllByRole("row").slice(1);
          expect(claudeRows).toHaveLength(3);
          expect(claudeRows[0]).toHaveTextContent("Shared Provider");
          expect(claudeRows[0]).toHaveTextContent("42");
          expect(claudeRows[1]).toHaveTextContent("Shared Provider");
          expect(claudeRows[1]).toHaveTextContent("7");

          useProviderStatsMock.mockReturnValue({
            isLoading: false,
            data: targetStats,
          });
          rerender(table("codex"));
          expect(screen.queryByText("Shared Provider")).not.toBeInTheDocument();
          const targetRows = screen.getAllByRole("row").slice(1);
          expect(targetRows).toHaveLength(emptyTarget ? 1 : 2);
          if (emptyTarget) {
            expect(targetRows[0]).toHaveTextContent("usage.noData");
          } else {
            expect(targetRows[0]).toHaveTextContent("Codex only");
            expect(targetRows[1]).toHaveTextContent("Other");
          }
        }

        useProviderStatsMock.mockReturnValue({ isLoading: false, data: [] });
        rerender(table("gemini"));
        expect(screen.queryByText("Shared Provider")).not.toBeInTheDocument();
        expect(screen.getAllByRole("row")).toHaveLength(2);
        expect(screen.getByText("usage.noData")).toBeInTheDocument();
        expect(
          consoleError.mock.calls.filter((args) =>
            args.some((arg) => String(arg).includes("same key")),
          ),
        ).toHaveLength(0);
      } finally {
        consoleError.mockRestore();
      }
    },
  );
});
