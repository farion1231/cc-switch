import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createInstance, type i18n as I18n } from "i18next";
import type { ReactElement } from "react";
import { I18nextProvider, initReactI18next } from "react-i18next";
import { beforeAll, describe, expect, it } from "vitest";
import {
  buildAnnualReportData,
  type BuildAnnualReportInput,
} from "@/components/usage/annual-report/annualReportModel";
import { CalendarScreen } from "@/components/usage/annual-report/screens/CalendarScreen";
import { LineupScreen } from "@/components/usage/annual-report/screens/LineupScreen";
import zh from "@/i18n/locales/zh.json";

const day = (date: string, tokens: number) => ({
  date,
  requestCount: 10,
  totalCost: "1",
  totalTokens: tokens,
  totalInputTokens: tokens,
  totalOutputTokens: 0,
  totalCacheCreationTokens: 0,
  totalCacheReadTokens: 0,
});

const summary = (appType: string, tokens: number) => ({
  appType,
  summary: {
    totalRequests: 10,
    totalCost: "1",
    totalInputTokens: tokens,
    totalOutputTokens: 0,
    totalCacheCreationTokens: 0,
    totalCacheReadTokens: 0,
    successRate: 100,
    realTotalTokens: tokens,
    cacheHitRate: 0,
  },
});

const model = (name: string, tokens: number) => ({
  model: name,
  requestCount: 1,
  totalTokens: tokens,
  totalCost: "1",
  avgCostPerRequest: "1",
  successRate: 100,
  cacheReadTokens: 0,
  cacheableInputTokens: 0,
});

function makeReport(overrides: Partial<BuildAnnualReportInput> = {}) {
  const year = overrides.year ?? 2026;
  return buildAnnualReportData({
    year,
    nowMs: new Date(year + 1, 0, 5, 12).getTime(),
    summaryByApp: [summary("claude", 1_000)],
    prevSummaryByApp: [],
    dailyTrends: [],
    modelStats: [],
    providerStats: [],
    dailyTrendsByApp: [],
    hourDistribution: { from: null, hours: [], nights: [] },
    activitySummary: {
      from: null,
      totals: [],
      mcpServers: 0,
      mcpTotal: 0,
      skills: 0,
      skillsUsedOnceOrTwice: 0,
      scanning: false,
    },
    ...overrides,
  });
}

let i18n: I18n;
beforeAll(async () => {
  i18n = createInstance();
  await i18n.use(initReactI18next).init({
    lng: "zh",
    resources: { zh: { translation: zh } },
    interpolation: { escapeValue: false },
  });
});

const renderScreen = (element: ReactElement) =>
  render(<I18nextProvider i18n={i18n}>{element}</I18nextProvider>);

const dot = (kind: "usage" | "night" | "peak", date: string) =>
  document.querySelector(`[data-${kind}="${date}"]`);
const fact = (label: string) => screen.getByText(label).parentElement;
const radius = (kind: "usage" | "night", date: string) =>
  Number(dot(kind, date)?.getAttribute("r"));

