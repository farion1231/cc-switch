import { describe, expect, it } from "vitest";
import i18next, { type TFunction } from "i18next";
import de from "@/i18n/locales/de.json";
import en from "@/i18n/locales/en.json";
import ja from "@/i18n/locales/ja.json";
import ko from "@/i18n/locales/ko.json";
import ptBR from "@/i18n/locales/pt-BR.json";
import ru from "@/i18n/locales/ru.json";
import tr from "@/i18n/locales/tr.json";
import zhTW from "@/i18n/locales/zh-TW.json";
import zh from "@/i18n/locales/zh.json";
import {
  balanceLine,
  barPercent,
  cardRows,
  creditsLine,
  expiredLine,
  failedLines,
  hasLiveQuotaLine,
  hasPendingTimestamp,
  lineHint,
  pickLines,
  remainingLimitLine,
  resetCreditsLine,
  resolveQuotaLine,
  shortDate,
  tierLine,
  toneForLeft,
} from "@/components/quota/quotaRules";

const t = ((key: string, options?: Record<string, unknown>) => {
  const templates: Record<string, string> = {
    "quota.tierLeft": "{{labelSp}}剩余 {{value}}%",
    "quota.tierUsedUp": "{{labelSp}}已用完",
    "quota.percent": "{{value}}%",
    "quota.left": "剩余 {{value}}%",
    "quota.tierUsed": "{{labelSp}}已用 {{value}}%",
    "quota.used": "已用 {{value}}%",
    "quota.balance": "余额 {{value}}",
    "quota.remainingLimit": "Key left {{value}}",
    "quota.remainingLimitFull": "Remaining limit {{value}}",
    "quota.usedAmount": "Used {{value}}",
    "quota.tierShort": "{{label}} {{value}}%",
    "quota.resetCredits.left": "重置剩余 {{count}} 次",
    "quota.resetCredits.short": "重置 {{count}} 次",
    "quota.resetCredits.value": "剩余 {{count}} 次",
    "quota.resetCredits.expiresOn": "{{date}}到期",
    "quota.resetCredits.noExpiry": "不会过期",
    "quota.resetCredits.title": "存下的限额重置",
    "quota.resetCredits.times": "{{count}} 次",
    "quota.resetCredits.inTime": "{{time}}后",
    "subscription.resetsIn": "{{time}}后重置",
    "quota.credits.text": "Credits 约 {{usd}}",
    "quota.credits.usd": "约 {{usd}}",
  };
  const template = templates[key] ?? key;
  return template.replace(/\{\{(\w+)\}\}/g, (_, name) =>
    String(options?.[name] ?? ""),
  );
}) as unknown as TFunction;

