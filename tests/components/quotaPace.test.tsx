import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { TFunction } from "i18next";
import { QuotaBreakdownRow } from "@/components/quota/QuotaBreakdown";
import {
  QuotaDetailRow,
  hasQuotaDetail,
} from "@/components/quota/QuotaDetailRow";
import { QuotaBars, QuotaLines } from "@/components/quota/QuotaLines";
import { QuotaMeter } from "@/components/quota/QuotaMeter";
import { QuotaPaceBadge } from "@/components/quota/QuotaPaceBadge";
import {
  calendarMonthWindowMs,
  computeQuotaPace,
  formatDailyPercent,
  formatPaceDeltaDuration,
  formatQuotaPaceHint,
  formatResetDateTime,
  quotaLinePace,
  tierWindowMs,
  type QuotaPace,
} from "@/components/quota/quotaPace";
import {
  countdownStr,
  tierLine,
  type QuotaLine,
} from "@/components/quota/quotaRules";
import { AccountQuotaColumn } from "@/components/settings/auth/AccountQuota";
import { codebuddyQuotaState } from "@/components/settings/auth/AccountQuota";
import { workbuddyCreditsLine } from "@/components/providers/workbuddyQuota";

const t = ((key: string, options?: Record<string, unknown>) => {
  const templates: Record<string, string> = {
    "quota.tierLeft": "{{labelSp}}剩余 {{value}}%",
    "quota.tierUsedUp": "{{labelSp}}已用完",
    "quota.left": "剩余 {{value}}%",
    "quota.tierUsed": "{{labelSp}}已用 {{value}}%",
    "quota.used": "已用 {{value}}%",
    "quota.usedUp": "已用完",
    "quota.updatedAt": "更新于 {{time}}",
    "usage.justNow": "刚刚",
    "usage.minutesAgo": "{{count}} 分钟前",
    "usage.hoursAgo": "{{count}} 小时前",
    "usage.daysAgo": "{{count}} 天前",
    "quota.pace.leftBehind": "应剩 {{target}}% · 宽裕 {{diff}}%",
    "quota.pace.leftOnPace": "应剩 {{target}}% · 节奏正常",
    "quota.pace.leftAhead": "应剩 {{target}}% · 超支 {{diff}}%",
    "quota.pace.leftFast": "应剩 {{target}}% · 超支 {{diff}}%（偏紧）",
    "quota.pace.usedBehind": "时间进度 {{elapsed}}% · 宽裕 {{diff}}%",
    "quota.pace.usedOnPace": "时间进度 {{elapsed}}% · 节奏正常",
    "quota.pace.usedAhead": "时间进度 {{elapsed}}% · 超前 {{diff}}%",
    "quota.pace.usedFast": "时间进度 {{elapsed}}% · 超前 {{diff}}%（极快）",
    "quota.pace.durationDays": "{{value}}天",
    "quota.detail.openLabel": "查看 {{label}} 详情",
    "quota.detail.current": "当前",
    "quota.detail.currentExpectedLeft": "当前 / 应剩",
    "quota.detail.currentElapsed": "当前 / 进度",
    "quota.detail.paceDelta": "进度差",
    "quota.detail.deltaBehind": "宽裕 {{diff}}% · {{duration}}",
    "quota.detail.deltaOverLeft": "超支 {{diff}}% · {{duration}}",
    "quota.detail.deltaOverUsed": "超前 {{diff}}% · {{duration}}",
    "quota.detail.dailyBudget": "日均可用",
    "quota.detail.dailyBudgetValue": "{{daily}}%（均速 {{even}}%）",
    "quota.detail.count": "次数",
    "quota.detail.resetTime": "重置时间",
    "quota.detail.mayHaveReset": "可能已重置",
    "quota.detail.calculatedAtQuery": "按 {{time}}查询时计算",
    "quota.detail.staleData": "数据较旧",
  };
  const template = templates[key] ?? key;
  return template.replace(/\{\{(\w+)\}\}/g, (_, name) =>
    String(options?.[name] ?? ""),
  );
}) as unknown as TFunction;

const makePace = (
  overrides: Partial<QuotaPace> &
    Pick<
      QuotaPace,
      | "markerPercent"
      | "markerRounded"
      | "display"
      | "elapsedPercent"
      | "elapsedRounded"
      | "deltaPercent"
      | "status"
    >,
): QuotaPace => ({
  windowMs: 5 * 3600_000,
  remainingMs: ((100 - overrides.elapsedPercent) / 100) * 5 * 3600_000,
  deltaMs: (overrides.deltaPercent / 100) * 5 * 3600_000,
  dailyBudgetPercent: null,
  evenDailyPercent: null,
  ...overrides,
});

