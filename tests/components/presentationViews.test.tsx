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
import { render, screen } from "@testing-library/react";
import { QueryClient } from "@tanstack/react-query";
import { QuotaFooterView } from "@/components/quota/QuotaFooter";
import {
  copilotPresentationView,
  isPastShownUntil,
  scriptPresentationView,
  subscriptionPresentationView,
} from "@/components/quota/presentationViews";
import {
  codebuddyPresentationView,
  workbuddyPresentationView,
} from "@/components/quota/creditsViews";
import { runCardQuotaTest } from "@/components/quota/quotaRegistry";
import type {
  QuotaSurface,
  QuotaView,
  QuotaViewContext,
} from "@/components/quota/quotaView";
import type { QuotaDisplay, QuotaLine } from "@/components/quota/quotaRules";
import {
  subscriptionApi,
  type QuotaPresentation,
} from "@/lib/api/subscription";
import {
  quotaPresentation,
  quotaViewScenario,
  tierViewLine,
  type QuotaViewScenarioName,
} from "../utils/quotaView";
import { keyedT as t, quotaViewText } from "../utils/quotaViewText";
import backend from "../config/backendConstants.json";
import { createInstance, type TFunction } from "i18next";
import zh from "@/i18n/locales/zh.json";
import en from "@/i18n/locales/en.json";

const ctx = (
  surface: QuotaSurface,
  display: QuotaDisplay = "left",
  planInLabel?: boolean,
): QuotaViewContext => ({ t, locale: "zh", display, surface, planInLabel });

const SCENARIOS = Object.keys(
  backend.quotaViewScenarios,
) as QuotaViewScenarioName[];
const SURFACES: QuotaSurface[] = ["card", "expanded", "account"];
const DISPLAYS: QuotaDisplay[] = ["left", "used"];

type Formatter = (ctx: QuotaViewContext, view: QuotaPresentation) => QuotaView;

/** 订阅额度在登记表里的几种写法：账号由 CC Switch 自管的、有 CLI 命令可跑的、Kimi */
const SUBSCRIPTION: Record<string, Formatter> = {
  managed: (c, view) => subscriptionPresentationView(c, view),
  claude: (c, view) =>
    subscriptionPresentationView(c, view, { expiredHintTool: "claude" }),
  kimi: (c, view) =>
    subscriptionPresentationView(c, view, {
      expiredHintTool: "kimi",
      emptyText: c.t("kimi.oauth.noSubscription"),
    }),
};

/** 这份样本是哪种额度的，就按哪种额度的排版函数画 */
function formattersOf(name: string): Record<string, Formatter> {
  if (name.startsWith("script")) {
    return {
      script: (c, view) => scriptPresentationView(c, view),
      // Coding Plan 模板：每一条都按百分比给时按档画
      "script, coding plan template": (c, view) =>
        scriptPresentationView(c, view, { tiered: true }),
    };
  }
  if (name.startsWith("copilot")) return { copilot: copilotPresentationView };
  if (name.startsWith("codebuddy")) {
    return { codebuddy: codebuddyPresentationView };
  }
  if (name.startsWith("workbuddy")) {
    return {
      workbuddy: workbuddyPresentationView,
      // 授权中心把套餐放在账号第二行，行标签只写「积分」
      "workbuddy, plan not in the label": (c, view) =>
        workbuddyPresentationView({ ...c, planInLabel: false }, view),
    };
  }
  return SUBSCRIPTION;
}

/**
 * 平时；最早那笔积分、那次重置一天后到期（三天内到期要标出来）。样本里的时刻和这两个时刻
 * 都在 UTC 正午前后：写成本地日期时，换个时区跑也是同一天。
 */
const NOWS = {
  usual: Date.parse("2098-06-01T12:00:00Z"),
  "a day before the first expiry": Date.parse("2098-12-31T12:00:00Z"),
};

// 主窗口把展示模型画成什么，按排版规则逐条断言（下面「quota drawn from the backend's
// presentation」）：输入是后端生成的样本（`backendConstants.json` 的 `quotaViewScenarios`），
// 文案用带键名的 `t`（记的是「哪个文案键、带什么参数」，换文案不用改断言）。期望值是迁移时
// 对着原来吃原始结果的转行函数逐项核对过的那份整版快照里摘出来的。
//
// 这里另挑几份有代表性的样本，用真的中英文语言包画一遍：键写错、参数名对不上、语言包里缺了
// 这一条，在带键名的断言里看不出来，在这里看得出来。
describe("the copy a user actually reads", () => {
  const translators: Record<string, TFunction> = {};
  const timezone = process.env.TZ;
  beforeAll(async () => {
    process.env.TZ = "UTC";
    for (const [lng, translation] of Object.entries({ zh, en })) {
      const i18n = createInstance();
      await i18n.init({
        lng,
        resources: { [lng]: { translation } },
        interpolation: { escapeValue: false },
      });
      translators[lng] = i18n.t;
    }
  });
  afterAll(() => {
    if (timezone === undefined) delete process.env.TZ;
    else process.env.TZ = timezone;
  });
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(NOWS.usual);
  });
  afterEach(() => vi.useRealTimers());

  const drawn = (
    lng: "zh" | "en",
    name: QuotaViewScenarioName,
    surface: QuotaSurface = "card",
  ) => {
    const format = Object.values(formattersOf(name))[0];
    return quotaViewText(
      format(
        { t: translators[lng], locale: lng, display: "left", surface },
        quotaViewScenario(name),
      ),
    );
  };

  it("subscription tiers", () => {
    expect(drawn("zh", "claudeTiers")).toMatchInlineSnapshot(
      `"{kind=rows, rows=[{label=5 小时, line={key=five_hour, left=62, bar=62, tone=normal, emphasis=62%, text=5 小时剩余 62%, value=剩余 62%, label=5 小时, resetsAt=2099-01-01T12:00:00Z, short=5 小时 62%, window=0}}; {label=每周, line={key=seven_day, left=36, bar=36, tone=normal, emphasis=36%, text=每周剩余 36%, value=剩余 36%, label=每周, resetsAt=2099-01-01T12:00:00Z, short=每周 36%, window=2}}; {label=每周 Opus, line={key=seven_day_opus, left=19, bar=19, tone=warning, emphasis=19%, text=每周 Opus 剩余 19%, value=剩余 19%, label=每周 Opus, resetsAt=null, short=Opus 19%, window=2}}]}"`,
    );
    expect(drawn("en", "claudeTiers")).toMatchInlineSnapshot(
      `"{kind=rows, rows=[{label=5-hour, line={key=five_hour, left=62, bar=62, tone=normal, emphasis=62%, text=5-hour 62% left, value=62% left, label=5-hour, resetsAt=2099-01-01T12:00:00Z, short=5h 62%, window=0}}; {label=Weekly, line={key=seven_day, left=36, bar=36, tone=normal, emphasis=36%, text=Weekly 36% left, value=36% left, label=Weekly, resetsAt=2099-01-01T12:00:00Z, short=Wk 36%, window=2}}; {label=Weekly Opus, line={key=seven_day_opus, left=19, bar=19, tone=warning, emphasis=19%, text=Weekly Opus 19% left, value=19% left, label=Weekly Opus, resetsAt=null, short=Opus 19%, window=2}}]}"`,
    );
  });

  it("a login that expired, and a failure with the upstream's message", () => {
    expect(drawn("zh", "loginExpired")).toMatchInlineSnapshot(
      `"{kind=failed, reason=登录已过期, expandedReason=请在授权中心重新登录这个账号}"`,
    );
    expect(drawn("en", "loginExpired")).toMatchInlineSnapshot(
      `"{kind=failed, reason=Sign-in expired, expandedReason=Sign in to this account again in Accounts}"`,
    );
    expect(drawn("zh", "failedWithMessage")).toMatchInlineSnapshot(
      `"{kind=failed, reason=boom}"`,
    );
    expect(drawn("en", "failedWithMessage")).toMatchInlineSnapshot(
      `"{kind=failed, reason=boom}"`,
    );
  });

  it("a third-party balance and a Coding Plan", () => {
    expect(drawn("zh", "scriptBalance")).toMatchInlineSnapshot(
      `"{kind=rows, rows=[{label=, line={key=0-, left=Infinity, tone=normal, emphasis=82.10 USD, text=余额 82.10 USD}}], title=套餐用量}"`,
    );
    expect(drawn("en", "scriptBalance")).toMatchInlineSnapshot(
      `"{kind=rows, rows=[{label=, line={key=0-, left=Infinity, tone=normal, emphasis=82.10 USD, text=Balance 82.10 USD}}], title=Plan usage}"`,
    );
    expect(drawn("zh", "scriptTokenPlan", "expanded")).toMatchInlineSnapshot(
      `"{kind=rows, rows=[{label=five_hour, line={key=0-five_hour, left=62, tone=normal, emphasis=62.00 %, text=余额 62.00 %, detail=five_hour · 总： 100.00 % · 已使用： 38.00 % · 2099-01-01T12:00:00Z, value=余额 62.00 %}, note=2099-01-01T12:00:00Z}; {label=weekly_limit, line={key=1-weekly_limit, left=5, tone=normal, emphasis=5.00 %, text=余额 5.00 %, detail=weekly_limit · 总： 100.00 % · 已使用： 95.00 % · 2099-01-03T12:00:00Z, value=余额 5.00 %}, note=2099-01-03T12:00:00Z}; {label=monthly, line={key=2-monthly, left=100, tone=normal, emphasis=100.00 %, text=余额 100.00 %, detail=monthly · 总： 100.00 % · 已使用： 0.00 %, value=余额 100.00 %}}], title=套餐用量}"`,
    );
    expect(drawn("en", "scriptTokenPlan", "expanded")).toMatchInlineSnapshot(
      `"{kind=rows, rows=[{label=five_hour, line={key=0-five_hour, left=62, tone=normal, emphasis=62.00 %, text=Balance 62.00 %, detail=five_hour · Total: 100.00 % · Used: 38.00 % · 2099-01-01T12:00:00Z, value=Balance 62.00 %}, note=2099-01-01T12:00:00Z}; {label=weekly_limit, line={key=1-weekly_limit, left=5, tone=normal, emphasis=5.00 %, text=Balance 5.00 %, detail=weekly_limit · Total: 100.00 % · Used: 95.00 % · 2099-01-03T12:00:00Z, value=Balance 5.00 %}, note=2099-01-03T12:00:00Z}; {label=monthly, line={key=2-monthly, left=100, tone=normal, emphasis=100.00 %, text=Balance 100.00 %, detail=monthly · Total: 100.00 % · Used: 0.00 %, value=Balance 100.00 %}}], title=Plan usage}"`,
    );
  });

  it("Copilot, CodeBuddy and a WorkBuddy account that cannot be queried now", () => {
    expect(drawn("zh", "copilotPro", "account")).toMatchInlineSnapshot(
      `"{kind=rows, rows=[{label=Credits, line={key=premium, left=10, bar=10, tone=warning, emphasis=10%, text=Credits 剩余 10%, value=剩余 10%, label=Credits, resetsAt=2099-01-01, window=3, detail=剩余 30 / 共 300}}], title=Pro}"`,
    );
    expect(drawn("en", "copilotPro", "account")).toMatchInlineSnapshot(
      `"{kind=rows, rows=[{label=Credits, line={key=premium, left=10, bar=10, tone=warning, emphasis=10%, text=Credits 10% left, value=10% left, label=Credits, resetsAt=2099-01-01, window=3, detail=30 of 300 left}}], title=Pro}"`,
    );
    expect(drawn("zh", "codebuddyPaid")).toMatchInlineSnapshot(
      `"{kind=rows, rows=[{label=专业版, line={key=codebuddy_credits, left=15, bar=15, tone=warning, text=专业版 150, value=150, detail=积分剩余 150 / 共 1,000，已用 850}}; {label=到期, line={key=codebuddy_expiry, left=Infinity, tone=plain, emphasis=2099年1月1日, text=100 积分 2099年1月1日到期, value=100, caption=2099年1月1日到期, breakdown={title=积分到期时间, openLabel=查看每笔积分的到期时间, items=[{key=2099年1月1日, label=2099年1月1日, hint=214d00h后, value=100, tone=plain}; {key=2099年2月1日, label=2099年2月1日, hint=245d00h后, value=30.5, tone=plain}; {key=no_expiry, label=不会过期, value=19.5, tone=plain}]}}}]}"`,
    );
    expect(drawn("en", "codebuddyPaid")).toMatchInlineSnapshot(
      `"{kind=rows, rows=[{label=专业版, line={key=codebuddy_credits, left=15, bar=15, tone=warning, text=专业版 150, value=150, detail=150 of 1,000 credits left, 850 used}}; {label=Expires, line={key=codebuddy_expiry, left=Infinity, tone=plain, emphasis=Jan 1, 2099, text=100 credits expire Jan 1, 2099, value=100, caption=Expires Jan 1, 2099, breakdown={title=Credit expiry, openLabel=Show when each batch of credits expires, items=[{key=Jan 1, 2099, label=Jan 1, 2099, hint=in 214d00h, value=100, tone=plain}; {key=Feb 1, 2099, label=Feb 1, 2099, hint=in 245d00h, value=30.5, tone=plain}; {key=no_expiry, label=No expiry, value=19.5, tone=plain}]}}}]}"`,
    );
    expect(
      drawn("zh", "workbuddyStaleNotRunning", "account"),
    ).toMatchInlineSnapshot(
      `"{kind=rows, rows=[{label=专业版, line={key=workbuddy_credits, left=50, bar=50, tone=normal, text=剩余 500 / 1,000, value=500, detail=专业版 · 积分剩余 500 / 共 1,000，已用 500 · WorkBuddy 没在运行，显示的是上次查到的结果}}; {label=到期, line={key=workbuddy_expiry, left=Infinity, tone=plain, emphasis=2099年1月1日, text=120 积分 2099年1月1日到期, value=120, caption=2099年1月1日到期, breakdown={title=积分到期时间, openLabel=查看每笔积分的到期时间, items=[{key=2099年1月1日, label=2099年1月1日, hint=214d00h后, value=120, tone=plain}; {key=2099年2月10日, label=2099年2月10日, hint=254d00h后, value=376, tone=plain}; {key=no_expiry, label=不会过期, value=4, tone=plain}]}}}]}"`,
    );
    expect(
      drawn("en", "workbuddyStaleNotRunning", "account"),
    ).toMatchInlineSnapshot(
      `"{kind=rows, rows=[{label=专业版, line={key=workbuddy_credits, left=50, bar=50, tone=normal, text=500 / 1,000 left, value=500, detail=专业版 · 500 of 1,000 credits left, 500 used · WorkBuddy isn't running; showing the last result}}; {label=Expires, line={key=workbuddy_expiry, left=Infinity, tone=plain, emphasis=Jan 1, 2099, text=120 credits expire Jan 1, 2099, value=120, caption=Expires Jan 1, 2099, breakdown={title=Credit expiry, openLabel=Show when each batch of credits expires, items=[{key=Jan 1, 2099, label=Jan 1, 2099, hint=in 214d00h, value=120, tone=plain}; {key=Feb 10, 2099, label=Feb 10, 2099, hint=in 254d00h, value=376, tone=plain}; {key=no_expiry, label=No expiry, value=4, tone=plain}]}}}]}"`,
    );
  });
});

