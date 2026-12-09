import type { TFunction } from "i18next";
import type {
  QuotaCardTierGroup,
  QuotaCopilotItem,
  QuotaPlanDetail,
  QuotaPlanTier,
  QuotaLineSubject,
  QuotaLineValue,
  QuotaPresentation,
  QuotaViewLine,
} from "@/lib/api/subscription";
import {
  balanceLine,
  creditsBalanceLine,
  creditsBreakdownItem,
  expiredLine,
  percentLine,
  resetCreditsLine,
  resetText,
  type QuotaBreakdown,
  type QuotaDisplay,
  type QuotaLine,
} from "./quotaRules";
import {
  isKnownTierName,
  tierLabel,
  tierShortLabel,
} from "./subscriptionQuotaLines";
import type { QuotaRow, QuotaView, QuotaViewContext } from "./quotaView";

/**
 * 后端的额度展示模型（{@link QuotaPresentation}）→ {@link QuotaView}。原始结果怎么读成
 * 档位、百分比、余额、失败类别由后端算好了，这里只做两件事：按版面挑行、排行（卡片右侧、
 * 展开、授权中心账号行），把每一行写成当前语言的文字。
 */

/** 卡片上合成一行的档写哪个组名 */
const CARD_GROUP_LABEL_KEYS: Record<QuotaCardTierGroup, string> = {
  agyGemini: "subscription.agyGemini",
  agyThirdParty: "subscription.agyThirdParty",
  kimiMonthly: "subscription.monthly",
};

/**
 * 卡片上不写组名、写留下那一档的短档名的分组：Antigravity 的两组固定画 5 小时档（后端
 * `card_preferred_tier`），用各语言的短档名（`subscription.short.agy*`，如「Gemini 5 小时 90%」
 * 「Claude 5h 100%」），省掉「剩余」二字，一眼分得清窗口又不拉宽额度列。
 */
const COMPACT_CARD_GROUPS: ReadonlySet<QuotaCardTierGroup> = new Set([
  "agyGemini",
  "agyThirdParty",
]);

/** 卡片上并进分组的一档写什么标签：短档名（见 {@link COMPACT_CARD_GROUPS}）或组名 */
function cardGroupLabel(
  t: TFunction,
  tier: string,
  cardGroup: QuotaCardTierGroup | null | undefined,
  inline: boolean,
): { label: string; grouped: boolean; compact: boolean } {
  if (!inline || !cardGroup) {
    return { label: tierLabel(t, tier), grouped: false, compact: false };
  }
  return COMPACT_CARD_GROUPS.has(cardGroup)
    ? { label: tierShortLabel(t, tier), grouped: true, compact: true }
    : {
        label: t(CARD_GROUP_LABEL_KEYS[cardGroup]),
        grouped: true,
        compact: false,
      };
}

type TierLine = QuotaViewLine & {
  subject: Extract<QuotaLineSubject, { kind: "tier" }>;
  value: Extract<QuotaLineValue, { kind: "percent" }>;
};

const isTierLine = (line: QuotaViewLine): line is TierLine =>
  line.subject.kind === "tier" && line.value.kind === "percent";

/** 主窗口逐档列出的档位行，按服务方给的顺序（只给托盘的行不算）。 */
function tierLinesOf(view: QuotaPresentation): TierLine[] {
  return view.lines
    .filter((line) => !line.compactOnly)
    .filter(isTierLine)
    .sort((a, b) => a.position - b.position);
}

/**
 * 缓存着的模型过没过它的展示期限：瞬时失败后上一次的结果只展示到 `shownUntil`，界面没有
 * 再发请求时模型不会自己变，过了这个时刻按失败画。期限多长是后端定的，这里只比时间。
 */
export function isPastShownUntil(
  view: Pick<QuotaPresentation, "shownUntil">,
  now = Date.now(),
): boolean {
  return view.shownUntil !== null && now >= view.shownUntil;
}

