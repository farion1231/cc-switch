import { fireEvent, render, screen, within } from "@testing-library/react";
import { createInstance } from "i18next";
import { I18nextProvider, initReactI18next } from "react-i18next";
import {
  afterEach,
  beforeAll,
  beforeEach,
  describe,
  expect,
  it,
  vi,
} from "vitest";
import SubscriptionQuotaFooter, {
  quotaFailureReason,
  SubscriptionQuotaView,
} from "@/components/SubscriptionQuotaFooter";
import UsageFooter from "@/components/UsageFooter";
import { QueryClientProvider } from "@tanstack/react-query";
import { subscriptionKeys } from "@/lib/query/subscription";
import { providerUsageKeys } from "@/lib/query/usage";
import { createTestQueryClient } from "../utils/testQueryClient";
import {
  GEMINI_CLI_DISCONTINUED,
  type QuotaTier,
  type SubscriptionQuota,
} from "@/types/subscription";
import type { QuotaDisplay } from "@/components/quota/quotaRules";
import zh from "@/i18n/locales/zh.json";
import zhTW from "@/i18n/locales/zh-TW.json";
import en from "@/i18n/locales/en.json";
import ja from "@/i18n/locales/ja.json";

const i18n = createInstance();
const now = Date.parse("2026-09-09T12:00:00Z");

beforeAll(async () => {
  await i18n.use(initReactI18next).init({
    lng: "zh",
    resources: {
      zh: { translation: zh },
      "zh-TW": { translation: zhTW },
      en: { translation: en },
      ja: { translation: ja },
    },
    interpolation: { escapeValue: false },
  });
});

beforeEach(async () => {
  vi.spyOn(Date, "now").mockReturnValue(now);
  await i18n.changeLanguage("zh");
});

afterEach(() => vi.restoreAllMocks());

const baseTiers: QuotaTier[] = [
  { name: "five_hour", utilization: 12, resetsAt: null },
  { name: "seven_day", utilization: 25, resetsAt: null },
];

function renderQuota(
  tiers: QuotaTier[],
  inline = true,
  overrides: Partial<SubscriptionQuota> = {},
  refetch: () => unknown = vi.fn(),
  display: QuotaDisplay = "left",
) {
  const quota: SubscriptionQuota = {
    tool: "claude",
    credentialStatus: "valid",
    credentialMessage: null,
    success: true,
    tiers,
    extraUsage: null,
    error: null,
    queriedAt: now,
    ...overrides,
  };
  return render(
    <I18nextProvider i18n={i18n}>
      <SubscriptionQuotaView
        quota={quota}
        loading={false}
        refetch={refetch}
        appIdForExpiredHint="claude"
        inline={inline}
        display={display}
      />
    </I18nextProvider>,
  );
}

/** 额度句子里数值单独包了一层 span（只给数值上色），按整句文字找最内层的元素 */
const sentence = (text: string) => (_: string, node: Element | null) =>
  node?.textContent === text &&
  !Array.from(node.children).some((child) => child.textContent === text);