describe("quota drawn from the backend's presentation", () => {
  // 到期日写成本地日期：固定时区，快照才不随跑测试的机器变
  const timezone = process.env.TZ;
  beforeAll(() => {
    process.env.TZ = "UTC";
  });
  afterAll(() => {
    if (timezone === undefined) delete process.env.TZ;
    else process.env.TZ = timezone;
  });
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  /** 一份要画的东西只留和排版规则有关的几项：每行写成「档名 | 键 | 色调 | 文字」 */
  const sketch = (view: QuotaView) => {
    if (view?.kind !== "rows") return view;
    return {
      rows: view.rows.map(({ label, line }) =>
        [label, line.key, line.tone, line.text].join(" | "),
      ),
      ...(view.title ? { title: view.title } : {}),
      ...(view.breakdown
        ? {
            breakdown: view.breakdown.items.map((item) =>
              [item.label, item.value, item.tone].join(" | "),
            ),
          }
        : {}),
      ...(view.footer ? { footer: true } : {}),
    };
  };
  const draw = (
    name: QuotaViewScenarioName,
    {
      how,
      surface = "card",
      display = "left",
      when = "usual",
    }: {
      how?: string;
      surface?: QuotaSurface;
      display?: QuotaDisplay;
      when?: keyof typeof NOWS;
    } = {},
  ) => {
    vi.setSystemTime(NOWS[when]);
    const formatters = formattersOf(name);
    const format = how ? formatters[how] : Object.values(formatters)[0];
    return format(ctx(surface, display), quotaViewScenario(name));
  };
  /** 每一行的某一项（悬停说明、数值格、额度条…） */
  const each = <K extends keyof QuotaLine>(view: QuotaView, field: K) =>
    view?.kind === "rows" ? view.rows.map((row) => row.line[field]) : null;

  // ── 对每一份样本、每个版面、两种写法、两个时刻都成立的规则 ──────────────────
  describe("rules every backend sample obeys", () => {
    const everyDrawing = (
      name: QuotaViewScenarioName,
      check: (
        drawn: QuotaView,
        at: { how: string; surface: QuotaSurface; display: QuotaDisplay },
      ) => void,
    ) => {
      for (const when of Object.keys(NOWS) as (keyof typeof NOWS)[]) {
        for (const how of Object.keys(formattersOf(name))) {
          for (const surface of SURFACES) {
            for (const display of DISPLAYS) {
              check(draw(name, { how, surface, display, when }), {
                how,
                surface,
                display,
              });
            }
          }
        }
      }
    };

    it.each(SCENARIOS)("%s: left / used change the wording only", (name) => {
      for (const when of Object.keys(NOWS) as (keyof typeof NOWS)[]) {
        for (const how of Object.keys(formattersOf(name))) {
          for (const surface of SURFACES) {
            const [left, used] = DISPLAYS.map((display) =>
              draw(name, { how, surface, display, when }),
            );
            expect(left?.kind, `${how} ${surface}`).toBe(used?.kind);
            expect(each(left, "key")).toEqual(each(used, "key"));
            expect(each(left, "tone")).toEqual(each(used, "tone"));
            expect(each(left, "left")).toEqual(each(used, "left"));
          }
        }
      }
    });

    /** 这份样本是哪一类额度的（名字的前缀；订阅额度的样本没有前缀） */
    const familyOf = (name: string) =>
      /^(script|copilot|codebuddy|workbuddy)/.exec(name)?.[1] ?? "subscription";
    const familiesOf = (names: string[]) => [...new Set(names.map(familyOf))];

    // 这条规则管哪些样本：先挑出来再逐份断言，没挑中的不算「通过」
    const FAILED = SCENARIOS.filter((name) => {
      const view = quotaViewScenario(name);
      // WorkBuddy 查不了有它自己的几种说法（见下面 WorkBuddy 那几条）
      if (name.startsWith("workbuddy")) return false;
      // 脚本额度：最近一次没查成、又没有留着的上一次结果，就是失败（没有凭据也写出来）
      return name.startsWith("script")
        ? view.status === "failed" || (view.failure !== null && !view.stale)
        : view.status === "failed";
    });
    // 脚本额度、WorkBuddy 的「不显示」另有规则（脚本照套餐明细画，WorkBuddy 提示打开客户端）
    const HIDDEN = SCENARIOS.filter(
      (name) =>
        quotaViewScenario(name).status === "hidden" &&
        !/^(script|workbuddy)/.test(name),
    );

    it("the two rules below each have samples of every kind of quota they cover", () => {
      expect(familiesOf(FAILED).sort()).toEqual([
        "codebuddy",
        "copilot",
        "script",
        "subscription",
      ]);
      expect(familiesOf(HIDDEN).sort()).toEqual([
        "codebuddy",
        "copilot",
        "subscription",
      ]);
      // 两条规则不重叠地各管一批；脚本的「没有凭据」模型是 hidden，照失败画
      expect(FAILED).toContain("scriptFailedNoCredentials");
      expect(FAILED.filter((name) => HIDDEN.includes(name))).toEqual([]);
      // 订阅额度查成功但没有可画的：Kimi 的写法在这条规则里写一句
      expect(
        HIDDEN.some(
          (name) =>
            familyOf(name) === "subscription" && quotaViewScenario(name).empty,
        ),
      ).toBe(true);
    });

    it.each(FAILED)("%s: a failed result is never drawn as rows", (name) => {
      const view = quotaViewScenario(name);
      const script = name.startsWith("script");
      const fixed: Record<string, string> = {
        loginExpired: "quota.reason.loginExpired",
        tokenRefreshPending: name.startsWith("codebuddy")
          ? "authCenter.codebuddy.quota.refreshPending{defaultValue=令牌待 CodeBuddy 续期，切到这个号用一次后再查}"
          : "quota.reason.tokenRefreshPending",
      };
      const reason = script
        ? view.failure?.message || "usage.queryFailed"
        : (fixed[view.failure?.kind ?? ""] ??
          (view.failure?.message || "subscription.queryFailed"));
      everyDrawing(name, (drawn, { surface }) => {
        // Copilot 展开时不占地方
        if (name.startsWith("copilot") && surface === "expanded") {
          expect(drawn).toBeNull();
          return;
        }
        expect(drawn).toMatchObject({ kind: "failed", reason });
        if (script && drawn?.kind === "failed") {
          expect(drawn.title).toBe("usage.planUsage");
        }
      });
    });

    it.each(HIDDEN)("%s: a hidden result draws nothing", (name) => {
      const view = quotaViewScenario(name);
      everyDrawing(name, (drawn, { how }) => {
        // Kimi 查成功但没有订阅时写一句
        if (how === "kimi" && view.empty) {
          expect(drawn).toEqual({
            kind: "note",
            text: "kimi.oauth.noSubscription",
          });
        } else {
          expect(drawn, how).toBeNull();
        }
      });
    });
  });

  // ── 订阅额度 ──────────────────────────────────────────────────────────
  describe("subscription tiers", () => {
    it("writes left or used, and marks a tier that is almost out or used up", () => {
      expect(sketch(draw("claudeTiers"))).toEqual({
        rows: [
          "subscription.fiveHour | five_hour | normal | quota.tierLeft{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=62}",
          "subscription.sevenDay | seven_day | normal | quota.tierLeft{label=subscription.sevenDay, labelSp=subscription.sevenDay , value=36}",
          "subscription.sevenDayOpus | seven_day_opus | warning | quota.tierLeft{label=subscription.sevenDayOpus, labelSp=subscription.sevenDayOpus , value=19}",
        ],
      });
      expect(sketch(draw("claudeTiers", { display: "used" }))).toEqual({
        rows: [
          "subscription.fiveHour | five_hour | normal | quota.tierUsed{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=38}",
          "subscription.sevenDay | seven_day | normal | quota.tierUsed{label=subscription.sevenDay, labelSp=subscription.sevenDay , value=64}",
          "subscription.sevenDayOpus | seven_day_opus | warning | quota.tierUsed{label=subscription.sevenDayOpus, labelSp=subscription.sevenDayOpus , value=81}",
        ],
      });
      expect(each(draw("claudeTiers"), "bar")).toEqual([62, 36, 19]);
      expect(each(draw("claudeTiers", { display: "used" }), "bar")).toEqual([
        38, 64, 81,
      ]);
      // 用完的那档写「已用完」，两种写法一样
      expect(sketch(draw("codexCredits", { display: "used" }))).toEqual({
        rows: [
          "subscription.fiveHour | five_hour | danger | quota.tierUsedUp{label=subscription.fiveHour, labelSp=subscription.fiveHour }",
          "subscription.sevenDay | seven_day | normal | quota.tierUsed{label=subscription.sevenDay, labelSp=subscription.sevenDay , value=36}",
          "quota.credits.label | credits_balance | normal | quota.credits.text{usd=$2500}",
          "quota.resetCredits.label | reset_credits | normal | quota.resetCredits.left{count=3}",
        ],
      });
    });

    it("a grouped card writes short tier names and lists every tier in the dropdown", () => {
      expect(sketch(draw("agyTiers"))).toEqual({
        breakdown: [
          "subscription.agyGeminiFiveHour | quota.left{value=100} | normal",
          "subscription.agyGeminiWeekly | quota.left{value=42} | normal",
          "subscription.agyGeminiArgonWeekly | quota.left{value=88} | normal",
          "subscription.agyThirdPartyFiveHour | quota.left{value=14} | warning",
          "subscription.agyThirdPartyWeekly | quota.left{value=60} | normal",
        ],
        rows: [
          "subscription.short.agyGeminiFiveHour | agy_gemini_five_hour | normal | quota.tierShort{label=subscription.short.agyGeminiFiveHour, value=100}",
          "subscription.short.agyThirdPartyFiveHour | agy_third_party_five_hour | warning | quota.tierShort{label=subscription.short.agyThirdPartyFiveHour, value=14}",
        ],
      });
      expect(sketch(draw("agyTiers", { display: "used" }))).toEqual({
        breakdown: [
          "subscription.agyGeminiFiveHour | quota.used{value=0} | normal",
          "subscription.agyGeminiWeekly | quota.used{value=58} | normal",
          "subscription.agyGeminiArgonWeekly | quota.used{value=12} | normal",
          "subscription.agyThirdPartyFiveHour | quota.used{value=86} | warning",
          "subscription.agyThirdPartyWeekly | quota.used{value=40} | normal",
        ],
        rows: [
          "subscription.short.agyGeminiFiveHour | agy_gemini_five_hour | normal | quota.tierShort{label=subscription.short.agyGeminiFiveHour, value=0}",
          "subscription.short.agyThirdPartyFiveHour | agy_third_party_five_hour | warning | quota.tierShort{label=subscription.short.agyThirdPartyFiveHour, value=86}",
        ],
      });
      expect(sketch(draw("agyTiers", { surface: "account" }))).toEqual({
        rows: [
          "subscription.agyGeminiFiveHour | agy_gemini_five_hour | normal | quota.tierLeft{label=subscription.agyGeminiFiveHour, labelSp=subscription.agyGeminiFiveHour , value=100}",
          "subscription.agyGeminiWeekly | agy_gemini_weekly | normal | quota.tierLeft{label=subscription.agyGeminiWeekly, labelSp=subscription.agyGeminiWeekly , value=42}",
          "subscription.agyGeminiArgonWeekly | agy_gemini_argon_weekly | normal | quota.tierLeft{label=subscription.agyGeminiArgonWeekly, labelSp=subscription.agyGeminiArgonWeekly , value=88}",
          "subscription.agyThirdPartyFiveHour | agy_third_party_five_hour | warning | quota.tierLeft{label=subscription.agyThirdPartyFiveHour, labelSp=subscription.agyThirdPartyFiveHour , value=14}",
          "subscription.agyThirdPartyWeekly | agy_third_party_weekly | normal | quota.tierLeft{label=subscription.agyThirdPartyWeekly, labelSp=subscription.agyThirdPartyWeekly , value=60}",
        ],
      });
      // Kimi：月度两档并成一行（用得多的那档），写组名
      expect(sketch(draw("kimiTiers"))).toEqual({
        breakdown: [
          "subscription.fiveHour | quota.left{value=90} | normal",
          "subscription.kimiMonthlyTotal | quota.left{value=70} | normal",
          "subscription.kimiMonthlyCode | quota.left{value=45} | normal",
        ],
        rows: [
          "subscription.fiveHour | five_hour | normal | quota.tierLeft{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=90}",
          "subscription.monthly | kimi_monthly_code | normal | quota.tierLeft{label=subscription.monthly, labelSp=subscription.monthly , value=45}",
        ],
      });
      expect(sketch(draw("kimiTiers", { surface: "expanded" }))).toEqual({
        rows: [
          "subscription.fiveHour | five_hour | normal | quota.tierLeft{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=90}",
          "subscription.kimiMonthlyTotal | kimi_monthly_total | normal | quota.tierLeft{label=subscription.kimiMonthlyTotal, labelSp=subscription.kimiMonthlyTotal , value=70}",
          "subscription.kimiMonthlyCode | kimi_monthly_code | normal | quota.tierLeft{label=subscription.kimiMonthlyCode, labelSp=subscription.kimiMonthlyCode , value=45}",
        ],
      });
    });

    it("draws only the tiers it knows", () => {
      expect(sketch(draw("mixedTiers", { surface: "expanded" }))).toEqual({
        rows: [
          "subscription.fiveHour | five_hour | normal | quota.tierLeft{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=88}",
        ],
      });
    });

    it("puts Credits before reset credits on a card and after them elsewhere", () => {
      expect(
        each(draw("codexCredits", { surface: "expanded" }), "key"),
      ).toEqual(["five_hour", "seven_day", "reset_credits", "credits_balance"]);
      expect(each(draw("codexCredits", { surface: "account" }), "key")).toEqual(
        each(draw("codexCredits", { surface: "expanded" }), "key"),
      );
      // 没有哪档用完：卡片上余额不占一行，点开重置次数能看到；展开时自己有一行
      const idle = draw("codexCreditsIdle");
      const resets =
        idle?.kind === "rows" &&
        idle.rows.find((row) => row.line.key === "reset_credits")?.line;
      expect(resets && resets.breakdown?.items.map((item) => item.key)).toEqual(
        ["2099年1月1日", "no_expiry"],
      );
      expect(
        resets && resets.breakdown?.footer?.map((item) => item.key),
      ).toEqual(["credits_balance"]);
      const expanded = draw("codexCreditsIdle", { surface: "expanded" });
      const expandedResets =
        expanded?.kind === "rows" &&
        expanded.rows.find((row) => row.line.key === "reset_credits")?.line;
      expect(
        expandedResets &&
          expandedResets.breakdown?.items.map((item) => item.key),
      ).toEqual(["2099年1月1日", "no_expiry"]);
      expect(
        expandedResets && expandedResets.breakdown?.footer,
      ).toBeUndefined();
      expect(sketch(draw("codexCreditsIdle", { surface: "expanded" }))).toEqual(
        {
          rows: [
            "subscription.fiveHour | five_hour | normal | quota.tierLeft{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=80}",
            "subscription.sevenDay | seven_day | normal | quota.tierLeft{label=subscription.sevenDay, labelSp=subscription.sevenDay , value=64}",
            "quota.resetCredits.label | reset_credits | normal | quota.resetCredits.left{count=3}",
            "quota.credits.label | credits_balance | normal | quota.credits.text{usd=$2500}",
          ],
        },
      );
    });

    it("marks reset credits that expire within three days", () => {
      const line = (when: keyof typeof NOWS) => {
        const view = draw("codexCredits", { when });
        const row =
          view?.kind === "rows" &&
          view.rows.find((item) => item.line.key === "reset_credits");
        return row && [row.line.tone, row.line.text, row.line.caption];
      };
      expect(line("usual")).toEqual([
        "normal",
        "quota.resetCredits.left{count=3}",
        "quota.resetCredits.expiresOn{date=2099年1月1日}",
      ]);
      expect(line("a day before the first expiry")).toEqual([
        "warning",
        "quota.resetCredits.left{count=3}",
        "quota.resetCredits.expiresOn{date=2099年1月1日}",
      ]);
    });

    it("attaches extra usage only to the expanded view", () => {
      expect(
        sketch(draw("claudeTiers", { surface: "expanded" })),
      ).toMatchObject({
        footer: true,
      });
      for (const surface of ["card", "account"] as const) {
        expect(sketch(draw("claudeTiers", { surface }))).not.toHaveProperty(
          "footer",
        );
      }
    });

    it("tells how to sign in again, by who manages the login", () => {
      for (const name of ["loginExpired", "tokenRefreshPending"] as const) {
        expect(draw(name, { how: "managed" })).toMatchObject({
          expandedReason: "subscription.expiredHintAccounts",
        });
        expect(draw(name, { how: "claude" })).toMatchObject({
          expandedReason: "subscription.expiredHint{tool=claude}",
        });
        expect(draw(name, { how: "kimi" })).toMatchObject({
          expandedReason: "subscription.expiredHint{tool=kimi}",
        });
      }
      expect(draw("failedWithMessage", { how: "claude" })).toEqual({
        kind: "failed",
        reason: "boom",
        expandedReason: undefined,
      });
    });

    it("says a Kimi account has no subscription only when the query succeeded", () => {
      const note = { kind: "note", text: "kimi.oauth.noSubscription" };
      expect(draw("noTiers", { how: "kimi" })).toEqual(note);
      expect(draw("emptySuccess", { how: "kimi" })).toEqual(note);
      expect(draw("notSignedIn", { how: "kimi" })).toBeNull();
      expect(draw("noTiers", { how: "claude" })).toBeNull();
    });
  });

  // ── 文字之外各版面还要读的几项 ─────────────────────────────────────────
  describe("what a row carries besides its text", () => {
    const lineOf = (view: QuotaView, key: string) => {
      const line =
        view?.kind === "rows" &&
        view.rows.find((row) => row.line.key === key)?.line;
      if (!line) throw new Error(`no ${key} row`);
      return line;
    };
    /** 额度条、数值格、紧凑写法、倒计时和排序用的那几项 */
    const meter = (view: QuotaView, key: string) => {
      const { bar, emphasis, value, short, resetsAt, window } = lineOf(
        view,
        key,
      );
      return { bar, emphasis, value, short, resetsAt, window };
    };

    it("a tier row: bar, emphasised number, value cell, short form, reset time and window", () => {
      expect(meter(draw("claudeTiers"), "five_hour")).toEqual({
        bar: 62,
        emphasis: "62%",
        resetsAt: "2099-01-01T12:00:00Z",
        short: "quota.tierShort{label=subscription.short.fiveHour, value=62}",
        value: "quota.left{value=62}",
        window: 0,
      });
      expect(
        meter(draw("claudeTiers", { display: "used" }), "seven_day_opus"),
      ).toEqual({
        bar: 81,
        emphasis: "81%",
        resetsAt: null,
        short:
          "quota.tierShort{label=subscription.short.sevenDayOpus, value=81}",
        value: "quota.used{value=81}",
        window: 2,
      });
      // 用完的那档：没有要强调的数字，数值格写「已用完」，紧凑写法照写百分比
      expect(meter(draw("codexCredits"), "five_hour")).toEqual({
        bar: 0,
        emphasis: undefined,
        resetsAt: "2099-01-01T12:00:00Z",
        short: "quota.tierShort{label=subscription.short.fiveHour, value=0}",
        value: "quota.usedUp",
        window: 0,
      });
      expect(
        meter(draw("codexCredits", { display: "used" }), "five_hour"),
      ).toEqual({
        bar: 100,
        emphasis: undefined,
        resetsAt: "2099-01-01T12:00:00Z",
        short: "quota.tierShort{label=subscription.short.fiveHour, value=100}",
        value: "quota.usedUp",
        window: 0,
      });
      // 并进卡片分组的档：紧凑写法就是卡片上那句
      expect(meter(draw("agyTiers"), "agy_gemini_five_hour")).toEqual({
        bar: 100,
        emphasis: "100%",
        resetsAt: "2099-01-01T12:00:00Z",
        short:
          "quota.tierShort{label=subscription.short.agyGeminiFiveHour, value=100}",
        value: "quota.left{value=100}",
        window: 0,
      });
      expect(
        meter(draw("agyTiers", { surface: "expanded" }), "agy_gemini_weekly"),
      ).toEqual({
        bar: 42,
        emphasis: "42%",
        resetsAt: "2099-01-01T12:00:00Z",
        short:
          "quota.tierShort{label=subscription.short.agyGeminiWeekly, value=42}",
        value: "quota.left{value=42}",
        window: 9,
      });
      expect(meter(draw("kimiTiers"), "kimi_monthly_code")).toEqual({
        bar: 45,
        emphasis: "45%",
        resetsAt: null,
        short: "quota.tierShort{label=subscription.monthly, value=45}",
        value: "quota.left{value=45}",
        window: 3,
      });
      // Coding Plan 模板按档画的、Copilot 的同样带这几项
      expect(
        meter(
          draw("scriptTokenPlan", { how: "script, coding plan template" }),
          "1-weekly_limit",
        ),
      ).toEqual({
        bar: 5,
        emphasis: "5%",
        resetsAt: "2099-01-03T12:00:00Z",
        short: "quota.tierShort{label=subscription.short.sevenDay, value=5}",
        value: "quota.left{value=5}",
        window: 2,
      });
      expect(meter(draw("copilotPro", { display: "used" }), "premium")).toEqual(
        {
          bar: 90,
          emphasis: "90%",
          resetsAt: "2099-01-01",
          short: undefined,
          value: "quota.used{value=90}",
          window: 3,
        },
      );
    });

    it("the tier dropdown: its title, and a countdown for each tier that resets", () => {
      const dropdown = (view: QuotaView) =>
        view?.kind === "rows" && view.breakdown
          ? {
              title: view.breakdown.title,
              openLabel: view.breakdown.openLabel,
              items: view.breakdown.items.map((item) =>
                [item.key, item.hint ?? "-", item.value].join(" | "),
              ),
            }
          : null;
      expect(dropdown(draw("agyTiers"))).toEqual({
        items: [
          "agy_gemini_five_hour | subscription.resetsIn{time=214d00h} | quota.left{value=100}",
          "agy_gemini_weekly | subscription.resetsIn{time=214d00h} | quota.left{value=42}",
          "agy_gemini_argon_weekly | - | quota.left{value=88}",
          "agy_third_party_five_hour | subscription.resetsIn{time=214d00h} | quota.left{value=14}",
          "agy_third_party_weekly | - | quota.left{value=60}",
        ],
        openLabel: "quota.windows.showAll",
        title: "quota.windows.title",
      });
      expect(
        dropdown(draw("agyTiers", { when: "a day before the first expiry" })),
      ).toEqual({
        items: [
          "agy_gemini_five_hour | subscription.resetsIn{time=24h00m} | quota.left{value=100}",
          "agy_gemini_weekly | subscription.resetsIn{time=24h00m} | quota.left{value=42}",
          "agy_gemini_argon_weekly | - | quota.left{value=88}",
          "agy_third_party_five_hour | subscription.resetsIn{time=24h00m} | quota.left{value=14}",
          "agy_third_party_weekly | - | quota.left{value=60}",
        ],
        openLabel: "quota.windows.showAll",
        title: "quota.windows.title",
      });
      expect(dropdown(draw("kimiTiers", { display: "used" }))).toEqual({
        items: [
          "five_hour | subscription.resetsIn{time=214d00h} | quota.used{value=10}",
          "kimi_monthly_total | subscription.resetsIn{time=214d00h} | quota.used{value=30}",
          "kimi_monthly_code | - | quota.used{value=55}",
        ],
        openLabel: "quota.windows.showAll",
        title: "quota.windows.title",
      });
      expect(
        dropdown(
          draw("scriptTokenPlanKimi", {
            how: "script, coding plan template",
            display: "used",
          }),
        ),
      ).toEqual({
        items: [
          "five_hour | - | quota.used{value=23}",
          "kimi_monthly_total | - | quota.used{value=40}",
          "kimi_monthly_code | subscription.resetsIn{time=214d00h} | quota.used{value=80}",
        ],
        openLabel: "quota.windows.showAll",
        title: "quota.windows.title",
      });
      // 没合并的卡片、逐档列出的版面没有下拉
      expect(dropdown(draw("claudeTiers"))).toBeNull();
      expect(dropdown(draw("agyTiers", { surface: "expanded" }))).toBeNull();
    });

    it("a tier name given twice: the card keeps the more used one, the dropdown lists both", () => {
      const card = draw("duplicateTiers");
      expect(sketch(card)).toEqual({
        breakdown: [
          "subscription.fiveHour | quota.left{value=90} | normal",
          "subscription.fiveHour | quota.left{value=30} | normal",
          "subscription.sevenDay | quota.left{value=80} | normal",
        ],
        rows: [
          "subscription.fiveHour | five_hour | normal | quota.tierLeft{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=30}",
          "subscription.sevenDay | seven_day | normal | quota.tierLeft{label=subscription.sevenDay, labelSp=subscription.sevenDay , value=80}",
        ],
      });
      expect(meter(card, "five_hour")).toEqual({
        bar: 30,
        emphasis: "30%",
        resetsAt: "2099-01-01T12:00:00Z",
        short: "quota.tierShort{label=subscription.short.fiveHour, value=30}",
        value: "quota.left{value=30}",
        window: 0,
      });
      expect(sketch(draw("duplicateTiers", { display: "used" }))).toEqual({
        breakdown: [
          "subscription.fiveHour | quota.used{value=10} | normal",
          "subscription.fiveHour | quota.used{value=70} | normal",
          "subscription.sevenDay | quota.used{value=20} | normal",
        ],
        rows: [
          "subscription.fiveHour | five_hour | normal | quota.tierUsed{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=70}",
          "subscription.sevenDay | seven_day | normal | quota.tierUsed{label=subscription.sevenDay, labelSp=subscription.sevenDay , value=20}",
        ],
      });
    });

    it("writes used percentages where tiers are listed one by one", () => {
      expect(
        sketch(draw("claudeTiers", { surface: "expanded", display: "used" })),
      ).toEqual({
        footer: true,
        rows: [
          "subscription.fiveHour | five_hour | normal | quota.tierUsed{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=38}",
          "subscription.sevenDay | seven_day | normal | quota.tierUsed{label=subscription.sevenDay, labelSp=subscription.sevenDay , value=64}",
          "subscription.sevenDaySonnet | seven_day_sonnet | normal | quota.tierUsed{label=subscription.sevenDaySonnet, labelSp=subscription.sevenDaySonnet , value=10}",
          "subscription.sevenDayOpus | seven_day_opus | warning | quota.tierUsed{label=subscription.sevenDayOpus, labelSp=subscription.sevenDayOpus , value=81}",
        ],
      });
      expect(
        each(
          draw("claudeTiers", { surface: "account", display: "used" }),
          "value",
        ),
      ).toEqual([
        "quota.used{value=38}",
        "quota.used{value=64}",
        "quota.used{value=10}",
        "quota.used{value=81}",
      ]);
      expect(
        sketch(
          draw("scriptTokenPlanKimi", {
            how: "script, coding plan template",
            surface: "expanded",
            display: "used",
          }),
        ),
      ).toEqual({
        rows: [
          "subscription.fiveHour | 0-five_hour | normal | quota.tierUsed{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=23}",
          "subscription.kimiMonthlyTotal | 1-kimi_monthly_total | normal | quota.tierUsed{label=subscription.kimiMonthlyTotal, labelSp=subscription.kimiMonthlyTotal , value=40}",
          "subscription.kimiMonthlyCode | 2-kimi_monthly_code | normal | quota.tierUsed{label=subscription.kimiMonthlyCode, labelSp=subscription.kimiMonthlyCode , value=80}",
        ],
        title: "usage.planUsage",
      });
      expect(
        sketch(
          draw("copilotAllCounted", { surface: "account", display: "used" }),
        ),
      ).toEqual({
        rows: [
          "subscription.copilotPremium | premium | normal | quota.tierUsed{label=subscription.copilotPremium, labelSp=subscription.copilotPremium , value=20}",
          "subscription.copilotCompletions | completions | normal | quota.tierUsed{label=subscription.copilotCompletions, labelSp=subscription.copilotCompletions , value=0}",
          "subscription.copilotChat | chat | normal | quota.tierUsed{label=subscription.copilotChat, labelSp=subscription.copilotChat , value=45}",
        ],
        title: "Pro+",
      });
    });

    it("the Credits row: dollars up front, the raw balance in the caption and hover text", () => {
      const line = lineOf(draw("codexCredits"), "credits_balance");
      expect(line).toEqual({
        caption: "62,500",
        detail: "quota.credits.detail{balance=62,500, usd=$2500}",
        emphasis: "$2500",
        key: "credits_balance",
        left: Infinity,
        short: "$2500",
        text: "quota.credits.text{usd=$2500}",
        tone: "normal",
        value: "quota.credits.usd{usd=$2500}",
        window: 11,
      });
      for (const surface of ["expanded", "account"] as const) {
        expect(
          lineOf(draw("codexCredits", { surface }), "credits_balance"),
        ).toEqual(line);
      }
    });

    it("the reset-credits row: count, next expiry, each batch, and the balance under a card's dropdown", () => {
      const card = lineOf(draw("codexCredits"), "reset_credits");
      expect(card).toEqual({
        breakdown: {
          footer: [
            {
              hint: "62,500",
              key: "credits_balance",
              label: "quota.credits.label",
              tone: "normal",
              value: "quota.credits.usd{usd=$2500}",
            },
          ],
          items: [
            {
              hint: "quota.resetCredits.inTime{time=213d23h}",
              key: "2099年1月1日",
              label: "2099年1月1日",
              tone: "normal",
              value: "quota.resetCredits.times{count=2}",
            },
            {
              hint: undefined,
              key: "no_expiry",
              label: "quota.resetCredits.noExpiry",
              tone: "normal",
              value: "quota.resetCredits.times{count=1}",
            },
          ],
          openLabel: "quota.resetCredits.showAll{count=3}",
          title: "quota.resetCredits.title",
        },
        caption: "quota.resetCredits.expiresOn{date=2099年1月1日}",
        detail: "quota.resetCredits.detail{count=3, date=2099年1月1日}",
        emphasis: "3",
        key: "reset_credits",
        left: Infinity,
        short: "quota.resetCredits.short{count=3}",
        text: "quota.resetCredits.left{count=3}",
        tone: "normal",
        value: "quota.resetCredits.value{count=3}",
        window: 10,
      });
      // 展开时余额自己有一行，下拉里不重复
      const { breakdown, ...rest } = card;
      const listed = lineOf(
        draw("codexCredits", { surface: "expanded" }),
        "reset_credits",
      );
      expect(listed).toEqual({
        ...rest,
        breakdown: { ...breakdown, footer: undefined },
      });
      expect(breakdown?.footer).toHaveLength(1);
      // 最早那批三天内到期：这一行和那一批都标出来，倒计时跟着变
      const soon = lineOf(
        draw("codexCredits", { when: "a day before the first expiry" }),
        "reset_credits",
      );
      expect(soon.tone).toBe("warning");
      expect(
        soon.breakdown?.items.map((item) =>
          [item.key, item.hint ?? "-", item.value, item.tone].join(" | "),
        ),
      ).toEqual([
        "2099年1月1日 | quota.resetCredits.inTime{time=23h00m} | quota.resetCredits.times{count=2} | warning",
        "no_expiry | - | quota.resetCredits.times{count=1} | normal",
      ]);
      expect({ ...soon, tone: card.tone, breakdown: undefined }).toEqual({
        ...card,
        breakdown: undefined,
      });
    });
  });

  // ── 脚本额度（第三方余额 / Coding Plan / 自定义脚本） ──────────────────────
  describe("script quota", () => {
    it("a balance: no label on a card, the plan name (or a dash) when listed", () => {
      expect(sketch(draw("scriptBalance"))).toEqual({
        rows: [" | 0- | normal | quota.balance{value=82.10 USD}"],
        title: "usage.planUsage",
      });
      expect(sketch(draw("scriptBalance", { surface: "expanded" }))).toEqual({
        rows: ["— | 0- | normal | quota.balance{value=82.10 USD}"],
        title: "usage.planUsage",
      });
      expect(
        sketch(draw("scriptBalanceOfTotal", { surface: "account" })),
      ).toEqual({
        rows: [
          "Pay as you go | 0-Pay as you go | normal | quota.balance{value=12.35 CNY}",
        ],
        title: "usage.planUsage",
      });
      expect(each(draw("scriptBalanceOfTotal"), "detail")).toEqual([
        "Pay as you go · usage.total 50.00 CNY · usage.used 37.66 CNY",
      ]);
      // 列出来时数值格写的就是那句话
      expect(
        each(draw("scriptBalance", { surface: "expanded" }), "value"),
      ).toEqual(each(draw("scriptBalance", { surface: "expanded" }), "text"));
      expect(each(draw("scriptBalance"), "value")).toEqual([undefined]);
    });

    it("a balance that is owed or zero is drawn as used up", () => {
      expect(sketch(draw("scriptBalanceOwed"))).toEqual({
        rows: [" | 0- | danger | quota.balance{value=-3.50 USD}"],
        title: "usage.planUsage",
      });
      expect(sketch(draw("scriptBalanceZero"))).toEqual({
        rows: [" | 0- | danger | quota.balance{value=0.00 USD}"],
        title: "usage.planUsage",
      });
    });

    it("one row per plan: balance, expired, used only, unlimited, with its note", () => {
      expect(sketch(draw("scriptMultiPlan"))).toEqual({
        rows: [
          " | 0-Pro | normal | quota.balance{value=12.50 USD}",
          " | 1-Bonus | normal | quota.balance{value=3.00 credits}",
          " | 2-Old | danger | quota.planExpired",
          " | 3-Gone | danger | quota.planExpired",
          " | 4-Metered | plain | usage.used 42.13 USD",
          " | 5-Unlimited | plain | usage.used ∞",
          " | 6- | plain | usage.used 7.00",
        ],
        title: "usage.planUsage",
      });
      const listed = draw("scriptMultiPlan", { surface: "expanded" });
      expect(sketch(listed)).toEqual({
        rows: [
          "Pro | 0-Pro | normal | quota.balance{value=12.50 USD}",
          "Bonus | 1-Bonus | normal | quota.balance{value=3.00 credits}",
          "Old | 2-Old | danger | quota.planExpired",
          "Gone | 3-Gone | danger | quota.planExpired",
          "Metered | 4-Metered | plain | usage.used 42.13 USD",
          "Unlimited | 5-Unlimited | plain | usage.used ∞",
          "— | 6- | plain | usage.used 7.00",
        ],
        title: "usage.planUsage",
      });
      expect(each(listed, "detail")).toEqual([
        "Pro · usage.total 100.00 USD · usage.used 87.50 USD · renews monthly",
        "Bonus · usage.total ∞ credits",
        "expired on 2026-01-01",
        "Gone",
        "Metered · usage.used 42.13 USD",
        "Unlimited · usage.used ∞",
        "usage.used 7.00",
      ]);
      expect(
        listed?.kind === "rows" && listed.rows.map((row) => row.note),
      ).toEqual([
        "renews monthly",
        undefined,
        undefined,
        undefined,
        undefined,
        undefined,
        undefined,
      ]);
      expect(sketch(draw("scriptExpiredOnly"))).toEqual({
        rows: [" | 0- | danger | quota.planExpired"],
        title: "usage.planUsage",
      });
    });

    it("draws nothing when there is no plan to draw", () => {
      for (const name of ["scriptNothingToDraw", "scriptEmpty"] as const) {
        for (const how of Object.keys(formattersOf(name))) {
          for (const surface of SURFACES) {
            expect(draw(name, { how, surface }), name).toBeNull();
          }
        }
      }
      // 模型说没有可画的行，套餐明细还在：照明细画
      expect(sketch(draw("scriptTierWithoutTotal"))).toEqual({
        rows: [
          " | 0-five_hour | plain | usage.used 30.00 %",
          " | 1-monthly | normal | quota.balance{value=9.50 USD}",
        ],
        title: "usage.planUsage",
      });
    });

    const TIERED = "script, coding plan template";

    it("a Coding Plan template draws tiers; any other template draws the same data as balances", () => {
      expect(sketch(draw("scriptTokenPlan", { how: TIERED }))).toEqual({
        rows: [
          "subscription.fiveHour | 0-five_hour | normal | quota.tierLeft{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=62}",
          "subscription.sevenDay | 1-weekly_limit | warning | quota.tierLeft{label=subscription.sevenDay, labelSp=subscription.sevenDay , value=5}",
          "subscription.monthly | 2-monthly | normal | quota.tierLeft{label=subscription.monthly, labelSp=subscription.monthly , value=100}",
        ],
        title: "usage.planUsage",
      });
      expect(
        sketch(draw("scriptTokenPlan", { how: TIERED, display: "used" })),
      ).toEqual({
        rows: [
          "subscription.fiveHour | 0-five_hour | normal | quota.tierUsed{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=38}",
          "subscription.sevenDay | 1-weekly_limit | warning | quota.tierUsed{label=subscription.sevenDay, labelSp=subscription.sevenDay , value=95}",
          "subscription.monthly | 2-monthly | normal | quota.tierUsed{label=subscription.monthly, labelSp=subscription.monthly , value=0}",
        ],
        title: "usage.planUsage",
      });
      expect(sketch(draw("scriptTokenPlan"))).toEqual({
        rows: [
          " | 0-five_hour | normal | quota.balance{value=62.00 %}",
          " | 1-weekly_limit | normal | quota.balance{value=5.00 %}",
          " | 2-monthly | normal | quota.balance{value=100.00 %}",
        ],
        title: "usage.planUsage",
      });
      expect(sketch(draw("scriptTokenPlanSingle", { how: TIERED }))).toEqual({
        rows: [
          "subscription.fiveHour | 0-five_hour | danger | quota.tierUsedUp{label=subscription.fiveHour, labelSp=subscription.fiveHour }",
        ],
        title: "usage.planUsage",
      });
      // 套餐名：进每一行的悬停说明，也是展开时的标题
      const zenmux = draw("scriptTokenPlanZenmux", { how: TIERED });
      expect(sketch(zenmux)).toEqual({
        rows: [
          "subscription.fiveHour | 0-five_hour | normal | quota.tierLeft{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=88}",
          "subscription.sevenDay | 1-weekly_limit | normal | quota.tierLeft{label=subscription.sevenDay, labelSp=subscription.sevenDay , value=45}",
        ],
        title: "ZenMux·PRO",
      });
      expect(each(zenmux, "detail")).toEqual(["ZenMux·PRO", "ZenMux·PRO"]);
      expect(sketch(draw("scriptOfficialTemplate", { how: TIERED }))).toEqual({
        rows: [
          "subscription.fiveHour | 0-five_hour | normal | quota.tierLeft{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=62}",
          "subscription.sevenDay | 1-seven_day | normal | quota.tierLeft{label=subscription.sevenDay, labelSp=subscription.sevenDay , value=36}",
        ],
        title: "usage.planUsage",
      });
    });

    it("a Coding Plan card merges a group into one row with a dropdown of the known tiers", () => {
      expect(sketch(draw("scriptTokenPlanKimi", { how: TIERED }))).toEqual({
        breakdown: [
          "subscription.fiveHour | quota.left{value=77} | normal",
          "subscription.kimiMonthlyTotal | quota.left{value=60} | normal",
          "subscription.kimiMonthlyCode | quota.left{value=20} | normal",
        ],
        rows: [
          "subscription.fiveHour | 0-five_hour | normal | quota.tierLeft{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=77}",
          "subscription.monthly | 1-kimi_monthly_code | normal | quota.tierLeft{label=subscription.monthly, labelSp=subscription.monthly , value=20}",
        ],
        title: "usage.planUsage",
      });
      expect(
        sketch(
          draw("scriptTokenPlanKimi", { how: TIERED, surface: "expanded" }),
        ),
      ).toEqual({
        rows: [
          "subscription.fiveHour | 0-five_hour | normal | quota.tierLeft{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=77}",
          "subscription.kimiMonthlyTotal | 1-kimi_monthly_total | normal | quota.tierLeft{label=subscription.kimiMonthlyTotal, labelSp=subscription.kimiMonthlyTotal , value=60}",
          "subscription.kimiMonthlyCode | 2-kimi_monthly_code | normal | quota.tierLeft{label=subscription.kimiMonthlyCode, labelSp=subscription.kimiMonthlyCode , value=20}",
        ],
        title: "usage.planUsage",
      });
      // 同名的档、不认识的档名、没有名字的档
      expect(sketch(draw("scriptTokenPlanOddTiers", { how: TIERED }))).toEqual({
        breakdown: [
          "subscription.fiveHour | quota.left{value=90} | normal",
          "subscription.fiveHour | quota.left{value=30} | normal",
          "subscription.sevenDay | quota.left{value=100} | normal",
        ],
        rows: [
          "subscription.fiveHour | 0-five_hour | normal | quota.tierLeft{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=30}",
          "one_hour | 1-one_hour | normal | quota.tierLeft{label=one_hour, labelSp=one_hour , value=67}",
          "subscription.sevenDay | 2-seven_day | normal | quota.tierLeft{label=subscription.sevenDay, labelSp=subscription.sevenDay , value=100}",
          " | 3- | normal | quota.tierLeft{label=, labelSp=, value=95}",
        ],
        title: "usage.planUsage",
      });
      expect(
        sketch(
          draw("scriptTokenPlanOddTiers", { how: TIERED, surface: "expanded" }),
        ),
      ).toEqual({
        rows: [
          "subscription.fiveHour | 0-five_hour | normal | quota.tierLeft{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=90}",
          "subscription.fiveHour | 1-five_hour | normal | quota.tierLeft{label=subscription.fiveHour, labelSp=subscription.fiveHour , value=30}",
          "one_hour | 2-one_hour | normal | quota.tierLeft{label=one_hour, labelSp=one_hour , value=67}",
          "subscription.sevenDay | 3-seven_day | normal | quota.tierLeft{label=subscription.sevenDay, labelSp=subscription.sevenDay , value=100}",
          " | 4- | normal | quota.tierLeft{label=, labelSp=, value=95}",
        ],
        title: "usage.planUsage",
      });
      expect(sketch(draw("scriptTokenPlanOddTiers"))).toEqual({
        rows: [
          " | 0-five_hour | plain | usage.used 10.00 %",
          " | 1-five_hour | plain | usage.used 70.00 %",
          " | 2-one_hour | plain | usage.used 33.30 %",
          " | 4- | plain | usage.used 5.00 %",
        ],
        title: "usage.planUsage",
      });
    });

    it("falls back to the balance layout when not every plan is a tier", () => {
      for (const name of [
        "scriptTokenPlanBalanceFallback",
        "scriptTierWithoutTotal",
        "scriptMultiPlan",
      ] as const) {
        for (const surface of SURFACES) {
          expect(draw(name, { how: TIERED, surface }), name).toEqual(
            draw(name, { surface }),
          );
        }
      }
      expect(
        sketch(draw("scriptTokenPlanBalanceFallback", { how: TIERED })),
      ).toEqual({
        rows: [" | 0-账户余额 | normal | quota.balance{value=18.60 CNY}"],
        title: "usage.planUsage",
      });
    });

    it("writes the backend's message for a failure, credentials included", () => {
      expect(draw("scriptFailed")).toEqual({
        kind: "failed",
        reason: "HTTP 401",
        title: "usage.planUsage",
      });
      expect(draw("scriptFailedWithoutMessage")).toEqual({
        kind: "failed",
        reason: "usage.queryFailed",
        title: "usage.planUsage",
      });
      expect(draw("scriptFailedTransient")).toEqual({
        kind: "failed",
        reason: "API error (HTTP 503)",
        title: "usage.planUsage",
      });
      expect(draw("scriptFailedNoCredentials")).toEqual({
        kind: "failed",
        reason: "API key is empty",
        title: "usage.planUsage",
      });
      expect(draw("scriptTransportError", { surface: "expanded" })).toEqual({
        kind: "failed",
        reason: "offline",
        title: "usage.planUsage",
      });
    });
  });

  // ── GitHub Copilot ────────────────────────────────────────────────────
  describe("Copilot", () => {
    it("a card skips what the plan does not include; an account row lists it", () => {
      expect(sketch(draw("copilotFree"))).toEqual({
        rows: [
          "subscription.copilotCompletions | completions | normal | quota.tierLeft{label=subscription.copilotCompletions, labelSp=subscription.copilotCompletions , value=25}",
          "subscription.copilotChat | chat | danger | quota.tierUsedUp{label=subscription.copilotChat, labelSp=subscription.copilotChat }",
        ],
        title: "Free",
      });
      const account = draw("copilotFree", { surface: "account" });
      expect(sketch(account)).toEqual({
        rows: [
          "subscription.copilotPremium | premium | normal | subscription.copilotNotIncluded",
          "subscription.copilotCompletions | completions | normal | quota.tierLeft{label=subscription.copilotCompletions, labelSp=subscription.copilotCompletions , value=25}",
          "subscription.copilotChat | chat | danger | quota.tierUsedUp{label=subscription.copilotChat, labelSp=subscription.copilotChat }",
        ],
        title: "Free",
      });
      expect(each(account, "value")).toEqual([
        "",
        "quota.left{value=25}",
        "quota.usedUp",
      ]);
      expect(each(account, "caption")).toEqual([
        "subscription.copilotNotIncluded",
        undefined,
        undefined,
      ]);
      expect(sketch(draw("copilotFree", { surface: "expanded" }))).toEqual(
        sketch(account),
      );
    });

    it("puts the plan and the counts in the hover text, without the plan on an account row", () => {
      expect(sketch(draw("copilotPro"))).toEqual({
        rows: [
          "subscription.copilotPremium | premium | warning | quota.tierLeft{label=subscription.copilotPremium, labelSp=subscription.copilotPremium , value=10}",
        ],
        title: "Pro",
      });
      expect(each(draw("copilotPro"), "detail")).toEqual([
        "Pro · subscription.copilotCount{remaining=30, total=300}",
      ]);
      expect(
        each(draw("copilotPro", { surface: "account" }), "detail"),
      ).toEqual(["subscription.copilotCount{remaining=30, total=300}"]);
      expect(sketch(draw("copilotAllCounted", { display: "used" }))).toEqual({
        rows: [
          "subscription.copilotPremium | premium | normal | quota.tierUsed{label=subscription.copilotPremium, labelSp=subscription.copilotPremium , value=20}",
          "subscription.copilotCompletions | completions | normal | quota.tierUsed{label=subscription.copilotCompletions, labelSp=subscription.copilotCompletions , value=0}",
          "subscription.copilotChat | chat | normal | quota.tierUsed{label=subscription.copilotChat, labelSp=subscription.copilotChat , value=45}",
        ],
        title: "Pro+",
      });
      expect(each(draw("copilotAllCounted"), "window")).toEqual([3, 9, 9]);
    });

    it("draws nothing when every item is unlimited", () => {
      for (const name of [
        "copilotUnlimited",
        "copilotPremiumUnlimitedWithTotal",
        "copilotNoCredentials",
      ] as const) {
        for (const surface of SURFACES) {
          expect(draw(name, { surface }), name).toBeNull();
        }
      }
    });

    it("a failure takes no room when expanded and points to Accounts when the login expired", () => {
      for (const name of [
        "copilotLoginExpired",
        "copilotTokenRefreshPending",
      ] as const) {
        expect(draw(name)).toMatchObject({
          expandedReason: "subscription.expiredHintAccounts",
        });
        expect(draw(name, { surface: "expanded" })).toBeNull();
      }
      expect(draw("copilotFailed", { surface: "account" })).toEqual({
        kind: "failed",
        reason: "HTTP 404",
        expandedReason: undefined,
      });
      expect(draw("copilotFailedWithoutMessage")).toMatchObject({
        reason: "subscription.queryFailed",
      });
      expect(draw("copilotTransportError")).toMatchObject({
        reason: "offline",
      });
    });
  });

  // ── CodeBuddy 积分 ─────────────────────────────────────────────────────
  describe("CodeBuddy credits", () => {
    it("labels the row with the plan, except on an account row", () => {
      expect(sketch(draw("codebuddyPaid"))).toEqual({
        rows: [
          "专业版 | codebuddy_credits | warning | 专业版 150",
          "workbuddy.quota.expiry | codebuddy_expiry | plain | workbuddy.quota.expiresOn{credits=100, date=2099年1月1日}",
        ],
      });
      expect(sketch(draw("codebuddyPaid", { surface: "expanded" }))).toEqual({
        rows: [
          "专业版 | codebuddy_credits | warning | 150",
          "workbuddy.quota.expiry | codebuddy_expiry | plain | workbuddy.quota.expiresOn{credits=100, date=2099年1月1日}",
        ],
      });
      expect(sketch(draw("codebuddyPaid", { surface: "account" }))).toEqual({
        rows: [
          "authCenter.codebuddy.quota.credits{defaultValue=积分} | codebuddy_credits | warning | 150",
          "workbuddy.quota.expiry | codebuddy_expiry | plain | workbuddy.quota.expiresOn{credits=100, date=2099年1月1日}",
        ],
      });
      expect(
        sketch(draw("codebuddyEnterprise", { surface: "account" })),
      ).toEqual({
        rows: [
          "authCenter.codebuddy.quota.enterprise{defaultValue=企业版} | codebuddy_credits | normal | 1,500",
          "workbuddy.quota.expiry | codebuddy_expiry | plain | workbuddy.quota.expiresOn{credits=1,500, date=2099年1月1日}",
        ],
      });
    });

    it("writes what is left or what is used, and the bar follows", () => {
      const used = draw("codebuddyPaid", { display: "used" });
      expect(sketch(used)).toEqual({
        rows: [
          "专业版 | codebuddy_credits | warning | 专业版 850",
          "workbuddy.quota.expiry | codebuddy_expiry | plain | workbuddy.quota.expiresOn{credits=100, date=2099年1月1日}",
        ],
      });
      expect([each(draw("codebuddyPaid"), "bar"), each(used, "bar")]).toEqual([
        [15, undefined],
        [85, undefined],
      ]);
      expect(each(used, "detail")).toEqual(
        each(draw("codebuddyPaid"), "detail"),
      );
      expect(each(used, "detail")).toEqual([
        "authCenter.codebuddy.quota.detail{defaultValue=积分剩余 {{remaining}} / 共 {{total}}，已用 {{used}}, remaining=150, total=1,000, used=850}",
        undefined,
      ]);
    });

    it("large numbers, no expiries, used up, enterprise and unlimited", () => {
      expect(sketch(draw("codebuddyLarge"))).toEqual({
        rows: [
          "Pro | codebuddy_credits | normal | Pro 12.3万",
          "workbuddy.quota.expiry | codebuddy_expiry | plain | workbuddy.quota.expiresOn{credits=12.3万, date=2099年1月1日}",
        ],
      });
      expect(sketch(draw("codebuddyNoDetail"))).toEqual({
        rows: ["体验版 | codebuddy_credits | normal | 体验版 500"],
      });
      expect(sketch(draw("codebuddyUsedUp", { display: "used" }))).toEqual({
        rows: ["体验版 | codebuddy_credits | danger | 体验版 quota.usedUp"],
      });
      expect(sketch(draw("codebuddyEnterprise"))).toEqual({
        rows: [
          "authCenter.codebuddy.quota.enterprise{defaultValue=企业版} | codebuddy_credits | normal | authCenter.codebuddy.quota.enterprise{defaultValue=企业版} 1,500",
          "workbuddy.quota.expiry | codebuddy_expiry | plain | workbuddy.quota.expiresOn{credits=1,500, date=2099年1月1日}",
        ],
      });
      const unlimited = draw("codebuddyEnterpriseUnlimited");
      expect(sketch(unlimited)).toEqual({
        rows: [
          "authCenter.codebuddy.quota.enterprise{defaultValue=企业版} | codebuddy_credits | normal | authCenter.codebuddy.quota.enterprise{defaultValue=企业版} authCenter.codebuddy.quota.unlimited{defaultValue=不限量}",
        ],
      });
      expect([
        each(unlimited, "value"),
        each(unlimited, "caption"),
        each(unlimited, "detail"),
      ]).toEqual([
        ["321"],
        ["authCenter.codebuddy.quota.unlimited{defaultValue=不限量}"],
        [
          "authCenter.codebuddy.quota.usedDetail{defaultValue=本周期已用 {{used}} 积分, used=321}",
        ],
      ]);
    });

    it("marks credits that expire within three days and lists every batch", () => {
      const expiry = (when: keyof typeof NOWS) => {
        const view = draw("codebuddyPaid", { when });
        const line =
          view?.kind === "rows" &&
          view.rows.find((row) => row.line.key === "codebuddy_expiry")?.line;
        return (
          line && {
            tone: line.tone,
            text: line.text,
            batches: line.breakdown?.items.map((item) =>
              [item.label, item.hint, item.value, item.tone].join(" | "),
            ),
          }
        );
      };
      expect(expiry("usual")).toEqual({
        batches: [
          "2099年1月1日 | workbuddy.quota.inTime{time=214d00h} | 100 | plain",
          "2099年2月1日 | workbuddy.quota.inTime{time=245d00h} | 30.5 | plain",
          "workbuddy.quota.noExpiry |  | 19.5 | plain",
        ],
        text: "workbuddy.quota.expiresOn{credits=100, date=2099年1月1日}",
        tone: "plain",
      });
      expect(expiry("a day before the first expiry")).toEqual({
        batches: [
          "2099年1月1日 | workbuddy.quota.inTime{time=24h00m} | 100 | warning",
          "2099年2月1日 | workbuddy.quota.inTime{time=32d00h} | 30.5 | plain",
          "workbuddy.quota.noExpiry |  | 19.5 | plain",
        ],
        text: "workbuddy.quota.expiresOn{credits=100, date=2099年1月1日}",
        tone: "warning",
      });
    });

    it("has its own words for a token waiting to be renewed", () => {
      expect(draw("codebuddyRefreshPending")).toEqual({
        kind: "failed",
        reason:
          "authCenter.codebuddy.quota.refreshPending{defaultValue=令牌待 CodeBuddy 续期，切到这个号用一次后再查}",
      });
      expect(draw("codebuddyLoginExpired", { surface: "expanded" })).toEqual({
        kind: "failed",
        reason: "quota.reason.loginExpired",
      });
      expect(draw("codebuddyFailedWithoutMessage")).toEqual({
        kind: "failed",
        reason: "subscription.queryFailed",
      });
      expect(draw("codebuddyNotFound")).toBeNull();
    });
  });

  // ── WorkBuddy 积分 ─────────────────────────────────────────────────────
  describe("WorkBuddy credits", () => {
    const UNLABELLED = "workbuddy, plan not in the label";

    it("a card has no labels; a listed row is labelled with the plan unless told otherwise", () => {
      expect(sketch(draw("workbuddyFresh"))).toEqual({
        rows: [
          " | workbuddy_credits | normal | workbuddy.quota.leftOf{remaining=500, total=1,000}",
          " | workbuddy_expiry | plain | workbuddy.quota.expiresOn{credits=120, date=2099年1月1日}",
        ],
      });
      expect(sketch(draw("workbuddyFresh", { surface: "expanded" }))).toEqual({
        rows: [
          "专业版 | workbuddy_credits | normal | workbuddy.quota.leftOf{remaining=500, total=1,000}",
          "workbuddy.quota.expiry | workbuddy_expiry | plain | workbuddy.quota.expiresOn{credits=120, date=2099年1月1日}",
        ],
      });
      expect(
        sketch(draw("workbuddyFresh", { how: UNLABELLED, surface: "account" })),
      ).toEqual({
        rows: [
          "workbuddy.quota.credits | workbuddy_credits | normal | workbuddy.quota.leftOf{remaining=500, total=1,000}",
          "workbuddy.quota.expiry | workbuddy_expiry | plain | workbuddy.quota.expiresOn{credits=120, date=2099年1月1日}",
        ],
      });
      // 没有套餐名时两种都写「积分」；卡片不看这个开关
      expect(sketch(draw("workbuddyPlain", { surface: "account" }))).toEqual({
        rows: [
          "workbuddy.quota.credits | workbuddy_credits | warning | workbuddy.quota.leftOf{remaining=20, total=200}",
        ],
      });
      expect(draw("workbuddyFresh", { how: UNLABELLED })).toEqual(
        draw("workbuddyFresh"),
      );
    });

    it("writes left, used, used up or unlimited, with the plan in the hover text", () => {
      const used = draw("workbuddyFresh", { display: "used" });
      expect(sketch(used)).toEqual({
        rows: [
          " | workbuddy_credits | normal | workbuddy.quota.usedOf{used=500, total=1,000}",
          " | workbuddy_expiry | plain | workbuddy.quota.expiresOn{credits=120, date=2099年1月1日}",
        ],
      });
      expect([
        each(draw("workbuddyFresh"), "value"),
        each(used, "value"),
      ]).toEqual([
        ["500", "120"],
        ["500", "120"],
      ]);
      expect([each(draw("workbuddyFresh"), "bar"), each(used, "bar")]).toEqual([
        [50, undefined],
        [50, undefined],
      ]);
      expect(each(used, "detail")).toEqual([
        "专业版 · workbuddy.quota.detail{remaining=500, total=1,000, used=500}",
        undefined,
      ]);
      expect(sketch(draw("workbuddyUsedUp", { display: "used" }))).toEqual({
        rows: [
          " | workbuddy_credits | danger | workbuddy.quota.usedUp{total=200}",
        ],
      });
      const unlimited = draw("workbuddyUnlimited");
      expect(sketch(unlimited)).toEqual({
        rows: [
          " | workbuddy_credits | normal | workbuddy.quota.unlimitedUsed{used=321}",
        ],
      });
      expect([
        each(unlimited, "value"),
        each(unlimited, "caption"),
        each(unlimited, "detail"),
      ]).toEqual([
        ["workbuddy.quota.unlimited"],
        ["workbuddy.quota.unlimited"],
        ["企业版 · workbuddy.quota.unlimitedUsed{used=321}"],
      ]);
    });

    it("says why the numbers are the last known ones, once per reason", () => {
      const notes = (
        [
          "workbuddyStaleNotRunning",
          "workbuddyStaleNotCurrent",
          "workbuddyStaleNotSignedIn",
          "workbuddyStaleFailed",
        ] as const
      ).map((name) => {
        const card = draw(name);
        return [
          sketch(card),
          each(card, "detail"),
          sketch(draw(name, { surface: "account" })),
        ];
      });
      expect(notes[0]).toEqual([
        {
          rows: [
            " | workbuddy_credits | normal | workbuddy.quota.leftOf{remaining=500, total=1,000}",
            " | workbuddy_stale | muted | quota.updatedAt{time=usage.daysAgo{count=46903}}",
          ],
        },
        [
          "专业版 · workbuddy.quota.detail{remaining=500, total=1,000, used=500} · workbuddy.quota.staleNotRunning",
          "workbuddy.quota.staleNotRunning",
        ],
        {
          rows: [
            "专业版 | workbuddy_credits | normal | workbuddy.quota.leftOf{remaining=500, total=1,000}",
            "workbuddy.quota.expiry | workbuddy_expiry | plain | workbuddy.quota.expiresOn{credits=120, date=2099年1月1日}",
          ],
        },
      ]);
      expect(notes.map(([, details]) => details)).toEqual([
        [
          "专业版 · workbuddy.quota.detail{remaining=500, total=1,000, used=500} · workbuddy.quota.staleNotRunning",
          "workbuddy.quota.staleNotRunning",
        ],
        [
          "专业版 · workbuddy.quota.detail{remaining=500, total=1,000, used=500} · workbuddy.quota.staleNotCurrent",
          "workbuddy.quota.staleNotCurrent",
        ],
        [
          "专业版 · workbuddy.quota.detail{remaining=500, total=1,000, used=500} · workbuddy.quota.staleNotSignedIn",
          "workbuddy.quota.staleNotSignedIn",
        ],
        [
          "专业版 · workbuddy.quota.detail{remaining=500, total=1,000, used=500} · workbuddy.quota.staleFailed",
          "workbuddy.quota.staleFailed",
        ],
      ]);
      // 四种原因画的是同样的行
      for (const [card, , account] of notes) {
        expect(card).toEqual(notes[0][0]);
        expect(account).toEqual(notes[0][2]);
      }
    });

    it("a stale card shows an expiry only when it is close", () => {
      expect(
        sketch(
          draw("workbuddyStaleNotRunning", {
            when: "a day before the first expiry",
          }),
        ),
      ).toEqual({
        rows: [
          " | workbuddy_credits | normal | workbuddy.quota.leftOf{remaining=500, total=1,000}",
          " | workbuddy_expiry | warning | workbuddy.quota.expiresOn{credits=120, date=2099年1月1日}",
        ],
      });
      expect(
        sketch(
          draw("workbuddyFresh", { when: "a day before the first expiry" }),
        ),
      ).toEqual({
        rows: [
          " | workbuddy_credits | normal | workbuddy.quota.leftOf{remaining=500, total=1,000}",
          " | workbuddy_expiry | warning | workbuddy.quota.expiresOn{credits=120, date=2099年1月1日}",
        ],
      });
    });

    it("asks to open WorkBuddy only for the account it is signed in to", () => {
      expect(sketch(draw("workbuddyNotRunning"))).toEqual({
        rows: [
          " | workbuddy_not_running | muted | workbuddy.quota.openToQuery",
        ],
      });
      const listed = draw("workbuddyNotRunning", { surface: "account" });
      expect(sketch(listed)).toEqual({
        rows: [
          "workbuddy.quota.credits | workbuddy_not_running | muted | workbuddy.quota.openToQuery",
        ],
      });
      expect([
        each(listed, "value"),
        each(listed, "caption"),
        each(listed, "detail"),
      ]).toEqual([
        [""],
        ["workbuddy.quota.openToQuery"],
        ["workbuddy.quota.onlyWhileRunning"],
      ]);
      for (const name of [
        "workbuddyNotRunningOther",
        "workbuddyNotCurrent",
        "workbuddyNotSignedIn",
      ] as const) {
        for (const surface of SURFACES) {
          expect(draw(name, { surface }), name).toBeNull();
        }
      }
    });

    it("a query that failed: two lines on a card, a failure when listed", () => {
      expect(sketch(draw("workbuddyFailed"))).toEqual({
        rows: [
          " | failed | danger | quota.failed",
          " | reason | muted | ipc boom",
        ],
      });
      expect(draw("workbuddyFailed", { surface: "expanded" })).toEqual({
        kind: "failed",
        reason: "ipc boom",
      });
      expect(sketch(draw("workbuddyFailedWithoutMessage"))).toEqual({
        rows: [
          " | failed | danger | quota.failed",
          " | reason | muted | workbuddy.quota.unavailable",
        ],
      });
      expect(
        draw("workbuddyFailedWithoutMessage", { surface: "account" }),
      ).toEqual({
        kind: "failed",
        reason: "workbuddy.quota.unavailable",
      });
      expect(draw("workbuddyTransportError", { surface: "account" })).toEqual({
        kind: "failed",
        reason: "offline",
      });
    });
  });

  // 迁移前两条转换不一致、主窗口照原来画的几处
  it("keeps what the main window drew where the raw converters and the model disagreed", () => {
    // 同名的档出现两次：卡片上只留用得多的那个，另附逐档的下拉
    const duplicate = subscriptionPresentationView(
      ctx("card"),
      quotaViewScenario("duplicateTiers"),
    );
    expect(duplicate?.kind === "rows" && duplicate.rows).toHaveLength(2);
    expect(
      duplicate?.kind === "rows" &&
        duplicate.breakdown?.items.map((item) => item.value),
    ).toEqual([
      "quota.left{value=90}",
      "quota.left{value=30}",
      "quota.left{value=80}",
    ]);
    // 没有报错原文、只有凭据说明的失败：写通用的「查询失败」，不写凭据说明
    expect(
      subscriptionPresentationView(
        ctx("card"),
        quotaViewScenario("failedWithoutError"),
      ),
    ).toEqual({
      kind: "failed",
      reason: "subscription.queryFailed",
      expandedReason: undefined,
    });
    // 取数以传输层报错告终、从没查到过：写报错原文，不写「xx 前查询」
    const never = quotaViewScenario("transportErrorNeverFetched");
    expect(never.queriedAt).toBeNull();
    expect(subscriptionPresentationView(ctx("card"), never)).toMatchObject({
      kind: "failed",
      reason: "offline",
    });
    // 确定性的失败照常带着这次查询的时间
    expect(quotaViewScenario("loginExpired").queriedAt).toBe(1_000);
    // Copilot 的失败结果不记时间
    expect(quotaViewScenario("copilotLoginExpired").queriedAt).toBeNull();
  });

  it("covers rows, a merged card with a breakdown, extras, failures and hidden results", () => {
    const drawn = (name: QuotaViewScenarioName, surface: QuotaSurface) =>
      subscriptionPresentationView(ctx(surface), quotaViewScenario(name));
    const rows = (view: QuotaView) =>
      view?.kind === "rows" ? view.rows.map((row) => row.line.key) : null;

    // Sonnet 每周卡片上不列，展开照列，顺序是服务方给的
    expect(rows(drawn("claudeTiers", "card"))).toEqual([
      "five_hour",
      "seven_day",
      "seven_day_opus",
    ]);
    expect(rows(drawn("claudeTiers", "expanded"))).toEqual([
      "five_hour",
      "seven_day",
      "seven_day_sonnet",
      "seven_day_opus",
    ]);
    // Antigravity 卡片上每组一行（固定是 5 小时档，每周用得更多也不换），附逐档的下拉
    const agy = drawn("agyTiers", "card");
    expect(rows(agy)).toEqual([
      "agy_gemini_five_hour",
      "agy_third_party_five_hour",
    ]);
    expect(agy?.kind === "rows" && agy.breakdown?.items).toHaveLength(5);
    // 有一档用完：卡片上 Credits 余额露出来，排在重置次数前面
    expect(rows(drawn("codexCredits", "card"))).toEqual([
      "five_hour",
      "seven_day",
      "credits_balance",
      "reset_credits",
    ]);
    expect(rows(drawn("codexCreditsIdle", "card"))).toEqual([
      "five_hour",
      "seven_day",
      "reset_credits",
    ]);
    expect(drawn("loginExpired", "expanded")).toEqual({
      kind: "failed",
      reason: "quota.reason.loginExpired",
      expandedReason: "subscription.expiredHintAccounts",
    });
    expect(drawn("failedWithMessage", "card")).toMatchObject({
      kind: "failed",
      reason: "boom",
    });
    expect(drawn("notSignedIn", "card")).toBeNull();
    expect(drawn("emptySuccess", "card")).toBeNull();
  });

  // 瞬时失败后上一次的结果只展示到后端给的时刻：界面缓存着的模型不会自己变，过了就按失败画
  it("draws kept-last-good lines only until the moment the backend says", () => {
    const kept: QuotaPresentation = {
      ...quotaViewScenario("claudeTiers"),
      stale: true,
      failure: { kind: "transient", message: "offline" },
      shownUntil: 10_000,
    };
    const at = (now: number) =>
      subscriptionPresentationView(ctx("card"), kept, {}, now);
    expect(at(9_999)?.kind).toBe("rows");
    expect(at(10_000)).toEqual({
      kind: "failed",
      reason: "offline",
      expandedReason: undefined,
    });
    expect(isPastShownUntil({ shownUntil: null }, 99_999)).toBe(false);
  });

  it("draws through the shared footer: tiers on a card, extra usage when expanded", () => {
    const view = quotaViewScenario("claudeTiers");
    const { unmount } = render(
      <QuotaFooterView
        view={subscriptionPresentationView(ctx("card"), view)}
        loading={false}
        refetch={() => {}}
      />,
    );
    expect(screen.getByTestId("quota-refresh-icon")).toBeInTheDocument();
    unmount();
    render(
      <QuotaFooterView
        view={subscriptionPresentationView(ctx("expanded"), view)}
        loading={false}
        refetch={() => {}}
        inline={false}
      />,
    );
    expect(screen.getAllByRole("meter")).toHaveLength(4);
    expect(screen.getByText(/subscription\.extraUsage/)).toBeInTheDocument();
    expect(screen.getByText(/\$3\.20/)).toBeInTheDocument();
  });
});