/** 额度查询失败的原因：登录过期 / 令牌待刷新写固定文案，其余写后端给的报错原文 */
export function failureReason(
  t: TFunction,
  failure: QuotaPresentation["failure"],
): string {
  if (failure?.kind === "loginExpired") {
    return t("quota.reason.loginExpired");
  }
  if (failure?.kind === "tokenRefreshPending") {
    return t("quota.reason.tokenRefreshPending");
  }
  return failure?.message || t("subscription.queryFailed");
}

/** 一档 → 额度行；`inline` 时并进卡片分组的档写组名。 */
function tierRow(
  t: TFunction,
  line: TierLine,
  { inline, display }: { inline: boolean; display: QuotaDisplay },
): QuotaRow {
  const { tier, cardGroup, window } = line.subject;
  const { label, grouped, compact } = cardGroupLabel(
    t,
    tier,
    cardGroup,
    inline,
  );
  return {
    label,
    line: percentLine(t, {
      key: tier,
      left: line.value.leftPercent,
      label,
      resetsAt: line.resetsAt,
      window,
      short: grouped ? label : tierShortLabel(t, tier),
      display,
      compact,
    }),
  };
}

/**
 * 卡片把几档合成了一行时（Antigravity、Kimi 按组合并；同一个档名出现两次也只留一行），
 * 整列做成一个下拉逐档列出：「Gemini 5 小时  4h59m后重置  剩余 100%」。没合并时不需要
 * （undefined）
 */
function tierBreakdown(
  t: TFunction,
  tiers: TierLine[],
  display: QuotaDisplay,
): QuotaBreakdown | undefined {
  // 卡片上一行画的是哪一格：并进卡片分组的是那一组，其余就是档名
  const slots = new Set(
    tiers.map(({ subject }) => subject.cardGroup ?? `tier:${subject.tier}`),
  );
  if (slots.size === tiers.length) return undefined;
  return {
    title: t("quota.windows.title"),
    openLabel: t("quota.windows.showAll"),
    items: tiers.map((tier) => {
      const { label, line } = tierRow(t, tier, { inline: false, display });
      return {
        key: line.key,
        label,
        hint: resetText(t, line) ?? undefined,
        value: line.value ?? line.text,
        tone: line.tone,
      };
    }),
  };
}

interface SubscriptionViewOptions {
  /**
   * 展开时登录过期提示里的 CLI 命令名（`subscription.expiredHint` 的 {tool}）。
   * 不传＝账号由 CC Switch 自管（Codex / xAI OAuth），没有 CLI 命令可跑，提示改为去授权中心重新登录
   */
  expiredHintTool?: string;
  /** 查询成功但一档都没有时写的一句（Kimi 没订阅的号返回空对象）；不给时不显示 */
  emptyText?: string;
}

/**
 * 订阅额度的展示模型 → 要画的东西：没登录不显示；登录过期 / 令牌待刷新 / 查询失败写
 * 「额度查询失败」+ 原因；成功按档写剩余或已用。卡片上按组合并档位并附下拉，展开时逐档
 * 列出并附「额外用量」。
 *
 * 各档之外的几行：存下的重置次数、Credits 余额（只有 ChatGPT 订阅有）。Credits 要等额度
 * 用完才扣，卡片上平时不占位置（点开重置次数能看到），有一档用完才露出来，并排在重置次数
 * 前面：卡片合并行放不下时按剩余挑段，两者都没有比例、谁在前留谁（见 pickLines）。
 */
