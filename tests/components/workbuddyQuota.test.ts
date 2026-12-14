import { describe, expect, it } from "vitest";
import type { TFunction } from "i18next";
import type { CodebuddyQuota, WorkBuddyQuota } from "@/lib/api/auth";
import {
  hasPendingCreditExpiry,
  workbuddyCardLines,
} from "@/components/providers/workbuddyQuota";
import {
  codebuddyQuotaState,
  workbuddyQuotaState,
} from "@/components/settings/auth/AccountQuota";

const t = ((key: string, options?: Record<string, unknown>) =>
  options && Object.keys(options).length
    ? `${key}:${JSON.stringify(options)}`
    : key) as unknown as TFunction;

const snapshot = {
  planName: "体验版",
  isPaid: false,
  total: 1500,
  remaining: 300,
  used: 1200,
  queriedAt: 1_000_000,
};
const quota = (patch: Partial<WorkBuddyQuota> = {}): WorkBuddyQuota => ({
  snapshot,
  current: true,
  unavailable: null,
  error: null,
  ...patch,
});

describe("workbuddyCardLines", () => {
  it("shows remaining / total credits with a bar tone from the share left", () => {
    const [line, ...rest] = workbuddyCardLines(t, quota(), "en", "left")!;
    expect(rest).toEqual([]);
    expect(line.text).toBe(
      'workbuddy.quota.leftOf:{"remaining":"300","total":"1,500"}',
    );
    expect(line.left).toBe(20);
    expect(line.detail).toContain("体验版");
  });

  it("shows an unlimited enterprise quota by what is used, not as used up", () => {
    const [line] = workbuddyCardLines(
      t,
      quota({
        snapshot: {
          ...snapshot,
          planName: null,
          total: 0,
          remaining: 0,
          used: 12.5,
          unlimited: true,
        },
      }),
      "en",
      "left",
    )!;
    expect(line.text).toBe('workbuddy.quota.unlimitedUsed:{"used":"12.5"}');
    expect(line.value).toBe("workbuddy.quota.unlimited");
    expect(line.left).toBe(Infinity);
    expect(line.text).not.toContain("usedUp");
  });

  it("writes what is used when the quota display says so", () => {
    const [line] = workbuddyCardLines(t, quota(), "en", "used")!;
    expect(line.text).toBe(
      'workbuddy.quota.usedOf:{"used":"1,200","total":"1,500"}',
    );
    expect(line.bar).toBe(80);
  });

  it("adds when the last result was taken while WorkBuddy is not running", () => {
    const lines = workbuddyCardLines(
      t,
      quota({ unavailable: "not_running" }),
      "en",
      "left",
      1_000_000 + 2 * 3600_000,
    )!;
    expect(lines.map((line) => line.key)).toEqual([
      "workbuddy_credits",
      "workbuddy_stale",
    ]);
    expect(lines[0].detail).toContain("workbuddy.quota.staleNotRunning");
    expect(lines[1].text).toContain("quota.updatedAt");
  });

  it("shows muted notes when nothing was ever queried for not_running or not_current, and hides not_signed_in", () => {
    expect(
      workbuddyCardLines(
        t,
        quota({ snapshot: null, unavailable: "not_running" }),
        "en",
      )?.[0],
    ).toMatchObject({
      key: "workbuddy_not_running",
      tone: "muted",
      text: "workbuddy.quota.openToQuery",
    });
    expect(
      workbuddyCardLines(
        t,
        quota({ snapshot: null, current: false, unavailable: "not_current" }),
        "en",
      )?.[0],
    ).toMatchObject({
      key: "workbuddy_not_current",
      tone: "muted",
      text: 'workbuddy.quota.notCurrent:{"defaultValue":"切到这个号后才能查额度"}',
    });
    expect(
      workbuddyCardLines(
        t,
        quota({ snapshot: null, unavailable: "not_signed_in" }),
        "en",
      ),
    ).toBeNull();
  });

  it("returns muted notes from workbuddyQuotaState for not_current and not_running without snapshot", () => {
    expect(
      workbuddyQuotaState(
        t,
        quota({ snapshot: null, current: false, unavailable: "not_current" }),
        false,
        "en",
      ),
    ).toEqual({
      kind: "note",
      text: 'workbuddy.quota.notCurrent:{"defaultValue":"切到这个号后才能查额度"}',
    });
    expect(
      workbuddyQuotaState(
        t,
        quota({ snapshot: null, current: true, unavailable: "not_running" }),
        false,
        "en",
      ),
    ).toEqual({
      kind: "note",
      text: "workbuddy.quota.openToQuery",
    });
  });

  it("falls back to a failure line without a previous result", () => {
    const lines = workbuddyCardLines(
      t,
      quota({ snapshot: null, unavailable: "failed", error: null }),
      "en",
    )!;
    expect(lines[0].text).toBe("quota.failed");
    expect(lines[1].text).toBe("workbuddy.quota.unavailable");
  });
});