describe("Claude Fable subscription quota", () => {
  it("pins the shortest window first, shows the tightest remaining tier, and lists all tiers in the dropdown", async () => {
    renderQuota([
      ...baseTiers,
      {
        name: "seven_day_fable",
        utilization: 95,
        resetsAt: "2026-09-12T00:00:00Z",
      },
    ]);
    // 卡片最多两行单档：第一行固定是 5 小时，第二行留剩余最少的 Fable，不再同行合并
    const trigger = screen.getByRole("button", { name: "查看各档额度" });
    const lines = trigger.querySelectorAll("[data-quota-row]");
    expect(lines).toHaveLength(2);
    expect(lines[0]).toHaveTextContent("5 小时剩余 88%");
    expect(lines[1]).toHaveTextContent("Fable 剩余 5%");
    // 两行均拆成「档名 | 数值 | 后缀」，数值一列右对齐
    expect(lines[0].children[0]).toHaveTextContent("5 小时剩余");
    expect(lines[0].children[1]).toHaveTextContent("88%");
    expect(lines[0].children[1]).toHaveClass("justify-self-end");
    expect(lines[1].children[0]).toHaveTextContent("Fable 剩余");
    expect(lines[1].children[1]).toHaveTextContent("5%");
    // 只有数值上色，档名跟着外层灰字
    expect(screen.getByText("5%")).toHaveClass("text-orange-500");
    expect(screen.getByText("88%")).toHaveClass("text-green-600");
    expect(lines[0].parentElement).toHaveClass("text-fg-2");
    // 重置倒计时只出现在对应那一档：5 小时没有重置时间留空占位，Fable 显示 2d12h
    expect(screen.getByText("2d12h")).toBeInTheDocument();
    expect(
      screen.getAllByText(/后重置$/).map((node) => node.textContent),
    ).toEqual(["2d12h后重置"]);
    // 悬停说明与下拉明细均包含全部三档
    expect(
      screen
        .getByRole("button", { name: "点击重新查询" })
        .getAttribute("title"),
    ).toContain("Fable · 2d12h后重置");
    // 收进下拉的每周那档也写在悬停说明里
    expect(
      screen
        .getByRole("button", { name: "点击重新查询" })
        .getAttribute("title"),
    ).toContain("每周 剩余 75%");
    fireEvent.click(trigger);
    const dialog = await screen.findByRole("dialog", { name: "各档额度" });
    expect(
      within(dialog)
        .getAllByRole("listitem")
        .map((item) => item.textContent),
    ).toEqual([
      "5 小时剩余 88%",
      "每周剩余 75%",
      "Fable2d12h后重置剩余 5%约 5h41m 用完",
    ]);
  });

  it.each([
    ["en", "Show all limits", "5-hour 88% left", "Fable 5% left"],
    ["ja", "各枠の残量を表示", "5時間 残り 88%", "Fable 残り 5%"],
  ])(
    "shows localized single-tier rows with the breakdown dropdown in %s",
    async (language, openLabel, first, second) => {
      await i18n.changeLanguage(language);
      renderQuota([
        ...baseTiers,
        { name: "seven_day_fable", utilization: 95, resetsAt: null },
      ]);
      const lines = screen
        .getByRole("button", { name: openLabel })
        .querySelectorAll("[data-quota-row]");
      expect(lines).toHaveLength(2);
      expect(lines[0]).toHaveTextContent(first);
      expect(lines[1]).toHaveTextContent(second);
    },
  );

  it("shows every tier as a bar when expanded", () => {
    renderQuota(
      [
        ...baseTiers,
        {
          name: "seven_day_fable",
          utilization: 100,
          resetsAt: "2026-09-12T00:00:00Z",
        },
      ],
      false,
    );
    expect(
      screen.getByRole("meter", { name: "5 小时: 剩余 88%" }),
    ).toHaveAttribute("aria-valuenow", "88");
    expect(screen.getByText("已用完")).toHaveClass("text-red-500");
    // 展开时重置时间直接写在数值后面
    expect(screen.getByText("2d12h后重置")).toBeInTheDocument();
  });

  it("writes what is used when chosen, on the card and in the bars", () => {
    const tiers: QuotaTier[] = [
      ...baseTiers,
      { name: "seven_day_fable", utilization: 95, resetsAt: null },
    ];
    renderQuota(tiers, true, {}, vi.fn(), "used");
    const lines = screen
      .getByRole("button", { name: "查看各档额度" })
      .querySelectorAll("[data-quota-row]");
    expect(lines).toHaveLength(2);
    expect(lines[0]).toHaveTextContent("5 小时已用 12%");
    expect(lines[1]).toHaveTextContent("Fable 已用 95%");
    // 颜色仍按剩余：Fable 已用 95% = 剩余 5%
    expect(screen.getByText("95%")).toHaveClass("text-orange-500");
    expect(screen.getByText("12%")).toHaveClass("text-green-600");
  });

  it("draws the expanded bar as used when chosen", () => {
    renderQuota(baseTiers, false, {}, vi.fn(), "used");
    expect(
      screen.getByRole("meter", { name: "5 小时: 已用 12%" }),
    ).toHaveAttribute("aria-valuenow", "12");
  });

  it("shows an unused Fable limit in the normal color", () => {
    renderQuota([{ name: "seven_day_fable", utilization: 0, resetsAt: null }]);
    expect(screen.getByText("100%")).toHaveClass("text-green-600");
  });

  it("keeps legacy quotas visible without inventing a Fable limit", () => {
    renderQuota(baseTiers);
    expect(screen.getByText(sentence("5 小时剩余 88%"))).toBeInTheDocument();
    expect(screen.getByText(sentence("每周剩余 75%"))).toBeInTheDocument();
    expect(screen.queryByText(/Fable/)).not.toBeInTheDocument();
  });

  it.each([
    ["zh-TW", "Fable 剩餘 63%"],
    ["en", "Fable 63% left"],
    ["ja", "Fable 残り 63%"],
  ])("localizes the Fable line in %s", async (language, text) => {
    await i18n.changeLanguage(language);
    renderQuota([{ name: "seven_day_fable", utilization: 37, resetsAt: null }]);
    expect(screen.getByText(sentence(text))).toBeInTheDocument();
  });
});

