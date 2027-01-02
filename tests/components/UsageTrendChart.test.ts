import { describe, expect, it, vi } from "vitest";
import {
  buildUsageTrendChartData,
  createUsageTrendTokenTickFormatter,
  formatUsageTrendTokenTickLabel,
  formatUsageTrendTickLabel,
  hitRateAxisFloor,
} from "@/components/usage/UsageTrendChart";

const day = (isoDate: string) =>
  ({
    date: `${isoDate}T12:00:00.000Z`,
    totalInputTokens: 100,
    totalOutputTokens: 50,
    totalCacheCreationTokens: 0,
    totalCacheReadTokens: 0,
    totalCost: "0.01",
  }) as const;

describe("buildUsageTrendChartData (#6302)", () => {
  it("keeps unique x-axis keys when the same MM/DD appears in multiple years", () => {
    // 2025-04-27 and 2026-04-27 share the same MM/DD tick text in single-year
    // formatting. Using that text as the Recharts category key made activeDots
    // jump to the earlier year's point while the tooltip followed the cursor.
    const startDate = Math.floor(Date.parse("2025-01-01T00:00:00Z") / 1000);
    const endDate = Math.floor(Date.parse("2026-08-10T00:00:00Z") / 1000);

    const points = buildUsageTrendChartData(
      [day("2025-04-27"), day("2026-04-27")],
      {
        isHourly: false,
        dateLocale: "en-US",
        startDate,
        endDate,
      },
    );

    expect(points).toHaveLength(2);
    expect(points[0].xKey).not.toBe(points[1].xKey);
    expect(points[0].xKey).toContain("2025-04-27");
    expect(points[1].xKey).toContain("2026-04-27");
    // Tooltip always carries a year so the user can tell which April it is.
    expect(points[0].tooltipLabel).toMatch(/2025/);
    expect(points[1].tooltipLabel).toMatch(/2026/);
  });

  it("includes a year in the axis tick when the selected range spans years", () => {
    const startDate = Math.floor(Date.parse("2025-01-01T00:00:00Z") / 1000);
    const endDate = Math.floor(Date.parse("2026-08-10T00:00:00Z") / 1000);

    const points = buildUsageTrendChartData([day("2026-04-27")], {
      isHourly: false,
      dateLocale: "en-US",
      startDate,
      endDate,
    });

    expect(points[0].label).toMatch(/26|2026/);
  });

  it("keeps short MM/DD ticks for single-year ranges", () => {
    const startDate = Math.floor(Date.parse("2026-01-01T00:00:00Z") / 1000);
    const endDate = Math.floor(Date.parse("2026-08-10T00:00:00Z") / 1000);

    const points = buildUsageTrendChartData([day("2026-04-27")], {
      isHourly: false,
      dateLocale: "en-US",
      startDate,
      endDate,
    });

    // en-US 2-digit month/day — should not need a year prefix inside one year.
    expect(points[0].label).not.toMatch(/2026/);
    expect(points[0].tooltipLabel).toMatch(/2026/);
  });
});

describe("hourly tick labels", () => {
  const hour = (iso: string) => ({
    date: iso,
    totalInputTokens: 1,
    totalOutputTokens: 1,
    totalCacheCreationTokens: 0,
    totalCacheReadTokens: 0,
    totalCost: "0",
  });

  it("shows only the hour within one day, and the date where a new day starts", () => {
    const at = (h: number, d = 22) => new Date(2026, 9, d, h).toISOString();
    const sec = (date: Date) => Math.floor(date.getTime() / 1000);

    const sameDay = buildUsageTrendChartData([hour(at(1)), hour(at(13))], {
      isHourly: true,
      dateLocale: "en-US",
      startDate: sec(new Date(2026, 9, 22, 0)),
      endDate: sec(new Date(2026, 9, 22, 23, 59)),
    });
    expect(sameDay.map((p) => p.label)).toEqual(["01:00", "13:00"]);
    // 悬停提示仍然写全日期
    expect(sameDay[0].tooltipLabel).toContain("10/22/2026");

    const acrossMidnight = buildUsageTrendChartData(
      [hour(at(23, 21)), hour(at(0)), hour(at(1))],
      {
        isHourly: true,
        dateLocale: "en-US",
        startDate: sec(new Date(2026, 9, 21, 20)),
        endDate: sec(new Date(2026, 9, 22, 20)),
      },
    );
    expect(acrossMidnight.map((p) => p.label)).toEqual([
      "23:00",
      "10/22",
      "01:00",
    ]);
  });
});

