import type { TFunction } from "i18next";
import type {
  QuotaLineValue,
  QuotaPresentation,
  QuotaViewLine,
} from "@/lib/api/subscription";
import { failureReason, isPastShownUntil } from "./presentationViews";
import {
  countdownStr,
  failedLines,
  formatRelativeTime,
  RESET_EXPIRING_SOON_MS,
  shortDate,
  type QuotaBreakdownItem,
  type QuotaDisplay,
  type QuotaLine,
  type QuotaTone,
} from "./quotaRules";
import type { QuotaView, QuotaViewContext } from "./quotaView";

/**
 * CodeBuddy / WorkBuddy 的套餐积分（同一套计费后端）：后端的展示模型 → 要画的东西。模型里
 * 是一行积分（按比例，或不限量只有已用）加上还没到期的各笔积分；这里按版面排行、写文字。
 */

/** 积分数：一万以上用紧凑写法（「12.3万」「12.3K」） */
export function formatCredits(value: number, locale: string): string {
  try {
    return new Intl.NumberFormat(
      locale,
      value >= 10_000
        ? { notation: "compact", maximumFractionDigits: 1 }
        : { maximumFractionDigits: value < 100 ? 2 : 0 },
    ).format(value);
  } catch {
    return String(Math.round(value));
  }
}

type CreditsValue = Extract<QuotaLineValue, { kind: "percent" | "unlimited" }>;

/** 模型里的积分那一行；还没有结果时为 null */
function creditsOf(view: QuotaPresentation): {
  value: CreditsValue;
  line: QuotaViewLine;
  enterprise: boolean;
} | null {
  if (view.status !== "lines") return null;
  for (const line of view.lines) {
    if (
      line.subject.kind === "credits" &&
      (line.value.kind === "percent" || line.value.kind === "unlimited")
    ) {
      return {
        value: line.value,
        line,
        enterprise: line.subject.enterprise,
      };
    }
  }
  return null;
}

/** 积分行的颜色：后端按实际比例（不取整）算好了用完 / 快用完 */
const creditsTone = (line: QuotaViewLine): QuotaTone =>
  line.usedUp ? "danger" : line.almostOut ? "warning" : "normal";

/** 按比例的积分：剩余 / 已用 / 总量三个数写成的文字，和画条用的剩余百分比 */
function countedCredits(
  value: Extract<CreditsValue, { kind: "percent" }>,
  locale: string,
) {
  const remainingCount = value.remaining ?? 0;
  return {
    remaining: formatCredits(remainingCount, locale),
    used: formatCredits(value.used ?? 0, locale),
    total: formatCredits(value.total ?? 0, locale),
    /** 没有剩余积分了（比例是不是零另算，见后端 `Credits::lines`） */
    usedUp: remainingCount <= 0,
    leftPct: 100 - value.usedPercent,
  };
}

/**
 * 积分最早哪天到期：「496 积分 11月30日到期」，三天内到期时标橙。按日期合并，不止一个日期时
 * 可以点开逐条看。没有会到期的积分（或这次没查到套餐明细）时为 null。缓存着的模型里已经
 * 过了到期时间的那几笔不再算。
 */
function creditExpiryLine(
  t: TFunction,
  view: QuotaPresentation,
  locale: string,
  lineKey: string,
  now: number,
): QuotaLine | null {
  const groups: { key: string; at: number | null; credits: number }[] = [];
  // 后端已按到期先后排好，不会过期的在最后
  const expiries = view.lines
    .filter((line) => line.subject.kind === "creditExpiry")
    .sort((a, b) => a.position - b.position);
  for (const { value } of expiries) {
    if (value.kind !== "expiring") continue;
    const { amount, expiresAt } = value;
    if (expiresAt !== null && expiresAt <= now) continue;
    const key =
      expiresAt === null
        ? "no_expiry"
        : shortDate(new Date(expiresAt).toISOString(), locale);
    const last = groups[groups.length - 1];
    if (last?.key === key) last.credits += amount;
    else groups.push({ key, at: expiresAt, credits: amount });
  }
  const first = groups[0];
  if (!first || first.at === null) return null;

  const soon = (at: number | null) =>
    at !== null && at - now < RESET_EXPIRING_SOON_MS;
  const credits = formatCredits(first.credits, locale);
  const date = first.key;
  const items: QuotaBreakdownItem[] = groups.map(({ key, at, credits }) => {
    const countdown =
      at === null ? null : countdownStr(new Date(at).toISOString(), now);
    return {
      key,
      label: at === null ? t("workbuddy.quota.noExpiry") : key,
      hint: countdown
        ? t("workbuddy.quota.inTime", { time: countdown })
        : undefined,
      value: formatCredits(credits, locale),
      tone: soon(at) ? "warning" : "plain",
    };
  });
  return {
    key: lineKey,
    left: Infinity,
    tone: soon(first.at) ? "warning" : "plain",
    emphasis: date,
    text: t("workbuddy.quota.expiresOn", { credits, date }),
    value: credits,
    caption: t("workbuddy.quota.expiresOnShort", { date }),
    breakdown:
      groups.length > 1
        ? {
            title: t("workbuddy.quota.expiryTitle"),
            openLabel: t("workbuddy.quota.expiryShowAll"),
            items,
          }
        : undefined,
  };
}

