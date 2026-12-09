import { describe, expect, it } from "vitest";
import type {
  QuotaCardView,
  QuotaEntrySummary,
  QuotaPresentation,
  QuotaSourceSummary,
} from "@/lib/api/subscription";
import { formatQuotaDiagnostics, maskQuotaId } from "@/lib/quotaDiagnostics";
import { quotaPresentation, tierViewLine } from "../utils/quotaView";

describe("quota diagnostics", () => {
  it("keeps only the ends of an id, and less of a shorter one", () => {
    const cases: [string, string][] = [
      // 16 位及以上：前后各 4 位
      ["user-1234567890abcdef", "user…cdef"],
      ["1234567890123456", "1234…3456"],
      // 12–15 位：前后各 2 位
      ["123456789012345", "12…45"],
      ["123456789012", "12…12"],
      // 更短的只留开头 2 位
      ["12345678901", "12…"],
      ["default", "de…"],
      ["abc", "ab…"],
      // 两位以内的整个不露
      ["ab", "…"],
      ["", "…"],
    ];
    for (const [id, masked] of cases) {
      expect(maskQuotaId(id), id).toBe(masked);
    }
  });

  it("shows only the first letter and the top-level domain of an email-like id", () => {
    const cases: [string, string][] = [
      ["alice@example.com", "a***@***.com"],
      ["a@b.io", "a***@***.io"],
      ["first.last+tag@mail.corp.example.co.uk", "f***@***.uk"],
      // 没有顶级域、没有本地部分也不露别的
      ["bob@localhost", "b***@***"],
      ["@example.com", "***@***.com"],
      // 有多个 @ 时按最后一个切
      ["weird@name@example.org", "w***@***.org"],
    ];
    for (const [id, masked] of cases) {
      expect(maskQuotaId(id), id).toBe(masked);
    }
    for (const [id, masked] of cases) {
      const local = id.slice(1, id.lastIndexOf("@"));
      if (local.length > 2) expect(masked).not.toContain(local);
      expect(masked).not.toContain("example");
    }
  });

  it("lists each snapshot's key, shape, outcome, times and failure kind", () => {
    const entries: QuotaEntrySummary[] = [
      {
        key: {
          kind: "provider",
          app: "claude",
          providerId: "relay-provider-0001",
        },
        shape: "script",
        success: false,
        lastSuccessAt: null,
        lastAttemptAt: Date.UTC(2026, 10, 30, 8, 0, 0),
        failure: "transient",
        shown: false,
      },
      {
        key: {
          kind: "account",
          service: "codex",
          accountId: "alice@example.com",
        },
        shape: "subscription",
        success: true,
        lastSuccessAt: Date.UTC(2026, 10, 30, 7, 0, 0),
        lastAttemptAt: Date.UTC(2026, 10, 30, 7, 0, 0),
        failure: null,
        shown: true,
      },
      {
        key: { kind: "clientLogin", app: "gemini" },
        shape: "subscription",
        success: true,
        lastSuccessAt: 0,
        lastAttemptAt: 0,
        failure: null,
        shown: true,
      },
    ];
    const sources: QuotaSourceSummary[] = [
      {
        app: "claude",
        providerId: "relay-provider-0001",
        key: {
          kind: "provider",
          app: "claude",
          providerId: "relay-provider-0001",
        },
        displayKind: "script",
        officialApi: false,
      },
      {
        app: "codex",
        providerId: "codex-official-card",
        key: {
          kind: "account",
          service: "codex",
          accountId: "alice@example.com",
        },
        displayKind: "codexAccount",
        officialApi: true,
      },
      // 额度属于授权中心的账号、但还定不出是哪个号
      {
        app: "workbuddy",
        providerId: "wb",
        key: null,
        displayKind: "workbuddy",
        officialApi: true,
      },
    ];

    const text = formatQuotaDiagnostics(
      { manualOnly: true, entries, sources },
      Date.UTC(2026, 10, 30, 9),
    );
    expect(text.split("\n")).toEqual([
      "CC Switch quota snapshots: 3 @ 2026-11-30T09:00:00.000Z",
      "manual-only: on",
      "account service=codex id=a***@***.com | shape=subscription | ok | shown=yes | lastSuccess=2026-11-30T07:00:00.000Z | lastAttempt=2026-11-30T07:00:00.000Z | failure=-",
      "clientLogin app=gemini | shape=subscription | ok | shown=yes | lastSuccess=1970-01-01T00:00:00.000Z | lastAttempt=1970-01-01T00:00:00.000Z | failure=-",
      "provider app=claude id=rela…0001 | shape=script | failed | shown=no | lastSuccess=- | lastAttempt=2026-11-30T08:00:00.000Z | failure=transient",
      "quota sources: 3",
      "card app=claude id=rela…0001 | display=script | official=no | key=provider app=claude id=rela…0001",
      "card app=codex id=code…card | display=codexAccount | official=yes | key=account service=codex id=a***@***.com",
      "card app=workbuddy id=… | display=workbuddy | official=yes | key=-",
    ]);
    // 账号、供应商的完整 id 不出现在复制出去的文字里
    expect(text).not.toContain("alice");
    expect(text).not.toContain("example");
    expect(text).not.toContain("relay-provider-0001");
    expect(text).not.toContain("codex-official-card");
  });

  it("appends each card's presentation model without values, plan names or error text", () => {
    const source: QuotaSourceSummary = {
      app: "claude",
      providerId: "relay-provider-0001",
      key: { kind: "clientLogin", app: "claude" },
      displayKind: "clientLogin",
      officialApi: true,
    };
    const view: QuotaPresentation = quotaPresentation(
      [
        tierViewLine("five_hour", 12),
        tierViewLine("seven_day_opus", 20, { groupWorst: false }),
        tierViewLine("seven_day", 95, { resetsAt: "2026-12-03T00:00:00Z" }),
        {
          ...tierViewLine("five_hour", 0),
          subject: { kind: "plan", planName: "Secret Plan" },
          value: { kind: "balance", remaining: -3.21, unit: "CNY" },
          almostOut: false,
          usedUp: true,
        },
      ],
      {
        failure: { kind: "transient", message: "token sk-leaky timed out" },
        planName: "Max 20x",
        queriedAt: Date.UTC(2026, 10, 30, 7),
        lastSuccessAt: Date.UTC(2026, 10, 30, 7),
        lastAttemptAt: Date.UTC(2026, 10, 30, 8),
        stale: true,
      },
    );
    const failed: QuotaPresentation = {
      ...view,
      status: "failed",
      lines: [],
      failure: { kind: "loginExpired", message: null },
      queriedAt: null,
      stale: false,
    };
    const views: (QuotaCardView | null)[] = [
      { source, view },
      { source, view: failed },
      { source, view: null },
      null,
    ];
    const text = formatQuotaDiagnostics(
      {
        manualOnly: false,
        entries: [],
        sources: views.map(() => source),
        views,
      },
      0,
    );
    const card =
      "card app=claude id=rela…0001 | display=clientLogin | official=yes | key=clientLogin app=claude";
    expect(text.split("\n").slice(3)).toEqual([
      `${card} | view=failed | lines=- | stale=no | failure=loginExpired | queriedAt=-`,
      `${card} | view=lines | lines=tier:five_hour/percent,tier:seven_day_opus/percent[notWorst],tier:seven_day/percent[almostOut],plan/balance[usedUp] | stale=yes | failure=transient | queriedAt=2026-11-30T07:00:00.000Z`,
      `${card} | view=none`,
      `${card} | view=unreadable`,
    ]);
    for (const hidden of ["Secret", "Max 20x", "sk-leaky", "3.21", "88"]) {
      expect(text, hidden).not.toContain(hidden);
    }
  });

  it("still says so when the store is empty", () => {
    expect(
      formatQuotaDiagnostics(
        { manualOnly: false, entries: [], sources: [] },
        0,
      ),
    ).toBe(
      [
        "CC Switch quota snapshots: 0 @ 1970-01-01T00:00:00.000Z",
        "manual-only: off",
        "quota sources: 0",
      ].join("\n"),
    );
  });
});