describe("formatUsageTrendTickLabel", () => {
  it("resolves labels by xKey even when the tick index is thinned", () => {
    const startDate = Math.floor(Date.parse("2025-01-01T00:00:00Z") / 1000);
    const endDate = Math.floor(Date.parse("2026-08-10T00:00:00Z") / 1000);
    const points = buildUsageTrendChartData(
      [
        {
          date: "2025-01-01T12:00:00.000Z",
          totalInputTokens: 1,
          totalOutputTokens: 1,
          totalCacheCreationTokens: 0,
          totalCacheReadTokens: 0,
          totalCost: "0",
        },
        {
          date: "2025-04-27T12:00:00.000Z",
          totalInputTokens: 1,
          totalOutputTokens: 1,
          totalCacheCreationTokens: 0,
          totalCacheReadTokens: 0,
          totalCost: "0",
        },
        {
          date: "2026-04-27T12:00:00.000Z",
          totalInputTokens: 1,
          totalOutputTokens: 1,
          totalCacheCreationTokens: 0,
          totalCacheReadTokens: 0,
          totalCost: "0",
        },
      ],
      { isHourly: false, dateLocale: "en-US", startDate, endDate },
    );

    // Simulate Recharts passing a later category as the only visible tick
    // (filtered index 0 would wrongly map to the first chart row).
    const last = points[2];
    expect(formatUsageTrendTickLabel(last.xKey, points)).toBe(last.label);
    expect(formatUsageTrendTickLabel(last.xKey, points)).not.toBe(
      points[0].label,
    );
  });
});

describe("formatUsageTrendTokenTickLabel", () => {
  it.each(["zhb", "jam"])(
    "avoids Chinese/Japanese axis units for %s",
    (locale) => {
      const formatter = createUsageTrendTokenTickFormatter(locale);
      expect(formatUsageTrendTokenTickLabel(50_000_000, formatter)).not.toMatch(
        /[千亿億万萬]/,
      );
      expect(formatUsageTrendTokenTickLabel(50_000_000, formatter)).toBe("50M");
    },
  );

  it("uses localized compact units for large token axis ticks", () => {
    const zhFormatter = createUsageTrendTokenTickFormatter("zh-CN");
    const zhTwFormatter = createUsageTrendTokenTickFormatter("zh-TW");
    const enFormatter = createUsageTrendTokenTickFormatter("en-US");

    expect(formatUsageTrendTokenTickLabel(600_000_000, zhFormatter)).toBe(
      "6亿",
    );
    expect(formatUsageTrendTokenTickLabel(1_950_000_000, zhFormatter)).toBe(
      "19.5亿",
    );
    expect(formatUsageTrendTokenTickLabel(65_000_000, zhTwFormatter)).toBe(
      "6.5千萬",
    );
    expect(formatUsageTrendTokenTickLabel(600_000_000, enFormatter)).toBe(
      "600M",
    );
  });

  it("writes four-digit wan / yi ticks with a thousand unit in CJK", () => {
    const zh = createUsageTrendTokenTickFormatter("zh-CN");
    const zhTw = createUsageTrendTokenTickFormatter("zh-TW");
    const ja = createUsageTrendTokenTickFormatter("ja-JP");
    const en = createUsageTrendTokenTickFormatter("en-US");

    expect(formatUsageTrendTokenTickLabel(50_000_000, zh)).toBe("5千万");
    expect(formatUsageTrendTokenTickLabel(15_000_000, zh)).toBe("1.5千万");
    expect(formatUsageTrendTokenTickLabel(200_000_000_000, zh)).toBe("2千亿");
    expect(formatUsageTrendTokenTickLabel(50_000_000, zhTw)).toBe("5千萬");
    expect(formatUsageTrendTokenTickLabel(50_000_000, ja)).toBe("5千万");
    expect(formatUsageTrendTokenTickLabel(200_000_000_000, ja)).toBe("2千億");
    // 三位以内照旧，进位到 10 的交回原格式
    expect(formatUsageTrendTokenTickLabel(5_000_000, zh)).toBe("500万");
    expect(formatUsageTrendTokenTickLabel(100_000_000, zh)).toBe("1亿");
    expect(formatUsageTrendTokenTickLabel(99_600_000, zh)).toBe("9960万");
    expect(formatUsageTrendTokenTickLabel(50_000_000, en)).toBe("50M");
  });

  it("keeps zero and small-thousand token ticks readable", () => {
    expect(
      formatUsageTrendTokenTickLabel(
        0,
        createUsageTrendTokenTickFormatter("zh-CN"),
      ),
    ).toBe("0");
    expect(
      formatUsageTrendTokenTickLabel(
        1500,
        createUsageTrendTokenTickFormatter("en-US"),
      ),
    ).toBe("1.5K");
  });
});