describe("quota lines", () => {
  it("writes what is left, quiet until under 10%", () => {
    expect(
      tierLine(
        t,
        { name: "five_hour", utilization: 31, resetsAt: null },
        "5 小时",
      ),
    ).toMatchObject({
      text: "5 小时剩余 69%",
      value: "剩余 69%",
      tone: "normal",
    });
    expect(
      tierLine(
        t,
        { name: "seven_day", utilization: 94, resetsAt: null },
        "每周",
      ),
    ).toMatchObject({ text: "每周剩余 6%", tone: "warning" });
    expect(
      tierLine(
        t,
        { name: "premium", utilization: 100, resetsAt: null },
        "高级请求",
      ),
    ).toMatchObject({ text: "高级请求已用完", tone: "danger" });
    // 档名以字母结尾时隔一个空格
    expect(
      tierLine(
        t,
        { name: "seven_day_opus", utilization: 50, resetsAt: null },
        "每周 Opus",
      ).text,
    ).toBe("每周 Opus 剩余 50%");
    expect(toneForLeft(20)).toBe("normal");
    expect(toneForLeft(19)).toBe("warning");
  });

  it("writes what is used when chosen, colored and picked by what is left", () => {
    const used = (name: string, utilization: number, label = "每周") =>
      tierLine(t, { name, utilization, resetsAt: null }, label, {
        short: label,
        display: "used",
      });
    expect(used("five_hour", 31.4, "5 小时")).toMatchObject({
      text: "5 小时已用 31%",
      value: "已用 31%",
      short: "5 小时 31%",
      emphasis: "31%",
      left: 69,
      tone: "normal",
    });
    // 颜色仍按剩余：已用 94% = 剩余 6%
    expect(used("seven_day", 94)).toMatchObject({
      text: "每周已用 94%",
      tone: "warning",
    });
    expect(used("seven_day", 100)).toMatchObject({
      text: "每周已用完",
      tone: "danger",
    });
    // 超额也只写到已用完，不写已用 120%
    expect(used("seven_day", 120).text).toBe("每周已用完");
    // 挑卡片上留哪几档也照旧按剩余
    expect(
      pickLines([used("a", 10), used("b", 95), used("c", 60)], 2).map(
        (line) => line.key,
      ),
    ).toEqual(["b", "c"]);
  });

  it("draws the bar along with the number shown", () => {
    const tier = { name: "five_hour", utilization: 30, resetsAt: null };
    expect(barPercent(tierLine(t, tier, "5 小时"))).toBe(70);
    expect(barPercent(tierLine(t, tier, "5 小时", { display: "used" }))).toBe(
      30,
    );
    // 余额不跟着翻：按剩余画，没有总额时画满
    expect(barPercent(balanceLine(t, { remaining: 5, total: 100 }))).toBe(5);
    expect(barPercent(balanceLine(t, { remaining: 5 }))).toBe(100);
  });

  it("only colors a balance once it runs out, even when nearly gone", () => {
    expect(balanceLine(t, { remaining: 82.1, unit: "¥" })).toMatchObject({
      text: "余额 82.10 ¥",
      tone: "normal",
    });
    // 不到总额 10% 也不加深，条长照旧按总额算
    expect(balanceLine(t, { remaining: 5, total: 100 })).toMatchObject({
      tone: "normal",
      left: 5,
    });
    // 用完也写金额：欠费是负数，-0 和舍入后的 -0.00 归成 0.00（#8812）
    expect(balanceLine(t, { remaining: 0 })).toMatchObject({
      text: "余额 0.00",
      tone: "danger",
      emphasis: undefined,
    });
    expect(balanceLine(t, { remaining: -24.96, unit: "CNY" })).toMatchObject({
      text: "余额 -24.96 CNY",
      tone: "danger",
    });
    expect(balanceLine(t, { remaining: -0 }).text).toBe("余额 0.00");
    expect(balanceLine(t, { remaining: -0.004 }).text).toBe("余额 0.00");
  });

  it("labels OpenRouter key limits as remaining or used, never as balance", () => {
    const line = (
      display: "left" | "used",
      {
        remaining = 42.5,
        total = 50,
        used = 7.5,
      }: {
        remaining?: number;
        total?: number | null;
        used?: number | null;
      } = {},
    ) =>
      remainingLimitLine(t, {
        key: "openrouter",
        remaining,
        total,
        used,
        unit: "USD",
        display,
      });

    expect(line("left")).toMatchObject({
      text: "Key left 42.50 USD",
      tone: "normal",
      left: 85,
      display: "left",
      emphasis: "42.50 USD",
    });
    expect(barPercent(line("left"))).toBe(85);

    expect(line("used")).toMatchObject({
      text: "Used 7.50 USD",
      tone: "normal",
      left: 85,
      display: "used",
      emphasis: "7.50 USD",
      bar: 15,
    });
    expect(barPercent(line("used"))).toBe(15);

    expect(line("used", { remaining: 5, total: 100, used: 95 })).toMatchObject({
      text: "Used 95.00 USD",
      tone: "warning",
      left: 5,
    });
    expect(line("used", { remaining: 0, total: 50, used: 50 })).toMatchObject({
      text: "Used 50.00 USD",
      tone: "danger",
      emphasis: undefined,
    });

    expect(
      remainingLimitLine(t, {
        remaining: 42.5,
        total: 50,
        used: null,
        unit: "USD",
        display: "used",
      }).text,
    ).toBe("Used 7.50 USD");
    expect(barPercent(line("left", { total: null }))).toBe(100);
  });

  it("compacts key-limit amounts from 1,000 upward without changing small values", () => {
    const line = (
      display: "left" | "used",
      remaining: number,
      total: number,
      used: number,
    ) =>
      remainingLimitLine(t, {
        key: "openrouter",
        remaining,
        total,
        used,
        unit: "USD",
        display,
      });

    expect(line("left", 2000, 5000, 3000)).toMatchObject({
      text: "Key left 2K USD",
      emphasis: "2K USD",
      left: 40,
    });
    expect(line("used", 2000, 5000, 3000)).toMatchObject({
      text: "Used 3K USD",
      emphasis: "3K USD",
      bar: 60,
    });
    expect(line("left", 12_345.67, 20_000, 7_654.33).text).toBe(
      "Key left 12.3K USD",
    );
    expect(line("left", 2_500_000, 5_000_000, 2_500_000).text).toBe(
      "Key left 2.5M USD",
    );
    expect(line("used", 1_200_000_000, 2_500_000_000, 1_300_000_000).text).toBe(
      "Used 1.3B USD",
    );
    expect(
      line("left", 999_999_999_999.99, 1_999_999_999_999.98, 1e12).text,
    ).toBe("Key left 1T USD");
    expect(line("left", 999.99, 2000, 1000.01).text).toBe(
      "Key left 999.99 USD",
    );
    expect(line("left", 999.999, 2000, 1000.001).text).toBe("Key left 1K USD");
    expect(line("left", -2000, 5000, 3000).text).toBe("Key left -2K USD");
  });

  it("shows a failed query as a red line plus a gray reason", () => {
    expect(failedLines(t, "登录已过期")).toEqual([
      expect.objectContaining({ text: "quota.failed", tone: "danger" }),
      expect.objectContaining({ text: "登录已过期", tone: "muted" }),
    ]);
    expect(expiredLine(t).tone).toBe("danger");
  });

  it("keeps the two tiers with the least left, in their original order", () => {
    const lines = [
      tierLine(t, { name: "a", utilization: 10, resetsAt: null }, "A"),
      tierLine(t, { name: "b", utilization: 95, resetsAt: null }, "B"),
      tierLine(t, { name: "c", utilization: 60, resetsAt: null }, "C"),
    ];
    expect(pickLines(lines, 2).map((line) => line.key)).toEqual(["b", "c"]);
  });

  it("pins the shortest window on the card and merges the other tiers", () => {
    const tier = (name: string, utilization: number) =>
      tierLine(t, { name, utilization, resetsAt: null }, name, { short: name });
    const keys = (rows: ReturnType<typeof cardRows>) =>
      rows.map((row) => row.map((line) => line.key));

    // 两档以内一档一行
    expect(
      keys(cardRows([tier("seven_day", 20), tier("five_hour", 10)])),
    ).toEqual([["seven_day"], ["five_hour"]]);
    // 三档：最短的窗口在第一行，其余按原顺序并成一行
    expect(
      keys(
        cardRows([
          tier("seven_day", 30),
          tier("five_hour", 10),
          tier("seven_day_fable", 95),
        ]),
      ),
    ).toEqual([["five_hour"], ["seven_day", "seven_day_fable"]]);
    // 合并行最多两段，多了留剩余最少的
    expect(
      keys(
        cardRows([
          tier("five_hour", 10),
          tier("seven_day", 30),
          tier("seven_day_opus", 5),
          tier("seven_day_fable", 95),
        ]),
      ),
    ).toEqual([["five_hour"], ["seven_day", "seven_day_fable"]]);
    // 没有短写法的行（余额等）照旧留剩余最少的
    const plain = [
      tierLine(t, { name: "a", utilization: 10, resetsAt: null }, "A"),
      tierLine(t, { name: "b", utilization: 95, resetsAt: null }, "B"),
      tierLine(t, { name: "c", utilization: 60, resetsAt: null }, "C"),
    ];
    expect(keys(cardRows(plain))).toEqual([["b"], ["c"]]);
  });
});