describe("quotaPace", () => {
  const now = Date.parse("2026-12-08T07:23:00Z");

  it("computes pace for 5-hour and weekly windows in used mode", () => {
    // 5 小时窗口还剩 4h02m（已过 58 分钟 ≈ 19.33%），已用 5% → 低于进度 14%
    const fiveHour = tierLine(
      t,
      {
        name: "agy_gemini_five_hour",
        utilization: 5,
        resetsAt: new Date(now + (4 * 60 + 2) * 60_000).toISOString(),
      },
      "Gemini 5 小时",
      { display: "used" },
    );
    const fiveHourPace = quotaLinePace(fiveHour, now)!;
    expect(fiveHourPace).not.toBeNull();
    expect(fiveHourPace.elapsedPercent).toBeCloseTo((58 / 300) * 100, 2);
    expect(fiveHourPace.markerPercent).toBeCloseTo((58 / 300) * 100, 2);
    expect(fiveHourPace.elapsedRounded).toBe(19);
    expect(fiveHourPace.deltaPercent).toBe(-14);
    expect(fiveHourPace.status).toBe("behind");
    expect(fiveHourPace.dailyBudgetPercent).toBeNull();
    expect(fiveHourPace.evenDailyPercent).toBeNull();
    expect(formatQuotaPaceHint(t, fiveHourPace)).toBe(
      "时间进度 19% · 宽裕 14%",
    );

    // 每周窗口还剩 4d20h（116h，已过 52h ≈ 30.95%），已用 24% → 低于进度 7%
    const weekly = tierLine(
      t,
      {
        name: "agy_gemini_weekly",
        utilization: 24,
        resetsAt: new Date(now + 116 * 3600_000).toISOString(),
      },
      "Gemini 每周",
      { display: "used" },
    );
    const weeklyPace = quotaLinePace(weekly, now)!;
    expect(weeklyPace.elapsedRounded).toBe(31);
    expect(weeklyPace.deltaPercent).toBe(-7);
    expect(weeklyPace.status).toBe("behind");
    expect(weeklyPace.windowMs).toBe(7 * 24 * 3600_000);
    expect(weeklyPace.remainingMs).toBe(116 * 3600_000);
    expect(weeklyPace.dailyBudgetPercent).toBeCloseTo(76 / (116 / 24), 4);
    expect(weeklyPace.evenDailyPercent).toBeCloseTo(100 / 7, 4);
  });

  it("mirrors marker position in left mode and separates left vs used wording", () => {
    // 5 小时已过 1 小时（20%），剩余时间 80%；实际已用 45%（剩余 55%）→ 超出进度 25%（极快）
    const resetsAt = new Date(now + 4 * 3600_000).toISOString();
    const leftLine = tierLine(
      t,
      { name: "five_hour", utilization: 45, resetsAt },
      "5 小时",
      { display: "left" },
    );
    const usedLine = tierLine(
      t,
      { name: "five_hour", utilization: 45, resetsAt },
      "5 小时",
      { display: "used" },
    );

    const leftPace = quotaLinePace(leftLine, now)!;
    const usedPace = quotaLinePace(usedLine, now)!;

    expect(leftPace.markerPercent).toBeCloseTo(80, 5);
    expect(leftPace.markerRounded).toBe(80);
    expect(leftPace.display).toBe("left");
    expect(usedPace.markerPercent).toBeCloseTo(20, 5);
    expect(usedPace.markerRounded).toBe(20);
    expect(usedPace.display).toBe("used");
    expect(leftPace.status).toBe("fast");
    expect(usedPace.status).toBe("fast");
    expect(leftPace.deltaPercent).toBe(25);
    expect(leftPace.deltaMs).toBeCloseTo(1.25 * 3600_000, 0);
    expect(formatQuotaPaceHint(t, leftPace)).toBe(
      "应剩 80% · 超支 25%（偏紧）",
    );
    expect(formatQuotaPaceHint(t, usedPace)).toBe(
      "时间进度 20% · 超前 25%（极快）",
    );
  });

  it("classifies ±5% as on_pace, <-5% as behind, >=+20% or left/expectedLeft<0.5 as fast, rest ahead", () => {
    // 5 小时已过 1 小时（20%，应剩 80%）
    const resetsAt = new Date(now + 4 * 3600_000).toISOString();
    const atUsed = (used: number, display: "left" | "used" = "used") =>
      computeQuotaPace({
        left: 100 - used,
        resetsAt,
        windowMs: 5 * 3600_000,
        now,
        display,
      })!;

    // ±5% 缓冲带内全部为 on_pace
    for (const used of [15, 18, 20, 22, 25]) {
      expect(atUsed(used).status).toBe("on_pace");
    }
    expect(formatQuotaPaceHint(t, atUsed(20, "used"))).toBe(
      "时间进度 20% · 节奏正常",
    );
    expect(formatQuotaPaceHint(t, atUsed(20, "left"))).toBe(
      "应剩 80% · 节奏正常",
    );

    // < -5% → behind
    expect(atUsed(14).status).toBe("behind");
    expect(formatQuotaPaceHint(t, atUsed(14, "left"))).toBe(
      "应剩 80% · 宽裕 6%",
    );
    expect(formatQuotaPaceHint(t, atUsed(14, "used"))).toBe(
      "时间进度 20% · 宽裕 6%",
    );

    // +6%..+19%（且 left/expectedLeft >= 0.5）→ ahead
    expect(atUsed(26).status).toBe("ahead");
    expect(atUsed(39).status).toBe("ahead");
    expect(formatQuotaPaceHint(t, atUsed(39, "left"))).toBe(
      "应剩 80% · 超支 19%",
    );
    expect(formatQuotaPaceHint(t, atUsed(39, "used"))).toBe(
      "时间进度 20% · 超前 19%",
    );

    // >= +20% → fast
    expect(atUsed(40).status).toBe("fast");

    // 末段兜底：7 天剩 2 天（expectedLeft ≈ 28.57%，elapsed ≈ 71.43%），实际剩 13%（used=87%，delta=+16% < 20%）
    // 但 left / expectedLeft = 13 / 28.57 ≈ 0.455 < 0.5 → fast
    const lateReset = new Date(now + 2 * 24 * 3600_000).toISOString();
    const lateTight = computeQuotaPace({
      left: 13,
      resetsAt: lateReset,
      windowMs: 7 * 24 * 3600_000,
      now,
      display: "left",
    })!;
    expect(lateTight.deltaPercent).toBe(16);
    expect(lateTight.status).toBe("fast");

    // 末段但 |delta| <= 5 时仍优先判 on_pace（不因剩余比例放大微小绝对差）
    const tinyRemainingReset = new Date(now + 12 * 3600_000).toISOString();
    const lateOnPace = computeQuotaPace({
      left: 2,
      resetsAt: tinyRemainingReset,
      windowMs: 7 * 24 * 3600_000,
      now,
      display: "left",
    })!;
    expect(lateOnPace.deltaPercent).toBe(5);
    expect(lateOnPace.status).toBe("on_pace");
  });

  it("anchors stale snapshot pace to queriedAt instead of drifting with wall-clock time, while still hiding after resetsAt", () => {
    const queriedAt = now - 2 * 3600_000;
    const resetsAt = new Date(queriedAt + 4 * 3600_000).toISOString();
    // 查询时已过 20%（已用 35% → +15% ahead）；2 小时后未刷新，锚定 queriedAt 仍为 ahead 而非翻成 behind
    const anchored = computeQuotaPace({
      left: 65,
      resetsAt,
      windowMs: 5 * 3600_000,
      now,
      queriedAt,
      display: "used",
    })!;
    expect(anchored.elapsedRounded).toBe(20);
    expect(anchored.deltaPercent).toBe(15);
    expect(anchored.remainingMs).toBe(4 * 3600_000);
    expect(anchored.status).toBe("ahead");

    const line = tierLine(
      t,
      { name: "five_hour", utilization: 35, resetsAt },
      "5 小时",
      { display: "used" },
    );
    expect(quotaLinePace(line, { now, queriedAt })).toMatchObject({
      elapsedRounded: 20,
      deltaPercent: 15,
      status: "ahead",
    });

    // 未提供 queriedAt 或 queriedAt 超前于 now 时，回落到实时 now（已过 60% → behind）
    const withoutQueryTime = computeQuotaPace({
      left: 65,
      resetsAt,
      windowMs: 5 * 3600_000,
      now,
      display: "used",
    })!;
    expect(withoutQueryTime.elapsedRounded).toBe(60);
    expect(withoutQueryTime.status).toBe("behind");

    const futureQueryTime = computeQuotaPace({
      left: 65,
      resetsAt,
      windowMs: 5 * 3600_000,
      now,
      queriedAt: now + 10 * 60_000,
      display: "used",
    })!;
    expect(futureQueryTime.elapsedRounded).toBe(60);
    expect(futureQueryTime.status).toBe("behind");

    // 7 天旧快照的日均预算也锚定至查询时刻（当时剩 5 天、剩 55% → 11%/天，不因拖延 2 天虚高到 18.3%/天）
    const staleWeeklyQuery = now - 2 * 24 * 3600_000;
    const staleWeekly = computeQuotaPace({
      left: 55,
      resetsAt: new Date(staleWeeklyQuery + 5 * 24 * 3600_000).toISOString(),
      windowMs: 7 * 24 * 3600_000,
      now,
      queriedAt: staleWeeklyQuery,
      display: "left",
    })!;
    expect(staleWeekly.dailyBudgetPercent).toBeCloseTo(11, 5);

    // 越过重置点后仍按实时 now 返回 null
    expect(
      computeQuotaPace({
        left: 65,
        resetsAt,
        windowMs: 5 * 3600_000,
        now: Date.parse(resetsAt) + 1000,
        queriedAt,
        display: "used",
      }),
    ).toBeNull();
  });

  it("enforces boundary guards for exhausted, near-start, near-end, and over-window tiers", () => {
    const windowMs = 5 * 3600_000;
    // left <= 0 或四舍五入后剩余为 0%（已用 100%）→ null（已用完看倒计时即可）
    expect(
      computeQuotaPace({
        left: 0,
        resetsAt: new Date(now + 2 * 3600_000).toISOString(),
        windowMs,
        now,
      }),
    ).toBeNull();
    expect(
      computeQuotaPace({
        left: 0.3,
        resetsAt: new Date(now + 2 * 3600_000).toISOString(),
        windowMs,
        now,
      }),
    ).toBeNull();

    // elapsedPercent >= 99.5 → null（5h 的 0.5% = 90 秒）
    expect(
      computeQuotaPace({
        left: 20,
        resetsAt: new Date(now + 80_000).toISOString(),
        windowMs,
        now,
      }),
    ).toBeNull();

    // elapsedPercent < 0.5 && usedRounded === 0 → null（刚启动且未消耗）
    expect(
      computeQuotaPace({
        left: 100,
        resetsAt: new Date(now + windowMs - 60_000).toISOString(),
        windowMs,
        now,
      }),
    ).toBeNull();

    // elapsedPercent < 0.5 但已开始消耗（usedRounded > 0）→ 照常计算
    const earlyBurn = computeQuotaPace({
      left: 75,
      resetsAt: new Date(now + windowMs - 60_000).toISOString(),
      windowMs,
      now,
      display: "used",
    })!;
    expect(earlyBurn).not.toBeNull();
    expect(earlyBurn.status).toBe("fast");

    // 缺少 resetsAt / 已过期 / 剩余 >= 窗口长度 → null
    expect(
      computeQuotaPace({ left: 95, resetsAt: null, windowMs, now }),
    ).toBeNull();
    expect(
      computeQuotaPace({
        left: 50,
        resetsAt: new Date(now - 1000).toISOString(),
        windowMs,
        now,
      }),
    ).toBeNull();
    expect(
      computeQuotaPace({
        left: 100,
        resetsAt: new Date(now + windowMs).toISOString(),
        windowMs,
        now,
      }),
    ).toBeNull();
    expect(
      computeQuotaPace({
        left: 80,
        resetsAt: new Date(now + 10 * 24 * 3600_000).toISOString(),
        windowMs: 7 * 24 * 3600_000,
        now,
      }),
    ).toBeNull();
  });

  it("computes dailyBudgetPercent only when window >= 2 days and remaining >= 1 day", () => {
    const sevenDays = 7 * 24 * 3600_000;
    // 剩 5 天、剩 55% → 日均可用 11%，均速 ~14.29%
    const ok = computeQuotaPace({
      left: 55,
      resetsAt: new Date(now + 5 * 24 * 3600_000).toISOString(),
      windowMs: sevenDays,
      now,
    })!;
    expect(ok.dailyBudgetPercent).toBeCloseTo(11, 5);
    expect(ok.evenDailyPercent).toBeCloseTo(100 / 7, 5);
    expect(ok.dailyBudgetPercent!).toBeLessThanOrEqual(100);

    // 剩不足 1 天（23h）→ 不展示日均预算
    const underOneDay = computeQuotaPace({
      left: 50,
      resetsAt: new Date(now + 23 * 3600_000).toISOString(),
      windowMs: sevenDays,
      now,
    })!;
    expect(underOneDay.dailyBudgetPercent).toBeNull();
    expect(underOneDay.evenDailyPercent).toBeNull();

    // 24h 窗口（< 2 天）→ 不展示日均预算
    const oneDayWindow = computeQuotaPace({
      left: 60,
      resetsAt: new Date(now + 12 * 3600_000).toISOString(),
      windowMs: 24 * 3600_000,
      now,
    })!;
    expect(oneDayWindow.dailyBudgetPercent).toBeNull();
  });

  it("formats delta durations, daily percentages, and reset date-times cleanly", () => {
    expect(formatPaceDeltaDuration(t, { deltaMs: 35 * 60_000 })).toBe("35m");
    expect(formatPaceDeltaDuration(t, { deltaMs: 59.7 * 60_000 })).toBe("1h");
    expect(formatPaceDeltaDuration(t, { deltaMs: 1.25 * 3600_000 })).toBe(
      "1.3h",
    );
    expect(formatPaceDeltaDuration(t, { deltaMs: 23.96 * 3600_000 })).toBe(
      "1天",
    );
    expect(formatPaceDeltaDuration(t, { deltaMs: -1.75 * 24 * 3600_000 })).toBe(
      "1.8天",
    );

    expect(formatDailyPercent(14.2857)).toBe("14");
    expect(formatDailyPercent(11)).toBe("11");
    expect(formatDailyPercent(7.0)).toBe("7");
    expect(formatDailyPercent(3.33)).toBe("3.3");
    expect(formatDailyPercent(0.04)).toBe("<0.1");

    // 纯日期串按 UTC 格式化日期，不附带时区偏移小时；同年判定对齐本地日历年
    expect(formatResetDateTime("2026-12-01", "en-US", now)).toBe("Dec 1");
    expect(
      formatResetDateTime(
        "2027-02-01",
        "en-US",
        new Date(2027, 0, 1, 1, 0, 0).getTime(),
      ),
    ).toBe("Feb 1");
    // 跨年日期带年份
    expect(formatResetDateTime("2027-01-01", "en-US", now)).toContain("2027");
    // 含时刻的 ISO 串带具体时间
    expect(formatResetDateTime("2026-12-15T06:30:00Z", "zh", now)).toMatch(
      /\d{2}:\d{2}/,
    );

    // 前后空白的 resetsAt 在节奏计算、倒计时与日期格式化间保持完全一致（不因未 trim 退回 NaN 或按本地午夜偏移）
    const cleanIso = new Date(now + 4 * 3600_000).toISOString();
    const paddedIso = `  ${cleanIso}  `;
    expect(
      computeQuotaPace({
        left: 60,
        resetsAt: paddedIso,
        windowMs: 5 * 3600_000,
        now,
      }),
    ).toEqual(
      computeQuotaPace({
        left: 60,
        resetsAt: cleanIso,
        windowMs: 5 * 3600_000,
        now,
      }),
    );
    const paddedLine = tierLine(
      t,
      { name: "five_hour", utilization: 40, resetsAt: paddedIso },
      "5 小时",
      { display: "left" },
    );
    expect(quotaLinePace(paddedLine, now)).toEqual(
      quotaLinePace({ ...paddedLine, resetsAt: cleanIso }, now),
    );
    expect(countdownStr(paddedIso, now)).toBe(countdownStr(cleanIso, now));
    expect(countdownStr("  2026-12-15  ", now)).toBe(
      countdownStr("2026-12-15", now),
    );
    expect(
      computeQuotaPace({
        left: 60,
        resetsAt: "  2026-12-15  ",
        windowMs: 30 * 24 * 3600_000,
        now,
      }),
    ).toEqual(
      computeQuotaPace({
        left: 60,
        resetsAt: "2026-12-15",
        windowMs: 30 * 24 * 3600_000,
        now,
      }),
    );
  });

  it("returns null from quotaLinePace when paceDisabled is set", () => {
    const resetsAt = new Date(now + 4 * 3600_000).toISOString();
    const disabled = tierLine(
      t,
      { name: "weekly_limit", utilization: 20, resetsAt },
      "每周",
      { display: "used", paceDisabled: true },
    );
    expect(quotaLinePace(disabled, now)).toBeNull();
  });

  it("computes calendar month windows accurately including month-end clamping", () => {
    expect(calendarMonthWindowMs(Date.parse("2027-01-01T00:00:00Z"))).toBe(
      31 * 24 * 3600_000,
    );
    expect(calendarMonthWindowMs(Date.parse("2026-03-01T00:00:00Z"))).toBe(
      28 * 24 * 3600_000,
    );
    expect(calendarMonthWindowMs(Date.parse("2026-03-31T00:00:00Z"))).toBe(
      31 * 24 * 3600_000,
    );
    const tzReset = "2026-03-01T00:00:00+08:00";
    expect(calendarMonthWindowMs(Date.parse(tzReset), tzReset)).toBe(
      28 * 24 * 3600_000,
    );
    expect(tierWindowMs("monthly", Date.parse(tzReset), tzReset)).toBe(
      28 * 24 * 3600_000,
    );
    expect(
      tierWindowMs("completions", Date.parse("2027-01-01T00:00:00Z")),
    ).toBe(31 * 24 * 3600_000);
    expect(tierWindowMs("12_hour", now)).toBe(12 * 3600_000);
    expect(tierWindowMs("14_day", now)).toBe(14 * 24 * 3600_000);
    expect(tierWindowMs("balance", now)).toBeNull();
  });

  it("uses the supplied billing period and skips ambiguous or inferred windows", () => {
    const testNow = Date.parse("2027-02-01T00:00:00Z");
    const line = { key: "monthly", left: 85, resetsAt: "2027-02-28T00:00:00Z" };
    expect(quotaLinePace(line, testNow)).toBeNull();
    expect(
      quotaLinePace({ ...line, paceWindow: { seconds: 28 * 86400 } }, testNow),
    ).toMatchObject({ elapsedRounded: 4, status: "ahead" });
    expect(
      quotaLinePace(
        {
          key: "five_hour",
          left: 40,
          resetsAt: "2027-02-01T04:00:00Z",
          paceWindow: "unknown",
        },
        testNow,
      ),
    ).toBeNull();
  });

  it("uses preserved tierName even when callers override React key (UsageFooter Token Plan)", () => {
    const resetsAt = new Date(now + 4 * 3600_000).toISOString();
    const base = tierLine(
      t,
      { name: "five_hour", utilization: 5, resetsAt },
      "5 小时",
      { display: "used" },
    );
    const overridden = { ...base, key: "0-five_hour" };
    expect(overridden.tierName).toBe("five_hour");

    const pace = quotaLinePace(overridden, now)!;
    expect(pace).not.toBeNull();
    expect(pace.elapsedRounded).toBe(20);
    expect(pace.deltaPercent).toBe(-15);
    expect(pace.status).toBe("behind");
  });
});

