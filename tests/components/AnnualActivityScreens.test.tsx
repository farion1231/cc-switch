import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createInstance, type i18n as I18n } from "i18next";
import type { ReactElement } from "react";
import { I18nextProvider, initReactI18next } from "react-i18next";
import { beforeAll, describe, expect, it, vi } from "vitest";
import {
  evaluateBadges,
  summarizeBadges,
  type AnnualFacts,
} from "@/components/usage/annual-report/annualBadges";
import { buildAnnualPersona } from "@/components/usage/annual-report/annualPersona";
import type {
  AnnualActivity,
  AnnualActivityCount,
  AnnualAdviceId,
  AnnualBadgeId,
  AnnualBadgeTier,
  AnnualLevelTitleId,
  AnnualMetricId,
  AnnualPersonaClauseId,
  AnnualReportData,
} from "@/components/usage/annual-report/annualReportTypes";
import { ClockScreen } from "@/components/usage/annual-report/screens/ClockScreen";
import { CraftScreen } from "@/components/usage/annual-report/screens/CraftScreen";
import { PortraitScreen } from "@/components/usage/annual-report/screens/PortraitScreen";
import { SealsScreen } from "@/components/usage/annual-report/screens/SealsScreen";
import zh from "@/i18n/locales/zh.json";

vi.mock("@/hooks/useMoneyFormat", () => ({
  useMoneyFormat: () => ({ moneyShort: (usd: unknown) => `$${String(usd)}` }),
}));

const facts: AnnualFacts = {
  totalTokens: 14_900_000_000,
  outputTokens: 114_000_000,
  peakDayTokens: 312_000_000,
  activeDays: 234,
  longestStreak: 34,
  activeWeeks: 41,
  cacheHitRate: 0.928,
  regularModels: 5,
  usedModels: 9,
  regularTools: 4,
  multiToolDays: 22,
  lightModelShare: 0.02,
  topModelShare: 0.52,
  weekendShare: 0.243,
  nightShare: 0.176,
  morningShare: 0.071,
  commands: 31_480,
  commandFailures: 1_889,
  commandSuccessRate: 0.94,
  commits: 1_204,
  buildTests: 4_316,
  buildTestPassRate: 0.71,
  subagents: 612,
  skills: 34,
  skillCalls: 1_460,
  rarelyUsedSkills: 11,
  mcpServers: 9,
  mcpCalls: 6_820,
  mcpSuccessRate: 0.951,
  peakToAverage: 4.9,
  cost: 10_441,
};

const count = (
  total: number,
  succeeded = 0,
  failed = 0,
): AnnualActivityCount => ({
  total,
  succeeded,
  failed,
  successRate: succeeded + failed > 0 ? succeeded / (succeeded + failed) : null,
});

const activity: AnnualActivity = {
  from: "2026-12-01",
  commands: count(31_480, 29_591, 1_889),
  commits: count(1_250, 1_204, 46),
  buildTests: count(4_316, 3_064, 1_252),
  mcp: count(6_820, 6_486, 334),
  mcpServers: 9,
  skill: count(1_460),
  skills: 34,
  skillsUsedOnceOrTwice: 11,
  subagents: count(612),
};

