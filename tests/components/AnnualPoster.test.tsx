import { readFileSync } from "node:fs";
import path from "node:path";
import { QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import i18n from "i18next";
import {
  afterEach,
  beforeAll,
  beforeEach,
  describe,
  expect,
  it,
  vi,
} from "vitest";
import { buildAnnualReportData } from "@/components/usage/annual-report/annualReportModel";
import { POSTER_PALETTES } from "@/components/usage/annual-report/annualPosterCanvas";
import { PosterPanel } from "@/components/usage/annual-report/screens/PosterPanel";
import zh from "@/i18n/locales/zh.json";
import { toast } from "@/lib/toast";
import { createTestQueryClient } from "../utils/testQueryClient";

const saveUsagePoster = vi.hoisted(() => vi.fn());
const getUsageFirstDate = vi.hoisted(() => vi.fn());
const renderPoster = vi.hoisted(() => vi.fn());

vi.mock("@/lib/toast", () => ({
  toast: { success: vi.fn(), error: vi.fn() },
}));
vi.mock("@/lib/api/usage", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api/usage")>();
  return {
    ...actual,
    usageApi: { ...actual.usageApi, saveUsagePoster, getUsageFirstDate },
  };
});
// jsdom 没有 Canvas：只替换绘制，内容仍由面板生成
vi.mock(
  "@/components/usage/annual-report/annualPosterCanvas",
  async (importOriginal) => ({
    ...(await importOriginal<
      typeof import("@/components/usage/annual-report/annualPosterCanvas")
    >()),
    renderAnnualPosterPng: renderPoster,
  }),
);

const PROVIDER = "Acme Relay";
const COST = "98765.43";

const day = (date: string, tokens: number) => ({
  date,
  requestCount: 10,
  totalCost: COST,
  totalTokens: tokens,
  totalInputTokens: tokens,
  totalOutputTokens: 0,
  totalCacheCreationTokens: 0,
  totalCacheReadTokens: 0,
});

/** 2026-05-20 当天看的报告，2 月 3 日才有第一条记录 */
const report = buildAnnualReportData({
  year: 2026,
  nowMs: new Date(2026, 4, 20, 12).getTime(),
  summaryByApp: [
    {
      appType: "claude",
      summary: {
        totalRequests: 30,
        totalCost: COST,
        totalInputTokens: 1_072_800_000,
        totalOutputTokens: 0,
        totalCacheCreationTokens: 0,
        totalCacheReadTokens: 13_827_200_000,
        successRate: 100,
        realTotalTokens: 14_900_000_000,
        cacheHitRate: 0.928,
      },
    },
  ],
  prevSummaryByApp: [],
  dailyTrends: [
    day("2026-02-03", 4_000_000_000),
    day("2026-03-04", 1_000),
    day("2026-05-18", 6_000_000_000),
  ],
  modelStats: [],
  providerStats: [
    {
      providerId: "acme",
      appType: "claude",
      providerName: PROVIDER,
      requestCount: 30,
      totalTokens: 14_900_000_000,
      totalCost: COST,
      successRate: 100,
      avgLatencyMs: 0,
      cacheReadTokens: 0,
      cacheableInputTokens: 0,
    },
  ],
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
});

const png = {
  blob: new Blob(["png"]),
  dataUrl: "data:image/png;base64,QQ==",
  base64: "QQ==",
};

function renderPanel(onBack = () => {}) {
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <PosterPanel report={report} headingId="poster-heading" onBack={onBack} />
    </QueryClientProvider>,
  );
  return userEvent.setup();
}

const button = (name: string) => screen.getByRole("button", { name });

beforeAll(() => {
  i18n.addResourceBundle("zh", "translation", zh, true, true);
});

beforeEach(() => {
  renderPoster.mockResolvedValue(png);
  getUsageFirstDate.mockResolvedValue("2026-02-03");
});

afterEach(() => {
  document.documentElement.classList.remove("dark");
});

describe("poster panel", () => {
  it("starts with the app theme and saves the colors that are selected", async () => {
    document.documentElement.classList.add("dark");
    saveUsagePoster.mockResolvedValue("/tmp/poster.png");
    const user = renderPanel();
    expect(await screen.findByRole("img")).toHaveAttribute("src", png.dataUrl);
    expect(renderPoster.mock.lastCall?.[0]).toMatchObject({ theme: "dark" });
    expect(button("深色")).toHaveAttribute("aria-pressed", "true");

    await user.click(button("浅色"));
    await user.click(button("保存 PNG"));

    await waitFor(() => expect(toast.success).toHaveBeenCalledTimes(1));
    expect(renderPoster.mock.lastCall?.[0]).toMatchObject({ theme: "light" });
    expect(saveUsagePoster).toHaveBeenCalledWith(
      "cc-switch-2026-light.png",
      png.base64,
    );
    expect(vi.mocked(toast.success).mock.calls[0][0]).toContain(
      "/tmp/poster.png",
    );
  });

  it("says nothing when the save dialog is cancelled, and can save again", async () => {
    saveUsagePoster.mockResolvedValue(null);
    const user = renderPanel();
    await user.click(button("保存 PNG"));
    await waitFor(() =>
      expect(button("保存 PNG")).toHaveAttribute("aria-busy", "false"),
    );
    expect(toast.success).not.toHaveBeenCalled();
    expect(toast.error).not.toHaveBeenCalled();

    await user.click(button("保存 PNG"));
    expect(saveUsagePoster).toHaveBeenCalledTimes(2);
  });

  it("reports why saving failed", async () => {
    saveUsagePoster.mockRejectedValue("disk full");
    const user = renderPanel();
    await user.click(button("保存 PNG"));
    await waitFor(() =>
      expect(toast.error).toHaveBeenCalledWith(
        expect.stringContaining("disk full"),
      ),
    );
    expect(toast.success).not.toHaveBeenCalled();
  });

  it("calls clipboard.write before the poster has finished rendering", async () => {
    const user = renderPanel();
    await screen.findByRole("img");
    const write = vi.fn(async (_items: { data: object }[]) => {});
    vi.stubGlobal(
      "ClipboardItem",
      class {
        constructor(public data: Record<string, Promise<Blob>>) {}
      },
    );
    vi.spyOn(navigator, "clipboard", "get").mockReturnValue({
      write,
    } as unknown as Clipboard);
    let finish!: (value: typeof png) => void;
    renderPoster.mockReturnValue(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );

    try {
      await user.click(button("复制图片"));
      // 等图画完再写，macOS 的 WKWebView 会拒绝
      expect(write).toHaveBeenCalledTimes(1);
      const [item] = write.mock.calls[0][0] as unknown as {
        data: Record<string, Promise<Blob>>;
      }[];
      finish(png);
      await expect(item.data["image/png"]).resolves.toBe(png.blob);
      await waitFor(() => expect(toast.success).toHaveBeenCalledTimes(1));
    } finally {
      vi.unstubAllGlobals();
      vi.restoreAllMocks();
    }
  });

  it("goes back to the report", async () => {
    const onBack = vi.fn();
    const user = renderPanel(onBack);
    await user.click(button("返回报告"));
    expect(onBack).toHaveBeenCalledTimes(1);
  });
});

