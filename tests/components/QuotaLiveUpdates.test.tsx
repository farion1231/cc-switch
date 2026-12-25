import React from "react";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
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
import zh from "@/i18n/locales/zh.json";
import en from "@/i18n/locales/en.json";
import type { QuotaTier, SubscriptionQuota } from "@/types/subscription";
import { SubscriptionQuotaView } from "@/components/SubscriptionQuotaFooter";
import UsageFooter from "@/components/UsageFooter";
import {
  MIN_REFRESH_SPIN_MS,
  QuotaLines,
  REFRESH_RESULT_MS,
} from "@/components/quota/QuotaLines";
import { QuotaBreakdownRow } from "@/components/quota/QuotaBreakdown";
import { resetCreditsLine, tierLine } from "@/components/quota/quotaRules";
import CodexOauthAccountQuota from "@/components/CodexOauthAccountQuota";
import {
  AccountQuotaColumn,
  subscriptionQuotaState,
} from "@/components/settings/auth/AccountQuota";
import { QueryClientProvider } from "@tanstack/react-query";
import { usageApi } from "@/lib/api/usage";
import { usageKeys } from "@/lib/query/usage";
import { createTestQueryClient } from "../utils/testQueryClient";

const START_MS = Date.parse("2026-09-09T12:00:00Z");
const MINUTE_MS = 60_000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;
const iso = (ms: number) => new Date(ms).toISOString();

const testI18n = createInstance();

beforeAll(async () => {
  await testI18n.use(initReactI18next).init({
    lng: "zh",
    fallbackLng: "zh",
    resources: {
      zh: { translation: zh },
      en: { translation: en },
    },
    interpolation: { escapeValue: false },
  });
});

function renderWithI18n(ui: React.ReactElement) {
  return render(<I18nextProvider i18n={testI18n}>{ui}</I18nextProvider>);
}

const baseTiers: QuotaTier[] = [
  { name: "five_hour", utilization: 12, resetsAt: null },
  { name: "seven_day", utilization: 25, resetsAt: null },
];

function makeQuota(
  tiers: QuotaTier[],
  overrides: Partial<SubscriptionQuota> = {},
): SubscriptionQuota {
  return {
    tool: "codex",
    credentialStatus: "valid",
    credentialMessage: null,
    success: true,
    tiers,
    extraUsage: null,
    error: null,
    queriedAt: null,
    ...overrides,
  };
}