/** 只填这四屏用到的字段 */
function makeReport(
  overrides: Partial<AnnualReportData> = {},
  factOverrides: Partial<AnnualFacts> = {},
): AnnualReportData {
  const merged = { ...facts, ...factOverrides };
  const badges = evaluateBadges(merged);
  const points = Array.from({ length: 24 }, (_, hour) => ({
    hour,
    tokens: hour === 22 ? 27 : 1,
    requests: 1,
    share: hour === 22 ? 0.54 : 0.02,
  }));
  return {
    weekendShare: 0.243,
    peakWeekday: {
      weekdayIndex: 2,
      tokens: 1,
      requests: 1,
      activeDays: 1,
      ratio: 1,
      share: 0.194,
    },
    hours: {
      from: "2026-12-01",
      points,
      busiest: points[22],
      nightShare: 0.1,
      morningShare: 0.08,
    },
    activity,
    badges: summarizeBadges(badges),
    persona: buildAnnualPersona(merged, badges),
    ...overrides,
  } as AnnualReportData;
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

const badgeCard = (name: string) =>
  screen.getByRole("heading", { level: 3, name }).closest("li")!;

describe("ClockScreen", () => {
  it("names the busiest hour and says when hourly counting started", () => {
    renderScreen(<ClockScreen report={makeReport()} headingId="h" />);
    expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent(
      "最忙的是晚上 10 点",
    );
    expect(screen.getByText(/从 2026年12月1日起累计/)).toBeInTheDocument();
    expect(screen.getByText("星期三")).toBeInTheDocument();
    expect(
      screen.getByRole("img", { name: /22 点最高，0 到 5 点占 10%/ }),
    ).toBeInTheDocument();
  });
});

describe("CraftScreen", () => {
  it("states the start date and the two covered tools, and counts successful commits only", () => {
    renderScreen(<CraftScreen report={makeReport()} headingId="h" />);
    expect(
      screen.getByText(/从 2026年12月1日起累计，只含 Claude Code 与 Codex/),
    ).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent(
      "Agent 替你敲了 31,480 条命令",
    );
    expect(screen.getByText("1,204")).toBeInTheDocument();
    expect(
      screen.getByRole("img", { name: /约 94 条成功，6 条失败/ }),
    ).toBeInTheDocument();
  });

  it("keeps a rare failure visible instead of rounding it away", () => {
    const report = makeReport({
      activity: { ...activity, commands: count(10_000, 9_999, 1) },
    });
    renderScreen(<CraftScreen report={report} headingId="h" />);
    expect(
      screen.getByRole("img", { name: /约 99 条成功，1 条失败/ }),
    ).toBeInTheDocument();
  });

  it("scales a handful of commands to 100 and leaves unknown results out", () => {
    const report = makeReport({
      activity: { ...activity, commands: count(5, 2, 1) },
    });
    renderScreen(<CraftScreen report={report} headingId="h" />);
    expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent(
      "Agent 替你敲了 5 条命令",
    );
    expect(
      screen.getByText("每 100 条有结果的命令里 67 条成功"),
    ).toBeInTheDocument();
    expect(screen.getByText("33 条失败")).toBeInTheDocument();
  });

  it("claims no success rate when no result is known", () => {
    const report = makeReport({
      activity: {
        ...activity,
        commands: count(20),
        buildTests: count(3),
        mcp: count(5),
      },
    });
    renderScreen(<CraftScreen report={report} headingId="h" />);
    expect(screen.queryByRole("img")).not.toBeInTheDocument();
    expect(screen.getByText("没有已知结果")).toBeInTheDocument();
    expect(screen.queryByText(/%/)).not.toBeInTheDocument();
  });
});

describe("SealsScreen", () => {
  it("writes the tier and the value under each badge, and the gap for screen readers", () => {
    renderScreen(<SealsScreen report={makeReport()} headingId="h" />);
    // 金档，升炫彩要 96% 且 100 亿：差的是命中率
    const card = badgeCard("缓存炼金");
    expect(card).toHaveTextContent("金 ·92.8%");
    expect(
      within(card).getByText("升炫彩：缓存命中 96%，还差 3.2 个百分点"),
    ).toBeInTheDocument();
    expect(
      within(badgeCard("全勤打卡")).getByText("距炫彩还差 26 天"),
    ).toBeInTheDocument();
    // 印章上的汉字只是装饰
    expect(within(card).getByText("炼")).toHaveAttribute("aria-hidden", "true");
  });

  it("says there is no data instead of showing zero for badges not counted yet", () => {
    const report = makeReport();
    const pending = evaluateBadges({ ...facts, commands: null }).find(
      (badge) => badge.id === "terminal_ninja",
    )!;
    report.badges = { ...report.badges, showcase: [pending] };
    renderScreen(<SealsScreen report={report} headingId="h" />);
    const card = badgeCard("终端忍者");
    expect(within(card).getByText("暂无数据")).toBeInTheDocument();
    expect(card).not.toHaveTextContent("0");
  });

  const tiersShown = () =>
    screen
      .getAllByRole("listitem")
      .map((item) => within(item).getByText(/ ·$/).textContent);

  it("shows every badge at the top tier when all are maxed", () => {
    const report = makeReport(
      {},
      {
        totalTokens: 30_000_000_000,
        outputTokens: 500_000_000,
        peakDayTokens: 900_000_000,
        activeDays: 361,
        longestStreak: 200,
        activeWeeks: 53,
        cacheHitRate: 0.97,
        regularModels: 18,
        usedModels: 61,
        regularTools: 9,
        multiToolDays: 140,
        lightModelShare: 0.4,
        weekendShare: 0.45,
        nightShare: 0.33,
        morningShare: 0.27,
        commands: 250_000,
        commandSuccessRate: 0.98,
        commits: 4_200,
        buildTests: 16_000,
        buildTestPassRate: 0.88,
        subagents: 2_600,
        skills: 91,
        skillCalls: 5_200,
        mcpServers: 23,
        mcpCalls: 26_000,
        mcpSuccessRate: 0.99,
      },
    );
    renderScreen(<SealsScreen report={report} headingId="h" />);
    expect(tiersShown()).toEqual(Array(12).fill("炫彩 ·"));
    expect(screen.getAllByText("已达最高档")).toHaveLength(12);
    expect(
      screen.getByText("共 23 枚：炫彩 23 · 金 0 · 银 0 · 铜 0 · 待点亮 0"),
    ).toBeInTheDocument();
  });

  it("shows how far away each badge is when none is lit", () => {
    const none = Object.fromEntries(
      Object.keys(facts).map((id) => [id, 0]),
    ) as unknown as AnnualFacts;
    const report = makeReport(
      {},
      { ...none, activeDays: 1, cacheHitRate: 0.3 },
    );
    renderScreen(<SealsScreen report={report} headingId="h" />);
    expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent(
      "点亮 0 枚，Lv.1 见习生",
    );
    expect(tiersShown()).toEqual(Array(12).fill("待点亮 ·"));
    expect(
      within(badgeCard("缓存炼金")).getByText("30%，差 40%"),
    ).toBeInTheDocument();
    expect(
      within(badgeCard("全勤打卡")).getByText("1，差 59"),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("progressbar", { name: "等级进度" }),
    ).toHaveAttribute("aria-valuenow", "0");
  });
});

describe("PortraitScreen", () => {
  it("switches between neutral and roast, with the evidence shown only in roast", async () => {
    const user = userEvent.setup();
    renderScreen(<PortraitScreen report={makeReport()} headingId="h" />);
    const heading = screen.getByRole("heading", { level: 2 });
    const neutral = screen.getByRole("button", { name: "中性" });
    const roast = screen.getByRole("button", { name: "锐评" });

    expect(neutral).toHaveAttribute("aria-pressed", "true");
    expect(heading).toHaveTextContent("缓存用得省，夜里开工多");
    expect(screen.queryByText("估算 $10441")).not.toBeInTheDocument();

    await user.click(roast);
    expect(roast).toHaveAttribute("aria-pressed", "true");
    expect(neutral).toHaveAttribute("aria-pressed", "false");
    expect(heading).toHaveTextContent("缓存省到 92.8%，夜班占了 17.6%");
    expect(screen.getByText("估算 $10441")).toBeInTheDocument();

    await user.click(neutral);
    expect(heading).toHaveTextContent("缓存用得省，夜里开工多");
  });

  it("drops the advice column and its footnote when there is no advice", () => {
    const report = makeReport();
    report.persona = { ...report.persona, dos: [], donts: [] };
    renderScreen(<PortraitScreen report={report} headingId="h" />);
    expect(screen.getByText("专家")).toBeInTheDocument();
    expect(screen.queryByText("宜")).not.toBeInTheDocument();
    expect(screen.queryByText("忌")).not.toBeInTheDocument();
    expect(screen.queryByText(/每条建议下面/)).not.toBeInTheDocument();
  });
});

// 这些 key 由数据拼出来，localeParity 的字面量检查看不到
describe("annual report copy looked up by id", () => {
  const badges: Record<AnnualBadgeId, true> = {
    token_whale: true,
    active_days: true,
    daily_streak: true,
    week_regular: true,
    output_master: true,
    cache_master: true,
    peak_day: true,
    model_sommelier: true,
    model_taster: true,
    tool_hopper: true,
    multi_tool_day: true,
    frugal_mix: true,
    weekend_warrior: true,
    night_owl: true,
    early_bird: true,
    terminal_ninja: true,
    commit_crafter: true,
    test_runner: true,
    steady_hand: true,
    green_build: true,
    hive_mind: true,
    skill_collector: true,
    mcp_conductor: true,
  };
  const tiers: Record<AnnualBadgeTier, true> = {
    locked: true,
    bronze: true,
    silver: true,
    gold: true,
    prismatic: true,
  };
  const titles: Record<AnnualLevelTitleId, true> = {
    trainee: true,
    apprentice: true,
    artisan: true,
    expert: true,
    master: true,
    grandmaster: true,
    legend: true,
  };
  const clauses: Record<AnnualPersonaClauseId, true> = {
    cacheSaver: true,
    longStreak: true,
    steadyCommands: true,
    manyModels: true,
    manyTools: true,
    nightShift: true,
    earlyBird: true,
    weekendWorker: true,
    daysLogged: true,
  };
  const advice: Record<AnnualAdviceId, true> = {
    minimalTestCommand: true,
    lightModelForSmallTasks: true,
    nightIdeasToTodo: true,
    reuseSession: true,
    commitSmallSteps: true,
    splitToSubagents: true,
    retryWithoutReading: true,
    hoardSkills: true,
    keepFlakyMcp: true,
    cramIntoOneDay: true,
    fillWeekends: true,
    oneModelForAll: true,
  };
  const keys = [
    ...Object.keys(badges).map((id) => `badges.${id}`),
    ...Object.keys(tiers).map((id) => `tiers.${id}`),
    ...Object.keys(titles).map((id) => `titles.${id}`),
    ...(Object.keys(facts) as AnnualMetricId[]).map((id) => `metrics.${id}`),
    ...Object.keys(advice).map((id) => `persona.advice.${id}`),
    ...Object.keys(clauses).flatMap((id) =>
      ["neutral", "roast"].flatMap((tone) =>
        ["headline", "detail"].map(
          (part) => `persona.clauses.${id}.${tone}.${part}`,
        ),
      ),
    ),
  ];

  // 其他语言是否齐全由 localeParity 对照
  it("defines every id", () => {
    expect(
      keys.filter((key) => !i18n.exists(`usage.annualReport.${key}`)),
    ).toEqual([]);
  });

  // 海报直接用中性标题，海报上不能出现花费
  it("keeps cost out of every neutral headline", () => {
    const locales = import.meta.glob<{
      usage: {
        annualReport: {
          persona: {
            clauses: Record<string, { neutral: { headline: string } }>;
          };
        };
      };
    }>("../../src/i18n/locales/*.json", { eager: true, import: "default" });
    const withCost = Object.entries(locales).flatMap(([file, tree]) =>
      Object.entries(tree.usage.annualReport.persona.clauses)
        .filter(([, clause]) => clause.neutral.headline.includes("{{cost}}"))
        .map(([id]) => `${file}: ${id}`),
    );
    expect(Object.keys(locales)).toHaveLength(9);
    expect(withCost).toEqual([]);
  });
});