describe("workbuddyQuotaState", () => {
  it("labels the row with the plan name", () => {
    const state = workbuddyQuotaState(t, quota(), false, "en");
    expect(state).toMatchObject({
      kind: "rows",
      rows: [{ label: "体验版", line: { value: "300" } }],
    });
  });

  it("says used up when no credits are left", () => {
    const state = workbuddyQuotaState(
      t,
      quota({ snapshot: { ...snapshot, remaining: 0, used: 1500 } }),
      false,
      "en",
    );
    expect(state).toMatchObject({
      kind: "rows",
      rows: [{ line: { value: "quota.usedUp", tone: "danger" } }],
    });
  });

  it("reports a failed query without a previous result", () => {
    expect(
      workbuddyQuotaState(
        t,
        quota({ snapshot: null, unavailable: "failed", error: "boom" }),
        false,
        "en",
      ),
    ).toEqual({ kind: "failed", reason: "boom" });
    expect(workbuddyQuotaState(t, undefined, true, "en")).toEqual({
      kind: "loading",
    });
  });
});

describe("workbuddyExpiryLine", () => {
  const DAY = 24 * 3600_000;
  // 本地时间中午：显示日期按本机时区算，测试不随时区变
  const now = new Date(2026, 10, 12, 12).getTime();
  // 后端按到期先后排好；同一天的合并，过期的（缓存里留下的）不算
  const expiries = [
    { credits: 50, expiresAt: now - DAY },
    { credits: 496.52, expiresAt: now + 18 * DAY },
    { credits: 3.48, expiresAt: now + 18 * DAY + 60_000 },
    { credits: 1500, expiresAt: now + 30 * DAY },
    { credits: 120, expiresAt: null },
  ];
  const withExpiries = (
    list: typeof expiries | undefined,
    patch: Partial<WorkBuddyQuota> = {},
  ) => quota({ snapshot: { ...snapshot, expiries: list }, ...patch });

  it("writes the earliest date as the second card line and lists every date", () => {
    const lines = workbuddyCardLines(
      t,
      withExpiries(expiries),
      "en",
      "left",
      now,
    )!;
    expect(lines.map((line) => line.key)).toEqual([
      "workbuddy_credits",
      "workbuddy_expiry",
    ]);
    const expiry = lines[1];
    expect(expiry.text).toBe(
      'workbuddy.quota.expiresOn:{"credits":"500","date":"Nov 30"}',
    );
    expect(expiry.tone).toBe("plain");
    expect(
      expiry.breakdown?.items.map((item) => [item.label, item.value]),
    ).toEqual([
      ["Nov 30", "500"],
      ["Dec 12", "1,500"],
      ["workbuddy.quota.noExpiry", "120"],
    ]);
  });

  it("turns orange within three days and then beats the stale note", () => {
    const soon = [{ credits: 10, expiresAt: now + 2 * DAY }];
    const lines = workbuddyCardLines(
      t,
      withExpiries(soon, { unavailable: "not_running" }),
      "en",
      "left",
      now,
    )!;
    expect(lines[1].key).toBe("workbuddy_expiry");
    expect(lines[1].tone).toBe("warning");
    expect(lines[1].breakdown).toBeUndefined();
  });

  it("keeps the stale note when nothing expires soon, and shows nothing without dates", () => {
    const stale = workbuddyCardLines(
      t,
      withExpiries(expiries, { unavailable: "not_running" }),
      "en",
      "left",
      now,
    )!;
    expect(stale[1].key).toBe("workbuddy_stale");
    for (const list of [undefined, [], [{ credits: 5, expiresAt: null }]]) {
      const lines = workbuddyCardLines(
        t,
        withExpiries(list),
        "en",
        "left",
        now,
      )!;
      expect(lines.map((line) => line.key)).toEqual(["workbuddy_credits"]);
    }
  });

  it("adds an expiry row in the auth center and drops it once expired", () => {
    const state = workbuddyQuotaState(
      t,
      withExpiries(expiries),
      false,
      "en",
      "left",
      true,
      now,
    );
    expect(
      state?.kind === "rows" && state.rows.map((row) => row.label),
    ).toEqual(["体验版", "workbuddy.quota.expiry"]);

    const atBoundary = workbuddyQuotaState(
      t,
      withExpiries(expiries),
      false,
      "en",
      "left",
      true,
      now + 30 * DAY,
    );
    expect(
      atBoundary?.kind === "rows" && atBoundary.rows.map((row) => row.label),
    ).toEqual(["体验版"]);
  });

  it("propagates explicit now to codebuddyQuotaState expiry rows", () => {
    const codebuddy = (
      patch: Partial<CodebuddyQuota> = {},
    ): CodebuddyQuota => ({
      credentialStatus: "valid",
      success: true,
      planName: "Pro",
      isPaid: true,
      enterprise: false,
      unlimited: false,
      total: 2000,
      remaining: 1500,
      used: 500,
      expiries,
      error: null,
      queriedAt: now,
      ...patch,
    });

    const beforeExpiry = codebuddyQuotaState(
      t,
      codebuddy(),
      false,
      "en",
      "left",
      { planInLabel: false, now },
    );
    expect(
      beforeExpiry?.kind === "rows" &&
        beforeExpiry.rows.map((row) => [row.label, row.line.tone]),
    ).toEqual([
      ['authCenter.codebuddy.quota.credits:{"defaultValue":"积分"}', "normal"],
      ["workbuddy.quota.expiry", "plain"],
    ]);

    const expiringSoon = codebuddyQuotaState(
      t,
      codebuddy({ expiries: [{ credits: 100, expiresAt: now + 2 * DAY }] }),
      false,
      "en",
      "left",
      { now },
    );
    expect(
      expiringSoon?.kind === "rows" && expiringSoon.rows[1]?.line.tone,
    ).toBe("warning");

    const afterExpiry = codebuddyQuotaState(
      t,
      codebuddy(),
      false,
      "en",
      "left",
      { now: now + 30 * DAY },
    );
    expect(
      afterExpiry?.kind === "rows" && afterExpiry.rows.map((row) => row.label),
    ).toEqual(["Pro"]);

    const unlimited = codebuddyQuotaState(
      t,
      codebuddy({ unlimited: true }),
      false,
      "en",
      "left",
      { now },
    );
    expect(
      unlimited?.kind === "rows" && unlimited.rows.map((row) => row.label),
    ).toEqual(["Pro"]);
  });

  it("detects pending timed credit expiries accurately", () => {
    expect(hasPendingCreditExpiry(undefined, now)).toBe(false);
    expect(hasPendingCreditExpiry(null, now)).toBe(false);
    expect(hasPendingCreditExpiry([], now)).toBe(false);
    expect(
      hasPendingCreditExpiry([{ credits: 120, expiresAt: null }], now),
    ).toBe(false);
    expect(
      hasPendingCreditExpiry([{ credits: 120, expiresAt: Number.NaN }], now),
    ).toBe(false);
    expect(hasPendingCreditExpiry([{ credits: 50, expiresAt: now }], now)).toBe(
      false,
    );
    expect(
      hasPendingCreditExpiry([{ credits: 50, expiresAt: now - DAY }], now),
    ).toBe(false);
    expect(hasPendingCreditExpiry(expiries, now)).toBe(true);
    expect(hasPendingCreditExpiry(expiries, now + 30 * DAY)).toBe(false);
  });

  it("ignores non-finite and out-of-range expiry timestamps instead of throwing", () => {
    expect(
      hasPendingCreditExpiry([{ credits: 50, expiresAt: 1e16 }], now),
    ).toBe(false);
    const lines = workbuddyCardLines(
      t,
      withExpiries([
        { credits: 50, expiresAt: Number.NaN },
        { credits: 75, expiresAt: 1e16 },
        { credits: 300, expiresAt: now + 18 * DAY },
      ]),
      "en",
      "left",
      now,
    )!;
    expect(lines.map((line) => line.key)).toEqual([
      "workbuddy_credits",
      "workbuddy_expiry",
    ]);
    expect(lines[1].text).toBe(
      'workbuddy.quota.expiresOn:{"credits":"300","date":"Nov 30"}',
    );
  });

  it("sorts unsorted credit expiries, merges non-adjacent same-day entries, and emits pure serializable data", () => {
    const lines = workbuddyCardLines(
      t,
      withExpiries([
        { credits: 120, expiresAt: null },
        { credits: 500, expiresAt: now + 30 * DAY },
        { credits: 200, expiresAt: now + 2 * DAY },
        { credits: 100, expiresAt: now + 2 * DAY + 60_000 },
      ]),
      "en",
      "left",
      now,
    )!;
    expect(lines[1].key).toBe("workbuddy_expiry");
    expect(lines[1].tone).toBe("warning");
    expect(lines[1].text).toBe(
      'workbuddy.quota.expiresOn:{"credits":"300","date":"Nov 14"}',
    );
    expect(
      lines[1].breakdown?.items.map((item) => [item.key, item.value]),
    ).toEqual([
      ["Nov 14", "300"],
      ["Dec 12", "500"],
      ["no_expiry", "120"],
    ]);
    expect(JSON.parse(JSON.stringify(lines[1])).live).toEqual(lines[1].live);
  });
});