describe("Kimi monthly quota", () => {
  const tiers: QuotaTier[] = [
    { name: "five_hour", utilization: 23, resetsAt: null },
    { name: "kimi_monthly_total", utilization: 40, resetsAt: null },
    { name: "kimi_monthly_code", utilization: 35, resetsAt: null },
  ];

  it("shows only the tighter monthly pool on the card", () => {
    renderQuota(tiers, true, { tool: "coding_plan" });
    const lines = screen.getByRole("button", { name: "查看各档额度" }).children;
    expect(lines).toHaveLength(2);
    expect(lines[0]).toHaveTextContent("5 小时剩余 77%");
    expect(lines[1]).toHaveTextContent("每月剩余 60%");
  });

  it("uses the coding pool when it has less left and keeps its reset time", () => {
    renderQuota([
      ...tiers.slice(0, 2),
      {
        name: "kimi_monthly_code",
        utilization: 80,
        resetsAt: "2026-09-12T00:00:00Z",
      },
    ]);
    const lines = screen.getByRole("button", { name: "查看各档额度" }).children;
    expect(lines).toHaveLength(2);
    expect(lines[1]).toHaveTextContent("每月剩余 20%");
    expect(lines[1]).toHaveTextContent("2d12h");
  });

  it("keeps both monthly pools accessible in the dropdown", async () => {
    renderQuota(tiers);
    fireEvent.click(screen.getByRole("button", { name: "查看各档额度" }));
    const dialog = await screen.findByRole("dialog", { name: "各档额度" });
    expect(
      within(dialog)
        .getAllByRole("listitem")
        .map((item) => item.textContent),
    ).toEqual(["5 小时剩余 77%", "月总额度剩余 60%", "月编程额度剩余 65%"]);
  });

  it("uses a single Monthly line in English", async () => {
    await i18n.changeLanguage("en");
    renderQuota(tiers, true, { tool: "coding_plan" });
    const lines = screen.getByRole("button", {
      name: "Show all limits",
    }).children;
    expect(lines).toHaveLength(2);
    expect(lines[1]).toHaveTextContent("Monthly 60% left");
  });

  it("also collapses monthly pools on the API-key provider card", () => {
    const providerId = "kimi-monthly-test";
    const queryClient = createTestQueryClient();
    queryClient.setQueryData(providerUsageKeys.script(providerId, "claude"), {
      success: true,
      data: tiers.map((tier) => ({
        planName: tier.name,
        used: tier.utilization,
        unit: "%",
      })),
    });
    render(
      <I18nextProvider i18n={i18n}>
        <QueryClientProvider client={queryClient}>
          <UsageFooter
            provider={{
              id: providerId,
              name: "Kimi",
              settingsConfig: {},
              meta: {
                usage_script: {
                  enabled: true,
                  language: "javascript",
                  code: "",
                  templateType: "token_plan",
                },
              },
            }}
            providerId={providerId}
            appId="claude"
            usageEnabled
            inline
          />
        </QueryClientProvider>
      </I18nextProvider>,
    );
    const lines = screen.getByRole("button", { name: "查看各档额度" }).children;
    expect(lines).toHaveLength(2);
    expect(lines[1]).toHaveTextContent("每月剩余 60%");
  });

  it.each([
    ["zh", "月总额度", "月编程额度"],
    ["zh-TW", "月總額度", "月程式設計額度"],
    ["en", "Monthly total", "Monthly coding"],
    ["ja", "月間合計", "月間コーディング"],
  ])(
    "shows separate localized monthly bars in %s",
    async (language, total, coding) => {
      await i18n.changeLanguage(language);
      renderQuota(tiers, false, { tool: "coding_plan" });
      expect(screen.getByText(total)).toBeInTheDocument();
      expect(screen.getByText(coding)).toBeInTheDocument();
      expect(screen.getAllByRole("meter")).toHaveLength(3);
    },
  );

  it("drops the 0% weekly tier on the collapsed card so monthly keeps its own reset countdown (#11112)", async () => {
    const fourTiers: QuotaTier[] = [
      {
        name: "five_hour",
        utilization: 0,
        resetsAt: new Date(now + (4 * 60 + 36) * 60_000).toISOString(),
      },
      {
        name: "weekly_limit",
        utilization: 0,
        resetsAt: new Date(now + (2 * 24 + 8) * 3600_000).toISOString(),
      },
      {
        name: "kimi_monthly_total",
        utilization: 81,
        resetsAt: new Date(now + (5 * 24 + 8) * 3600_000).toISOString(),
      },
      {
        name: "kimi_monthly_code",
        utilization: 72,
        resetsAt: new Date(now + (5 * 24 + 8) * 3600_000).toISOString(),
      },
    ];
    renderQuota(fourTiers, true, { tool: "coding_plan" }, vi.fn(), "used");
    const trigger = screen.getByRole("button", { name: "查看各档额度" });
    const rows = trigger.querySelectorAll("[data-quota-row]");
    expect(rows).toHaveLength(2);
    expect(rows[0]).toHaveTextContent("5 小时已用 0%");
    expect(rows[0]).toHaveTextContent("4h36m");
    expect(rows[1]).toHaveTextContent("每月已用 81%");
    expect(rows[1]).toHaveTextContent("5d08h");
    expect(screen.queryByText("2d08h")).not.toBeInTheDocument();

    fireEvent.click(trigger);
    const dialog = await screen.findByRole("dialog", { name: "各档额度" });
    expect(
      within(dialog)
        .getAllByRole("listitem")
        .map((item) => item.textContent),
    ).toEqual([
      expect.stringContaining("4h36m后重置"),
      expect.stringContaining("2d08h后重置"),
      expect.stringContaining("5d08h后重置"),
      expect.stringContaining("5d08h后重置"),
    ]);
  });

  it.each([
    ["both used up", 100, 100],
    // 卡片上都写「已用完」，按显示的整数比
    ["equal after rounding", 100, 99.6],
    ["both untouched", 0, 0],
  ])(
    "keeps the tier that resets last when the rest are tied: %s",
    (_name, weekly, monthly) => {
      const at = (hours: number) =>
        new Date(now + hours * 3600_000).toISOString();
      renderQuota(
        [
          { name: "five_hour", utilization: 10, resetsAt: at(3) },
          { name: "weekly_limit", utilization: weekly, resetsAt: at(56) },
          { name: "monthly", utilization: monthly, resetsAt: at(480) },
        ],
        true,
        { tool: "coding_plan" },
      );
      const rows = screen
        .getByRole("button", { name: "查看各档额度" })
        .querySelectorAll("[data-quota-row]");
      expect(rows[1]).toHaveTextContent("每月");
      expect(rows[1]).toHaveTextContent("20d00h");
      expect(
        screen
          .getByRole("button", { name: "点击重新查询" })
          .getAttribute("title"),
      ).toContain("每周 · 2d08h后重置");
    },
  );

  it("shows the tightest tier and its own reset on UsageFooter API-key cards with 4 Kimi tiers or 3 custom token_plan tiers", async () => {
    const providerId = "kimi-11112-api-key";
    const queryClient = createTestQueryClient();
    const h4m36 = new Date(now + (4 * 60 + 36) * 60_000).toISOString();
    const d2h08 = new Date(now + (2 * 24 + 8) * 3600_000).toISOString();
    const d5h08 = new Date(now + (5 * 24 + 8) * 3600_000).toISOString();
    queryClient.setQueryData(["settings"], { quotaDisplay: "used" });
    queryClient.setQueryData(providerUsageKeys.script(providerId, "claude"), {
      success: true,
      data: [
        { planName: "five_hour", used: 0, unit: "%", extra: h4m36 },
        { planName: "weekly_limit", used: 0, unit: "%", extra: d2h08 },
        { planName: "kimi_monthly_total", used: 81, unit: "%", extra: d5h08 },
        { planName: "kimi_monthly_code", used: 72, unit: "%", extra: d5h08 },
      ],
    });
    const { unmount } = render(
      <I18nextProvider i18n={i18n}>
        <QueryClientProvider client={queryClient}>
          <UsageFooter
            provider={{
              id: providerId,
              name: "Kimi",
              settingsConfig: {},
              meta: {
                usage_script: {
                  enabled: true,
                  language: "javascript",
                  code: "",
                  templateType: "token_plan",
                },
              },
            }}
            providerId={providerId}
            appId="claude"
            usageEnabled
            inline
          />
        </QueryClientProvider>
      </I18nextProvider>,
    );
    const trigger = screen.getByRole("button", { name: "查看各档额度" });
    const rows = trigger.querySelectorAll("[data-quota-row]");
    expect(rows).toHaveLength(2);
    expect(rows[0]).toHaveTextContent("5 小时已用 0%");
    expect(rows[0]).toHaveTextContent("4h36m");
    expect(rows[1]).toHaveTextContent("每月已用 81%");
    expect(rows[1]).toHaveTextContent("5d08h");
    expect(screen.queryByText("2d08h")).not.toBeInTheDocument();
    fireEvent.click(trigger);
    const dialog = await screen.findByRole("dialog", { name: "各档额度" });
    expect(within(dialog).getAllByRole("listitem")).toHaveLength(4);
    unmount();

    const customId = "custom-token-plan-3-tiers";
    const customClient = createTestQueryClient();
    customClient.setQueryData(providerUsageKeys.script(customId, "claude"), {
      success: true,
      data: [
        { planName: "custom_fast", used: 10, unit: "%", extra: h4m36 },
        { planName: "custom_mid", used: 20, unit: "%", extra: d2h08 },
        { planName: "custom_long", used: 80, unit: "%", extra: d5h08 },
      ],
    });
    render(
      <I18nextProvider i18n={i18n}>
        <QueryClientProvider client={customClient}>
          <UsageFooter
            provider={{
              id: customId,
              name: "Custom",
              settingsConfig: {},
              meta: {
                usage_script: {
                  enabled: true,
                  language: "javascript",
                  code: "",
                  templateType: "token_plan",
                },
              },
            }}
            providerId={customId}
            appId="claude"
            usageEnabled
            inline
          />
        </QueryClientProvider>
      </I18nextProvider>,
    );
    const customTrigger = screen.getByRole("button", { name: "查看各档额度" });
    const customRows = customTrigger.querySelectorAll("[data-quota-row]");
    expect(customRows).toHaveLength(2);
    expect(customRows[0]).toHaveTextContent("custom_fast 剩余 90%");
    expect(customRows[1]).toHaveTextContent("custom_long 剩余 20%");
    expect(customRows[1]).toHaveTextContent("5d08h");
    expect(screen.queryByText("2d08h")).not.toBeInTheDocument();
    fireEvent.click(customTrigger);
    const customDialog = await screen.findByRole("dialog", {
      name: "各档额度",
    });
    expect(within(customDialog).getAllByRole("listitem")).toHaveLength(3);
  });
});