describe("saved limit resets", () => {
  const now = Date.parse("2026-10-04T00:00:00Z");
  const day = 24 * 60 * 60 * 1000;
  const at = (ms: number) => new Date(ms).toISOString();

  it("is hidden when there is no usable reset", () => {
    expect(resetCreditsLine(t, undefined, { now, locale: "en" })).toBeNull();
    expect(
      resetCreditsLine(t, { expiresAt: [] }, { now, locale: "en" }),
    ).toBeNull();
    // 查询之后才过期的也不算
    expect(
      resetCreditsLine(
        t,
        { expiresAt: [at(now - 1000)] },
        { now, locale: "en" },
      ),
    ).toBeNull();
  });

  it("counts what is left and writes the earliest expiry where the bar would be", () => {
    const line = resetCreditsLine(
      t,
      { expiresAt: [at(now - day), at(now + 10 * day), null] },
      { now, locale: "en-US" },
    );
    expect(line).toMatchObject({
      text: "重置剩余 2 次",
      short: "重置 2 次",
      value: "剩余 2 次",
      tone: "normal",
      left: Infinity,
    });
    expect(line?.caption).toMatch(/到期$/);
    expect(
      resetCreditsLine(t, { expiresAt: [null] }, { now, locale: "en" }),
    ).toMatchObject({ caption: "不会过期", tone: "normal" });
  });

  it("lists every expiry once there is more than one, same day grouped", () => {
    // 只有一次：行里写全了，不给明细
    expect(
      resetCreditsLine(
        t,
        { expiresAt: [at(now + 10 * day)] },
        { now, locale: "en" },
      )?.breakdown,
    ).toBeUndefined();

    const soon = now + 2 * day;
    const later = now + 20 * day;
    const breakdown = resetCreditsLine(
      t,
      { expiresAt: [at(soon), at(soon + 60_000), at(later), null] },
      { now, locale: "en-US" },
    )?.breakdown;
    expect(breakdown?.title).toBe("存下的限额重置");
    expect(
      breakdown?.items.map(({ hint, value, tone }) => [hint, value, tone]),
    ).toEqual([
      ["2d00h后", "2 次", "warning"],
      ["20d00h后", "1 次", "normal"],
      [undefined, "1 次", "normal"],
    ]);
    expect(breakdown?.items[2].label).toBe("不会过期");
  });

  it("stands out when the earliest one expires within three days", () => {
    expect(
      resetCreditsLine(
        t,
        { expiresAt: [at(now + 2 * day)] },
        { now, locale: "en" },
      )?.tone,
    ).toBe("warning");
  });

  it("joins the weekly tier on the card's second row", () => {
    const fiveHour = tierLine(
      t,
      { name: "five_hour", utilization: 18, resetsAt: null },
      "5 小时",
      { short: "5 小时" },
    );
    const weekly = tierLine(
      t,
      { name: "seven_day", utilization: 36, resetsAt: null },
      "每周",
      { short: "每周" },
    );
    const resets = resetCreditsLine(
      t,
      { expiresAt: [null] },
      { now, locale: "en" },
    )!;
    const rows = cardRows([fiveHour, weekly, resets]);
    expect(rows.map((row) => row.map((line) => line.key))).toEqual([
      ["five_hour"],
      ["seven_day", "reset_credits"],
    ]);
    // 只有一档时各占一行，写全称
    expect(cardRows([weekly, resets]).map((row) => row[0].text)).toEqual([
      "每周剩余 64%",
      "重置剩余 1 次",
    ]);
  });
});

