import {
  afterAll,
  afterEach,
  beforeAll,
  beforeEach,
  describe,
  expect,
  it,
  vi,
} from "vitest";
import type { TFunction } from "i18next";
import { workbuddyPresentationView } from "@/components/quota/creditsViews";
import type { QuotaDisplay, QuotaLine } from "@/components/quota/quotaRules";
import type { QuotaView } from "@/components/quota/quotaView";
import { quotaViewOfRaw } from "../utils/quotaRawCases";

// WorkBuddy 给的结果（上一次查到的套餐积分、这次为什么没查成）怎么读成积分行和到期明细是
// 后端算的（`view.rs` 的 `Credits::lines`）；这里照旧写 WorkBuddy 回了什么，看界面拿着后端
// 给的模型画成什么。

const t = ((key: string, options?: Record<string, unknown>) =>
  options && Object.keys(options).length
    ? `${key}:${JSON.stringify(options)}`
    : key) as unknown as TFunction;

/** WorkBuddy 账号额度的原始结果（同后端 `WorkBuddyQuota`） */
interface WorkBuddyQuota {
  snapshot: {
    planName?: string | null;
    isPaid: boolean;
    total: number;
    remaining: number;
    used: number;
    unlimited?: boolean;
    queriedAt: number;
    expiries?: { credits: number; expiresAt: number | null }[] | null;
  } | null;
  current: boolean;
  unavailable:
    | "not_running"
    | "not_current"
    | "not_signed_in"
    | "failed"
    | null;
  error: string | null;
}

/** 卡片右侧画成的各行；不显示为 null */
function workbuddyCardLines(
  _t: TFunction,
  quota: WorkBuddyQuota,
  locale: string,
  display: QuotaDisplay = "left",
  now = Date.now(),
): QuotaLine[] | null {
  const view = workbuddyPresentationView(
    { t, locale, display, surface: "card" },
    quotaViewOfRaw("workbuddy", quota),
    now,
  );
  return view?.kind === "rows" ? view.rows.map((row) => row.line) : null;
}

/** 授权中心账号行画成什么 */
function workbuddyAccountView(
  _t: TFunction,
  quota: WorkBuddyQuota,
  locale: string,
  now = Date.now(),
): QuotaView {
  return workbuddyPresentationView(
    { t, locale, display: "left", surface: "account" },
    quotaViewOfRaw("workbuddy", quota),
    now,
  );
}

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

  it("asks to open WorkBuddy when nothing was ever queried, and hides other accounts", () => {
    expect(
      workbuddyCardLines(
        t,
        quota({ snapshot: null, unavailable: "not_running" }),
        "en",
      )?.[0].text,
    ).toBe("workbuddy.quota.openToQuery");
    expect(
      workbuddyCardLines(
        t,
        quota({ snapshot: null, current: false, unavailable: "not_current" }),
        "en",
      ),
    ).toBeNull();
    expect(
      workbuddyCardLines(
        t,
        quota({ snapshot: null, unavailable: "not_signed_in" }),
        "en",
      ),
    ).toBeNull();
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

describe("workbuddyAccountView", () => {
  it("labels the row with the plan name", () => {
    const state = workbuddyAccountView(t, quota(), "en");
    expect(state).toMatchObject({
      kind: "rows",
      rows: [{ label: "体验版", line: { value: "300" } }],
    });
  });

  it("says used up when no credits are left", () => {
    const state = workbuddyAccountView(
      t,
      quota({ snapshot: { ...snapshot, remaining: 0, used: 1500 } }),
      "en",
    );
    expect(state).toMatchObject({
      kind: "rows",
      rows: [{ line: { value: "quota.usedUp", tone: "danger" } }],
    });
  });

  it("reports a failed query without a previous result", () => {
    expect(
      workbuddyAccountView(
        t,
        quota({ snapshot: null, unavailable: "failed", error: "boom" }),
        "en",
      ),
    ).toEqual({ kind: "failed", reason: "boom" });
  });
});

describe("workbuddyExpiryLine", () => {
  const DAY = 24 * 3600_000;
  // 到期时间用很远的将来（积分到没到期，后端生成夹具时就筛过一遍）；日期写成本地日期，
  // 所以固定时区，并把「现在」停在这一刻（同一年的日期不写年份）
  const now = Date.UTC(2098, 10, 12, 12);
  const timezone = process.env.TZ;
  beforeAll(() => {
    process.env.TZ = "UTC";
  });
  afterAll(() => {
    if (timezone === undefined) delete process.env.TZ;
    else process.env.TZ = timezone;
  });
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(now);
  });
  afterEach(() => {
    vi.useRealTimers();
  });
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

  it("adds an expiry row in the auth center", () => {
    const state = workbuddyAccountView(t, withExpiries(expiries), "en", now);
    expect(
      state?.kind === "rows" && state.rows.map((row) => row.label),
    ).toEqual(["体验版", "workbuddy.quota.expiry"]);
  });
});