// 测试里拼小模型的帮手自己填的几项（剩余取整、快用完、已用完、档位是什么）和后端算的一样
describe("the quota view test helpers", () => {
  it.each(["claudeTiers", "agyTiers", "codexCredits"] as const)(
    "tierViewLine fills what the backend computes for %s",
    (name) => {
      const tiers = quotaViewScenario(name).lines.filter(
        (line) => line.subject.kind === "tier",
      );
      expect(tiers.length).toBeGreaterThan(0);
      for (const line of tiers) {
        if (line.subject.kind !== "tier" || line.value.kind !== "percent") {
          throw new Error("not a tier line");
        }
        expect(
          tierViewLine(line.subject.tier, line.value.usedPercent, {
            resetsAt: line.resetsAt,
            position: line.position,
            groupWorst: line.groupWorst,
            cardShown: line.cardShown,
          }),
        ).toEqual(line);
      }
    },
  );

  it("quotaPresentation carries exactly the fields of a backend view", () => {
    const keys = (value: object) => Object.keys(value).sort();
    expect(keys(quotaPresentation([tierViewLine("five_hour", 10)]))).toEqual(
      keys(quotaViewScenario("claudeTiers")),
    );
  });
});

// 用量配置弹窗的「测试」：发的是卡片上那条查询（带 manual），结果说成一句话。摘要逐档报
// 服务方给的每一档（不认识的档名也报）；没查到给后端的报错原文，没有原文就没有原因
describe("the usage modal's test outcome from the presentation", () => {
  afterEach(() => vi.restoreAllMocks());

  const outcomeOf = (name: QuotaViewScenarioName) => {
    const copilot = name.startsWith("copilot");
    const call = vi
      .spyOn(subscriptionApi, "getSourceQuotaView")
      .mockResolvedValue({ view: quotaViewScenario(name), plan: null });
    return runCardQuotaTest(new QueryClient(), t, {
      appId: "claude",
      provider: { id: "p", name: "p", settingsConfig: {} },
      source: {
        key: {
          kind: "account",
          service: copilot ? "copilot" : "codex",
          accountId: "a",
        },
        display: copilot
          ? { kind: "copilot", accountId: "a" }
          : { kind: "codexAccount", accountId: "a" },
        autoQueryMinutes: 0,
      },
    }).then((outcome) => {
      expect(call).toHaveBeenCalledWith(
        expect.objectContaining({ kind: "account", accountId: "a" }),
        "manual",
        expect.anything(),
      );
      return outcome;
    });
  };

  // 同上：对着迁移前吃原始结果的两条摘要函数逐份核对过之后记下的
  it("says the same thing about every backend sample as before", async () => {
    const outcomes: Record<string, unknown> = {};
    for (const name of SCENARIOS) {
      // 只有订阅额度和 Copilot 的卡有这条「测试」（脚本模板试的是表单里还没保存的值）
      if (/^(codebuddy|workbuddy|script)/.test(name)) continue;
      outcomes[name] = await outcomeOf(name);
    }
    expect(outcomes).toEqual({
      agyTiers: {
        ok: true,
        summary:
          "agy_gemini_five_hour: 0%,agy_gemini_weekly: 58%,agy_gemini_argon_weekly: 12%,agy_third_party_five_hour: 86%,agy_third_party_weekly: 40%",
      },
      claudeTiers: {
        ok: true,
        summary:
          "five_hour: 38%,seven_day: 64%,seven_day_sonnet: 10%,seven_day_opus: 81%",
      },
      codexCredits: {
        ok: true,
        summary: "five_hour: 100%,seven_day: 36%",
      },
      codexCreditsIdle: {
        ok: true,
        summary: "five_hour: 20%,seven_day: 36%",
      },
      copilotAllCounted: {
        ok: true,
        summary:
          "[Pro+] usage.remaining 1200/1500 (usageScript.resetDate: 2099-01-01)",
      },
      copilotFailed: {
        ok: false,
        reason: "HTTP 404",
      },
      copilotFailedWithoutMessage: {
        ok: false,
        reason: null,
      },
      copilotFree: {
        ok: true,
        summary:
          "[Free] usage.remaining 0/0 (usageScript.resetDate: 2099-01-01)",
      },
      copilotLoginExpired: {
        ok: false,
        reason: "quota.reason.loginExpired",
      },
      copilotNoCredentials: {
        ok: false,
        reason: "copilot.loginRequired",
      },
      copilotPremiumUnlimitedWithTotal: {
        ok: true,
        summary: "[Enterprise] (usageScript.resetDate: 2099-01-01)",
      },
      copilotPro: {
        ok: true,
        summary:
          "[Pro] usage.remaining 30/300 (usageScript.resetDate: 2099-01-01)",
      },
      copilotTokenRefreshPending: {
        ok: false,
        reason: null,
      },
      copilotTransportError: {
        ok: false,
        reason: "offline",
      },
      copilotUnlimited: {
        ok: true,
        summary: "[Business] (usageScript.resetDate: 2099-01-01)",
      },
      duplicateTiers: {
        ok: true,
        summary: "five_hour: 10%,five_hour: 70%,seven_day: 20%",
      },
      emptySuccess: {
        ok: true,
        summary: "one_hour: 10%",
      },
      failedWithMessage: {
        ok: false,
        reason: "boom",
      },
      failedWithoutError: {
        ok: false,
        reason: null,
      },
      kimiTiers: {
        ok: true,
        summary:
          "five_hour: 10%,kimi_monthly_total: 30%,kimi_monthly_code: 55%",
      },
      loginExpired: {
        ok: false,
        reason: "expired",
      },
      mixedTiers: {
        ok: true,
        summary: "five_hour: 12%,one_hour: 56%",
      },
      noTiers: {
        ok: false,
        reason: null,
      },
      notSignedIn: {
        ok: false,
        reason: null,
      },
      tokenRefreshPending: {
        ok: false,
        reason: "pending",
      },
      transportErrorNeverFetched: {
        ok: false,
        reason: "offline",
      },
    });
  });

  it("lists every tier the service reported, known or not", async () => {
    await expect(outcomeOf("mixedTiers")).resolves.toEqual({
      ok: true,
      summary: "five_hour: 12%,one_hour: 56%",
    });
    // 一档都不认识：卡片上不画，「测试」仍然算成功
    await expect(outcomeOf("emptySuccess")).resolves.toEqual({
      ok: true,
      summary: "one_hour: 10%",
    });
    // 查成功但一档都没有：没有原因的失败
    await expect(outcomeOf("noTiers")).resolves.toEqual({
      ok: false,
      reason: null,
    });
    // 没查到：后端给的报错原文（登录过期也一样，不换成固定文案）
    await expect(outcomeOf("loginExpired")).resolves.toEqual({
      ok: false,
      reason: "expired",
    });
    await expect(outcomeOf("failedWithoutError")).resolves.toEqual({
      ok: false,
      reason: null,
    });
  });

  it("a rejected refresh is thrown as is, without falling back to the kept view", async () => {
    const call = vi
      .spyOn(subscriptionApi, "getSourceQuotaView")
      .mockRejectedValue(new Error("offline"));
    await expect(
      runCardQuotaTest(new QueryClient(), t, {
        appId: "claude",
        provider: { id: "p", name: "p", settingsConfig: {} },
        source: {
          key: { kind: "account", service: "codex", accountId: "a" },
          display: { kind: "codexAccount", accountId: "a" },
          autoQueryMinutes: 0,
        },
      }),
    ).rejects.toThrow("offline");
    expect(call).toHaveBeenCalledTimes(1);
  });
});