describe("poster content", () => {
  it("shows the year's figures and only the badges that are lit", async () => {
    renderPanel();
    const image = await screen.findByRole("img");
    const { content } = renderPoster.mock.lastCall![0];
    expect(content.period).toBe("01.01 – 05.20");
    expect(
      content.stats
        .slice(0, 3)
        .map((s: { number: string; unit: string }) => [s.number, s.unit]),
    ).toEqual([
      ["149", "亿"],
      ["3", "天"],
      ["92.8", "%"],
    ]);
    expect(content.seals).toEqual([
      { text: "焰", tier: "prismatic" },
      { text: "炼", tier: "gold" },
      { text: "鲸", tier: "gold" },
    ]);
    expect(image).toHaveAccessibleName(expect.stringContaining("149 亿"));
    expect(image).toHaveAccessibleName(expect.stringMatching(/徽章：.+。$/));
  });

  it("marks the days before the first use only for someone new", async () => {
    getUsageFirstDate.mockResolvedValue("2026-02-03");
    renderPanel();
    await waitFor(() =>
      expect(renderPoster.mock.lastCall?.[0].content.startedOn).toBe(
        "2026-02-03",
      ),
    );
    cleanup();

    // 去年就在用的人，年初空着只是没用
    getUsageFirstDate.mockResolvedValue("2025-08-01");
    renderPanel();
    await waitFor(() =>
      expect(renderPoster.mock.lastCall?.[0].content.startedOn).toBeNull(),
    );
  });

  it("never contains the cost or a provider name", async () => {
    renderPanel();
    const image = await screen.findByRole("img");
    // 数字可能按千分位或整数写，只比对数字本身
    const shown = `${JSON.stringify(renderPoster.mock.lastCall![0].content)} ${image.getAttribute("alt")}`;
    expect(shown).not.toContain(PROVIDER);
    expect(shown.replace(/[,\s]/g, "")).not.toMatch(/9876[56]/);
  });

  it("has no language whose neutral headline needs the cost", () => {
    const locales = import.meta.glob<typeof zh>(
      "../../src/i18n/locales/*.json",
      { eager: true, import: "default" },
    );
    for (const locale of Object.values(locales)) {
      const { clauses } = locale.usage.annualReport.persona as unknown as {
        clauses: Record<string, { neutral: { headline: string } }>;
      };
      for (const { neutral } of Object.values(clauses)) {
        expect(neutral.headline).not.toContain("{{cost}}");
      }
    }
  });
});

describe("poster palettes", () => {
  const css = readFileSync(
    path.resolve(
      __dirname,
      "../../src/components/usage/annual-report/annualReport.css",
    ),
    "utf8",
  ).replace(/\/\*[\s\S]*?\*\//g, "");
  const tokensOf = (selector: string) =>
    [...css.matchAll(/^([^\s{][^{]*) \{([^}]*)\}/gm)]
      .filter(([, name]) => name === selector)
      .flatMap(([, , body]) => [...body.matchAll(/(--[\w-]+):\s*([^;]+);/g)])
      .map(([, name, value]) => [name, value] as const);
  const light = tokensOf(".annual-report");
  const themes = {
    light: new Map(light),
    // 深色只写了与浅色不同的变量
    dark: new Map([...light, ...tokensOf(".dark .annual-report")]),
  };
  function resolve(tokens: Map<string, string>, name: string): string {
    const value = tokens.get(name) ?? "";
    const reference = /^var\((--[\w-]+)\)$/.exec(value);
    return reference ? resolve(tokens, reference[1]) : value;
  }

  it.each(["light", "dark"] as const)(
    "matches the %s colors of the report",
    (theme) => {
      const { paper, ink, red, blue, yellow, onYellow } =
        POSTER_PALETTES[theme];
      const color = (name: string) => resolve(themes[theme], name);
      expect({ paper, ink, red, blue, yellow, onYellow }).toEqual({
        paper: color("--ar-paper"),
        ink: color("--ar-ink"),
        red: color("--ar-red"),
        blue: color("--ar-blue"),
        yellow: color("--ar-yellow"),
        onYellow: color("--ar-black"),
      });
    },
  );
});