describe("Antigravity quota groups", () => {
  const agyTiers: QuotaTier[] = [
    { name: "agy_gemini_five_hour", utilization: 10, resetsAt: null },
    {
      name: "agy_gemini_weekly",
      utilization: 40,
      resetsAt: "2026-09-12T00:00:00Z",
    },
    { name: "agy_third_party_five_hour", utilization: 95, resetsAt: null },
    { name: "agy_third_party_weekly", utilization: 20, resetsAt: null },
  ];

  it("keeps the 5-hour window per group on the card even when weekly is tighter", () => {
    renderQuota(agyTiers);
    const lines = screen.getByRole("button", { name: "查看各档额度" }).children;
    expect(lines).toHaveLength(2);
    expect(lines[0]).toHaveTextContent("Gemini 5 小时 90%");
    expect(lines[1]).toHaveTextContent("Claude 5 小时 5%");
    // 5 小时档没有重置时间，卡片不显示每周那档的 2d12h
    expect(screen.queryByText("2d12h")).not.toBeInTheDocument();
  });

  it("keeps the Gemini 5-hour line even when Argon weekly is tighter, so the card stays two rows", () => {
    // 按后端排好的顺序：Argon 在 Gemini 每周之后、Claude 之前
    renderQuota([
      ...agyTiers.slice(0, 2),
      { name: "agy_gemini_argon_weekly", utilization: 70, resetsAt: null },
      ...agyTiers.slice(2),
    ]);
    const lines = screen.getByRole("button", { name: "查看各档额度" }).children;
    expect(lines).toHaveLength(2);
    expect(lines[0]).toHaveTextContent("Gemini 5 小时 90%");
    expect(lines[1]).toHaveTextContent("Claude 5 小时 5%");
  });

  it("opens one dropdown listing all four windows; ↻ still refreshes", async () => {
    const refetch = vi.fn();
    renderQuota(agyTiers, true, {}, refetch);
    fireEvent.click(screen.getByRole("button", { name: "查看各档额度" }));
    expect(refetch).not.toHaveBeenCalled();
    const dialog = await screen.findByRole("dialog", { name: "各档额度" });
    expect(
      within(dialog)
        .getAllByRole("listitem")
        .map((item) => item.textContent),
    ).toEqual([
      "Gemini 5 小时剩余 90%",
      "Gemini 每周2d12h后重置剩余 60%宽裕",
      "Claude 5 小时剩余 5%",
      "Claude 每周剩余 80%",
    ]);
    expect(within(dialog).getByText("宽裕")).toHaveAttribute(
      "data-pace-badge",
      "behind",
    );

    fireEvent.click(screen.getByRole("button", { name: "点击重新查询" }));
    expect(refetch).toHaveBeenCalledTimes(1);
  });

  it.each(["off", "tray"] as const)(
    "hides pace badges and pace markers in main UI when quotaPaceDisplay is %s",
    async (mode) => {
      const queryClient = createTestQueryClient();
      queryClient.setQueryData(["settings"], { quotaPaceDisplay: mode });
      const { container } = render(
        <I18nextProvider i18n={i18n}>
          <QueryClientProvider client={queryClient}>
            <SubscriptionQuotaView
              quota={{
                tool: "agy",
                planName: null,
                tiers: agyTiers,
                success: true,
                error: null,
                credentialStatus: "valid",
                credentialMessage: null,
                extraUsage: null,
                queriedAt: Date.now(),
              }}
              inline
              loading={false}
              refetch={() => {}}
            />
            <SubscriptionQuotaView
              quota={{
                tool: "agy",
                planName: null,
                tiers: agyTiers,
                success: true,
                error: null,
                credentialStatus: "valid",
                credentialMessage: null,
                extraUsage: null,
                queriedAt: Date.now(),
              }}
              inline={false}
              loading={false}
              refetch={() => {}}
            />
          </QueryClientProvider>
        </I18nextProvider>,
      );

      expect(container.querySelectorAll("[data-pace-badge]")).toHaveLength(0);
      expect(container.querySelectorAll("[data-pace-marker]")).toHaveLength(0);

      fireEvent.click(screen.getByRole("button", { name: "查看各档额度" }));
      const dialog = await screen.findByRole("dialog", { name: "各档额度" });
      expect(
        within(dialog)
          .getAllByRole("listitem")
          .map((item) => item.textContent),
      ).toEqual([
        "Gemini 5 小时剩余 90%",
        "Gemini 每周2d12h后重置剩余 60%",
        "Claude 5 小时剩余 5%",
        "Claude 每周剩余 80%",
      ]);
      expect(dialog.querySelectorAll("[data-pace-badge]")).toHaveLength(0);
    },
  );

  it("keeps other cards' quota column clickable to refresh", () => {
    renderQuota([{ name: "five_hour", utilization: 10, resetsAt: null }]);
    expect(
      screen.queryByRole("button", { name: "查看各档额度" }),
    ).not.toBeInTheDocument();
  });

  it("lists every group and window when expanded", () => {
    renderQuota(agyTiers, false);
    for (const name of [
      "Gemini 5 小时: 剩余 90%",
      "Gemini 每周: 剩余 60%",
      "Claude 5 小时: 剩余 5%",
      "Claude 每周: 剩余 80%",
    ]) {
      expect(screen.getByRole("meter", { name })).toBeInTheDocument();
    }
  });
});