describe("QuotaMeter", () => {
  it("renders a pace marker, keeps track child structure, and shows fast red segment even when tone is warning", () => {
    const { container, rerender } = render(
      <QuotaMeter
        percent={5}
        fillClassName="bg-chart-1"
        display="used"
        pace={makePace({
          markerPercent: 20,
          markerRounded: 20,
          display: "used",
          elapsedPercent: 20,
          elapsedRounded: 20,
          deltaPercent: -15,
          status: "behind",
        })}
      />,
    );
    const marker = container.querySelector<HTMLElement>("[data-pace-marker]");
    expect(marker).toHaveAttribute("data-pace-marker", "behind");
    expect(marker?.style.left).toBe("20%");
    const fills = container.querySelectorAll<HTMLElement>(
      ".rounded-full > span",
    );
    expect(fills).toHaveLength(1);
    expect(fills[0].style.width).toBe("5%");

    // 已用偏快（橙色）
    rerender(
      <QuotaMeter
        percent={35}
        fillClassName="bg-chart-1"
        display="used"
        pace={makePace({
          markerPercent: 20,
          markerRounded: 20,
          display: "used",
          elapsedPercent: 20,
          elapsedRounded: 20,
          deltaPercent: 15,
          status: "ahead",
        })}
      />,
    );
    const aheadMarker =
      container.querySelector<HTMLElement>("[data-pace-marker]");
    expect(aheadMarker).toHaveAttribute("data-pace-marker", "ahead");
    expect(aheadMarker?.className).toContain("amber");
    const aheadFill = container.querySelector<HTMLElement>(
      ".rounded-full > span",
    );
    expect(aheadFill?.style.backgroundImage).toContain(
      "var(--quota-pace-over)",
    );

    // 已用模式低额度（tone="warning"）且状态为 ahead：基础条已是橙色，不叠加重复橙段
    rerender(
      <QuotaMeter
        percent={88}
        fillClassName="bg-warning"
        display="used"
        tone="warning"
        pace={makePace({
          markerPercent: 75,
          markerRounded: 75,
          display: "used",
          elapsedPercent: 75,
          elapsedRounded: 75,
          deltaPercent: 13,
          status: "ahead",
        })}
      />,
    );
    expect(
      container.querySelector<HTMLElement>(".rounded-full > span")?.style
        .backgroundImage,
    ).toBe("");

    // 已用模式低额度（tone="warning"）且状态为 fast：仍叠加红色超速段（修复误屏蔽）
    rerender(
      <QuotaMeter
        percent={90}
        fillClassName="bg-warning"
        display="used"
        tone="warning"
        pace={makePace({
          markerPercent: 20,
          markerRounded: 20,
          display: "used",
          elapsedPercent: 20,
          elapsedRounded: 20,
          deltaPercent: 70,
          status: "fast",
        })}
      />,
    );
    const warningFastFill = container.querySelector<HTMLElement>(
      ".rounded-full > span",
    );
    expect(warningFastFill?.style.backgroundImage).toContain(
      "var(--quota-pace-fast)",
    );

    // 剩余模式极快状态：缺口铺红色底纹
    rerender(
      <QuotaMeter
        percent={50}
        fillClassName="bg-chart-1"
        display="left"
        pace={makePace({
          markerPercent: 80,
          markerRounded: 80,
          display: "left",
          elapsedPercent: 20,
          elapsedRounded: 20,
          deltaPercent: 30,
          status: "fast",
        })}
      />,
    );
    const fastTrack = container.querySelector<HTMLElement>(".rounded-full");
    expect(fastTrack?.style.backgroundImage).toContain(
      "var(--quota-pace-fast-deficit)",
    );

    // pace 为 null 时不渲染闸刀
    rerender(
      <QuotaMeter percent={50} fillClassName="bg-chart-1" pace={null} />,
    );
    expect(container.querySelector("[data-pace-marker]")).toBeNull();
  });
});

