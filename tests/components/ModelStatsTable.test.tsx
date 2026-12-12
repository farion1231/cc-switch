import { fireEvent, screen, within } from "@testing-library/react";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import { describe, expect, it, vi } from "vitest";
import { ModelStatsTable } from "@/components/usage/ModelStatsTable";
import type { ModelStats } from "@/types/usage";

const useModelStatsMock = vi.hoisted(() => vi.fn());

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string) => key,
    i18n: { resolvedLanguage: "en", language: "en" },
  }),
}));

vi.mock("@/lib/query/usage", () => ({
  useModelStats: (...args: unknown[]) => useModelStatsMock(...args),
}));

const stat = (overrides: Partial<ModelStats>): ModelStats => ({
  model: "m",
  requestCount: 1,
  totalTokens: 1_000,
  totalCost: "1",
  avgCostPerRequest: "1",
  successRate: 100,
  cacheReadTokens: 0,
  cacheableInputTokens: 0,
  ...overrides,
});

const header = (name: RegExp) => screen.getByRole("columnheader", { name });
// 按钮名要精确匹配：表头里的说明「?」也是按钮，名字里带着同样的词
const sortButton = (label: string) =>
  within(header(new RegExp(label))).getByRole("button", { name: label });
const modelOrder = () =>
  screen
    .getAllByRole("row")
    .slice(1)
    .map((row) => row.firstElementChild?.textContent);

const renderTable = () =>
  render(<ModelStatsTable range={{ preset: "7d" }} refreshIntervalMs={0} />);

describe("ModelStatsTable", () => {
  it("sorts by requests, most first, by default", () => {
    useModelStatsMock.mockReturnValue({
      isLoading: false,
      data: [
        stat({ model: "few", requestCount: 2 }),
        stat({ model: "many", requestCount: 30 }),
        stat({ model: "some", requestCount: 9 }),
      ],
    });

    renderTable();

    expect(modelOrder()).toEqual(["many", "some", "few"]);
    expect(header(/usage.requests/)).toHaveAttribute("aria-sort", "descending");
    expect(header(/usage.tokens/)).not.toHaveAttribute("aria-sort");
  });

  it("sorts by the clicked column and flips on a second click", () => {
    useModelStatsMock.mockReturnValue({
      isLoading: false,
      data: [
        stat({
          model: "a",
          requestCount: 30,
          totalTokens: 100,
          totalCost: "9.5",
        }),
        stat({
          model: "b",
          requestCount: 2,
          totalTokens: 9_000,
          totalCost: "10",
        }),
        stat({
          model: "c",
          requestCount: 9,
          totalTokens: 500,
          totalCost: "0.2",
        }),
      ],
    });

    renderTable();

    fireEvent.click(sortButton("usage.tokens"));
    expect(modelOrder()).toEqual(["b", "c", "a"]);
    expect(header(/usage.tokens/)).toHaveAttribute("aria-sort", "descending");
    expect(header(/usage.requests/)).not.toHaveAttribute("aria-sort");

    fireEvent.click(sortButton("usage.tokens"));
    expect(modelOrder()).toEqual(["a", "c", "b"]);
    expect(header(/usage.tokens/)).toHaveAttribute("aria-sort", "ascending");

    // 费用是字符串，按数值比较
    fireEvent.click(sortButton("usage.cost"));
    expect(modelOrder()).toEqual(["b", "a", "c"]);

    fireEvent.click(sortButton("usage.model"));
    expect(modelOrder()).toEqual(["a", "b", "c"]);
    expect(header(/usage.model/)).toHaveAttribute("aria-sort", "ascending");
  });

  it("keeps rows without a first token last and keeps the order across refreshes", () => {
    useModelStatsMock.mockReturnValue({
      isLoading: false,
      data: [
        stat({ model: "none", requestCount: 50, firstTokenMedianMs: null }),
        stat({ model: "slow", firstTokenMedianMs: 4_000 }),
        stat({ model: "fast", firstTokenMedianMs: 800 }),
      ],
    });

    const { rerender } = renderTable();

    // 首字越快越好：头一次点是升序
    fireEvent.click(sortButton("usage.firstToken"));
    expect(modelOrder()).toEqual(["fast", "slow", "none"]);
    fireEvent.click(sortButton("usage.firstToken"));
    expect(modelOrder()).toEqual(["slow", "fast", "none"]);

    // 定时刷新拿到新数据：排序方式不变，按新数据重排
    useModelStatsMock.mockReturnValue({
      isLoading: false,
      data: [
        stat({ model: "slow", firstTokenMedianMs: 400 }),
        stat({ model: "fast", firstTokenMedianMs: 800 }),
        stat({ model: "none", requestCount: 50, firstTokenMedianMs: null }),
      ],
    });
    rerender(
      <ModelStatsTable range={{ preset: "7d" }} refreshIntervalMs={0} />,
    );
    expect(modelOrder()).toEqual(["fast", "slow", "none"]);
  });

  it("goes back to the first page when sorting or project scope changes", () => {
    useModelStatsMock.mockReturnValue({
      isLoading: false,
      data: Array.from({ length: 25 }, (_, i) =>
        stat({ model: `model-${i + 1}`, requestCount: 100 - i }),
      ),
    });

    const { rerender } = render(
      <ModelStatsTable
        range={{ preset: "7d" }}
        projectKeys={["first"]}
        refreshIntervalMs={0}
      />,
    );

    expect(modelOrder()[0]).toBe("model-1");
    fireEvent.click(screen.getByRole("button", { name: "usage.nextPage" }));
    expect(modelOrder()[0]).toBe("model-21");

    fireEvent.click(sortButton("usage.requests"));
    expect(modelOrder()[0]).toBe("model-25");
    expect(modelOrder()).toHaveLength(20);
    fireEvent.click(screen.getByRole("button", { name: "usage.nextPage" }));
    expect(modelOrder()[0]).toBe("model-5");
    rerender(
      <ModelStatsTable
        range={{ preset: "7d" }}
        projectKeys={["second"]}
        refreshIntervalMs={0}
      />,
    );
    expect(modelOrder()[0]).toBe("model-25");
    expect(useModelStatsMock.mock.calls.at(-1)?.[1].projectKeys).toEqual([
      "second",
    ]);
  });
});