describe("credential failures", () => {
  const failed = (credentialStatus: SubscriptionQuota["credentialStatus"]) =>
    renderQuota([], true, {
      success: false,
      credentialStatus,
      error: "raw backend message",
    });

  it("says the token is waiting for a refresh, not that the login expired", () => {
    failed("refresh_pending");
    expect(screen.getByText("额度查询失败")).toBeInTheDocument();
    expect(screen.getByText("令牌待刷新")).toBeInTheDocument();
    expect(screen.queryByText("登录已过期")).not.toBeInTheDocument();
    expect(screen.queryByText("raw backend message")).not.toBeInTheDocument();
  });

  it("still says the login expired when it really did", () => {
    failed("expired");
    expect(screen.getByText("登录已过期")).toBeInTheDocument();
  });

  it("names the CLI command to run for a CLI login", () => {
    renderQuota([], false, { success: false, credentialStatus: "expired" });
    expect(screen.getByText("请运行 claude 命令刷新登录")).toBeInTheDocument();
  });

  it("points accounts CC Switch manages to Accounts instead of a command", () => {
    render(
      <I18nextProvider i18n={i18n}>
        <SubscriptionQuotaView
          quota={{
            tool: "codex_oauth",
            credentialStatus: "expired",
            credentialMessage: null,
            success: false,
            tiers: [],
            extraUsage: null,
            error: null,
            queriedAt: now,
          }}
          loading={false}
          refetch={vi.fn()}
        />
      </I18nextProvider>,
    );
    expect(
      screen.getByText("请在授权中心重新登录这个账号"),
    ).toBeInTheDocument();
    expect(screen.queryByText(/codex_oauth/)).not.toBeInTheDocument();
  });

  const renderFollowCard = (
    appId: "codex" | "claude",
    credentialStatus: SubscriptionQuota["credentialStatus"],
  ) => {
    const client = createTestQueryClient();
    client.setQueryData<SubscriptionQuota>(subscriptionKeys.quota(appId), {
      tool: appId,
      credentialStatus,
      credentialMessage: null,
      success: false,
      tiers: [],
      extraUsage: null,
      error: null,
      queriedAt: now,
    });
    render(
      <I18nextProvider i18n={i18n}>
        <QueryClientProvider client={client}>
          <SubscriptionQuotaFooter appId={appId} inline isCurrent />
        </QueryClientProvider>
      </I18nextProvider>,
    );
  };

  it("says which login expired and how to renew it on a card following Codex's login", () => {
    renderFollowCard("codex", "expired");
    expect(screen.getByText("Codex 登录已过期")).toBeInTheDocument();
    expect(screen.queryByText("登录已过期")).not.toBeInTheDocument();
    expect(screen.getByRole("button").title).toContain(
      zh.quota.reason.codexLoginExpiredDetail,
    );
  });

  it("keeps the generic reason for other apps and other failures", () => {
    renderFollowCard("claude", "expired");
    expect(screen.getByText("登录已过期")).toBeInTheDocument();
    renderFollowCard("codex", "refresh_pending");
    expect(screen.getByText("令牌待刷新")).toBeInTheDocument();
    expect(screen.queryByText("Codex 登录已过期")).not.toBeInTheDocument();
  });
});

