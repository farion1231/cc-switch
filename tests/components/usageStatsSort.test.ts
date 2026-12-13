import { describe, expect, it } from "vitest";
import {
  DEFAULT_STATS_SORT,
  nextStatsSort,
  sortStatsRows,
  type StatsSortRow,
} from "@/components/usage/statsSort";

type Row = StatsSortRow & { name: string };

const row = (overrides: Partial<Row>): Row => ({
  name: "m",
  requestCount: 1,
  totalTokens: 0,
  totalCost: "0",
  successRate: 100,
  cacheReadTokens: 0,
  cacheableInputTokens: 0,
  ...overrides,
});

const names = (rows: Row[]) => rows.map((r) => r.name);
const getName = (r: Row) => r.name;

describe("nextStatsSort", () => {
  it("defaults to requests, most first", () => {
    expect(DEFAULT_STATS_SORT).toEqual({ key: "requests", direction: "desc" });
  });

  it("starts a new column with its better-first direction and flips on repeat", () => {
    expect(nextStatsSort(DEFAULT_STATS_SORT, "tokens")).toEqual({
      key: "tokens",
      direction: "desc",
    });
    // 首字越快越好、名称 A→Z：头一次都是升序
    expect(nextStatsSort(DEFAULT_STATS_SORT, "firstToken")).toEqual({
      key: "firstToken",
      direction: "asc",
    });
    expect(nextStatsSort(DEFAULT_STATS_SORT, "name")).toEqual({
      key: "name",
      direction: "asc",
    });
    expect(nextStatsSort(DEFAULT_STATS_SORT, "requests")).toEqual({
      key: "requests",
      direction: "asc",
    });
    expect(nextStatsSort({ key: "cost", direction: "asc" }, "cost")).toEqual({
      key: "cost",
      direction: "desc",
    });
  });
});

describe("sortStatsRows", () => {
  it("compares cost strings as numbers", () => {
    const rows = [
      row({ name: "a", totalCost: "9.5" }),
      row({ name: "b", totalCost: "10" }),
      row({ name: "c", totalCost: "0.25" }),
    ];
    expect(
      names(sortStatsRows(rows, { key: "cost", direction: "desc" }, getName)),
    ).toEqual(["b", "a", "c"]);
    expect(
      names(sortStatsRows(rows, { key: "cost", direction: "asc" }, getName)),
    ).toEqual(["c", "a", "b"]);
  });

  it("keeps rows without a value last in both directions", () => {
    const rows = [
      row({ name: "none", requestCount: 50 }),
      row({
        name: "slow",
        speedOutputTokens: 1_000,
        speedGenerationMs: 100_000,
      }),
      row({
        name: "fast",
        speedOutputTokens: 1_000,
        speedGenerationMs: 10_000,
      }),
      // 只有会话日志的估算速度：按估算值参与排序
      row({
        name: "est",
        estSpeedOutputTokens: 1_000,
        estSpeedDurationMs: 50_000,
      }),
    ];
    expect(
      names(sortStatsRows(rows, { key: "speed", direction: "desc" }, getName)),
    ).toEqual(["fast", "est", "slow", "none"]);
    expect(
      names(sortStatsRows(rows, { key: "speed", direction: "asc" }, getName)),
    ).toEqual(["slow", "est", "fast", "none"]);
  });

  it("sorts hit rate and first token by the displayed value", () => {
    const rows = [
      row({ name: "half", cacheReadTokens: 50, cacheableInputTokens: 100 }),
      row({ name: "none" }),
      row({ name: "most", cacheReadTokens: 90, cacheableInputTokens: 100 }),
    ];
    expect(
      names(
        sortStatsRows(rows, { key: "hitRate", direction: "desc" }, getName),
      ),
    ).toEqual(["most", "half", "none"]);

    const timed = [
      row({
        name: "exact",
        firstTokenMedianMs: 2_000,
        estFirstTokenMedianMs: 500,
      }),
      row({
        name: "est",
        firstTokenMedianMs: null,
        estFirstTokenMedianMs: 1_000,
      }),
      row({ name: "missing", firstTokenMedianMs: null }),
    ];
    expect(
      names(
        sortStatsRows(timed, { key: "firstToken", direction: "asc" }, getName),
      ),
    ).toEqual(["est", "exact", "missing"]);
  });

  it("breaks ties by requests, then by name", () => {
    const rows = [
      row({ name: "b", requestCount: 1, totalTokens: 5 }),
      row({ name: "a", requestCount: 1, totalTokens: 5 }),
      row({ name: "c", requestCount: 9, totalTokens: 5 }),
    ];
    expect(
      names(sortStatsRows(rows, { key: "tokens", direction: "asc" }, getName)),
    ).toEqual(["c", "a", "b"]);
  });

  it("sorts names naturally and does not touch the input array", () => {
    const rows = Object.freeze([
      row({ name: "model-10" }),
      row({ name: "Model-2" }),
      row({ name: "model-1" }),
    ]);
    expect(
      names(sortStatsRows(rows, { key: "name", direction: "asc" }, getName)),
    ).toEqual(["model-1", "Model-2", "model-10"]);
    expect(
      names(sortStatsRows(rows, { key: "name", direction: "desc" }, getName)),
    ).toEqual(["model-10", "Model-2", "model-1"]);
    expect(names([...rows])).toEqual(["model-10", "Model-2", "model-1"]);
  });
});