export function subscriptionPresentationView(
  { t, locale, display, surface }: QuotaViewContext,
  view: QuotaPresentation,
  { expiredHintTool, emptyText }: SubscriptionViewOptions = {},
  now = Date.now(),
): QuotaView {
  const pastWindow = isPastShownUntil(view, now);
  if (view.status === "failed" || pastWindow) {
    // 登录过期和令牌待刷新都是重新登录一次就能解决，展开时给同一条提示
    const expired =
      view.failure?.kind === "loginExpired" ||
      view.failure?.kind === "tokenRefreshPending";
    return {
      kind: "failed",
      reason: failureReason(t, view.failure),
      expandedReason: expired
        ? expiredHintTool
          ? t("subscription.expiredHint", { tool: expiredHintTool })
          : t("subscription.expiredHintAccounts")
        : undefined,
    };
  }

  const inline = surface === "card";
  const tiers = tierLinesOf(view);
  const rows = (inline ? tiers.filter((line) => line.cardShown) : tiers).map(
    (line) => tierRow(t, line, { inline, display }),
  );
  if (view.status === "hidden" || rows.length === 0) {
    // 查成功了、只是没有可画的档：给了说明就写一句；没登录不显示
    const queried = view.status === "lines" || view.empty;
    return queried && emptyText ? { kind: "note", text: emptyText } : null;
  }

  const balanceLine = view.lines.find(
    (line) => line.subject.kind === "creditsBalance",
  );
  const balance =
    balanceLine?.value.kind === "balance"
      ? creditsBalanceLine(
          t,
          balanceLine.value.remaining,
          balanceLine.approxUsd ?? 0,
          locale,
        )
      : null;
  // 卡片上点开重置次数时附带余额（展开时余额自己有一行，不重复）
  const resets = resetCreditsLine(t, view.resetCreditExpiries, {
    now,
    locale,
    footer: inline && balance ? [creditsBreakdownItem(t, balance)] : undefined,
  });
  const credits =
    inline && !rows.some((row) => row.line.left <= 0) ? null : balance;
  const resetsRow = resets && {
    label: t("quota.resetCredits.label"),
    line: resets,
  };
  const creditsRow = credits && {
    label: t("quota.credits.label"),
    line: credits,
  };
  const extras = inline ? [creditsRow, resetsRow] : [resetsRow, creditsRow];

  const extraLine = view.lines.find(
    (line) => line.subject.kind === "extraUsage",
  );
  const extra = extraLine?.value.kind === "used" ? extraLine.value : null;
  const currency = extra?.unit === "USD" ? "$" : "";
  return {
    kind: "rows",
    rows: [
      ...rows,
      ...extras.filter((row): row is NonNullable<typeof row> => Boolean(row)),
    ],
    breakdown: inline ? tierBreakdown(t, tiers, display) : undefined,
    footer:
      surface === "expanded" && extra ? (
        <div className="mt-2 border-t border-border pt-2 text-caption text-fg-2">
          <span className="font-medium">{t("subscription.extraUsage")}: </span>
          <span className="tabular-nums">
            {currency}
            {extra.used.toFixed(2)}
            {extra.limit != null && (
              <>
                {" "}
                / {currency}
                {extra.limit.toFixed(2)}
              </>
            )}
          </span>
        </div>
      ) : undefined,
  };
}

const COPILOT_ITEM_LABEL_KEYS: Record<QuotaCopilotItem, string> = {
  premium: "subscription.copilotPremium",
  completions: "subscription.copilotCompletions",
  chat: "subscription.copilotChat",
};

/** 卡片放不下每项一行时谁写在第一行（见 cardRows）：Credits 排在补全、聊天前面 */
const COPILOT_ITEM_WINDOW: Record<QuotaCopilotItem, number> = {
  premium: 3,
  completions: 9,
  chat: 9,
};

/**
 * GitHub Copilot 的三项额度（Credits、补全、聊天，共用一个重置日期）。只画百分比的话，Max 和
 * Free 月初都是「剩余 100%」，所以把「剩余 x / 共 y」写进悬停说明，套餐排在前面。卡片上
 * 位置紧，计划不含的项不占一行；授权中心的账号行照列（写「不含」），套餐已在账号第二行，
 * 悬停说明里不重复。
 *
 * 没查到时和订阅额度同一套写法：没有账号 / 读不到凭据不显示；登录过期、令牌待刷新写固定
 * 文案；其余写「额度查询失败」加后端给的报错。GitHub 账号由 CC Switch 自管，重新登录在
 * 授权中心。
 */