describe("QuotaPaceBadge", () => {
  it("uses semantic colors, mode-specific target keys, and omits own title", () => {
    const behindUsed = makePace({
      markerPercent: 32,
      markerRounded: 32,
      display: "used",
      elapsedPercent: 32,
      elapsedRounded: 32,
      deltaPercent: -7,
      status: "behind",
    });
    const onPaceLeft = makePace({
      markerPercent: 68,
      markerRounded: 68,
      display: "left",
      elapsedPercent: 32,
      elapsedRounded: 32,
      deltaPercent: 1,
      status: "on_pace",
    });
    const aheadLeft = makePace({
      markerPercent: 68,
      markerRounded: 68,
      display: "left",
      elapsedPercent: 32,
      elapsedRounded: 32,
      deltaPercent: 12,
      status: "ahead",
    });
    const fastUsed = makePace({
      markerPercent: 32,
      markerRounded: 32,
      display: "used",
      elapsedPercent: 32,
      elapsedRounded: 32,
      deltaPercent: 23,
      status: "fast",
    });

    const { container, rerender } = render(
      <QuotaPaceBadge pace={behindUsed} />,
    );
    const roomy = container.querySelector<HTMLElement>("[data-pace-badge]");
    expect(roomy).toHaveAttribute("data-pace-badge", "behind");
    expect(roomy?.textContent).toBe("quota.pace.badgeRoomy");
    expect(roomy).not.toHaveAttribute("title");
    expect(roomy).toHaveClass("bg-success-soft", "text-success-text");

    rerender(<QuotaPaceBadge pace={behindUsed} showTarget />);
    expect(
      container.querySelector<HTMLElement>("[data-pace-badge]")?.textContent,
    ).toBe("quota.pace.targetUsedRoomy");

    rerender(<QuotaPaceBadge pace={onPaceLeft} showTarget />);
    const normal = container.querySelector<HTMLElement>("[data-pace-badge]");
    expect(normal).toHaveAttribute("data-pace-badge", "on_pace");
    expect(normal?.textContent).toBe("quota.pace.targetLeftNormal");
    expect(normal).toHaveClass("bg-success-soft", "text-success-text");

    rerender(<QuotaPaceBadge pace={aheadLeft} showTarget />);
    const aheadBadge =
      container.querySelector<HTMLElement>("[data-pace-badge]");
    expect(aheadBadge).toHaveAttribute("data-pace-badge", "ahead");
    expect(aheadBadge?.textContent).toBe("quota.pace.targetLeftAhead");
    expect(aheadBadge).toHaveClass("bg-warning-soft", "text-warning-text");

    rerender(<QuotaPaceBadge pace={fastUsed} showTarget />);
    const fastBadge = container.querySelector<HTMLElement>("[data-pace-badge]");
    expect(fastBadge).toHaveAttribute("data-pace-badge", "fast");
    expect(fastBadge?.textContent).toBe("quota.pace.targetUsedFast");
    expect(fastBadge).toHaveClass("bg-danger-soft", "text-danger-text");

    rerender(<QuotaPaceBadge pace={null} />);
    expect(container.querySelector("[data-pace-badge]")).toBeNull();
  });
});

