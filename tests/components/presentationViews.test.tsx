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
import type { QuotaDisplay } from "@/components/quota/quotaRules";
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

// 脚本额度（第三方余额 / Coding Plan 套餐 / 自定义脚本）的样本同样：迁移时对着原来的
// `UsageFooter`（吃脚本的原始结果）在卡片和展开两个版面、两种写法、两种模板、中英文下
// 逐份比过渲染出来的 HTML。
//
// 每份后端生成的样本（原始结果 → 展示模型是后端算的）在卡片、展开、账号行三个版面、
// 剩余 / 已用两种写法下画成什么。这些快照是迁移时对着原来吃原始结果的转行函数
// （`subscriptionQuotaView`、`copilotQuotaView`、`codebuddyQuotaView`、`workbuddyQuotaView`）
// 逐项核对过之后记下的：那几个函数已经删了，主窗口画的东西变了就在这里看得出来。
// 上面的快照用的是带键名的 `t`（记的是「哪个文案键、带什么参数」，换文案不用重录）。这里
// 另挑几份有代表性的样本，用真的中英文语言包画一遍：键写错、参数名对不上、语言包里缺了
// 这一条，在键名快照里看不出来，在这里看得出来。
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

  it.each(SCENARIOS)("%s", (name) => {
    // 第一种写法在平时画成什么逐个版面记下；别的写法、另一个时刻只记画得不一样的版面
    const baseline = new Map<string, string>();
    const lines: string[] = [];
    for (const [when, now] of Object.entries(NOWS)) {
      vi.setSystemTime(now);
      for (const [how, format] of Object.entries(formattersOf(name))) {
        for (const surface of SURFACES) {
          for (const display of DISPLAYS) {
            const where = `${surface} / ${display}`;
            const drawn = quotaViewText(
              format(ctx(surface, display), quotaViewScenario(name)),
            );
            if (!baseline.has(where)) {
              baseline.set(where, drawn);
              lines.push(`${where}: ${drawn}`);
            } else if (baseline.get(where) !== drawn) {
              lines.push(`${where} (${how}, ${when}): ${drawn}`);
            }
          }
        }
      }
    }
    expect(lines.join("\n")).toMatchSnapshot();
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
    expect(outcomes).toMatchSnapshot();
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
