import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { TFunction } from "i18next";
import { QuotaMeter } from "@/components/quota/QuotaMeter";
import {
  QuotaPaceBadge,
  QuotaPaceSlot,
} from "@/components/quota/QuotaPaceBadge";
import {
  calendarMonthWindowMs,
  computeQuotaPace,
  formatQuotaPaceHint,
  quotaLinePace,
  tierWindowMs,
} from "@/components/quota/quotaPace";
import { tierLine } from "@/components/quota/quotaRules";

const t = ((key: string, options?: Record<string, unknown>) => {
  const templates: Record<string, string> = {
    "quota.tierLeft": "{{labelSp}}剩余 {{value}}%",
    "quota.tierUsedUp": "{{labelSp}}已用完",
    "quota.left": "剩余 {{value}}%",
    "quota.tierUsed": "{{labelSp}}已用 {{value}}%",
    "quota.used": "已用 {{value}}%",
    "quota.pace.behind": "时间进度 {{elapsed}}%（低于进度 {{diff}}%）",
    "quota.pace.ahead": "时间进度 {{elapsed}}%（超出进度 {{diff}}%）",
    "quota.pace.fast": "时间进度 {{elapsed}}%（超出进度 {{diff}}%，消耗极快）",
    "quota.pace.onPace": "时间进度 {{elapsed}}%（与进度持平）",
  };
  const template = templates[key] ?? key;
  return template.replace(/\{\{(\w+)\}\}/g, (_, name) =>
    String(options?.[name] ?? ""),
  );
}) as unknown as TFunction;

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
    expect(formatQuotaPaceHint(t, fiveHourPace)).toBe(
      "时间进度 19%（低于进度 14%）",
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
  });

  it("mirrors marker position in left mode while keeping status consistent", () => {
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
    expect(formatQuotaPaceHint(t, leftPace)).toBe(
      "时间进度 20%（超出进度 25%，消耗极快）",
    );
  });

  it("classifies ±2% as on_pace, +3%..+19% as ahead, and >=+20% as fast", () => {
    // 5 小时已过 1 小时（20%）
    const resetsAt = new Date(now + 4 * 3600_000).toISOString();
    const atUsed = (used: number) =>
      computeQuotaPace({
        left: 100 - used,
        resetsAt,
        windowMs: 5 * 3600_000,
        now,
        display: "used",
      })!;

    expect(atUsed(20).status).toBe("on_pace");
    expect(atUsed(20).deltaPercent).toBe(0);
    expect(formatQuotaPaceHint(t, atUsed(20))).toBe(
      "时间进度 20%（与进度持平）",
    );
    expect(atUsed(21).status).toBe("on_pace");
    expect(atUsed(22).status).toBe("on_pace");
    expect(atUsed(19).status).toBe("on_pace");
    expect(atUsed(18).status).toBe("on_pace");
    expect(atUsed(17).status).toBe("behind");
    expect(atUsed(23).status).toBe("ahead");
    expect(atUsed(39).status).toBe("ahead");
    expect(formatQuotaPaceHint(t, atUsed(39))).toBe(
      "时间进度 20%（超出进度 19%）",
    );
    expect(atUsed(40).status).toBe("fast");
    expect(formatQuotaPaceHint(t, atUsed(40))).toBe(
      "时间进度 20%（超出进度 20%，消耗极快）",
    );
  });

  it("anchors elapsed time to queriedAt for stale snapshots while still hiding past resetsAt", () => {
    // 5 小时窗口已过 1 小时（20%）时查到已用 30% → 超出进度 10%（ahead）
    const queriedAt = now;
    const resetsAt = new Date(queriedAt + 4 * 3600_000).toISOString();
    // 2 小时后仍展示这份旧快照：不能按 now=60% 把旧数据误算成低于进度
    const twoHoursLater = queriedAt + 2 * 3600_000;
    const stale = computeQuotaPace({
      left: 70,
      resetsAt,
      windowMs: 5 * 3600_000,
      now: twoHoursLater,
      queriedAt,
      display: "used",
    })!;
    expect(stale).not.toBeNull();
    expect(stale.elapsedRounded).toBe(20);
    expect(stale.markerRounded).toBe(20);
    expect(stale.deltaPercent).toBe(10);
    expect(stale.status).toBe("ahead");

    // 越过重置点后仍按 now 隐藏
    const afterReset = Date.parse(resetsAt) + 1000;
    expect(
      computeQuotaPace({
        left: 70,
        resetsAt,
        windowMs: 5 * 3600_000,
        now: afterReset,
        queriedAt,
        display: "used",
      }),
    ).toBeNull();

    // queriedAt 为 0 或无效时回退到 now
    const fallback = computeQuotaPace({
      left: 70,
      resetsAt,
      windowMs: 5 * 3600_000,
      now: twoHoursLater,
      queriedAt: 0,
      display: "used",
    })!;
    expect(fallback.elapsedRounded).toBe(60);
    expect(fallback.status).toBe("behind");
  });

  it("returns null from quotaLinePace when paceDisabled is set", () => {
    const resetsAt = new Date(now + 4 * 3600_000).toISOString();
    const disabled = tierLine(
      t,
      { name: "weekly_limit", utilization: 20, resetsAt },
      "每周",
      { display: "used", paceDisabled: true },
    );
    expect(quotaLinePace(disabled, { now, queriedAt: now })).toBeNull();
  });

  it("computes calendar month windows accurately including month-end clamping", () => {
    // 12 月有 31 天
    expect(calendarMonthWindowMs(Date.parse("2027-01-01T00:00:00Z"))).toBe(
      31 * 24 * 3600_000,
    );
    // 非闰年 2 月有 28 天
    expect(calendarMonthWindowMs(Date.parse("2026-03-01T00:00:00Z"))).toBe(
      28 * 24 * 3600_000,
    );
    // 3 月 31 日倒推一个月对齐 2 月 28 日（31 天）
    expect(calendarMonthWindowMs(Date.parse("2026-03-31T00:00:00Z"))).toBe(
      31 * 24 * 3600_000,
    );
    // 带正时区偏移的 RFC3339（2026-03-01T00:00:00+08:00）保留原账单时区日期，得 28 天而非转 UTC 后的 31 天
    const tzReset = "2026-03-01T00:00:00+08:00";
    expect(calendarMonthWindowMs(Date.parse(tzReset), tzReset)).toBe(
      28 * 24 * 3600_000,
    );
    expect(tierWindowMs("monthly", Date.parse(tzReset), tzReset)).toBe(
      28 * 24 * 3600_000,
    );
    // Copilot 补全与月度窗口都使用自然月
    expect(
      tierWindowMs("completions", Date.parse("2027-01-01T00:00:00Z")),
    ).toBe(31 * 24 * 3600_000);
    expect(tierWindowMs("12_hour", now)).toBe(12 * 3600_000);
    expect(tierWindowMs("14_day", now)).toBe(14 * 24 * 3600_000);
    expect(tierWindowMs("balance", now)).toBeNull();
  });

  it("uses the supplied billing period and skips ambiguous or inferred windows", () => {
    const now = Date.parse("2027-02-01T00:00:00Z");
    const line = { key: "monthly", left: 91, resetsAt: "2027-02-28T00:00:00Z" };
    expect(quotaLinePace(line, now)).toBeNull();
    expect(
      quotaLinePace({ ...line, paceWindow: { seconds: 28 * 86400 } }, now),
    ).toMatchObject({ elapsedRounded: 4, status: "ahead" });
    expect(
      quotaLinePace(
        {
          key: "five_hour",
          left: 40,
          resetsAt: "2027-02-01T04:00:00Z",
          paceWindow: "unknown",
        },
        now,
      ),
    ).toBeNull();
  });

  it("hides pace when reset time is missing, blank, expired, exhausted, or exceeds window length", () => {
    expect(
      computeQuotaPace({
        left: 95,
        resetsAt: null,
        windowMs: 5 * 3600_000,
        now,
      }),
    ).toBeNull();
    // 空白 resetsAt 与缺失一致，不计算进度
    expect(
      computeQuotaPace({
        left: 95,
        resetsAt: "   ",
        windowMs: 5 * 3600_000,
        now,
      }),
    ).toBeNull();
    // 已用完（含四舍五入后已用 100%）：无论处于窗口中段还是末段都不返回 pace
    expect(
      computeQuotaPace({
        left: 0,
        resetsAt: new Date(now + 2.5 * 3600_000).toISOString(),
        windowMs: 5 * 3600_000,
        now,
      }),
    ).toBeNull();
    expect(
      computeQuotaPace({
        left: 0,
        resetsAt: new Date(now + 3 * 60_000).toISOString(),
        windowMs: 5 * 3600_000,
        now,
      }),
    ).toBeNull();
    expect(
      computeQuotaPace({
        left: -5,
        resetsAt: new Date(now + 2.5 * 3600_000).toISOString(),
        windowMs: 5 * 3600_000,
        now,
      }),
    ).toBeNull();
    expect(
      computeQuotaPace({
        left: 0.4,
        resetsAt: new Date(now + 2.5 * 3600_000).toISOString(),
        windowMs: 5 * 3600_000,
        now,
      }),
    ).toBeNull();
    expect(
      computeQuotaPace({
        left: 0.5,
        resetsAt: new Date(now + 2.5 * 3600_000).toISOString(),
        windowMs: 5 * 3600_000,
        now,
      }),
    ).toBeNull();
    expect(
      computeQuotaPace({
        left: 0.6,
        resetsAt: new Date(now + 2.5 * 3600_000).toISOString(),
        windowMs: 5 * 3600_000,
        now,
      }),
    ).toMatchObject({ status: "fast" });
    // 已过期
    expect(
      computeQuotaPace({
        left: 50,
        resetsAt: new Date(now - 1000).toISOString(),
        windowMs: 5 * 3600_000,
        now,
      }),
    ).toBeNull();
    // 剩余时间 >= 周期总长（窗口未启动或实际窗口更长）
    expect(
      computeQuotaPace({
        left: 100,
        resetsAt: new Date(now + 5 * 3600_000).toISOString(),
        windowMs: 5 * 3600_000,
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

  it("trims padded resetsAt and hides pace for exhausted tiers in quotaLinePace", () => {
    const resetsAt = new Date(now + 4 * 3600_000).toISOString();
    const padded = tierLine(
      t,
      { name: "five_hour", utilization: 5, resetsAt: `  ${resetsAt}  ` },
      "5 小时",
      { display: "used" },
    );
    expect(quotaLinePace(padded, now)).toMatchObject({
      elapsedRounded: 20,
      status: "behind",
    });

    const exhausted = tierLine(
      t,
      { name: "five_hour", utilization: 100, resetsAt },
      "5 小时",
    );
    expect(quotaLinePace(exhausted, now)).toBeNull();

    const roundedExhausted = tierLine(
      t,
      { name: "five_hour", utilization: 99.6, resetsAt },
      "5 小时",
    );
    expect(quotaLinePace(roundedExhausted, now)).toBeNull();
  });

  it("uses preserved tierName even when callers override React key (UsageFooter Token Plan)", () => {
    const resetsAt = new Date(now + 4 * 3600_000).toISOString();
    const base = tierLine(
      t,
      { name: "five_hour", utilization: 5, resetsAt },
      "5 小时",
      { display: "used" },
    );
    // 模拟 UsageFooter 为避免列表 key 冲突覆写 key 为 "0-five_hour"
    const overridden = { ...base, key: "0-five_hour" };
    expect(overridden.tierName).toBe("five_hour");

    const pace = quotaLinePace(overridden, now)!;
    expect(pace).not.toBeNull();
    expect(pace.elapsedRounded).toBe(20);
    expect(pace.deltaPercent).toBe(-15);
    expect(pace.status).toBe("behind");
  });
});

describe("computeQuotaPace runsOutAt", () => {
  const now = Date.UTC(2026, 11, 18, 12, 0, 0);
  const windowMs = 5 * 3600_000;

  it("projects run-out from the average burn rate when it lands before reset", () => {
    // 5 小时窗口过了一半（2.5h）已用 90%：每小时 36%，剩下 10% 约 17 分钟用完
    const pace = computeQuotaPace({
      left: 10,
      resetsAt: new Date(now + 2.5 * 3600_000).toISOString(),
      windowMs,
      now,
    })!;
    expect(pace.status).toBe("fast");
    expect(pace.runsOutAt).not.toBeNull();
    expect(Math.round((pace.runsOutAt! - now) / 60_000)).toBe(17);
  });

  it("is null when the quota lasts until reset or nothing has been used", () => {
    // 截图场景：剩 1h44m、剩余 85%，按平均速度撑得到重置
    const roomy = computeQuotaPace({
      left: 85,
      resetsAt: new Date(now + 104 * 60_000).toISOString(),
      windowMs,
      now,
    })!;
    expect(roomy.status).toBe("behind");
    expect(roomy.runsOutAt).toBeNull();

    const untouched = computeQuotaPace({
      left: 100,
      resetsAt: new Date(now + 3600_000).toISOString(),
      windowMs,
      now,
    })!;
    expect(untouched.runsOutAt).toBeNull();
  });

  it("anchors the projection at the query time for stale snapshots", () => {
    const queriedAt = now - 30 * 60_000;
    const pace = computeQuotaPace({
      left: 10,
      resetsAt: new Date(queriedAt + 2.5 * 3600_000).toISOString(),
      windowMs,
      now,
      queriedAt,
    })!;
    expect(Math.round((pace.runsOutAt! - queriedAt) / 60_000)).toBe(17);
  });
});

describe("QuotaMeter", () => {
  it("renders a pace marker and over-pace styling without breaking track child structure", () => {
    const { container, rerender } = render(
      <QuotaMeter
        percent={5}
        fillClassName="bg-chart-1"
        display="used"
        pace={{
          markerPercent: 20,
          markerRounded: 20,
          display: "used",
          elapsedPercent: 20,
          elapsedRounded: 20,
          deltaPercent: -15,
          status: "behind",
          runsOutAt: null,
        }}
      />,
    );
    const marker = container.querySelector<HTMLElement>("[data-pace-marker]");
    expect(marker).toHaveAttribute("data-pace-marker", "behind");
    expect(marker?.style.left).toBe("20%");
    // 保持 .rounded-full > span 唯一子元素结构
    const fills = container.querySelectorAll<HTMLElement>(
      ".rounded-full > span",
    );
    expect(fills).toHaveLength(1);
    expect(fills[0].style.width).toBe("5%");

    // 切换为已用偏快（橙色）状态
    rerender(
      <QuotaMeter
        percent={35}
        fillClassName="bg-chart-1"
        display="used"
        pace={{
          markerPercent: 20,
          markerRounded: 20,
          display: "used",
          elapsedPercent: 20,
          elapsedRounded: 20,
          deltaPercent: 15,
          status: "ahead",
          runsOutAt: null,
        }}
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

    // 切换为已用极快（红色）状态
    rerender(
      <QuotaMeter
        percent={50}
        fillClassName="bg-chart-1"
        display="used"
        pace={{
          markerPercent: 20,
          markerRounded: 20,
          display: "used",
          elapsedPercent: 20,
          elapsedRounded: 20,
          deltaPercent: 30,
          status: "fast",
          runsOutAt: null,
        }}
      />,
    );
    const fastMarker =
      container.querySelector<HTMLElement>("[data-pace-marker]");
    expect(fastMarker).toHaveAttribute("data-pace-marker", "fast");
    expect(fastMarker?.className).toContain("red");
    const fastFill = container.querySelector<HTMLElement>(
      ".rounded-full > span",
    );
    expect(fastFill?.style.backgroundImage).toContain("var(--quota-pace-fast)");

    // 剩余模式极快状态：缺口铺红色底纹
    rerender(
      <QuotaMeter
        percent={50}
        fillClassName="bg-chart-1"
        display="left"
        pace={{
          markerPercent: 80,
          markerRounded: 80,
          display: "left",
          elapsedPercent: 20,
          elapsedRounded: 20,
          deltaPercent: 30,
          status: "fast",
          runsOutAt: null,
        }}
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

  it("keeps the red fast overshoot on warning bars in used mode while suppressing redundant orange", () => {
    const fastPace = {
      markerPercent: 20,
      markerRounded: 20,
      display: "used" as const,
      elapsedPercent: 20,
      elapsedRounded: 20,
      deltaPercent: 65,
      status: "fast" as const,
      runsOutAt: null,
    };
    const aheadPace = {
      markerPercent: 75,
      markerRounded: 75,
      display: "used" as const,
      elapsedPercent: 75,
      elapsedRounded: 75,
      deltaPercent: 10,
      status: "ahead" as const,
      runsOutAt: null,
    };

    const { container, rerender } = render(
      <QuotaMeter
        percent={85}
        fillClassName="bg-warning"
        display="used"
        tone="warning"
        pace={fastPace}
      />,
    );
    const fill = () =>
      container.querySelector<HTMLElement>(".rounded-full > span");
    expect(fill()?.style.backgroundImage).toContain("var(--quota-pace-fast)");

    // warning 橙条配 ahead 橙段会撞色，继续省略叠加层
    rerender(
      <QuotaMeter
        percent={85}
        fillClassName="bg-warning"
        display="used"
        tone="warning"
        pace={aheadPace}
      />,
    );
    expect(fill()?.style.backgroundImage).toBe("");

    // danger 红条本身已是红色，不再叠加
    rerender(
      <QuotaMeter
        percent={100}
        fillClassName="bg-danger"
        display="used"
        tone="danger"
        pace={fastPace}
      />,
    );
    expect(fill()?.style.backgroundImage).toBe("");
  });
});

describe("QuotaPaceBadge", () => {
  it("uses semantic badge colors for each pace", () => {
    const behind = {
      markerPercent: 32,
      markerRounded: 32,
      display: "used" as const,
      elapsedPercent: 32,
      elapsedRounded: 32,
      deltaPercent: -7,
      status: "behind" as const,
      runsOutAt: null,
    };
    const onPace = {
      markerPercent: 68,
      markerRounded: 68,
      display: "left" as const,
      elapsedPercent: 32,
      elapsedRounded: 32,
      deltaPercent: 1,
      status: "on_pace" as const,
      runsOutAt: null,
    };
    const ahead = {
      markerPercent: 68,
      markerRounded: 68,
      display: "left" as const,
      elapsedPercent: 32,
      elapsedRounded: 32,
      deltaPercent: 12,
      status: "ahead" as const,
      runsOutAt: null,
    };
    const fast = {
      markerPercent: 68,
      markerRounded: 68,
      display: "left" as const,
      elapsedPercent: 32,
      elapsedRounded: 32,
      deltaPercent: 23,
      status: "fast" as const,
      runsOutAt: null,
    };

    const { container, rerender } = render(<QuotaPaceBadge pace={behind} />);
    const roomy = container.querySelector<HTMLElement>("[data-pace-badge]");
    expect(roomy).toHaveAttribute("data-pace-badge", "behind");
    expect(roomy?.textContent).toBe("quota.pace.badgeRoomy");
    expect(roomy).toHaveClass("bg-success-soft", "text-success-text");

    // 宽裕撑得到重置：明细弹窗里也只留状态词，不再带时间百分比
    rerender(<QuotaPaceBadge pace={behind} showRunOut />);
    expect(
      container.querySelector<HTMLElement>("[data-pace-badge]")?.textContent,
    ).toBe("quota.pace.badgeRoomy");

    rerender(<QuotaPaceBadge pace={onPace} />);
    const normal = container.querySelector<HTMLElement>("[data-pace-badge]");
    expect(normal).toHaveAttribute("data-pace-badge", "on_pace");
    expect(normal?.textContent).toBe("quota.pace.badgeNormal");
    expect(normal).toHaveClass("bg-success-soft", "text-success-text");

    rerender(
      <QuotaPaceBadge
        pace={{ ...ahead, runsOutAt: 1_000 + 40 * 60_000 }}
        showRunOut
        now={1_000}
      />,
    );
    const aheadBadge =
      container.querySelector<HTMLElement>("[data-pace-badge]");
    expect(aheadBadge).toHaveAttribute("data-pace-badge", "ahead");
    expect(aheadBadge?.textContent).toBe("quota.pace.runsOutIn");
    expect(aheadBadge).toHaveClass("bg-warning-soft", "text-warning-text");

    rerender(
      <QuotaPaceBadge
        pace={{ ...fast, runsOutAt: 1_000 + 17 * 60_000 }}
        showRunOut
        now={1_000}
      />,
    );
    const fastBadge = container.querySelector<HTMLElement>("[data-pace-badge]");
    expect(fastBadge).toHaveAttribute("data-pace-badge", "fast");
    expect(fastBadge?.textContent).toBe("quota.pace.runsOutIn");
    expect(fastBadge).toHaveClass("bg-danger-soft", "text-danger-text");

    // 旧快照推算的用完时刻已过：退回状态词，不显示 0m
    rerender(
      <QuotaPaceBadge
        pace={{ ...fast, runsOutAt: 1_000 }}
        showRunOut
        now={2_000}
      />,
    );
    expect(
      container.querySelector<HTMLElement>("[data-pace-badge]")?.textContent,
    ).toBe("quota.pace.badgeFast");

    // 预计用完剩余不足 1 分钟（0 < diff < 60_000）：退回状态词，不显示「约 0m 用完」
    rerender(
      <QuotaPaceBadge
        pace={{ ...fast, runsOutAt: 1_000 + 59_999 }}
        showRunOut
        now={1_000}
      />,
    );
    expect(
      container.querySelector<HTMLElement>("[data-pace-badge]")?.textContent,
    ).toBe("quota.pace.badgeFast");

    rerender(
      <QuotaPaceBadge
        pace={{ ...ahead, runsOutAt: 1_000 + 30_000 }}
        showRunOut
        now={1_000}
      />,
    );
    expect(
      container.querySelector<HTMLElement>("[data-pace-badge]")?.textContent,
    ).toBe("quota.pace.badgeAhead");

    // 满 1 分钟起恢复显示预计用完倒计时
    rerender(
      <QuotaPaceBadge
        pace={{ ...fast, runsOutAt: 1_000 + 60_000 }}
        showRunOut
        now={1_000}
      />,
    );
    expect(
      container.querySelector<HTMLElement>("[data-pace-badge]")?.textContent,
    ).toBe("quota.pace.runsOutIn");

    rerender(<QuotaPaceBadge pace={null} />);
    expect(container.querySelector("[data-pace-badge]")).toBeNull();
  });
});

describe("quotaLinePace before the window starts", () => {
  const now = Date.UTC(2026, 11, 18, 12, 0, 0);

  it("reads an untouched tier with null or whitespace-only reset time as roomy, with no marker", () => {
    // Antigravity 的 Claude 档：一点没用、接口不给重置时间（或仅空白串）
    for (const resetsAt of [null, "   "]) {
      const line = tierLine(
        t,
        { name: "agy_third_party_five_hour", utilization: 0, resetsAt },
        "Claude 5 小时",
      );
      const pace = quotaLinePace(line, now)!;
      expect(pace).toMatchObject({
        status: "behind",
        notStarted: true,
        runsOutAt: null,
      });
      expect(formatQuotaPaceHint(t, pace)).toBe("quota.pace.notStarted");

      const { container, unmount } = render(
        <QuotaMeter percent={100} fillClassName="bg-chart-1" pace={pace} />,
      );
      expect(container.querySelector("[data-pace-marker]")).toBeNull();
      unmount();
    }
  });

  it("stays silent when something was used, the window is unknown or pace is off", () => {
    const used = tierLine(
      t,
      { name: "five_hour", utilization: 3, resetsAt: null },
      "5 小时",
    );
    expect(quotaLinePace(used, now)).toBeNull();

    const unknown = tierLine(
      t,
      { name: "mystery_tier", utilization: 0, resetsAt: null },
      "?",
    );
    expect(quotaLinePace(unknown, now)).toBeNull();

    const disabled = tierLine(
      t,
      { name: "five_hour", utilization: 0, resetsAt: null },
      "5 小时",
      { paceDisabled: true },
    );
    expect(quotaLinePace(disabled, now)).toBeNull();
  });
});

describe("QuotaPaceSlot", () => {
  const roomy = {
    markerPercent: 36,
    markerRounded: 36,
    display: "left" as const,
    elapsedPercent: 64,
    elapsedRounded: 64,
    deltaPercent: -49,
    status: "behind" as const,
    runsOutAt: null,
  };

  it("reserves the column's badge width on rows without a badge", () => {
    // 截图场景：第一行有「宽裕」，第二行 Claude 没有节奏，也要留同宽空位
    const { container } = render(
      <QuotaPaceSlot pace={null} columnStatuses={["behind", "ahead"]} />,
    );
    const slot = container.firstElementChild as HTMLElement;
    expect(slot).not.toBeNull();
    expect(container.querySelector("[data-pace-badge]")).toBeNull();
    const ghosts = slot.querySelectorAll('[aria-hidden="true"]');
    expect([...ghosts].map((ghost) => ghost.textContent)).toEqual([
      "quota.pace.badgeRoomy",
      "quota.pace.badgeAhead",
    ]);
    ghosts.forEach((ghost) => expect(ghost).toHaveClass("invisible"));
  });

  it("stacks the row's own badge over ghosts of the other statuses only", () => {
    const { container } = render(
      <QuotaPaceSlot pace={roomy} columnStatuses={["behind", "fast"]} />,
    );
    const badges = container.querySelectorAll("[data-pace-badge]");
    expect(badges).toHaveLength(1);
    expect(badges[0]).toHaveAttribute("data-pace-badge", "behind");
    expect(
      [...container.querySelectorAll('[aria-hidden="true"]')].map(
        (ghost) => ghost.textContent,
      ),
    ).toEqual(["quota.pace.badgeFast"]);
  });

  it("takes no space when the column has no badge at all", () => {
    const { container } = render(
      <QuotaPaceSlot pace={null} columnStatuses={[]} />,
    );
    expect(container.firstChild).toBeNull();
  });
});
