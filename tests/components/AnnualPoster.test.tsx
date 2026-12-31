import { readFileSync } from "node:fs";
import path from "node:path";
import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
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
const renderPoster = vi.hoisted(() => vi.fn());

vi.mock("@/lib/toast", () => ({
  toast: { success: vi.fn(), error: vi.fn() },
}));
vi.mock("@/lib/api/usage", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api/usage")>();
  return { ...actual, usageApi: { ...actual.usageApi, saveUsagePoster } };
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

/** 2026-05-20 当天看的报告：3 月极少、5 月最多，6 月以后还没到 */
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
  it("shows the year's figures and leaves months to come blank", async () => {
    renderPanel();
    const image = await screen.findByRole("img");
    const { content, badgeIcons } = renderPoster.mock.lastCall![0];
    expect(content.period).toBe("01.01 – 05.20");
    expect(content.peakDateKey).toBe("2026-05-18");
    expect(
      content.stats
        .slice(0, 3)
        .map((s: { number: string; unit: string }) => [s.number, s.unit]),
    ).toEqual([
      ["149", "亿"],
      ["3", "天"],
      ["92.8", "%"],
    ]);
    expect(
      content.bars.map((bar: { valueText: string }) => bar.valueText),
    ).toEqual([
      "0.0",
      "40.0",
      "<0.1",
      "0.0",
      "60.0",
      "",
      "",
      "",
      "",
      "",
      "",
      "",
    ]);
    expect(content.badges).toHaveLength(6);
    expect(badgeIcons).toHaveLength(6);
    expect(image).toHaveAccessibleName(expect.stringContaining("149 亿"));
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
    path.resolve(__dirname, "../../src/index.css"),
    "utf8",
  );
  /** 深色只写了与浅色不同的变量，取不到时沿用浅色 */
  const tokensOf = (selector: string) =>
    [...css.matchAll(/^ {2}(\S+) \{([^}]*)\}/gm)]
      .filter(([, name]) => name === selector)
      .flatMap(([, , body]) => [...body.matchAll(/(--[\w-]+):\s*([^;]+);/g)])
      .map(([, name, value]) => [name, value] as const);
  const themes = {
    light: new Map(tokensOf(":root")),
    dark: new Map([...tokensOf(":root"), ...tokensOf(".dark")]),
  };
  const rgb = (hex: string) =>
    [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));

  function resolve(tokens: Map<string, string>, name: string): number[] {
    const value = tokens.get(name) ?? "";
    const mix = /var\((--[\w-]+)\) (\d+)%, transparent/.exec(value);
    if (mix) {
      const base = resolve(tokens, "--bg-app");
      const ratio = Number(mix[2]) / 100;
      return resolve(tokens, mix[1]).map(
        (channel, i) => channel * ratio + base[i] * (1 - ratio),
      );
    }
    const reference = /^var\((--[\w-]+)\)$/.exec(value);
    return reference ? resolve(tokens, reference[1]) : rgb(value);
  }

  it.each(["light", "dark"] as const)(
    "matches the %s tokens in index.css",
    (theme) => {
      const palette = POSTER_PALETTES[theme];
      const pairs: [string, string][] = [
        [palette.background, "--bg-app"],
        [palette.text1, "--text-1"],
        [palette.text2, "--text-2"],
        [palette.text3, "--text-3"],
        [palette.year, theme === "light" ? "--action-hover" : "--action-text"],
        [palette.line, "--border-strong"],
        [palette.grid, "--chart-grid"],
        [palette.bar, "--chart-usage"],
        [palette.heat[0], "--bg-subtle"],
        [palette.heat[1], "--heat-1"],
        [palette.heat[2], "--heat-2"],
        [palette.heat[3], "--heat-3"],
        [palette.heat[4], "--heat-4"],
        [palette.pipOff, "--bg-selected"],
        [palette.accent, "--action-bg"],
        [palette.inverse, "--inverse-bg"],
        [palette.onInverse, "--inverse-fg"],
      ];
      for (const [color, token] of pairs) {
        const expected = resolve(themes[theme], token);
        rgb(color).forEach((channel, i) =>
          // 半透明档位折算成实色时允许 1 的取整差
          expect(
            Math.abs(channel - expected[i]),
            `${token} ${color}`,
          ).toBeLessThanOrEqual(1),
        );
      }
    },
  );
});