describe("hitRateAxisFloor", () => {
  it("starts the axis a little below the lowest hit rate, on a 5% step", () => {
    // 最低 96%：余量 2 个百分点 → 94% → 取整到 90%
    expect(hitRateAxisFloor([0.99, 0.96, null, 0.985])).toBe(0.9);
    // 最低 98.5%：98.5 − 2 = 96.5 → 95%
    expect(hitRateAxisFloor([0.985, 0.99])).toBe(0.95);
    // 最低 97%：97 − 2 = 95，正好落在档上，不多掉一档
    expect(hitRateAxisFloor([0.97])).toBe(0.95);
    // 最低 80%：余量 10 个百分点 → 70%
    expect(hitRateAxisFloor([0.8, 0.95])).toBe(0.7);
  });

  it("falls back to 0 for low rates or no data", () => {
    // 最低 37%：算出来 5%，低于 50% 就不截断
    expect(hitRateAxisFloor([0.37, 0.99])).toBe(0);
    // 最低 70%：余量 15 个百分点 → 55%
    expect(hitRateAxisFloor([0.7])).toBe(0.55);
    expect(hitRateAxisFloor([null, null])).toBe(0);
    expect(hitRateAxisFloor([])).toBe(0);
  });
});

describe("native date formatter allocation", () => {
  it("keeps labels unchanged and constructs at most three formatters per dataset", () => {
    const NativeDateTimeFormat = Intl.DateTimeFormat;
    const construct = vi
      .spyOn(Intl, "DateTimeFormat")
      .mockImplementation(
        (locale, options) => new NativeDateTimeFormat(locale, options),
      );
    try {
      const dates = Array.from({ length: 500 }, (_, i) =>
        new Date(Date.UTC(2025, 11, 30, i)).toISOString(),
      );
      const data = buildUsageTrendChartData(
        dates.map((date) => ({
          date,
          totalInputTokens: 1,
          totalOutputTokens: 2,
          totalCacheCreationTokens: 0,
          totalCacheReadTokens: 0,
          totalCost: "0",
        })),
        {
          isHourly: true,
          dateLocale: "de-DE",
          startDate: Date.parse(dates[0]) / 1000,
          endDate: Date.parse(dates.at(-1)!) / 1000,
        },
      );
      expect(construct).toHaveBeenCalledTimes(3);
      for (let i = 0; i < dates.length; i++) {
        const date = new Date(dates[i]);
        expect(data[i].tooltipLabel).toBe(
          date.toLocaleString("de-DE", {
            year: "numeric",
            month: "2-digit",
            day: "2-digit",
            hour: "2-digit",
            minute: "2-digit",
          }),
        );
        expect(data[i].label).toBe(
          date.getHours() === 0
            ? date.toLocaleDateString("de-DE", {
                month: "2-digit",
                day: "2-digit",
              })
            : date.toLocaleTimeString("de-DE", {
                hour: "2-digit",
                minute: "2-digit",
                hourCycle: "h23",
              }),
        );
      }
    } finally {
      construct.mockRestore();
    }
  });
});

it.each([
  "en-US",
  "zh-CN",
  "zh-TW",
  "ja-JP",
  "ko-KR",
  "de-DE",
  "tr-TR",
  "ar-EG",
])("preserves daily and cross-year labels for %s", (dateLocale) => {
  const rows = [day("2025-12-31"), day("2026-01-01")];
  for (const spansYears of [false, true]) {
    const points = buildUsageTrendChartData(rows, {
      isHourly: false,
      dateLocale,
      startDate: Date.parse(spansYears ? "2025-12-01" : "2026-01-01") / 1000,
      endDate: Date.parse("2026-02-01") / 1000,
    });
    for (let i = 0; i < rows.length; i++) {
      const date = new Date(rows[i].date);
      expect(points[i].tooltipLabel).toBe(
        date.toLocaleDateString(dateLocale, {
          year: "numeric",
          month: "2-digit",
          day: "2-digit",
        }),
      );
      expect(points[i].label).toBe(
        date.toLocaleDateString(dateLocale, {
          ...(spansYears ? { year: "2-digit" } : {}),
          month: "2-digit",
          day: "2-digit",
        }),
      );
    }
  }
});

it("keeps empty datasets and invalid dates compatible with the previous formatter", () => {
  const options = {
    isHourly: false,
    dateLocale: "en-US",
    startDate: 0,
    endDate: 1,
  };
  expect(buildUsageTrendChartData(undefined, options)).toEqual([]);
  expect(buildUsageTrendChartData([], options)).toEqual([]);
  const [invalid] = buildUsageTrendChartData(
    [{ ...day("2026-01-01"), date: "invalid" }],
    options,
  );
  expect(invalid.label).toBe(new Date("invalid").toLocaleDateString("en-US"));
  expect(invalid.tooltipLabel).toBe(
    new Date("invalid").toLocaleDateString("en-US"),
  );
});