describe("QuotaDetailRow and AccountQuotaColumn popover", () => {
  const now = Date.parse("2026-12-08T08:00:00Z");

  it("opens a selectable KV popover for weekly left/used modes, daily budget, copilot count, expired reset, and stale footer", () => {
    const resetsAt = new Date(now + 5 * 24 * 3600_000).toISOString();
    const weeklyLeft = tierLine(
      t,
      { name: "seven_day", utilization: 65, resetsAt },
      "每周",
      { display: "left" },
    );
    const queriedAtStale = now - 2 * 3600_000;

    const { rerender } = render(
      <QuotaDetailRow
        label="每周"
        line={{ ...weeklyLeft, countText: "剩余 350 / 共 1,000" }}
        queriedAt={queriedAtStale}
        now={now}
        align="end"
      >
        <span>row-trigger</span>
      </QuotaDetailRow>,
    );

    const trigger = screen.getByRole("button", {
      name: "quota.detail.openLabel",
    });
    expect(trigger).not.toHaveAttribute("title");
    fireEvent.click(trigger);

    const dialog = screen.getByRole("dialog", { name: "每周" });
    expect(dialog).toHaveClass("selectable");
    expect(
      within(dialog).getByText("quota.detail.currentExpectedLeft"),
    ).toBeInTheDocument();
    expect(within(dialog).getByText("35%")).toBeInTheDocument();
    // 锚定到 2 小时前查询时刻（剩余 5d2h / 7d → 应剩 73%），而非漂移到 71%
    expect(within(dialog).getByText("73%")).toBeInTheDocument();
    expect(
      within(dialog).getByText("quota.detail.paceDelta"),
    ).toBeInTheDocument();
    expect(
      within(dialog).getByText("quota.detail.deltaOverLeft"),
    ).toBeInTheDocument();
    expect(
      within(dialog).getByText("quota.detail.dailyBudget"),
    ).toBeInTheDocument();
    expect(within(dialog).getByText("quota.detail.count")).toBeInTheDocument();
    expect(within(dialog).getByText("剩余 350 / 共 1,000")).toBeInTheDocument();
    expect(
      within(dialog).getByText("quota.detail.resetTime"),
    ).toBeInTheDocument();
    expect(
      within(dialog).getByText(/quota\.detail\.calculatedAtQuery/),
    ).toBeInTheDocument();
    expect(
      within(dialog).getByText(/quota\.detail\.staleData/),
    ).toBeInTheDocument();

    // 20 分钟前查询且有节奏：显示「按查询时计算」，不附带「数据较旧」
    rerender(
      <QuotaDetailRow
        label="每周"
        line={weeklyLeft}
        queriedAt={now - 20 * 60_000}
        now={now}
        align="end"
      >
        <span>row-trigger</span>
      </QuotaDetailRow>,
    );
    const mediumAgeDialog = screen.getByRole("dialog", { name: "每周" });
    expect(
      within(mediumAgeDialog).getByText("quota.detail.calculatedAtQuery"),
    ).toBeInTheDocument();
    expect(
      within(mediumAgeDialog).queryByText(/quota\.detail\.staleData/),
    ).not.toBeInTheDocument();

    // 切到 used 模式 + on_pace（省略进度差行）+ 新鲜快照（省略底行）
    const onPaceUsed = tierLine(
      t,
      {
        name: "five_hour",
        utilization: 22,
        resetsAt: new Date(now + 4 * 3600_000).toISOString(),
      },
      "5 小时",
      { display: "used" },
    );
    rerender(
      <QuotaDetailRow
        label="5 小时"
        line={onPaceUsed}
        queriedAt={now - 60_000}
        now={now}
        align="start"
      >
        <span>row-trigger</span>
      </QuotaDetailRow>,
    );
    const usedDialog = screen.getByRole("dialog", { name: "5 小时" });
    expect(
      within(usedDialog).getByText("quota.detail.currentElapsed"),
    ).toBeInTheDocument();
    expect(
      within(usedDialog).queryByText("quota.detail.paceDelta"),
    ).not.toBeInTheDocument();
    expect(
      within(usedDialog).queryByText("quota.detail.dailyBudget"),
    ).not.toBeInTheDocument();
    expect(
      within(usedDialog).queryByText(/quota\.detail\.calculatedAtQuery/),
    ).not.toBeInTheDocument();
    expect(
      within(usedDialog).queryByText(/quota\.updatedAt/),
    ).not.toBeInTheDocument();

    // 已过重置点：无节奏徽标，显示「可能已重置」，底行回落为普通更新时间
    const expiredLine = tierLine(
      t,
      {
        name: "five_hour",
        utilization: 40,
        resetsAt: new Date(now - 10 * 60_000).toISOString(),
      },
      "5 小时",
      { display: "left" },
    );
    rerender(
      <QuotaDetailRow
        label="5 小时"
        line={expiredLine}
        queriedAt={now - 20 * 60_000}
        now={now}
      >
        <span>row-trigger</span>
      </QuotaDetailRow>,
    );
    const expiredDialog = screen.getByRole("dialog", { name: "5 小时" });
    expect(expiredDialog.querySelector("[data-pace-badge]")).toBeNull();
    expect(
      within(expiredDialog).getByText("quota.detail.current"),
    ).toBeInTheDocument();
    expect(
      within(expiredDialog).getByText(/quota\.detail\.mayHaveReset/),
    ).toBeInTheDocument();
    expect(
      within(expiredDialog).getByText("quota.updatedAt"),
    ).toBeInTheDocument();
    expect(
      within(expiredDialog).queryByText(/quota\.detail\.calculatedAtQuery/),
    ).not.toBeInTheDocument();
    expect(
      within(expiredDialog).queryByText(/quota\.detail\.staleData/),
    ).not.toBeInTheDocument();
  });

  it("upgrades periodic rows in AccountQuotaColumn while keeping plain credits rows intact", () => {
    const resetsAt = new Date(now + 4 * 3600_000).toISOString();
    const tierRow = tierLine(
      t,
      { name: "five_hour", utilization: 40, resetsAt },
      "5 小时",
      { display: "left" },
    );
    const plainCredits: QuotaLine = {
      key: "codebuddy_credits",
      left: 50,
      bar: 50,
      display: "left",
      tone: "normal",
      text: "500",
      value: "500",
      detail: "剩余 500 / 共 1,000",
    };

    expect(hasQuotaDetail(tierRow, quotaLinePace(tierRow, now))).toBe(true);
    expect(hasQuotaDetail(plainCredits, null)).toBe(false);
    expect(
      hasQuotaDetail({ ...plainCredits, resetsAt: "not-a-date" }, null),
    ).toBe(false);
    expect(hasQuotaDetail({ ...plainCredits, resetsAt: "   " }, null)).toBe(
      false,
    );

    const { container } = render(
      <AccountQuotaColumn
        login="alice"
        state={{
          kind: "rows",
          rows: [
            { label: "5 小时", line: tierRow },
            { label: "积分", line: plainCredits },
          ],
        }}
        queriedAt={now}
        loading={false}
        onRefresh={() => {}}
      />,
    );

    // 周期档升级为点击按钮且移除外层与档名 title
    const detailBtn = screen.getByRole("button", {
      name: "quota.detail.openLabel",
    });
    expect(detailBtn).not.toHaveAttribute("title");
    expect(within(detailBtn).getByText("5 小时")).not.toHaveAttribute("title");

    // 积分行保留外层 title 与档名 title
    const creditsMeter = screen.getByRole("meter", { name: "积分: 500" });
    expect(creditsMeter.closest("[title]")?.getAttribute("title")).toContain(
      "剩余 500 / 共 1,000",
    );
    expect(container.querySelector('[title="积分"]')).toBeInTheDocument();
  });

  it("forwards display mode on CodeBuddy and WorkBuddy credits lines", () => {
    const cb = codebuddyQuotaState(
      t,
      {
        success: true,
        credentialStatus: "valid",
        remaining: 250,
        used: 750,
        total: 1000,
        unlimited: false,
        enterprise: false,
        isPaid: true,
        planName: "Pro",
        expiries: [],
        error: null,
        queriedAt: now,
      },
      false,
      "zh",
      "used",
    );
    expect(cb?.kind === "rows" && cb.rows[0].line.display).toBe("used");

    const wb = workbuddyCreditsLine(
      t,
      {
        snapshot: {
          planName: "Pro",
          isPaid: true,
          total: 1000,
          remaining: 250,
          used: 750,
          queriedAt: now,
        },
        current: true,
        unavailable: null,
        error: null,
      },
      "zh",
      "used",
    );
    expect(wb?.line.display).toBe("used");
  });

  it("syncs useNow immediately when AccountQuotaColumn transitions from idle to rows after a delay", () => {
    vi.useFakeTimers();
    try {
      const mountAt = Date.parse("2026-12-08T08:00:00Z");
      vi.setSystemTime(mountAt);
      const { container, rerender } = render(
        <AccountQuotaColumn
          login="alice"
          state={{ kind: "note", text: "点刷新查询额度" }}
          queriedAt={null}
          loading={false}
          onRefresh={() => {}}
        />,
      );

      // 10 分钟后手动刷新拿到 5 小时档（剩 4h55m）；若 useNow 不立即同步，remainingMs 将大于 5h 导致闸刀丢失 30 秒
      const refreshedAt = mountAt + 10 * 60_000;
      vi.setSystemTime(refreshedAt);
      const freshTier = tierLine(
        t,
        {
          name: "five_hour",
          utilization: 30,
          resetsAt: new Date(
            refreshedAt + (4 * 60 + 55) * 60_000,
          ).toISOString(),
        },
        "5 小时",
        { display: "left" },
      );

      act(() => {
        rerender(
          <AccountQuotaColumn
            login="alice"
            state={{
              kind: "rows",
              rows: [{ label: "5 小时", line: freshTier }],
            }}
            queriedAt={refreshedAt}
            loading={false}
            onRefresh={() => {}}
          />,
        );
      });

      expect(container.querySelector("[data-pace-marker]")).toHaveAttribute(
        "data-pace-marker",
        "fast",
      );
      expect(screen.getByText("4h55m")).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it("anchors pace to queriedAt while reading fresh countdown when standalone QuotaDetailRow opens later, and wraps long values cleanly", () => {
    vi.useFakeTimers();
    try {
      const mountAt = Date.parse("2026-12-08T08:00:00Z");
      vi.setSystemTime(mountAt);
      const resetsAt = new Date(mountAt + 3 * 3600_000).toISOString();
      const line = tierLine(
        t,
        { name: "five_hour", utilization: 60, resetsAt },
        "5 小时",
        { display: "left" },
      );

      const { rerender } = render(
        <QuotaDetailRow
          label="5 小时"
          line={line}
          queriedAt={mountAt}
          align="start"
        >
          <span>open-row</span>
        </QuotaDetailRow>,
      );

      // 挂载 1 小时后才点开：节奏锚定在 queriedAt（40% 已过 / 应剩 60%，实剩 40% → fast），倒计时读新鲜时钟（2h00m）
      vi.setSystemTime(mountAt + 3600_000);
      fireEvent.click(
        screen.getByRole("button", { name: "quota.detail.openLabel" }),
      );

      const dialog = screen.getByRole("dialog", { name: "5 小时" });
      expect(dialog.querySelector("[data-pace-badge]")).toHaveAttribute(
        "data-pace-badge",
        "fast",
      );
      expect(within(dialog).getByText(/2h00m/)).toBeInTheDocument();
      expect(
        within(dialog).getByText(/quota\.detail\.calculatedAtQuery/),
      ).toBeInTheDocument();
      expect(
        within(dialog).getByText(/quota\.detail\.staleData/),
      ).toBeInTheDocument();
      // 长文案格允许在触达 max-w-[360px] 时换行，不强制 nowrap 溢出边框
      const resetDd = within(dialog).getByText(/2h00m/);
      expect(resetDd).toHaveClass("break-words");
      expect(resetDd).not.toHaveClass("whitespace-nowrap");

      // 未传 queriedAt 时按实时时钟计算节奏（剩 2h → 已过 60%，应剩 40%，实剩 40% → on_pace）
      rerender(
        <QuotaDetailRow
          label="5 小时"
          line={line}
          queriedAt={null}
          align="start"
        >
          <span>open-row</span>
        </QuotaDetailRow>,
      );
      expect(
        screen
          .getByRole("dialog", { name: "5 小时" })
          .querySelector("[data-pace-badge]"),
      ).toHaveAttribute("data-pace-badge", "on_pace");

      // 传了 queriedAt 且在弹窗打开期间跨过重置点：节奏徽标消失、显示「可能已重置」，底行切回更新时间
      rerender(
        <QuotaDetailRow
          label="5 小时"
          line={line}
          queriedAt={mountAt}
          align="start"
        >
          <span>open-row</span>
        </QuotaDetailRow>,
      );
      vi.setSystemTime(mountAt + 3 * 3600_000 + 60_000 - 30_000);
      act(() => {
        vi.advanceTimersByTime(30_000);
      });
      const expiredDialog = screen.getByRole("dialog", { name: "5 小时" });
      expect(expiredDialog.querySelector("[data-pace-badge]")).toBeNull();
      expect(
        within(expiredDialog).getByText(/quota\.detail\.mayHaveReset/),
      ).toBeInTheDocument();
      expect(
        within(expiredDialog).getByText(/quota\.updatedAt/),
      ).toBeInTheDocument();
      expect(
        within(expiredDialog).queryByText(/quota\.detail\.calculatedAtQuery/),
      ).not.toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it("upgrades periodic rows in QuotaBars to clickable popovers while keeping plain rows intact", () => {
    const resetsAt = new Date(now + 4 * 3600_000).toISOString();
    const tierRow = tierLine(
      t,
      { name: "five_hour", utilization: 35, resetsAt },
      "5 小时",
      { display: "used" },
    );
    const balanceRow: QuotaLine = {
      key: "balance",
      left: Infinity,
      tone: "normal",
      text: "余额 12.00 USD",
      value: "12.00 USD",
      detail: "Plan A · 余额 12.00 USD",
    };

    render(
      <QuotaBars
        title="Token Plan"
        queriedAt={now}
        rows={[
          { label: "5 小时", line: tierRow },
          { label: "余额", line: balanceRow },
        ]}
      />,
    );

    const detailBtn = screen.getByRole("button", {
      name: "quota.detail.openLabel",
    });
    expect(detailBtn).not.toHaveAttribute("title");
    fireEvent.click(detailBtn);
    expect(screen.getByRole("dialog", { name: "5 小时" })).toBeInTheDocument();

    const balanceMeter = screen.getByRole("meter", {
      name: "余额: 12.00 USD",
    });
    expect(balanceMeter.closest("[title]")?.getAttribute("title")).toContain(
      "Plan A",
    );
  });

  it("handles padded resetsAt consistently in QuotaDetailRow and falls back to parent queriedAt in QuotaBreakdownRow", () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(now);
      const staleQueriedAt = now - 2 * 3600_000;
      const paddedReset = `  ${new Date(staleQueriedAt + 4 * 3600_000).toISOString()}  `;
      const staleLine = tierLine(
        t,
        { name: "five_hour", utilization: 35, resetsAt: paddedReset },
        "5 小时",
        { display: "left" },
      );

      render(
        <QuotaDetailRow
          label="5 小时"
          line={staleLine}
          queriedAt={staleQueriedAt}
          now={now}
        >
          <span>padded-trigger</span>
        </QuotaDetailRow>,
      );

      fireEvent.click(
        screen.getByRole("button", { name: "quota.detail.openLabel" }),
      );
      const detailDialog = screen.getByRole("dialog", { name: "5 小时" });
      expect(detailDialog.querySelector("[data-pace-badge]")).toHaveAttribute(
        "data-pace-badge",
        "ahead",
      );
      expect(within(detailDialog).getByText(/2h00m/)).toBeInTheDocument();

      // QuotaLines 透传 queriedAt 到 QuotaBreakdownRow：即便 breakdown 未重复写 queriedAt，弹窗内节奏也与卡片一致锚定在 queriedAt（ahead 而非漂成 behind）
      const expiredPadded = `  ${new Date(now - 60_000).toISOString()}  `;
      const precomputedPace = makePace({
        markerPercent: 80,
        markerRounded: 80,
        display: "left",
        elapsedPercent: 20,
        elapsedRounded: 20,
        deltaPercent: 15,
        status: "ahead",
      });
      render(
        <QuotaLines
          lines={[staleLine]}
          queriedAt={staleQueriedAt}
          onRefresh={() => {}}
          breakdown={{
            title: "各档额度",
            openLabel: "打开各档额度",
            items: [
              {
                key: "live-item",
                label: "5 小时",
                value: "剩余 65%",
                tone: "normal",
                paceLine: staleLine,
              },
              {
                key: "expired-padded-item",
                label: "已过期档",
                value: "剩余 50%",
                tone: "normal",
                pace: precomputedPace,
                resetsAt: expiredPadded,
              },
            ],
          }}
        />,
      );

      fireEvent.click(screen.getByRole("button", { name: "打开各档额度" }));
      const breakdownDialog = screen.getByRole("dialog", { name: "各档额度" });
      const badges =
        breakdownDialog.querySelectorAll<HTMLElement>("[data-pace-badge]");
      expect(badges).toHaveLength(1);
      expect(badges[0]).toHaveAttribute("data-pace-badge", "ahead");

      // breakdown 自身显式指定 queriedAt 时优先于外层兜底（未来时间回落到 now → behind）
      render(
        <QuotaBreakdownRow
          queriedAt={staleQueriedAt}
          breakdown={{
            title: "显式时间戳",
            openLabel: "打开显式时间戳",
            queriedAt: now + 60_000,
            items: [
              {
                key: "override-item",
                label: "5 小时",
                value: "剩余 65%",
                tone: "normal",
                paceLine: staleLine,
              },
            ],
          }}
        >
          <span>explicit-breakdown</span>
        </QuotaBreakdownRow>,
      );

      fireEvent.click(screen.getByRole("button", { name: "打开显式时间戳" }));
      const explicitDialog = screen.getByRole("dialog", { name: "显式时间戳" });
      expect(explicitDialog.querySelector("[data-pace-badge]")).toHaveAttribute(
        "data-pace-badge",
        "behind",
      );
    } finally {
      vi.useRealTimers();
    }
  });

  it("reuses parent liveNow in AccountQuotaColumn, opens fresh mid-interval, and hands off timer when resetsAt expires with queriedAt", () => {
    vi.useFakeTimers();
    try {
      const start = Date.parse("2026-12-08T08:00:00Z");
      vi.setSystemTime(start);
      const queriedAt = start - 59 * 60_000;
      const resetsAt = new Date(start + 45_000).toISOString();
      const tierRow = tierLine(
        t,
        { name: "five_hour", utilization: 95, resetsAt },
        "5 小时",
        { display: "left" },
      );

      const setIntervalSpy = vi.spyOn(globalThis, "setInterval");
      const clearIntervalSpy = vi.spyOn(globalThis, "clearInterval");

      render(
        <AccountQuotaColumn
          login="alice"
          state={{
            kind: "rows",
            rows: [{ label: "5 小时", line: tierRow }],
          }}
          queriedAt={queriedAt}
          loading={false}
          onRefresh={() => {}}
        />,
      );

      // 外层 AccountQuotaColumn（pending resetsAt）与 QuotaRefreshCell（queriedAt）各开启 1 个定时器，共 2 个
      expect(setIntervalSpy).toHaveBeenCalledTimes(2);

      // 推进 15s（外层未到 30s tick）后点开详情弹窗：复用外层 liveNow，不额外创建定时器
      act(() => {
        vi.advanceTimersByTime(15_000);
      });
      fireEvent.click(
        screen.getByRole("button", { name: "quota.detail.openLabel" }),
      );
      const dialog = screen.getByRole("dialog", { name: "5 小时" });
      expect(setIntervalSpy).toHaveBeenCalledTimes(2);
      expect(
        within(dialog).getByText(
          /quota\.updatedAt|quota\.detail\.calculatedAtQuery/,
        ),
      ).toBeInTheDocument();
      expect(
        within(dialog).queryByText(/quota\.detail\.staleData/),
      ).not.toBeInTheDocument();

      // 再推进 45s（累计 60s，跨过 +45s 的 resetsAt 且快照满 60 分钟）：
      // 外层 AccountQuotaColumn 停止定时器并将 liveNow 置为 undefined；
      // 弹窗仍打开且带 queriedAt，无缝接管定时器、显示「可能已重置」与「数据较旧」
      act(() => {
        vi.advanceTimersByTime(45_000);
      });
      expect(dialog.querySelector("[data-pace-badge]")).toBeNull();
      expect(
        within(dialog).getByText(/quota\.detail\.mayHaveReset/),
      ).toBeInTheDocument();
      expect(
        within(dialog).getByText(/quota\.detail\.staleData/),
      ).toBeInTheDocument();
      expect(clearIntervalSpy).toHaveBeenCalledTimes(1);
      expect(setIntervalSpy).toHaveBeenCalledTimes(3);

      // 关闭弹窗后接管的定时器立刻清理，仅余 QuotaRefreshCell 自身的 1 个定时器
      fireEvent.keyDown(dialog, { key: "Escape" });
      expect(
        screen.queryByRole("dialog", { name: "5 小时" }),
      ).not.toBeInTheDocument();
      expect(clearIntervalSpy).toHaveBeenCalledTimes(2);
      act(() => {
        vi.advanceTimersByTime(1000);
      });
      expect(vi.getTimerCount()).toBe(1);
    } finally {
      vi.restoreAllMocks();
      vi.useRealTimers();
    }
  });

  it("opens fresh mid-interval without flashing expired pace and starts no timers for static expired rows", () => {
    vi.useFakeTimers();
    try {
      const start = Date.parse("2026-12-08T08:00:00Z");
      vi.setSystemTime(start);
      // 5h 档 10s 后到期（30s tick 之前），7d 档 2d 后到期保持外层 liveNow 活跃
      const expiringSoon = tierLine(
        t,
        {
          name: "five_hour",
          utilization: 60,
          resetsAt: new Date(start + 10_000).toISOString(),
        },
        "5 小时",
        { display: "left" },
      );
      const weekly = tierLine(
        t,
        {
          name: "seven_day",
          utilization: 20,
          resetsAt: new Date(start + 2 * 24 * 3600_000).toISOString(),
        },
        "每周",
        { display: "left" },
      );

      render(
        <AccountQuotaColumn
          login="alice"
          state={{
            kind: "rows",
            rows: [
              { label: "5 小时", line: expiringSoon },
              { label: "每周", line: weekly },
            ],
          }}
          queriedAt={start - 2 * 3600_000}
          loading={false}
          onRefresh={() => {}}
        />,
      );

      // 推进 15s：外层 liveNow 仍停在 start，但 5 小时档已在 +10s 过期；打开时按 Math.max(liveNow, mountedAt) 立即识别过期
      act(() => {
        vi.advanceTimersByTime(15_000);
      });
      const buttons = screen.getAllByRole("button", {
        name: "quota.detail.openLabel",
      });
      fireEvent.click(buttons[0]);
      const dialog = screen.getByRole("dialog", { name: "5 小时" });
      expect(dialog.querySelector("[data-pace-badge]")).toBeNull();
      expect(
        within(dialog).getByText(/quota\.detail\.mayHaveReset/),
      ).toBeInTheDocument();
      fireEvent.keyDown(dialog, { key: "Escape" });

      // 已过期且无 queriedAt 的独立行：挂载与点开后均不启动任何定时器
      const alreadyExpired = tierLine(
        t,
        {
          name: "five_hour",
          utilization: 40,
          resetsAt: new Date(start - 60_000).toISOString(),
        },
        "已过期",
        { display: "left" },
      );
      const setIntervalSpy = vi.spyOn(globalThis, "setInterval");
      render(
        <QuotaDetailRow label="已过期" line={alreadyExpired} queriedAt={null}>
          <span>expired-row</span>
        </QuotaDetailRow>,
      );
      fireEvent.click(
        screen.getAllByRole("button", { name: "quota.detail.openLabel" })[2],
      );
      expect(
        within(screen.getByRole("dialog", { name: "已过期" })).getByText(
          /quota\.detail\.mayHaveReset/,
        ),
      ).toBeInTheDocument();
      expect(setIntervalSpy).not.toHaveBeenCalled();
    } finally {
      vi.restoreAllMocks();
      vi.useRealTimers();
    }
  });

  it("keeps AccountQuotaColumn timer idle for already-expired rows until detail popover opens with queriedAt", () => {
    vi.useFakeTimers();
    try {
      const start = Date.parse("2026-12-08T08:00:00Z");
      vi.setSystemTime(start);
      const expiredRow = tierLine(
        t,
        {
          name: "five_hour",
          utilization: 40,
          resetsAt: new Date(start - 60_000).toISOString(),
        },
        "5 小时",
        { display: "left" },
      );

      const setIntervalSpy = vi.spyOn(globalThis, "setInterval");
      const clearIntervalSpy = vi.spyOn(globalThis, "clearInterval");

      render(
        <AccountQuotaColumn
          login="alice"
          state={{
            kind: "rows",
            rows: [{ label: "5 小时", line: expiredRow }],
          }}
          queriedAt={start - 4 * 60_000}
          loading={false}
          onRefresh={() => {}}
        />,
      );

      // 未点开前外层列不启动定时器，仅有 QuotaRefreshCell（queriedAt）的 1 个定时器（与 #10508 一致）
      expect(setIntervalSpy).toHaveBeenCalledTimes(1);
      expect(vi.getTimerCount()).toBe(1);

      // 2 分钟后（快照满 6 分钟）再点开弹窗：读取新鲜时钟，立刻显示「更新于 …」，且打开期间弹窗自带定时刷新
      act(() => {
        vi.advanceTimersByTime(2 * 60_000);
      });
      fireEvent.click(
        screen.getByRole("button", { name: "quota.detail.openLabel" }),
      );
      const dialog = screen.getByRole("dialog", { name: "5 小时" });
      expect(setIntervalSpy).toHaveBeenCalledTimes(2);
      expect(within(dialog).getByText(/quota\.updatedAt/)).toBeInTheDocument();
      expect(
        within(dialog).queryByText(/quota\.detail\.staleData/),
      ).not.toBeInTheDocument();

      // 保持弹窗打开推进 55 分钟（快照超过 1 小时）：底行实时追加「数据较旧」
      act(() => {
        vi.advanceTimersByTime(55 * 60_000);
      });
      expect(
        within(dialog).getByText(/quota\.detail\.staleData/),
      ).toBeInTheDocument();

      // 关闭后弹窗定时器清理，回到仅有 QuotaRefreshCell 的 1 个定时器
      fireEvent.keyDown(dialog, { key: "Escape" });
      expect(clearIntervalSpy).toHaveBeenCalledTimes(1);
      act(() => {
        vi.advanceTimersByTime(1000);
      });
      expect(vi.getTimerCount()).toBe(1);
    } finally {
      vi.restoreAllMocks();
      vi.useRealTimers();
    }
  });
});