/**
 * CodeBuddy 的套餐积分：一行「套餐名  额度条  剩余积分」，悬停写全总量 / 剩余 / 已用；有会到期的
 * 积分时第二行写最早到期的那笔。卡片上没有档名一列，套餐名并进文字（到期那行不带标签）；
 * 授权中心的账号行第二行已显示套餐，标签只写「积分 / 企业版」。
 */
export function codebuddyPresentationView(
  { t, locale, display, surface }: QuotaViewContext,
  view: QuotaPresentation,
  now = Date.now(),
): QuotaView {
  if (view.status === "failed" || isPastShownUntil(view, now)) {
    return {
      kind: "failed",
      reason:
        view.failure?.kind === "tokenRefreshPending"
          ? t("authCenter.codebuddy.quota.refreshPending", {
              defaultValue: "令牌待 CodeBuddy 续期，切到这个号用一次后再查",
            })
          : failureReason(t, view.failure),
    };
  }
  const credits = creditsOf(view);
  if (!credits) return null;

  const onCard = surface === "card";
  const label =
    (surface === "account" ? null : view.planName) ||
    (credits.enterprise
      ? t("authCenter.codebuddy.quota.enterprise", { defaultValue: "企业版" })
      : t("authCenter.codebuddy.quota.credits", { defaultValue: "积分" }));
  const withLabel = (text: string) => (onCard ? `${label} ${text}` : text);

  if (credits.value.kind === "unlimited") {
    const used = formatCredits(credits.value.used ?? 0, locale);
    const caption = t("authCenter.codebuddy.quota.unlimited", {
      defaultValue: "不限量",
    });
    return {
      kind: "rows",
      rows: [
        {
          label,
          line: {
            key: "codebuddy_credits",
            left: Infinity,
            tone: "normal",
            text: withLabel(caption),
            caption,
            value: used,
            detail: t("authCenter.codebuddy.quota.usedDetail", {
              defaultValue: "本周期已用 {{used}} 积分",
              used,
            }),
          },
        },
      ],
    };
  }

  const { remaining, used, total, usedUp, leftPct } = countedCredits(
    credits.value,
    locale,
  );
  const showUsed = display === "used";
  const value = usedUp ? t("quota.usedUp") : showUsed ? used : remaining;
  // 和 WorkBuddy 一样：最早到期的积分另起一行（同一套计费后端）
  const expiry = creditExpiryLine(t, view, locale, "codebuddy_expiry", now);
  return {
    kind: "rows",
    rows: [
      {
        label,
        line: {
          key: "codebuddy_credits",
          left: leftPct,
          bar: showUsed ? 100 - leftPct : leftPct,
          tone: creditsTone(credits.line),
          text: withLabel(value),
          value,
          detail: t("authCenter.codebuddy.quota.detail", {
            defaultValue:
              "积分剩余 {{remaining}} / 共 {{total}}，已用 {{used}}",
            remaining,
            total,
            used,
          }),
        },
      },
      ...(expiry ? [{ label: t("workbuddy.quota.expiry"), line: expiry }] : []),
    ],
  };
}

/** 没刷新成时补的一句说明（显示的是上次结果时） */
export function workbuddyStaleNote(
  t: TFunction,
  view: Pick<QuotaPresentation, "unavailable">,
): string | undefined {
  switch (view.unavailable) {
    case "notRunning":
      return t("workbuddy.quota.staleNotRunning");
    case "notCurrent":
      return t("workbuddy.quota.staleNotCurrent");
    case "notSignedIn":
      return t("workbuddy.quota.staleNotSignedIn");
    case "failed":
      return t("workbuddy.quota.staleFailed");
    default:
      return undefined;
  }
}

/** 积分那一行：剩余（或按设置写已用）/ 总量，条按剩余比例画，悬停写全剩余 / 总量 / 已用。 */
function workbuddyCreditsLine(
  t: TFunction,
  view: QuotaPresentation,
  locale: string,
  display: QuotaDisplay,
): QuotaLine | null {
  const credits = creditsOf(view);
  if (!credits) return null;
  const planName = view.planName ?? undefined;
  if (credits.value.kind === "unlimited") {
    // 不限额的企业号：没有比例可画，只写已用
    const used = formatCredits(credits.value.used ?? 0, locale);
    const unlimited = t("workbuddy.quota.unlimited");
    const text = t("workbuddy.quota.unlimitedUsed", { used });
    return {
      key: "workbuddy_credits",
      left: Infinity,
      tone: "normal",
      text,
      value: unlimited,
      caption: unlimited,
      detail: [planName, text, workbuddyStaleNote(t, view)]
        .filter(Boolean)
        .join(" · "),
    };
  }
  const { remaining, used, total, usedUp, leftPct } = countedCredits(
    credits.value,
    locale,
  );
  const showUsed = display === "used";
  const value = usedUp ? t("quota.usedUp") : showUsed ? used : remaining;
  const text = usedUp
    ? t("workbuddy.quota.usedUp", { total })
    : showUsed
      ? t("workbuddy.quota.usedOf", { used, total })
      : t("workbuddy.quota.leftOf", { remaining, total });
  return {
    key: "workbuddy_credits",
    left: leftPct,
    bar: showUsed ? 100 - leftPct : leftPct,
    tone: creditsTone(credits.line),
    text,
    value,
    detail: [
      planName,
      t("workbuddy.quota.detail", { remaining, total, used }),
      workbuddyStaleNote(t, view),
    ]
      .filter(Boolean)
      .join(" · "),
  };
}