describe("reset time in hints", () => {
  const now = Date.parse("2026-10-04T10:00:00Z");
  const fiveHour = tierLine(
    t,
    {
      name: "five_hour",
      utilization: 31,
      resetsAt: "2026-10-04T12:30:00Z",
    },
    "5 小时",
  );

  it("counts down from the render time, not when the line was built", () => {
    expect(fiveHour.detail).toBeUndefined();
    expect(lineHint(t, fiveHour, now)).toBe("5 小时 · 2h30m后重置");
    expect(lineHint(t, fiveHour, now + 60 * 60 * 1000)).toBe(
      "5 小时 · 1h30m后重置",
    );
  });

  it("keeps the extra detail in front and falls back to the line itself", () => {
    expect(lineHint(t, { ...fiveHour, detail: "Pro" }, now)).toBe(
      "Pro · 5 小时 · 2h30m后重置",
    );
    // 重置时间已过：只剩这行本身
    expect(lineHint(t, fiveHour, Date.parse("2026-10-05T00:00:00Z"))).toBe(
      "5 小时剩余 69%",
    );
  });
});

describe("Codex Credits balance", () => {
  it("is hidden without a positive balance", () => {
    expect(creditsLine(t, undefined, { locale: "en" })).toBeNull();
    expect(creditsLine(t, null, { locale: "en" })).toBeNull();
    expect(creditsLine(t, 0, { locale: "en" })).toBeNull();
    expect(creditsLine(t, Number.NaN, { locale: "en" })).toBeNull();
  });

  it("counts credits and converts to whole dollars at $0.04 each", () => {
    const line = creditsLine(t, 62500, { locale: "en" })!;
    expect(line.caption).toBe("62,500");
    expect(line.value).toBe("约 $2500");
    expect(line.short).toBe("$2500");
    expect(line.text).toBe("Credits 约 $2500");
    expect(line.left).toBe(Infinity);
    expect(line.tone).toBe("normal");
    expect(creditsLine(t, 1234.5, { locale: "en" })!.short).toBe("$49");
  });

  it("says under a dollar instead of rounding a small balance to zero", () => {
    expect(creditsLine(t, 10, { locale: "en" })!.short).toBe("<$1");
  });
});