describe("ChatGPT saved limit resets", () => {
  const codex = (inline: boolean, refetch?: () => unknown) =>
    renderQuota(
      baseTiers,
      inline,
      {
        tool: "codex",
        resetCredits: {
          expiresAt: ["2026-09-20T00:00:00Z", null],
        },
      },
      refetch,
    );

  it("rides along with the weekly tier on the card", () => {
    codex(true);
    expect(screen.getByText(sentence("5 小时剩余 88%"))).toBeInTheDocument();
    expect(screen.getByText(sentence("重置 2 次"))).toBeInTheDocument();
    expect(
      screen
        .getByRole("button", { name: /点击重新查询/ })
        .getAttribute("title"),
    ).toContain("存下的限额重置剩余 2 次");
  });

  it("drops down the expiries from the resets, while the usage still refreshes", () => {
    const refetch = vi.fn();
    codex(true, refetch);

    // 点重置次数：开下拉，不重查
    fireEvent.click(
      screen.getByRole("button", { name: "查看 2 次重置各自的到期时间" }),
    );
    expect(refetch).not.toHaveBeenCalled();
    const dialog = screen.getByRole("dialog", { name: "存下的限额重置" });
    expect(within(dialog).getAllByRole("listitem")).toHaveLength(2);
    expect(within(dialog).getByText("不会过期")).toBeInTheDocument();

    // 第一行和同一行的「每周」照旧点了重查
    fireEvent.click(screen.getByRole("button", { name: /点击重新查询/ }));
    expect(refetch).toHaveBeenCalledTimes(1);
  });

  it("gets its own row in the expanded view, with the earliest expiry instead of a bar", () => {
    codex(false);
    expect(screen.getByText("重置")).toBeInTheDocument();
    expect(screen.getByText("剩余 2 次")).toBeInTheDocument();
    expect(screen.getByText(/到期$/)).toBeInTheDocument();
    // 只有两档画额度条
    expect(screen.getAllByRole("meter")).toHaveLength(2);
  });

  it("stays out of sight when nothing is saved", () => {
    renderQuota(baseTiers, true, {
      tool: "codex",
      resetCredits: { expiresAt: [] },
    });
    expect(screen.queryByText(/重置/)).not.toBeInTheDocument();
  });
});