export function copilotPresentationView(
  { t, locale, display, surface }: QuotaViewContext,
  view: QuotaPresentation,
  now = Date.now(),
): QuotaView {
  if (view.status === "failed" || isPastShownUntil(view, now)) {
    if (surface === "expanded") return null;
    const expired =
      view.failure?.kind === "loginExpired" ||
      view.failure?.kind === "tokenRefreshPending";
    return {
      kind: "failed",
      reason: failureReason(t, view.failure),
      expandedReason: expired
        ? t("subscription.expiredHintAccounts")
        : undefined,
    };
  }
  if (view.status === "hidden") return null;

  const plan = surface === "account" ? undefined : view.planName;
  const fmt = (n: number) => n.toLocaleString(locale);
  const rows = view.lines
    .filter((line) => !line.compactOnly)
    .sort((a, b) => a.position - b.position)
    .flatMap((line): QuotaRow[] => {
      if (line.subject.kind !== "copilot") return [];
      const item = line.subject.item;
      const label = t(COPILOT_ITEM_LABEL_KEYS[item]);
      if (line.value.kind === "notIncluded") {
        if (surface === "card") return [];
        // 额度条的位置写一句灰字，数值格空着
        const caption = t("subscription.copilotNotIncluded");
        return [
          {
            label,
            line: {
              key: item,
              text: caption,
              caption,
              value: "",
              tone: "normal",
              left: 100,
              label,
              detail: plan || undefined,
            },
          },
        ];
      }
      if (line.value.kind !== "percent") return [];
      const count = t("subscription.copilotCount", {
        remaining: fmt(line.value.remaining ?? 0),
        total: fmt(line.value.total ?? 0),
      });
      return [
        {
          label,
          line: {
            ...percentLine(t, {
              key: item,
              left: line.value.leftPercent,
              label,
              resetsAt: line.resetsAt,
              window: COPILOT_ITEM_WINDOW[item],
              display,
            }),
            detail: [plan, count].filter(Boolean).join(" · "),
          },
        },
      ];
    });
  if (rows.length === 0) return null;
  return { kind: "rows", rows, title: view.planName || undefined };
}

type TieredPlan = QuotaPlanDetail & { tier: QuotaPlanTier };

/** 脚本结果里的一条按档画：`inline` 时并进卡片分组的写组名。 */
function planTierRow(
  t: TFunction,
  plan: TieredPlan,
  key: string,
  { inline, display }: { inline: boolean; display: QuotaDisplay },
): QuotaRow {
  const name = plan.name || "";
  const { cardGroup, leftPercent, resetsAt, window } = plan.tier;
  const { label, grouped, compact } = cardGroupLabel(
    t,
    name,
    cardGroup,
    inline,
  );
  return {
    label,
    line: percentLine(t, {
      key,
      left: leftPercent,
      label,
      resetsAt,
      window,
      short: grouped ? label : tierShortLabel(t, name),
      display,
      compact,
    }),
  };
}

/** 脚本结果里的一个套餐 → 一行（名字和明细进悬停说明）；没有数可写的为 null */
function planLine(
  t: TFunction,
  plan: QuotaPlanDetail,
  index: number,
): QuotaLine | null {
  const key = `${index}-${plan.name ?? ""}`;
  const amount = (value: number | null) =>
    `${value === null ? "∞" : value.toFixed(2)}${plan.unit ? ` ${plan.unit}` : ""}`;
  const detail = [
    plan.name,
    plan.total !== null || plan.totalUnlimited
      ? `${t("usage.total")} ${amount(plan.total)}`
      : "",
    plan.used !== null || plan.usedUnlimited
      ? `${t("usage.used")} ${amount(plan.used)}`
      : "",
    plan.note,
  ]
    .filter(Boolean)
    .join(" · ");

  switch (plan.kind) {
    case "expired":
      return expiredLine(t, plan.invalidMessage || detail || undefined, key);
    case "balance":
      return balanceLine(t, {
        key,
        remaining: plan.remaining ?? 0,
        total: plan.total,
        unit: plan.unit,
        detail: detail || undefined,
      });
    case "used":
      return {
        key,
        left: Infinity,
        tone: "plain",
        text: `${t("usage.used")} ${amount(plan.used)}`,
        detail: detail || undefined,
      };
    default:
      return null;
  }
}