describe("shortDate", () => {
  it("compares the year against explicit now instead of wall-clock time", () => {
    const target = new Date(2026, 10, 30, 12).toISOString();
    const sameYearNow = new Date(2026, 10, 12, 12).getTime();
    const nextYearNow = new Date(2027, 0, 2, 12).getTime();

    expect(shortDate(target, "en", sameYearNow)).toBe("Nov 30");
    expect(shortDate(target, "en", nextYearNow)).toBe("Nov 30, 2026");

    const crossYearTarget = new Date(2027, 0, 15, 12).toISOString();
    const resets = resetCreditsLine(
      t,
      { expiresAt: [crossYearTarget] },
      { now: new Date(2026, 11, 20, 12).getTime(), locale: "en" },
    );
    expect(resets?.caption).toBe("Jan 15, 2027到期");
  });
});

describe("live quota line helpers", () => {
  const now = Date.parse("2026-10-04T10:00:00Z");
  const at = (ms: number) => new Date(ms).toISOString();

  it("detects pending ISO timestamps and rejects blank, invalid, or past values", () => {
    expect(hasPendingTimestamp(undefined, now)).toBe(false);
    expect(hasPendingTimestamp(null, now)).toBe(false);
    expect(hasPendingTimestamp("", now)).toBe(false);
    expect(hasPendingTimestamp("   ", now)).toBe(false);
    expect(hasPendingTimestamp("not-a-date", now)).toBe(false);
    expect(hasPendingTimestamp(at(now - 1), now)).toBe(false);
    expect(hasPendingTimestamp(at(now), now)).toBe(false);
    expect(hasPendingTimestamp(at(now + 1), now)).toBe(true);
    expect(hasPendingTimestamp(`  ${at(now + 1000)}  `, now)).toBe(true);
  });

  it("tracks live status for resetsAt, timed reset credits, non-expiring credits, and infinite relative lines", () => {
    const staticLine = tierLine(
      t,
      { name: "five_hour", utilization: 20, resetsAt: null },
      "5 小时",
    );
    expect(hasLiveQuotaLine(staticLine, now)).toBe(false);

    const timedTier = tierLine(
      t,
      { name: "five_hour", utilization: 20, resetsAt: at(now + 60_000) },
      "5 小时",
    );
    expect(hasLiveQuotaLine(timedTier, now)).toBe(true);
    expect(hasLiveQuotaLine(timedTier, now + 60_000)).toBe(false);

    const noExpiryOnly = resetCreditsLine(
      t,
      { expiresAt: [null] },
      { now, locale: "en" },
    )!;
    expect(noExpiryOnly.live).toBeUndefined();
    expect(hasLiveQuotaLine(noExpiryOnly, now)).toBe(false);

    const mixedResets = resetCreditsLine(
      t,
      { expiresAt: [at(now + 60_000), at(now + 120_000), null] },
      { now, locale: "en" },
    )!;
    expect(mixedResets.live).toMatchObject({
      kind: "reset_credits",
      since: now,
      locale: "en",
    });
    expect(hasLiveQuotaLine(mixedResets, now)).toBe(true);
    expect(hasLiveQuotaLine(mixedResets, now + 60_000)).toBe(true);
    expect(hasLiveQuotaLine(mixedResets, now + 120_000)).toBe(false);

    // A staleFallback credit expiry line stays live indefinitely, while timed-only stops after expiry.
    expect(
      hasLiveQuotaLine(
        {
          live: {
            kind: "credit_expiry",
            expiryKey: "workbuddy_expiry",
            expiries: [],
            staleFallback: { key: "workbuddy_stale", queriedAt: now },
          },
        },
        now,
      ),
    ).toBe(true);
    expect(
      hasLiveQuotaLine(
        {
          live: {
            kind: "credit_expiry",
            expiryKey: "workbuddy_expiry",
            expiries: [{ credits: 100, expiresAt: 1e16 }],
          },
        },
        now,
      ),
    ).toBe(false);

    // Pending resetsAt is still honored even if live is already expired.
    expect(
      hasLiveQuotaLine(
        {
          resetsAt: at(now + 60_000),
          live: {
            kind: "reset_credits",
            expiresAt: [at(now - 1000)],
          },
        },
        now,
      ),
    ).toBe(true);
  });

  it("resolves pure-data live resetCreditsLine forward in time without rewinding past since and survives JSON round-trip", () => {
    const firstExpiry = now + 60_000;
    const secondExpiry = now + 5 * 24 * 60 * 60 * 1000;
    const line = resetCreditsLine(
      t,
      {
        expiresAt: [at(now - 1000), at(firstExpiry), at(secondExpiry)],
      },
      { now, locale: "en" },
    )!;
    expect(line.text).toBe("重置剩余 2 次");
    expect(line.tone).toBe("warning");
    expect(line.breakdown?.items).toHaveLength(2);

    // Pure-data guarantee: QuotaLine survives JSON serialization with no closures lost.
    const serialized = JSON.parse(JSON.stringify(line));
    expect(serialized.live).toEqual(line.live);

    // Monotonic guard: passing an earlier tick in the same locale does not resurrect now - 1000.
    const rewound = resolveQuotaLine(t, line, now - 5_000, "en")!;
    expect(rewound).toBe(line);
    expect(rewound.text).toBe("重置剩余 2 次");

    // Switching locale triggers immediate recomputation at max(now, since) without rewinding.
    const switchedLocale = resolveQuotaLine(t, serialized, now - 5_000, "zh")!;
    expect(switchedLocale.text).toBe("重置剩余 2 次");
    expect(switchedLocale.caption).toContain("10月4日");

    // Advancing past firstExpiry drops it, resets tone to normal, and collapses breakdown.
    const afterFirst = resolveQuotaLine(t, serialized, firstExpiry, "en")!;
    expect(afterFirst.text).toBe("重置剩余 1 次");
    expect(afterFirst.tone).toBe("normal");
    expect(afterFirst.breakdown).toBeUndefined();

    // Advancing past all expiries removes the line completely.
    expect(resolveQuotaLine(t, serialized, secondExpiry, "en")).toBeNull();
  });

  it("sorts unsorted and malformed resetCredits expiresAt so earliest finite expiry drives tone and caption", () => {
    const soon = now + 2 * 24 * 60 * 60 * 1000;
    const later = now + 10 * 24 * 60 * 60 * 1000;
    const line = resetCreditsLine(
      t,
      {
        expiresAt: [null, at(later), "invalid", at(soon)],
      },
      { now, locale: "en" },
    )!;

    expect(line.tone).toBe("warning");
    expect(line.caption).toBe("Oct 6到期");
    expect(
      line.breakdown?.items.map((item) => [item.label, item.value]),
    ).toEqual([
      ["Oct 6", "1 次"],
      ["Oct 14", "1 次"],
      ["不会过期", "2 次"],
    ]);
  });
});

describe("percentage spelling per language", () => {
  // 上色靠在句子里找 emphasis：德语「88 %」、土耳其语「%88」，写法对不上就会整句变色
  it.each(
    Object.entries({
      de,
      en,
      ja,
      ko,
      "pt-BR": ptBR,
      ru,
      tr,
      "zh-TW": zhTW,
      zh,
    }),
  )("%s: every sentence contains the colored percentage", (lng, messages) => {
    const i18n = i18next.createInstance();
    void i18n.init({
      lng,
      resources: { [lng]: { translation: messages } },
      interpolation: { escapeValue: false },
      initImmediate: false,
    });
    const tier = { name: "five_hour", utilization: 12, resetsAt: null };
    for (const display of ["left", "used"] as const) {
      for (const compact of [false, true]) {
        const line = tierLine(i18n.t, tier, "Fable 5", {
          short: "Fable 5",
          display,
          compact,
        });
        const shown = display === "left" ? "88" : "12";
        expect(line.emphasis).toMatch(new RegExp(`^%?${shown} ?%?$`));
        expect(line.text).toContain(line.emphasis);
        expect(line.value).toContain(line.emphasis);
        expect(line.short).toContain(line.emphasis);
      }
    }
  });
});