describe("ChatGPT Credits balance", () => {
  const credits = {
    tool: "codex",
    creditsBalance: 62500,
    resetCredits: { expiresAt: ["2026-09-20T00:00:00Z", null] },
  };
  const usedUp: QuotaTier[] = [
    { name: "five_hour", utilization: 100, resetsAt: null },
    { name: "seven_day", utilization: 25, resetsAt: null },
  ];

  it("gets its own row in the expanded view: credits where the bar would be, dollars last", () => {
    renderQuota(baseTiers, false, credits);
    expect(screen.getByText("Credits")).toBeInTheDocument();
    expect(screen.getByText("62,500")).toBeInTheDocument();
    expect(screen.getByText("约 $2500")).toBeInTheDocument();
    // 只有两档画额度条
    expect(screen.getAllByRole("meter")).toHaveLength(2);
  });

  it("stays off the card while no tier is used up", () => {
    renderQuota(baseTiers, true, credits);
    expect(screen.queryByText(/\$2500/)).not.toBeInTheDocument();
    expect(screen.getByText(sentence("重置 2 次"))).toBeInTheDocument();
  });

  it("shows up on the card in dollars once a tier is used up, ahead of the resets", () => {
    renderQuota(usedUp, true, credits);
    expect(screen.getByText("$2500")).toBeInTheDocument();
    expect(screen.getByText(sentence("每周 75%"))).toBeInTheDocument();
    // 合并行不拆、连空着的徽标列一起占；多出来的宽度只加在 1fr 列，不把第一行撑开
    const rows = screen
      .getByRole("button", { name: /\$2500/ })
      .querySelectorAll("[data-quota-row]");
    expect(rows[1].children[0]).toHaveClass("col-span-4");
    expect(rows[0].parentElement?.className).toContain(
      "grid-cols-[minmax(0,max-content)_auto_auto_1fr_auto]",
    );
    // 合并行只放得下两段：余额排在重置次数前面
    expect(screen.queryByText(sentence("重置 2 次"))).not.toBeInTheDocument();
    // 没有下拉段时整列是一个按钮，悬停说明里写全余额
    expect(
      screen.getByRole("button", { name: /\$2500/ }).getAttribute("title"),
    ).toContain("Credits 余额 62,500");
  });

  it.each([
    ["en", "Wk 75% · $2500"],
    ["ja", "週 75% · $2500"],
  ])(
    "uses short tier names on the single-tier + credits merged row in %s",
    async (language, merged) => {
      await i18n.changeLanguage(language);
      renderQuota(usedUp, true, credits);
      const rows = screen
        .getByRole("button", { name: /\$2500/ })
        .querySelectorAll("[data-quota-row]");
      expect(rows[1]).toHaveTextContent(merged);
    },
  );

  it("keeps both the balance and the resets when the plan has a single tier", () => {
    renderQuota(
      [{ name: "seven_day", utilization: 100, resetsAt: null }],
      true,
      credits,
    );
    expect(screen.getByText("$2500")).toBeInTheDocument();
    expect(screen.getByText(sentence("重置 2 次"))).toBeInTheDocument();
  });

  it("is listed under the resets when they drop down on the card", () => {
    renderQuota(baseTiers, true, credits);
    fireEvent.click(
      screen.getByRole("button", { name: "查看 2 次重置各自的到期时间" }),
    );
    const dialog = screen.getByRole("dialog", { name: "存下的限额重置" });
    // 两次到期日 + 一条余额
    expect(within(dialog).getAllByRole("listitem")).toHaveLength(3);
    expect(within(dialog).getByText("Credits")).toBeInTheDocument();
    expect(within(dialog).getByText("62,500")).toBeInTheDocument();
    expect(within(dialog).getByText("约 $2500")).toBeInTheDocument();
  });

  it("lets a single saved reset drop down too, so the balance can be seen", () => {
    renderQuota(baseTiers, true, {
      ...credits,
      resetCredits: { expiresAt: ["2026-09-20T00:00:00Z"] },
    });
    fireEvent.click(
      screen.getByRole("button", { name: "查看 1 次重置各自的到期时间" }),
    );
    const dialog = screen.getByRole("dialog", { name: "存下的限额重置" });
    expect(within(dialog).getByText("约 $2500")).toBeInTheDocument();
  });

  it("does not repeat the balance inside the drop-down when expanded", () => {
    renderQuota(baseTiers, false, credits);
    fireEvent.click(
      screen.getByRole("button", { name: "查看 2 次重置各自的到期时间" }),
    );
    const dialog = screen.getByRole("dialog", { name: "存下的限额重置" });
    expect(within(dialog).getAllByRole("listitem")).toHaveLength(2);
  });

  it("stays out of sight without a balance", () => {
    renderQuota(usedUp, false, { tool: "codex" });
    expect(screen.queryByText("Credits")).not.toBeInTheDocument();
  });
});