/** 还没有任何结果、WorkBuddy 又没在运行的当前账号：提示打开它 */
const opensToQuery = (view: QuotaPresentation) =>
  view.unavailable === "notRunning" && view.currentLogin === true;

/**
 * 卡片右侧的额度列：积分一行；第二行写最早到期的积分，显示的是上次结果（WorkBuddy 没在运行等）
 * 时改写「xx 更新」，除非积分三天内就到期。
 * 还没有任何结果时：当前账号且 WorkBuddy 没运行 → 提示打开它；查询失败 → 「额度没查到」；其余不显示。
 */
function workbuddyCardLines(
  t: TFunction,
  view: QuotaPresentation,
  locale: string,
  display: QuotaDisplay,
  now: number,
): QuotaLine[] | null {
  const credits = workbuddyCreditsLine(t, view, locale, display);
  if (credits) {
    const lines = [credits];
    const expiry = creditExpiryLine(t, view, locale, "workbuddy_expiry", now);
    if (expiry && (expiry.tone === "warning" || !view.unavailable)) {
      lines.push(expiry);
    } else if (view.unavailable && view.queriedAt !== null) {
      lines.push({
        key: "workbuddy_stale",
        left: Infinity,
        tone: "muted",
        text: t("quota.updatedAt", {
          time: formatRelativeTime(view.queriedAt, now, t),
        }),
        detail: workbuddyStaleNote(t, view),
      });
    }
    return lines;
  }
  if (opensToQuery(view)) {
    return [
      {
        key: "workbuddy_not_running",
        left: Infinity,
        tone: "muted",
        text: t("workbuddy.quota.openToQuery"),
        detail: t("workbuddy.quota.onlyWhileRunning"),
      },
    ];
  }
  if (view.unavailable === "failed") {
    return failedLines(
      t,
      view.failure?.message || t("workbuddy.quota.unavailable"),
    );
  }
  return null;
}

/**
 * WorkBuddy 的套餐积分。卡片上：积分一行，第二行写最早到期的积分或「xx 更新」（显示的是上次
 * 结果时）；授权中心 / 展开：一行「套餐名  额度条  剩余积分」加到期一行，悬停写全剩余 / 总量 /
 * 已用，显示的是上次结果时悬停说明原因。还没有结果时：当前号且 WorkBuddy 没运行给一句提示，
 * 查询失败写「额度没查到」，其余不显示。`planInLabel`：行标签用套餐名；授权中心把套餐放在
 * 账号第二行，传 false 只写「积分」。不限量的企业号只写已用。
 */
export function workbuddyPresentationView(
  { t, locale, display, surface, planInLabel = true }: QuotaViewContext,
  view: QuotaPresentation,
  now = Date.now(),
): QuotaView {
  if (surface === "card") {
    const lines = workbuddyCardLines(t, view, locale, display, now);
    return lines
      ? { kind: "rows", rows: lines.map((line) => ({ label: "", line })) }
      : null;
  }
  const credits = workbuddyCreditsLine(t, view, locale, display);
  if (credits) {
    const expiry = creditExpiryLine(t, view, locale, "workbuddy_expiry", now);
    return {
      kind: "rows",
      rows: [
        {
          label:
            (planInLabel ? view.planName : null) ??
            t("workbuddy.quota.credits"),
          line: credits,
        },
        ...(expiry
          ? [{ label: t("workbuddy.quota.expiry"), line: expiry }]
          : []),
      ],
    };
  }
  if (opensToQuery(view)) {
    const caption = t("workbuddy.quota.openToQuery");
    return {
      kind: "rows",
      rows: [
        {
          label: t("workbuddy.quota.credits"),
          line: {
            key: "workbuddy_not_running",
            left: Infinity,
            tone: "muted",
            text: caption,
            caption,
            value: "",
            detail: t("workbuddy.quota.onlyWhileRunning"),
          },
        },
      ],
    };
  }
  if (view.unavailable === "failed") {
    return {
      kind: "failed",
      reason: view.failure?.message || t("workbuddy.quota.unavailable"),
    };
  }
  return null;
}