describe("CalendarScreen", () => {
  it("leaves out late night when no hourly data exists", () => {
    renderScreen(
      <CalendarScreen
        report={makeReport({ dailyTrends: [day("2026-03-01", 900)] })}
        headingId="h"
      />,
    );
    expect(screen.getByText("当天用量")).toBeInTheDocument();
    expect(screen.queryByText(/深夜/)).not.toBeInTheDocument();
    expect(document.querySelectorAll("[data-night]")).toHaveLength(0);
  });

  it("marks late night only on days that have it and says since when", async () => {
    renderScreen(
      <CalendarScreen
        report={makeReport({
          dailyTrends: [
            day("2026-11-30", 1_000),
            day("2026-12-01", 500),
            day("2026-12-02", 1_000),
          ],
          hourDistribution: {
            from: "2026-12-01",
            hours: [],
            nights: [{ date: "2026-12-02", tokens: 360 }],
          },
        })}
        headingId="h"
      />,
    );

    expect(screen.getByText("其中深夜 0–5 点的部分")).toBeInTheDocument();
    expect(
      screen.getByText(/深夜用量从 2026年12月1日起累计/),
    ).toBeInTheDocument();
    expect(document.querySelectorAll("[data-night]")).toHaveLength(1);
    // 红点只剩白天的 640，比同样用量、没有深夜数据的 11 月 30 日小
    expect(radius("usage", "2026-12-02")).toBeCloseTo(2 + 10 * 0.8);
    expect(radius("night", "2026-12-02")).toBeCloseTo(1.5 + 10 * 0.6);
    expect(radius("usage", "2026-11-30")).toBeCloseTo(12);

    expect(
      screen.getByRole("img", {
        name: "12月2日 · 1,000 Token 其中深夜 0–5 点 360",
      }),
    ).toBeInTheDocument();
    await userEvent.hover(document.querySelector('[data-day="2026-12-01"]')!);
    expect(screen.getByRole("tooltip")).toHaveTextContent(
      /^12月1日 · 500 Token$/,
    );
    await userEvent.hover(document.querySelector('[data-day="2026-12-03"]')!);
    expect(screen.getByRole("tooltip")).toHaveTextContent("12月3日 · 没有记录");
  });

  it("shows a year with a single active day", () => {
    renderScreen(
      <CalendarScreen
        report={makeReport({ dailyTrends: [day("2026-06-15", 20)] })}
        headingId="h"
      />,
    );
    expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent(
      "365 天里，活跃 1 天",
    );
    expect(document.querySelectorAll("[data-usage]")).toHaveLength(1);
    expect(dot("peak", "2026-06-15")).toBeInTheDocument();
    expect(screen.getByText("巅峰一天（圈出的那格）")).toBeInTheDocument();
    expect(fact("最忙的月份")).toHaveTextContent(
      /^最忙的月份6月花了 20 Token$/,
    );
  });

  it("picks the busiest month by its tokens, not its active days", () => {
    renderScreen(
      <CalendarScreen
        report={makeReport({
          nowMs: new Date(2026, 3, 10, 12).getTime(),
          dailyTrends: [
            day("2026-01-10", 5_000),
            day("2026-02-01", 100),
            day("2026-02-02", 100),
            day("2026-02-03", 100),
            day("2026-03-10", 6_000),
          ],
        })}
        headingId="h"
      />,
    );
    expect(fact("最忙的月份")).toHaveTextContent(
      /^最忙的月份3月花了 6,000 Token$/,
    );
  });

  it("includes 29 February in a leap year and stops at today", () => {
    renderScreen(
      <CalendarScreen
        report={makeReport({
          year: 2028,
          nowMs: new Date(2028, 2, 1, 12).getTime(),
          dailyTrends: [day("2028-02-29", 20)],
        })}
        headingId="h"
      />,
    );
    expect(dot("usage", "2028-02-29")).toBeInTheDocument();
    expect(document.querySelectorAll("[data-day]")).toHaveLength(31 + 29 + 1);
  });
});

describe("LineupScreen", () => {
  it("groups tools past the third and shortens a long model name in the middle", () => {
    const longModel =
      "anthropic/claude-sonnet-4-5-20250929-thinking-extended[1m]";
    renderScreen(
      <LineupScreen
        report={makeReport({
          summaryByApp: [
            summary("claude", 500),
            summary("codex", 200),
            summary("gemini", 150),
            summary("opencode", 100),
            summary("hermes", 50),
          ],
          modelStats: [model(longModel, 900), model("c", 100)],
        })}
        headingId="h"
      />,
    );
    const heading = screen.getByRole("heading", { level: 2 });
    expect(heading).toHaveTextContent(/anthropic\/claud.*….*extended\[1m\]$/);
    expect(heading).not.toHaveTextContent(longModel);

    expect(
      screen.getByRole("img", {
        name: "工具占比：Claude Code 50%, Codex 20%, Gemini CLI 15%, 其他 2 个 15%",
      }),
    ).toBeInTheDocument();
    // 列表里名字完整可读，只在画面上省略中间
    const rows = within(
      screen.getByRole("heading", { level: 3, name: "模型" }).parentElement!,
    ).getAllByRole("listitem");
    expect(rows[0]).toHaveTextContent(longModel);
    expect(rows[1]).toHaveTextContent(/^02c10%/);
  });
});