describe("Live resetCreditsLine and tierBreakdown updates", () => {
  beforeEach(async () => {
    vi.useFakeTimers();
    vi.setSystemTime(START_MS);
    await testI18n.changeLanguage("zh");
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  it("updates resetCreditsLine live on the card, collapses breakdown, expands merged tier, and stops timers", () => {
    const quota = makeQuota(baseTiers, {
      resetCredits: {
        expiresAt: [iso(START_MS + HOUR_MS), iso(START_MS + 10 * DAY_MS)],
      },
    });

    renderWithI18n(
      <SubscriptionQuotaView
        quota={quota}
        loading={false}
        refetch={vi.fn()}
        inline
      />,
    );

    const openBtn = screen.getByRole("button", {
      name: "查看 2 次重置各自的到期时间",
    });
    expect(openBtn).toHaveTextContent("重置 2 次");
    expect(screen.getByText("2")).toHaveClass("text-orange-500");

    fireEvent.click(openBtn);
    const dialog = screen.getByRole("dialog", { name: "存下的限额重置" });
    expect(within(dialog).getByText("1h00m后")).toBeInTheDocument();

    // Countdown inside the open popover ticks live.
    act(() => {
      vi.advanceTimersByTime(2 * MINUTE_MS);
    });
    expect(within(dialog).getByText("58m后")).toBeInTheDocument();

    // First reset expires: popover closes, count drops to 1, tone returns to green.
    act(() => {
      vi.advanceTimersByTime(58 * MINUTE_MS);
    });
    expect(
      screen.queryByRole("dialog", { name: "存下的限额重置" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /查看 .* 次重置各自的到期时间/ }),
    ).not.toBeInTheDocument();
    expect(screen.getByText("1")).toHaveClass("text-green-600");
    expect(screen.getByRole("button")).toHaveTextContent(
      "每周 75% · 重置 1 次",
    );

    // Second reset expires: resetCredits disappears, weekly tier expands back to full wording, timer stops.
    act(() => {
      vi.advanceTimersByTime(10 * DAY_MS);
    });
    expect(screen.queryByText(/重置/)).not.toBeInTheDocument();
    expect(screen.getByRole("button")).toHaveTextContent("每周剩余 75%");
    expect(vi.getTimerCount()).toBe(0);
  });

  it("turns resetCreditsLine orange on the card when crossing the 3-day warning threshold", () => {
    const quota = makeQuota(baseTiers, {
      resetCredits: {
        expiresAt: [iso(START_MS + 3 * DAY_MS + 45_000)],
      },
    });

    renderWithI18n(
      <SubscriptionQuotaView
        quota={quota}
        loading={false}
        refetch={vi.fn()}
        inline
      />,
    );

    expect(screen.getByText("1")).toHaveClass("text-green-600");

    act(() => {
      vi.advanceTimersByTime(60_000);
    });
    expect(screen.getByText("1")).toHaveClass("text-orange-500");
  });

  it("keeps the card reset breakdown openable for Credits balance when count drops from 2 to 1, then removes it at 0", () => {
    const quota = makeQuota(baseTiers, {
      creditsBalance: 62500,
      resetCredits: {
        expiresAt: [iso(START_MS + 45_000), iso(START_MS + 10 * DAY_MS)],
      },
    });

    renderWithI18n(
      <SubscriptionQuotaView
        quota={quota}
        loading={false}
        refetch={vi.fn()}
        inline
      />,
    );

    fireEvent.click(
      screen.getByRole("button", { name: "查看 2 次重置各自的到期时间" }),
    );
    const dialog = screen.getByRole("dialog", { name: "存下的限额重置" });
    expect(within(dialog).getAllByRole("listitem")).toHaveLength(3);

    act(() => {
      vi.advanceTimersByTime(60_000);
    });
    expect(
      screen.getByRole("button", { name: "查看 1 次重置各自的到期时间" }),
    ).toBeInTheDocument();
    expect(within(dialog).getAllByRole("listitem")).toHaveLength(2);
    expect(within(dialog).getByText("约 $2500")).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(10 * DAY_MS);
    });
    expect(
      screen.queryByRole("dialog", { name: "存下的限额重置" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByText(/重置/)).not.toBeInTheDocument();
    // Flush any zero-delay unmount cleanup timers from Radix Popover, then verify no interval remains.
    act(() => {
      vi.advanceTimersByTime(1000);
    });
    expect(vi.getTimerCount()).toBe(0);
  });

  it("stops the timer once timed resets expire and only a non-expiring reset remains", () => {
    const quota = makeQuota(baseTiers, {
      resetCredits: {
        expiresAt: [iso(START_MS + 45_000), null],
      },
    });

    renderWithI18n(
      <SubscriptionQuotaView
        quota={quota}
        loading={false}
        refetch={vi.fn()}
        inline
      />,
    );

    expect(screen.getByText("2")).toHaveClass("text-orange-500");
    expect(vi.getTimerCount()).toBe(1);

    act(() => {
      vi.advanceTimersByTime(60_000);
    });
    expect(screen.getByText("1")).toHaveClass("text-green-600");
    expect(screen.getByRole("button").getAttribute("title")).toContain(
      "不会过期",
    );
    expect(vi.getTimerCount()).toBe(0);
  });

  it("updates resetCreditsLine live inside expanded QuotaBars and removes the row once expired", () => {
    const quota = makeQuota(baseTiers, {
      resetCredits: {
        expiresAt: [iso(START_MS + HOUR_MS), iso(START_MS + 10 * DAY_MS)],
      },
    });

    renderWithI18n(
      <SubscriptionQuotaView
        quota={quota}
        loading={false}
        refetch={vi.fn()}
        inline={false}
      />,
    );

    expect(screen.getByText("重置")).toBeInTheDocument();
    expect(screen.getByText("2")).toHaveClass("text-orange-500");

    fireEvent.click(
      screen.getByRole("button", { name: "查看 2 次重置各自的到期时间" }),
    );
    const dialog = screen.getByRole("dialog", { name: "存下的限额重置" });
    expect(within(dialog).getByText("1h00m后")).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(2 * MINUTE_MS);
    });
    expect(within(dialog).getByText("58m后")).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(58 * MINUTE_MS);
    });
    expect(
      screen.queryByRole("dialog", { name: "存下的限额重置" }),
    ).not.toBeInTheDocument();
    expect(screen.getByText("剩余 1 次")).toBeInTheDocument();
    expect(screen.queryByText("1")).not.toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(10 * DAY_MS);
    });
    expect(screen.queryByText("重置")).not.toBeInTheDocument();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("updates resetCreditsLine live inside AccountQuotaColumn without parent re-renders", () => {
    const state = subscriptionQuotaState(
      testI18n.t,
      makeQuota(baseTiers, {
        resetCredits: {
          expiresAt: [iso(START_MS + HOUR_MS), iso(START_MS + 10 * DAY_MS)],
        },
      }),
      false,
      "zh",
    );

    renderWithI18n(
      <AccountQuotaColumn
        login="codex@example.com"
        state={state}
        queriedAt={null}
        loading={false}
        onRefresh={vi.fn()}
      />,
    );

    expect(screen.getByText("重置")).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "查看 2 次重置各自的到期时间" }),
    );
    const dialog = screen.getByRole("dialog", { name: "存下的限额重置" });
    expect(within(dialog).getByText("1h00m后")).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(2 * MINUTE_MS);
    });
    expect(within(dialog).getByText("58m后")).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(58 * MINUTE_MS);
    });
    expect(
      screen.queryByRole("dialog", { name: "存下的限额重置" }),
    ).not.toBeInTheDocument();
    expect(screen.getByText("剩余 1 次")).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(10 * DAY_MS);
    });
    expect(screen.queryByText("重置")).not.toBeInTheDocument();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("ticks tierBreakdown reset hints live while open, anchors pace to queriedAt, and clears past resets", () => {
    const agyTiers: QuotaTier[] = [
      { name: "agy_gemini_five_hour", utilization: 10, resetsAt: null },
      {
        name: "agy_gemini_weekly",
        utilization: 40,
        resetsAt: iso(START_MS + HOUR_MS),
      },
      { name: "agy_third_party_five_hour", utilization: 95, resetsAt: null },
      { name: "agy_third_party_weekly", utilization: 20, resetsAt: null },
    ];

    renderWithI18n(
      <SubscriptionQuotaView
        quota={makeQuota(agyTiers, { tool: "agy", queriedAt: START_MS })}
        loading={false}
        refetch={vi.fn()}
        inline
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "查看各档额度" }));
    const dialog = screen.getByRole("dialog", { name: "各档额度" });
    expect(within(dialog).getByText("1h00m后重置")).toBeInTheDocument();
    const initialBadgeText =
      within(dialog).getByText(/宽裕|正常|偏快|极快/).textContent;

    act(() => {
      vi.advanceTimersByTime(2 * MINUTE_MS);
    });
    expect(within(dialog).getByText("58m后重置")).toBeInTheDocument();
    // Pace stays anchored to queriedAt rather than drifting with now.
    expect(within(dialog).getByText(/宽裕|正常|偏快|极快/).textContent).toBe(
      initialBadgeText,
    );

    // Passing resetsAt hides both the reset countdown and the stale pace badge.
    act(() => {
      vi.advanceTimersByTime(58 * MINUTE_MS);
    });
    expect(within(dialog).queryByText(/后重置/)).not.toBeInTheDocument();
    expect(dialog.querySelector("[data-pace-badge]")).toBeNull();
  });

  it("computes fresh tierBreakdown countdowns when opened after an idle delay and stops timers when closed or expired", () => {
    const agyTiers: QuotaTier[] = [
      { name: "agy_gemini_five_hour", utilization: 10, resetsAt: null },
      {
        name: "agy_gemini_weekly",
        utilization: 40,
        resetsAt: iso(START_MS + HOUR_MS),
      },
      { name: "agy_third_party_five_hour", utilization: 95, resetsAt: null },
      { name: "agy_third_party_weekly", utilization: 20, resetsAt: null },
    ];

    renderWithI18n(
      <SubscriptionQuotaView
        quota={makeQuota(agyTiers, { tool: "agy", queriedAt: null })}
        loading={false}
        refetch={vi.fn()}
        inline
      />,
    );

    // Closed dropdown with no card-level timers schedules zero intervals.
    expect(vi.getTimerCount()).toBe(0);

    // 15 minutes pass while dropdown stays closed (no parent re-render).
    act(() => {
      vi.advanceTimersByTime(15 * MINUTE_MS);
    });

    const setIntervalSpy = vi.spyOn(globalThis, "setInterval");
    const clearIntervalSpy = vi.spyOn(globalThis, "clearInterval");

    const trigger = screen.getByRole("button", { name: "查看各档额度" });
    fireEvent.click(trigger);
    const dialog = screen.getByRole("dialog", { name: "各档额度" });
    expect(within(dialog).getByText("45m后重置")).toBeInTheDocument();
    expect(setIntervalSpy).toHaveBeenCalledTimes(1);

    // Closing the popover cleans up the interval.
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(
      screen.queryByRole("dialog", { name: "各档额度" }),
    ).not.toBeInTheDocument();
    expect(clearIntervalSpy).toHaveBeenCalledTimes(1);
    act(() => {
      vi.advanceTimersByTime(1000);
    });
    expect(vi.getTimerCount()).toBe(0);

    // Opening again after the reset has already passed shows no hint, no pace, and starts no interval.
    act(() => {
      vi.advanceTimersByTime(45 * MINUTE_MS);
    });
    fireEvent.click(trigger);
    const reopened = screen.getByRole("dialog", { name: "各档额度" });
    expect(within(reopened).queryByText(/后重置/)).not.toBeInTheDocument();
    expect(reopened.querySelector("[data-pace-badge]")).toBeNull();
    expect(setIntervalSpy).toHaveBeenCalledTimes(1);
    act(() => {
      vi.advanceTimersByTime(1000);
    });
    expect(vi.getTimerCount()).toBe(0);
  });

  it("does not resurrect already-expired entries when a parent refetches between 30s useNow ticks", () => {
    const initial = resetCreditsLine(
      testI18n.t,
      { expiresAt: [iso(START_MS + 5 * HOUR_MS)] },
      { now: START_MS, locale: "zh" },
    )!;

    const { rerender } = renderWithI18n(
      <QuotaLines lines={[initial]} queriedAt={START_MS} />,
    );
    expect(screen.getByText("1")).toBeInTheDocument();

    // Advance 20s (before the first 30s tick fires): QuotaLines' tick.now is still START_MS.
    act(() => {
      vi.advanceTimersByTime(20_000);
    });

    // Fresh line built at START_MS + 20s drops the +19s entry and keeps only +60s.
    const refetched = resetCreditsLine(
      testI18n.t,
      {
        expiresAt: [iso(START_MS + 19_000), iso(START_MS + 60_000)],
      },
      { now: START_MS + 20_000, locale: "zh" },
    )!;
    rerender(
      <I18nextProvider i18n={testI18n}>
        <QuotaLines lines={[refetched]} queriedAt={START_MS + 20_000} />
      </I18nextProvider>,
    );

    expect(screen.getByText("1")).toBeInTheDocument();
    expect(screen.queryByText("2")).not.toBeInTheDocument();

    // Advancing past +60s removes the remaining reset cleanly.
    act(() => {
      vi.advanceTimersByTime(40_000);
    });
    expect(screen.queryByText(/重置/)).not.toBeInTheDocument();
  });

  it("updates UsageFooter Token Plan tierBreakdown countdowns live and clears past resets without queriedAt", () => {
    const providerId = "kimi-live-dropdown";
    const queryClient = createTestQueryClient();
    queryClient.setQueryData(usageKeys.script(providerId, "claude"), {
      success: true,
      data: [
        { planName: "five_hour", used: 20, unit: "%" },
        {
          planName: "kimi_monthly_total",
          used: 40,
          unit: "%",
          extra: iso(START_MS + HOUR_MS),
        },
        { planName: "kimi_monthly_code", used: 35, unit: "%" },
      ],
    });

    renderWithI18n(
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
      </QueryClientProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "查看各档额度" }));
    const dialog = screen.getByRole("dialog", { name: "各档额度" });
    expect(within(dialog).getByText("1h00m后重置")).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(2 * MINUTE_MS);
    });
    expect(within(dialog).getByText("58m后重置")).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(58 * MINUTE_MS);
    });
    expect(within(dialog).queryByText(/后重置/)).not.toBeInTheDocument();
    expect(dialog.querySelector("[data-pace-badge]")).toBeNull();
  });

  it("stops the QuotaLines timer once a resetsAt tier has passed when queriedAt is absent", () => {
    const line = tierLine(
      testI18n.t,
      {
        name: "five_hour",
        utilization: 20,
        resetsAt: iso(START_MS + 45_000),
      },
      "5 小时",
    );

    renderWithI18n(<QuotaLines lines={[line]} queriedAt={null} />);
    expect(screen.getByText("0m")).toBeInTheDocument();
    expect(vi.getTimerCount()).toBe(1);

    act(() => {
      vi.advanceTimersByTime(60_000);
    });
    expect(screen.queryByText("0m")).not.toBeInTheDocument();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("reuses the parent QuotaLines timer for open tierBreakdown popovers without drift while opening fresh mid-interval", () => {
    const agyTiers: QuotaTier[] = [
      {
        name: "agy_gemini_five_hour",
        utilization: 10,
        resetsAt: iso(START_MS + HOUR_MS + 30_000),
      },
      {
        name: "agy_gemini_weekly",
        utilization: 40,
        // Expires 10s after mount (mid-interval before first 30s tick).
        resetsAt: iso(START_MS + 10_000),
      },
      { name: "agy_third_party_five_hour", utilization: 95, resetsAt: null },
      { name: "agy_third_party_weekly", utilization: 20, resetsAt: null },
    ];

    const setIntervalSpy = vi.spyOn(globalThis, "setInterval");
    renderWithI18n(
      <SubscriptionQuotaView
        quota={makeQuota(agyTiers, { tool: "agy", queriedAt: START_MS })}
        loading={false}
        refetch={vi.fn()}
        inline
      />,
    );

    expect(setIntervalSpy).toHaveBeenCalledTimes(1);

    // Advance 15s (mid-interval): QuotaLines' tick.now is still START_MS,
    // while agy_gemini_weekly already expired at +10s.
    act(() => {
      vi.advanceTimersByTime(15_000);
    });

    fireEvent.click(screen.getByRole("button", { name: "查看各档额度" }));
    const dialog = screen.getByRole("dialog", { name: "各档额度" });
    // Still only 1 setInterval call (BreakdownItems reuses QuotaLines' liveNow instead of starting a second timer).
    expect(setIntervalSpy).toHaveBeenCalledTimes(1);
    // Already-expired weekly tier does not flash a stale countdown on open.
    expect(within(dialog).getAllByText(/后重置/)).toHaveLength(1);
    expect(within(dialog).getByText("1h00m后重置")).toBeInTheDocument();

    // At +30s (15s later), the single parent timer ticks both card and popover together.
    act(() => {
      vi.advanceTimersByTime(15_000);
    });
    expect(screen.getByText("1h00m")).toBeInTheDocument();
    expect(within(dialog).getByText("1h00m后重置")).toBeInTheDocument();

    // At +60s, both card and popover tick down to 59m together.
    act(() => {
      vi.advanceTimersByTime(30_000);
    });
    expect(screen.getByText("59m")).toBeInTheDocument();
    expect(within(dialog).getByText("59m后重置")).toBeInTheDocument();
    expect(setIntervalSpy).toHaveBeenCalledTimes(1);
  });

  it("hands off ticking from QuotaLines to BreakdownItems when card resets expire while a hidden breakdown tier is still pending", () => {
    const agyTiers: QuotaTier[] = [
      {
        name: "agy_gemini_five_hour",
        utilization: 10,
        resetsAt: iso(START_MS + 45_000),
      },
      {
        name: "agy_gemini_weekly",
        utilization: 40,
        resetsAt: iso(START_MS + HOUR_MS),
      },
      { name: "agy_third_party_five_hour", utilization: 95, resetsAt: null },
      { name: "agy_third_party_weekly", utilization: 20, resetsAt: null },
    ];

    const setIntervalSpy = vi.spyOn(globalThis, "setInterval");
    const clearIntervalSpy = vi.spyOn(globalThis, "clearInterval");

    renderWithI18n(
      <SubscriptionQuotaView
        quota={makeQuota(agyTiers, { tool: "agy", queriedAt: null })}
        loading={false}
        refetch={vi.fn()}
        inline
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "查看各档额度" }));
    const dialog = screen.getByRole("dialog", { name: "各档额度" });
    expect(setIntervalSpy).toHaveBeenCalledTimes(1);
    expect(clearIntervalSpy).toHaveBeenCalledTimes(0);
    expect(within(dialog).getByText("1h00m后重置")).toBeInTheDocument();

    // After 60s the card's 5h tier expires and QuotaLines stops its timer;
    // BreakdownItems seamlessly starts its own timer for the remaining weekly tier.
    act(() => {
      vi.advanceTimersByTime(60_000);
    });
    expect(within(dialog).getByText("59m后重置")).toBeInTheDocument();
    expect(setIntervalSpy).toHaveBeenCalledTimes(2);
    expect(clearIntervalSpy).toHaveBeenCalledTimes(1);

    act(() => {
      vi.advanceTimersByTime(2 * MINUTE_MS);
    });
    expect(within(dialog).getByText("57m后重置")).toBeInTheDocument();

    // Once the weekly tier also expires, BreakdownItems stops its timer cleanly too.
    act(() => {
      vi.advanceTimersByTime(57 * MINUTE_MS);
    });
    expect(within(dialog).queryByText(/后重置/)).not.toBeInTheDocument();
    expect(clearIntervalSpy).toHaveBeenCalledTimes(2);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("handles blank or invalid resetsAt with paceLine and static hint fallback in QuotaBreakdownRow", () => {
    const futureReset = iso(START_MS + HOUR_MS);
    const setIntervalSpy = vi.spyOn(globalThis, "setInterval");
    const clearIntervalSpy = vi.spyOn(globalThis, "clearInterval");

    renderWithI18n(
      <QuotaBreakdownRow
        breakdown={{
          title: "Details",
          openLabel: "Open details",
          queriedAt: START_MS,
          items: [
            {
              key: "blank-reset",
              label: "Tier A",
              value: "60%",
              tone: "normal",
              resetsAt: "   ",
              paceLine: {
                key: "five_hour",
                left: 60,
                resetsAt: futureReset,
              },
            },
            {
              key: "invalid-reset",
              label: "Tier B",
              value: "80%",
              tone: "normal",
              hint: "Static hint",
              resetsAt: "not-a-date",
            },
          ],
        }}
      >
        <span>Trigger</span>
      </QuotaBreakdownRow>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Open details" }));
    const dialog = screen.getByRole("dialog", { name: "Details" });
    expect(within(dialog).getByText("1h00m后重置")).toBeInTheDocument();
    expect(within(dialog).getByText("Static hint")).toBeInTheDocument();
    expect(dialog.querySelector("[data-pace-badge]")).not.toBeNull();
    expect(setIntervalSpy).toHaveBeenCalledTimes(1);

    act(() => {
      vi.advanceTimersByTime(HOUR_MS);
    });
    expect(within(dialog).queryByText(/后重置/)).not.toBeInTheDocument();
    expect(within(dialog).getByText("Static hint")).toBeInTheDocument();
    expect(dialog.querySelector("[data-pace-badge]")).toBeNull();
    expect(clearIntervalSpy).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("updates prebuilt AccountQuotaColumn expiry lines immediately on locale change without parent rebuild", async () => {
    const state = subscriptionQuotaState(
      testI18n.t,
      makeQuota(baseTiers, {
        resetCredits: {
          expiresAt: [iso(START_MS + HOUR_MS), iso(START_MS + 10 * DAY_MS)],
        },
      }),
      false,
      "zh",
    );

    renderWithI18n(
      <AccountQuotaColumn
        login="codex@example.com"
        state={state}
        queriedAt={null}
        loading={false}
        onRefresh={vi.fn()}
      />,
    );

    expect(
      screen.getByRole("button", { name: "查看 2 次重置各自的到期时间" }),
    ).toBeInTheDocument();

    await act(async () => {
      await testI18n.changeLanguage("en");
    });

    const englishBtn = screen.getByRole("button", {
      name: "Show when each of the 2 resets expires",
    });
    expect(englishBtn).toBeInTheDocument();
    expect(englishBtn).toHaveTextContent("Expires Sep 9");
    expect(englishBtn).toHaveTextContent("2 left");
  });

  it("resets hover and quiet refresh state when live expiry collapses SplitQuotaColumn into a single button", () => {
    const onRefresh = vi.fn();
    const twoResets = makeQuota(baseTiers, {
      resetCredits: {
        expiresAt: [iso(START_MS + 45_000), iso(START_MS + 10 * DAY_MS)],
      },
    });

    const { rerender } = renderWithI18n(
      <SubscriptionQuotaView
        quota={twoResets}
        loading={false}
        refetch={onRefresh}
        inline
      />,
    );

    // Hover on the weekly segment in SplitQuotaColumn -> refresh icon becomes visible.
    const weekly = screen.getByText("75%").closest("[title]")!;
    fireEvent.mouseEnter(weekly);
    expect(screen.getByTestId("quota-refresh-icon")).toHaveClass("block");

    // Click refresh right before live expiry collapses SplitQuotaColumn -> quiet is set.
    fireEvent.click(weekly);
    expect(onRefresh).toHaveBeenCalledTimes(1);

    // First reset expires: SplitQuotaColumn unmounts and single button mounts.
    act(() => {
      vi.advanceTimersByTime(60_000);
    });
    // Finish any pending refresh spin + checkmark.
    act(() => {
      vi.advanceTimersByTime(MIN_REFRESH_SPIN_MS + REFRESH_RESULT_MS);
    });
    // Single button should NOT be stuck quiet; hover class must be restored.
    expect(screen.getByTestId("quota-refresh-icon")).toHaveClass(
      "group-hover:block",
    );

    // Restoring two resets (back to SplitQuotaColumn) should NOT be stuck hovered.
    const restored = makeQuota(baseTiers, {
      resetCredits: {
        expiresAt: [iso(START_MS + 2 * HOUR_MS), iso(START_MS + 10 * DAY_MS)],
      },
    });
    rerender(
      <I18nextProvider i18n={testI18n}>
        <SubscriptionQuotaView
          quota={restored}
          loading={false}
          refetch={onRefresh}
          inline
        />
      </I18nextProvider>,
    );
    expect(screen.getByTestId("quota-refresh-icon")).toHaveClass("hidden");
  });

  it("updates CodexOauthAccountQuota resetCreditsLine live in Auth Center", () => {
    const queryClient = createTestQueryClient();
    queryClient.setQueryData(
      ["codex_oauth", "quota", "acct-1"],
      makeQuota(baseTiers, {
        tool: "codex_oauth",
        resetCredits: {
          expiresAt: [iso(START_MS + 45_000)],
        },
      }),
    );

    const setIntervalSpy = vi.spyOn(globalThis, "setInterval");
    const clearIntervalSpy = vi.spyOn(globalThis, "clearInterval");

    renderWithI18n(
      <QueryClientProvider client={queryClient}>
        <CodexOauthAccountQuota accountId="acct-1" login="codex@example.com" />
      </QueryClientProvider>,
    );

    expect(screen.getByText("重置")).toBeInTheDocument();
    expect(screen.getByText("1")).toHaveClass("text-orange-500");
    expect(setIntervalSpy).toHaveBeenCalledTimes(1);

    act(() => {
      vi.advanceTimersByTime(60_000);
    });

    expect(screen.queryByText("重置")).not.toBeInTheDocument();
    expect(clearIntervalSpy).toHaveBeenCalledTimes(1);
  });

  it("loads a bound account on demand and keeps all local Codex traffic separate", async () => {
    const client = createTestQueryClient();
    const quotaKey = ["codex_oauth", "quota", "acct-1"];
    const reset = START_MS + HOUR_MS + 17_000;
    client.setQueryData(
      quotaKey,
      makeQuota([
        {
          name: "five_hour",
          utilization: 100,
          resetsAt: iso(reset),
          paceWindow: { seconds: 18_001 },
        },
      ]),
    );
    const totals = {
      totalRequests: 3,
      totalCost: "1.5",
      totalInputTokens: 50,
      totalOutputTokens: 13,
      totalCacheReadTokens: 60,
      totalCacheCreationTokens: 0,
      realTotalTokens: 123,
      cacheHitRate: 60 / 110,
      successRate: 100,
    };
    const account = vi
      .spyOn(usageApi, "getCodexAccountUsage")
      .mockResolvedValue(totals);
    const app = vi
      .spyOn(usageApi, "getUsageSummary")
      .mockResolvedValue({ ...totals, realTotalTokens: 987 });
    renderWithI18n(
      <QueryClientProvider client={client}>
        <CodexOauthAccountQuota accountId="acct-1" login="alice" />
      </QueryClientProvider>,
    );
    expect(account).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: /alice.*5 小时/ }));
    const dialog = within(screen.getByRole("dialog"));
    await act(() => vi.advanceTimersByTimeAsync(10));
    expect(account).toHaveBeenCalledWith(
      "acct-1",
      reset / 1000 - 18_001,
      START_MS / 1000,
    );
    expect(dialog.getByText("123")).toBeInTheDocument();
    expect(dialog.getByText("60")).toBeInTheDocument();
    expect(app).not.toHaveBeenCalled();

    fireEvent.click(dialog.getByRole("button", { name: "本机 Codex" }));
    expect(dialog.queryByText("123")).not.toBeInTheDocument();
    await act(() => vi.advanceTimersByTimeAsync(10));
    expect(app).toHaveBeenCalledWith(
      reset / 1000 - 18_001,
      START_MS / 1000,
      "codex",
    );
    expect(dialog.getByText("987")).toBeInTheDocument();

    fireEvent.click(dialog.getByRole("button", { name: "该账号 · 路由" }));
    const nextReset = START_MS + 4 * HOUR_MS;
    client.setQueryData(
      quotaKey,
      makeQuota([
        { name: "five_hour", utilization: 1, resetsAt: iso(nextReset) },
      ]),
    );
    await act(() => vi.advanceTimersByTimeAsync(20));
    expect(account).toHaveBeenLastCalledWith(
      "acct-1",
      nextReset / 1000 - 18_000,
      START_MS / 1000,
    );
    expect(dialog.queryByText("987")).not.toBeInTheDocument();
  });

  it("stops at the weekly reset and respects manual-only quota refresh", async () => {
    const client = createTestQueryClient();
    client.setQueryDefaults(["settings"], { staleTime: Infinity });
    client.setQueryData(["settings"], { officialQuotaManualOnly: true });
    const account = vi
      .spyOn(usageApi, "getCodexAccountUsage")
      .mockRejectedValue(new Error("db"));
    const onRefresh = vi.fn();
    const line = tierLine(
      testI18n.t,
      { name: "seven_day", utilization: 75, resetsAt: iso(START_MS + 20_000) },
      "每周",
    );
    renderWithI18n(
      <QueryClientProvider client={client}>
        <AccountQuotaColumn
          login="bob"
          codexAccountId="acct-b"
          state={{ kind: "rows", rows: [{ label: "每周", line }] }}
          onRefresh={onRefresh}
          loading={false}
        />
      </QueryClientProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: /bob.*每周/ }));
    await act(() => vi.advanceTimersByTimeAsync(10));
    expect(account).toHaveBeenCalledWith(
      "acct-b",
      START_MS / 1000 + 20 - 7 * 86400,
      START_MS / 1000,
    );
    expect(screen.getByRole("alert")).toHaveTextContent("查询失败");
    await act(() => vi.advanceTimersByTimeAsync(30_000));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(onRefresh).not.toHaveBeenCalled();
    fireEvent.click(
      within(screen.getByRole("dialog")).getByRole("button", { name: "刷新" }),
    );
    expect(onRefresh).toHaveBeenCalledTimes(1);
  });

  it.each([
    { resetsAt: null },
    { resetsAt: "invalid" },
    { resetsAt: iso(START_MS - 1) },
    { resetsAt: iso(START_MS + 6 * HOUR_MS) },
    { resetsAt: iso(START_MS + HOUR_MS), paceWindow: "unknown" as const },
  ])("does not invent a cycle for %j", async (tier) => {
    const client = createTestQueryClient();
    const account = vi.spyOn(usageApi, "getCodexAccountUsage");
    const onRefresh = vi.fn();
    const line = tierLine(
      testI18n.t,
      { name: "five_hour", utilization: 10, ...tier },
      "5 小时",
    );
    renderWithI18n(
      <QueryClientProvider client={client}>
        <AccountQuotaColumn
          login="bob"
          codexAccountId="acct-b"
          state={{ kind: "rows", rows: [{ label: "5 小时", line }] }}
          onRefresh={onRefresh}
          loading={false}
        />
      </QueryClientProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: /bob.*5 小时/ }));
    await act(() => vi.advanceTimersByTimeAsync(60_000));
    expect(
      screen.getByText(zh.usage.codexCycle.unavailable),
    ).toBeInTheDocument();
    expect(account).not.toHaveBeenCalled();
    expect(onRefresh).toHaveBeenCalledTimes(
      tier.resetsAt === iso(START_MS - 1) ? 1 : 0,
    );
  });
});