/**
 * 一张卡按用量配置查的额度（第三方余额 / Coding Plan 套餐 / 自定义脚本）。
 *
 * - Coding Plan 模板（`tiered`）、每一条都按百分比给：按档写剩余（或已用）百分比，卡片上
 *   同一组只留用得最多的那档并附逐档的下拉，展开时逐档列出。智谱按量账户没有套餐时后端回落
 *   成账户余额（单位是币种不是 %），走下面的余额样式；
 * - 其余按套餐逐条画：套餐过期 / 余额 / 只有已用，名字和明细进悬停说明；展开时每个套餐
 *   一行，附带的说明接在后面。
 *
 * 没查到写「额度查询失败」加后端给的报错；查成功但没有可画的不显示。
 */
export function scriptPresentationView(
  { t, display, surface }: QuotaViewContext,
  view: QuotaPresentation,
  { tiered = false }: { tiered?: boolean } = {},
  now = Date.now(),
): QuotaView {
  const title = t("usage.planUsage");
  // 最近一次没查成、又不是「留着上一次的结果照常展示」
  const failed =
    view.status === "failed" ||
    isPastShownUntil(view, now) ||
    (view.failure !== null && !view.stale);
  if (failed) {
    return {
      kind: "failed",
      reason: view.failure?.message || t("usage.queryFailed"),
      title,
    };
  }
  const plans = view.plans;
  if (plans.length === 0) return null;

  const inline = surface === "card";
  if (tiered && plans.every((plan): plan is TieredPlan => plan.tier !== null)) {
    const tiers = plans as TieredPlan[];
    const shown = inline ? tiers.filter((plan) => plan.tier.cardShown) : tiers;
    const rows = shown.map((plan, index) => {
      const row = planTierRow(t, plan, `${index}-${plan.name || ""}`, {
        inline,
        display,
      });
      return { ...row, line: { ...row.line, detail: view.planName ?? "" } };
    });
    // 卡片把几档合成了一行时附逐档的下拉（只列有自己文案的档）
    const known = tiers.filter((plan) => isKnownTierName(plan.name || ""));
    const slots = new Set(
      known.map((plan) => plan.tier.cardGroup ?? `tier:${plan.name}`),
    );
    const breakdown: QuotaBreakdown | undefined =
      inline && slots.size !== known.length
        ? {
            title: t("quota.windows.title"),
            openLabel: t("quota.windows.showAll"),
            items: known.map((plan) => {
              const { label, line } = planTierRow(t, plan, plan.name || "", {
                inline: false,
                display,
              });
              return {
                key: line.key,
                label,
                hint: resetText(t, line) ?? undefined,
                value: line.value ?? line.text,
                tone: line.tone,
              };
            }),
          }
        : undefined;
    return {
      kind: "rows",
      rows,
      breakdown,
      title: view.planName || title,
    };
  }

  const rows = plans.flatMap((plan, index): QuotaRow[] => {
    const line = planLine(t, plan, index);
    if (!line) return [];
    return inline
      ? [{ label: "", line }]
      : [
          {
            label: plan.name || "—",
            line: { ...line, value: line.text },
            note: plan.note ?? undefined,
          },
        ];
  });
  return rows.length > 0 ? { kind: "rows", rows, title } : null;
}