describe("quota pace edge cases", () => {
  it("suppresses pace badges and markers for Grok inferred windows while keeping them for other tools", () => {
    const tiers: QuotaTier[] = [
      {
        name: "weekly_limit",
        utilization: 20,
        resetsAt: new Date(now + 5 * 24 * 3600_000).toISOString(),
      },
      {
        name: "monthly",
        utilization: 30,
        resetsAt: new Date(now + 15 * 24 * 3600_000).toISOString(),
      },
    ];

    for (const tool of ["grokbuild", "xai_oauth"]) {
      const inlineView = renderQuota(tiers, true, { tool });
      expect(
        inlineView.container.querySelector("[data-pace-badge]"),
      ).toBeNull();
      inlineView.unmount();

      const expandedView = renderQuota(tiers, false, { tool });
      expect(
        expandedView.container.querySelector("[data-pace-marker]"),
      ).toBeNull();
      expandedView.unmount();
    }

    const otherInline = renderQuota(tiers, true, { tool: "coding_plan" });
    expect(
      otherInline.container.querySelectorAll("[data-pace-badge]").length,
    ).toBeGreaterThan(0);
    otherInline.unmount();

    const otherExpanded = renderQuota(tiers, false, { tool: "coding_plan" });
    expect(
      otherExpanded.container.querySelectorAll("[data-pace-marker]"),
    ).toHaveLength(2);
    otherExpanded.unmount();
  });

  it("anchors stale snapshot pace to queriedAt instead of drifting with wall-clock time", () => {
    // 2 小时前（5 小时已过 20%）查到已用 35% → 超出进度；现在虽已过 60%，未刷新前仍保持 ahead
    const queriedAt = now - 2 * 3600_000;
    const resetsAt = new Date(queriedAt + 4 * 3600_000).toISOString();
    const { container } = renderQuota(
      [{ name: "five_hour", utilization: 35, resetsAt }],
      true,
      { tool: "claude", queriedAt },
      vi.fn(),
      "used",
    );
    expect(container.querySelector("[data-pace-badge]")).toHaveAttribute(
      "data-pace-badge",
      "ahead",
    );
  });

  it("hides pace badges and markers for exhausted tiers across card, bars, and breakdown", async () => {
    const resetsAt = new Date(now + 2.5 * 3600_000).toISOString();
    const tiers: QuotaTier[] = [
      { name: "agy_gemini_five_hour", utilization: 100, resetsAt },
      { name: "agy_gemini_weekly", utilization: 100, resetsAt },
      { name: "agy_third_party_five_hour", utilization: 100, resetsAt },
      { name: "agy_third_party_weekly", utilization: 100, resetsAt },
    ];

    const inlineView = renderQuota(tiers, true, { tool: "agy" });
    expect(inlineView.container.querySelector("[data-pace-badge]")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "查看各档额度" }));
    const dialog = await screen.findByRole("dialog", { name: "各档额度" });
    expect(dialog.querySelector("[data-pace-badge]")).toBeNull();
    inlineView.unmount();

    const expandedView = renderQuota(tiers, false, { tool: "agy" });
    expect(
      expandedView.container.querySelector("[data-pace-marker]"),
    ).toBeNull();
    expandedView.unmount();
  });

  it("falls back to the pace status label instead of showing ~0m when projected run-out is under one minute", async () => {
    // 5h 窗口已过 45m（15%）、已用 99%（剩余 1%）：平均耗尽剩余约 27s（< 60s）→ 应显示「极快」而非「约 0m 用完」
    // 5h 窗口已过 2.5h（50%）、已用 99%（剩余 1%）：平均耗尽剩余约 91s（>= 60s）→ 应显示「约 1m 用完」
    const subMinuteReset = new Date(now + (5 * 60 - 45) * 60_000).toISOString();
    const oneMinuteReset = new Date(now + 2.5 * 3600_000).toISOString();
    const tiers: QuotaTier[] = [
      {
        name: "agy_gemini_five_hour",
        utilization: 99,
        resetsAt: subMinuteReset,
      },
      { name: "agy_gemini_weekly", utilization: 20, resetsAt: null },
      {
        name: "agy_third_party_five_hour",
        utilization: 99,
        resetsAt: oneMinuteReset,
      },
      { name: "agy_third_party_weekly", utilization: 20, resetsAt: null },
    ];

    renderQuota(tiers, true, { tool: "agy" });
    fireEvent.click(screen.getByRole("button", { name: "查看各档额度" }));
    const dialog = await screen.findByRole("dialog", { name: "各档额度" });
    const badges = dialog.querySelectorAll<HTMLElement>("[data-pace-badge]");
    expect([...badges].map((badge) => badge.textContent)).toEqual([
      "极快",
      "约 1m 用完",
    ]);
    expect(dialog.textContent).not.toContain("约 0m");
  });

  it("uses English status label instead of Out in ~0m for sub-minute run-out", async () => {
    await i18n.changeLanguage("en");
    const subMinuteReset = new Date(now + (5 * 60 - 45) * 60_000).toISOString();
    const oneMinuteReset = new Date(now + 2.5 * 3600_000).toISOString();
    const tiers: QuotaTier[] = [
      {
        name: "agy_gemini_five_hour",
        utilization: 99,
        resetsAt: subMinuteReset,
      },
      { name: "agy_gemini_weekly", utilization: 20, resetsAt: null },
      {
        name: "agy_third_party_five_hour",
        utilization: 99,
        resetsAt: oneMinuteReset,
      },
      { name: "agy_third_party_weekly", utilization: 20, resetsAt: null },
    ];

    renderQuota(tiers, true, { tool: "agy" });
    fireEvent.click(screen.getByRole("button", { name: "Show all limits" }));
    const dialog = await screen.findByRole("dialog", { name: "All limits" });
    const badges = dialog.querySelectorAll<HTMLElement>("[data-pace-badge]");
    expect([...badges].map((badge) => badge.textContent)).toEqual([
      "Rapid",
      "Out in ~1m",
    ]);
    expect(dialog.textContent).not.toContain("~0m");
  });
});

describe("Gemini CLI shutdown for personal accounts", () => {
  const failed = (patch: Partial<SubscriptionQuota>): SubscriptionQuota => ({
    tool: "gemini",
    credentialStatus: "valid",
    credentialMessage: null,
    success: false,
    tiers: [],
    extraUsage: null,
    error: "raw backend error",
    queriedAt: now,
    ...patch,
  });

  it("explains the shutdown instead of the raw error or a sign-in hint", () => {
    const t = i18n.getFixedT("zh");
    expect(
      quotaFailureReason(
        t,
        failed({ credentialMessage: GEMINI_CLI_DISCONTINUED }),
      ),
    ).toBe(zh.quota.reason.geminiCliDiscontinued);
    expect(quotaFailureReason(t, failed({}))).toBe("raw backend error");
  });
});
