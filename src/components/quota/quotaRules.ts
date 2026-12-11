import type { TFunction } from "i18next";
import type { QuotaTier, ResetCredits } from "@/types/subscription";
import type { QuotaPace } from "./quotaPace";

/**
 * 额度的文字和颜色（v7 QuotaSpec）：按档的百分比默认写「剩余」，设置里可改成「已用」（见 QuotaDisplay）；
 * 余额、Credits、重置次数始终写剩下的。颜色一律按剩余算，只给数值上色（见 emphasis）：平时绿色；
 * 任一档剩余不到 20% 橙色（余额不算，见 balanceLine）；用完 / 过期 / 没查到整句红色。卡片最多两行：
 * 档数更多时，第一行固定写窗口最短的那档，其余并成一行（见 cardRows）。
 */
/** 按档的百分比写剩余还是已用（设置 `quotaDisplay`，#8024） */
export type QuotaDisplay = "left" | "used";

/** plain：数值不表示额度好坏（「已用 $3.20」），不上色 */
export type QuotaTone = "normal" | "warning" | "danger" | "muted" | "plain";

export interface QuotaLine {
  key: string;
  /** 原始档位标识（调用方覆写 React `key` 时仍保留给时间进度计算使用） */
  tierName?: string;
  paceWindow?: QuotaTier["paceWindow"];
  text: string;
  /** 不带档名的值（「剩余 62%」），额度条里档名单独一列 */
  value?: string;
  tone: QuotaTone;
  /** 句子里按 tone 上色的那段数值（「62%」「¥82.10」），其余字保持灰色；没有时整句上色 */
  emphasis?: string;
  /** 剩余百分比；余额没有总额时是 Infinity，失败 / 过期是负数（排在最前） */
  left: number;
  /** 额度条画多长（0–100）；不给时按剩余画（见 barPercent） */
  bar?: number;
  /** 额度条和数值的展示口径（剩余或已用），供时间进度闸刀对齐方向 */
  display?: QuotaDisplay;
  /** 档位窗口仅靠剩余天数推断（如 Grok）时禁用时间进度估算，避免误判 */
  paceDisabled?: boolean;
  /** 悬停时补充的一句（套餐名、失败原因）；重置时间不写这里，见 resetsAt */
  detail?: string;
  /** 次数明细（如 Copilot 的「剩余 19,500 / 共 20,000」或「已用 500 / 共 20,000」），用于详情弹窗 */
  countText?: string;
  /** 档名（「5 小时」），悬停说明里接在重置倒计时前面 */
  label?: string;
  /** 这档下次重置的时间；倒计时在渲染时按当前时间现算（resetText / lineHint） */
  resetsAt?: string | null;
  /** 并进卡片合并行时的写法（「每周 64%」）；只有按档的额度行才有 */
  short?: string;
  /** 档位窗口的长短次序，越小越短（见 TIER_WINDOW_ORDER） */
  window?: number;
  /** 没有比例可画时，额度条的位置改写这句（重置次数写最早的到期日） */
  caption?: string;
  /** 一行写不下的明细，点开额度行时逐条列出（重置次数按到期日分组） */
  breakdown?: QuotaBreakdown;
}

export interface QuotaBreakdown {
  title: string;
  /** 点开按钮的无障碍名字 */
  openLabel: string;
  items: QuotaBreakdownItem[];
  /** 分隔线下面另列的几条（卡片上点开重置次数时，附带 Credits 余额） */
  footer?: QuotaBreakdownItem[];
  /** 快照查询时间戳（Unix 毫秒），用于在明细弹窗刷新倒计时时保持节奏锚定到查询时刻 */
  queriedAt?: number | null;
}

export interface QuotaBreakdownItem {
  key: string;
  /** 「10月12日」/「不会过期」 */
  label: string;
  /** 「8d3h后」 */
  hint?: string;
  /** 「2 次」 */
  value: string;
  tone: QuotaTone;
  /** 相对周期时间进度的节奏状态（各档额度明细展示高低标签用） */
  pace?: QuotaPace | null;
  /** 重置时间（弹窗保持打开跨过重置点时用于实时隐藏过期徽标） */
  resetsAt?: string | null;
  /** 原始档位行（传入时明细弹窗按实时时钟刷新倒计时，并在跨过重置点后自动隐藏过期节奏） */
  line?: QuotaLine;
}

export const WARN_BELOW_PERCENT = 20;

export function toneForLeft(left: number): QuotaTone {
  if (left <= 0) return "danger";
  if (left < WARN_BELOW_PERCENT) return "warning";
  return "normal";
}

/** 中文里档名以字母数字结尾（「每周 Opus」）时，和后面的「剩余」隔一个空格 */
function labelParams(label: string) {
  return {
    label,
    labelSp: /[A-Za-z0-9]$/.test(label) ? `${label} ` : label,
  };
}

/** 计算倒计时的纯时间字符串，如 "2h30m"、"3d12h" */
export function countdownStr(
  resetsAt: string | null | undefined,
  now = Date.now(),
) {
  if (!resetsAt) return null;
  const diffMs = new Date(resetsAt).getTime() - now;
  if (!Number.isFinite(diffMs) || diffMs <= 0) return null;
  const hours = Math.floor(diffMs / (1000 * 60 * 60));
  const minutes = Math.floor((diffMs % (1000 * 60 * 60)) / (1000 * 60));
  const pad = (n: number) => String(n).padStart(2, "0");
  if (hours > 24) return `${Math.floor(hours / 24)}d${pad(hours % 24)}h`;
  if (hours > 0) return `${hours}h${pad(minutes)}m`;
  return `${minutes}m`;
}

/** 档位窗口的长短：卡片第一行写最短的那档；不认识的档排最后 */
const TIER_WINDOW_ORDER: Record<string, number> = {
  five_hour: 0,
  agy_gemini_five_hour: 0,
  agy_third_party_five_hour: 0,
  gemini_pro: 1,
  gemini_flash: 1,
  gemini_flash_lite: 1,
  seven_day: 2,
  seven_day_fable: 2,
  seven_day_opus: 2,
  seven_day_sonnet: 2,
  agy_gemini_argon_weekly: 2,
  weekly_limit: 2,
  "30_day": 3,
  monthly: 3,
  kimi_monthly_total: 3,
  kimi_monthly_code: 3,
  credits: 3,
  premium: 3,
};
const UNKNOWN_WINDOW = 9;

/**
 * 一档额度 → 额度行。`short` 给了才能并进卡片的合并行（英日用短档名，放得下 136px 那一列）；
 * `display` 为 used 时数值和额度条都按已用写，颜色、挑哪几档仍按剩余
 */
export function tierLine(
  t: TFunction,
  tier: Pick<QuotaTier, "name" | "utilization" | "resetsAt" | "paceWindow">,
  label: string,
  {
    short,
    display = "left",
    compact = false,
    paceDisabled = false,
  }: {
    short?: string;
    display?: QuotaDisplay;
    compact?: boolean;
    paceDisabled?: boolean;
  } = {},
): QuotaLine {
  const left = Math.max(0, Math.round(100 - (tier.utilization ?? 0)));
  const used = display === "used";
  const shown = used ? 100 - left : left;
  const params = labelParams(label);
  return {
    key: tier.name,
    tierName: tier.name,
    paceWindow: tier.paceWindow,
    left,
    bar: shown,
    display,
    ...(paceDisabled ? { paceDisabled: true } : {}),
    tone: toneForLeft(left),
    emphasis: left <= 0 ? undefined : `${shown}%`,
    text:
      left <= 0
        ? t("quota.tierUsedUp", params)
        : compact
          ? t("quota.tierShort", { label, value: shown })
          : t(used ? "quota.tierUsed" : "quota.tierLeft", {
              ...params,
              value: shown,
            }),
    value:
      left <= 0
        ? t("quota.usedUp")
        : t(used ? "quota.used" : "quota.left", { value: shown }),
    label,
    resetsAt: tier.resetsAt,
    short:
      short === undefined
        ? undefined
        : t("quota.tierShort", { label: short, value: shown }),
    window: TIER_WINDOW_ORDER[tier.name] ?? UNKNOWN_WINDOW,
  };
}

/** 额度条的长度（0–100）：按档的行跟着显示方式，其余按剩余；没有比例的（余额无总额）画满 */
export function barPercent(line: Pick<QuotaLine, "bar" | "left">): number {
  const value = line.bar ?? line.left;
  return Number.isFinite(value) ? Math.max(0, Math.min(100, value)) : 100;
}

/** 「2h30m后重置」；没有重置时间或已经过了时为 null */
export function resetText(
  t: TFunction,
  line: Pick<QuotaLine, "resetsAt">,
  now = Date.now(),
): string | null {
  const countdown = countdownStr(line.resetsAt, now);
  return countdown ? t("subscription.resetsIn", { time: countdown }) : null;
}

/** 一行额度的悬停说明：补充说明 + 「档名 · x 后重置」；两样都没有时就是这行本身 */
export function lineHint(t: TFunction, line: QuotaLine, now = Date.now()) {
  const reset = resetText(t, line, now);
  return (
    [line.detail, reset && (line.label ? `${line.label} · ${reset}` : reset)]
      .filter(Boolean)
      .join(" · ") || line.text
  );
}

/** 最早那次重置三天内就过期时加深提醒 */
export const RESET_EXPIRING_SOON_MS = 3 * 24 * 60 * 60 * 1000;

/** 排在所有档位之后：卡片合并时跟在每周那档后面（「每周 64% · 重置 1 次」） */
const RESET_CREDITS_WINDOW = UNKNOWN_WINDOW + 1;

/** 「11月30日」；不是今年时带年份 */
export function shortDate(iso: string, locale: string): string {
  const date = new Date(iso);
  const sameYear = date.getFullYear() === new Date().getFullYear();
  try {
    return new Intl.DateTimeFormat(
      locale,
      sameYear
        ? { month: "short", day: "numeric" }
        : { year: "numeric", month: "short", day: "numeric" },
    ).format(date);
  } catch {
    return date.toLocaleDateString();
  }
}

/**
 * ChatGPT 订阅存下的限额重置 → 额度行；一次都没有时不显示（null）。
 * 查询之后才过期的也在这里去掉（额度会缓存一阵）。
 */
export function resetCreditsLine(
  t: TFunction,
  credits: ResetCredits | null | undefined,
  {
    now = Date.now(),
    locale,
    footer,
  }: { now?: number; locale: string; footer?: QuotaBreakdownItem[] },
): QuotaLine | null {
  const expiries = (credits?.expiresAt ?? []).filter((at) => {
    if (!at) return true;
    const ms = Date.parse(at);
    return !Number.isFinite(ms) || ms > now;
  });
  const count = expiries.length;
  if (count === 0) return null;

  // 后端已按到期先后排好，不过期的在最后
  const first = expiries[0];
  const firstMs = first ? Date.parse(first) : NaN;
  const date =
    first && Number.isFinite(firstMs) ? shortDate(first, locale) : null;
  const expiringSoon =
    Number.isFinite(firstMs) && firstMs - now < RESET_EXPIRING_SOON_MS;

  return {
    key: "reset_credits",
    left: Infinity,
    tone: expiringSoon ? "warning" : "normal",
    emphasis: String(count),
    text: t("quota.resetCredits.left", { count }),
    value: t("quota.resetCredits.value", { count }),
    short: t("quota.resetCredits.short", { count }),
    caption: date
      ? t("quota.resetCredits.expiresOn", { date })
      : t("quota.resetCredits.noExpiry"),
    detail: date
      ? t("quota.resetCredits.detail", { count, date })
      : t("quota.resetCredits.detailNoExpiry", { count }),
    window: RESET_CREDITS_WINDOW,
    // 只有一次时行里已经写全了，不用再点开；除非还要附带别的（footer）
    breakdown:
      count > 1 || footer?.length
        ? {
            title: t("quota.resetCredits.title"),
            openLabel: t("quota.resetCredits.showAll", { count }),
            items: resetCreditGroups(t, expiries, { now, locale }),
            footer: footer?.length ? footer : undefined,
          }
        : undefined,
  };
}

/**
 * Codex Credits 按 API 价计量：官方价目表每百万 token 的 Credits 数 = API 美元价 × 25
 * （GPT-6 Astra 输入 250 Credits ↔ $10，Sol、Luna 同比），即 1 Credit = $0.04。
 * 接口不给这个比例，OpenAI 改价时只改这里
 */
export const CODEX_USD_PER_CREDIT = 0.04;

/** 排在重置次数之后 */
const CREDITS_WINDOW = RESET_CREDITS_WINDOW + 1;

/**
 * ChatGPT 订阅买的 Codex Credits 余额 → 额度行；没有时不显示（null）。
 * 展开时额度条位置写 Credits 数、数值写约合美元（钱在最后）；卡片上只用美元（short / text）
 */
export function creditsLine(
  t: TFunction,
  balance: number | null | undefined,
  { locale }: { locale: string },
): QuotaLine | null {
  if (typeof balance !== "number" || !Number.isFinite(balance) || balance <= 0)
    return null;
  const usd = Math.round(balance * CODEX_USD_PER_CREDIT);
  // 美元取整、不加千位分隔（「约 $2500」）；不到 $1 时写「< $1」
  const dollars = usd >= 1 ? `$${usd}` : "<$1";
  let count: string;
  try {
    count = new Intl.NumberFormat(locale, { maximumFractionDigits: 2 }).format(
      balance,
    );
  } catch {
    count = String(balance);
  }
  return {
    key: "credits_balance",
    left: Infinity,
    tone: "normal",
    emphasis: dollars,
    text: t("quota.credits.text", { usd: dollars }),
    value: t("quota.credits.usd", { usd: dollars }),
    short: dollars,
    caption: count,
    detail: t("quota.credits.detail", { balance: count, usd: dollars }),
    window: CREDITS_WINDOW,
  };
}

/** Credits 余额写成下拉里的一条（「Credits  62,500  约 $2500」），钱在最后 */
export function creditsBreakdownItem(
  t: TFunction,
  line: QuotaLine,
): QuotaBreakdownItem {
  return {
    key: line.key,
    label: t("quota.credits.label"),
    hint: line.caption,
    value: line.value ?? line.text,
    tone: line.tone,
  };
}

/** 同一天到期的并成一条（「10月12日 · 8d3h后 · 2 次」），不过期的排最后 */
function resetCreditGroups(
  t: TFunction,
  expiries: (string | null)[],
  { now, locale }: { now: number; locale: string },
): QuotaBreakdownItem[] {
  // 解析不出的到期时间和后端一样当作不过期
  const groups = new Map<string, { at: string | null; count: number }>();
  for (const at of expiries) {
    const known = at && Number.isFinite(Date.parse(at)) ? at : null;
    const key = known ? shortDate(known, locale) : "no_expiry";
    const group = groups.get(key);
    if (group) group.count += 1;
    else groups.set(key, { at: known, count: 1 });
  }
  return [...groups].map(([key, { at, count }]) => {
    const countdown = countdownStr(at, now);
    return {
      key,
      label: at ? key : t("quota.resetCredits.noExpiry"),
      hint: countdown
        ? t("quota.resetCredits.inTime", { time: countdown })
        : undefined,
      value: t("quota.resetCredits.times", { count }),
      tone:
        at && Date.parse(at) - now < RESET_EXPIRING_SOON_MS
          ? "warning"
          : "normal",
    };
  });
}

/**
 * 余额一律灰色，只有用完才变红：不做「快用完」的加深。几张卡片的余额深浅不一，
 * 读起来像出了什么错，而不是「快用完了」（10-04 Jason 定）。left 照旧按总额算，
 * 展开时的条长、多行时挑哪几行还用它
 */
export function balanceLine(
  t: TFunction,
  {
    key = "balance",
    remaining,
    total,
    unit,
    detail,
  }: {
    key?: string;
    remaining: number;
    total?: number | null;
    unit?: string | null;
    detail?: string;
  },
): QuotaLine {
  const hasTotal = typeof total === "number" && total > 0;
  const left =
    remaining <= 0 ? 0 : hasTotal ? (remaining / total) * 100 : Infinity;
  // 用完也照写金额（欠费就是负数，#8812），整行变红；`|| 0` 把 -0 归成 0，免得显示 -0.00
  const amount = Number(remaining.toFixed(2)) || 0;
  const value = `${amount.toFixed(2)}${unit ? ` ${unit}` : ""}`;
  return {
    key,
    left,
    tone: remaining <= 0 ? "danger" : "normal",
    emphasis: remaining <= 0 ? undefined : value,
    text: t("quota.balance", { value }),
    detail,
  };
}

export function expiredLine(
  t: TFunction,
  detail?: string,
  key = "expired",
): QuotaLine {
  return {
    key,
    left: -1,
    tone: "danger",
    text: t("quota.planExpired"),
    detail,
  };
}

/** 查询失败那一行的 key：额度列靠它判断这次重查有没有成功 */
export const FAILED_LINE_KEY = "failed";

/** 查询失败：第一行红字，第二行灰字写原因 */
export function failedLines(t: TFunction, reason?: string | null): QuotaLine[] {
  const lines: QuotaLine[] = [
    {
      key: FAILED_LINE_KEY,
      left: -2,
      tone: "danger",
      text: t("quota.failed"),
    },
  ];
  const text = reason?.trim();
  if (text) lines.push({ key: "reason", left: -2, tone: "muted", text });
  return lines;
}

/** 卡片上最多留几行：留剩余最少的，再按原顺序排回去 */
export function pickLines(lines: QuotaLine[], max = 2): QuotaLine[] {
  if (lines.length <= max) return lines;
  return lines
    .map((line, index) => ({ line, index }))
    .sort((a, b) => a.line.left - b.line.left)
    .slice(0, max)
    .sort((a, b) => a.index - b.index)
    .map(({ line }) => line);
}

/** 合并行最多几段，再多就放不下了 */
const MERGED_MAX = 2;

/**
 * 卡片上的各行，每行一段或几段。放得下就一档一行；放不下时，按档的额度第一行固定写窗口
 * 最短的那档（位置不随用量跳），其余并成一行（多于两段留剩余最少的）；其他额度行
 * （余额、失败）照旧留剩余最少的几行
 */
export function cardRows(lines: QuotaLine[], max = 2): QuotaLine[][] {
  if (lines.length <= max) return lines.map((line) => [line]);
  if (max < 2 || !lines.every((line) => line.short)) {
    return pickLines(lines, max).map((line) => [line]);
  }
  const heads = lines
    .map((line, index) => ({ line, index }))
    .sort(
      (a, b) =>
        (a.line.window ?? UNKNOWN_WINDOW) - (b.line.window ?? UNKNOWN_WINDOW) ||
        a.index - b.index,
    )
    .slice(0, max - 1)
    .map(({ line }) => line);
  const rest = lines.filter((line) => !heads.includes(line));
  return [...heads.map((line) => [line]), pickLines(rest, MERGED_MAX)];
}

/** 相对时间（「3 分钟前」） */
export function formatRelativeTime(
  timestamp: number,
  now: number,
  t: TFunction,
): string {
  const diff = Math.floor((now - timestamp) / 1000);
  if (diff < 60) return t("usage.justNow");
  if (diff < 3600)
    return t("usage.minutesAgo", { count: Math.floor(diff / 60) });
  if (diff < 86400)
    return t("usage.hoursAgo", { count: Math.floor(diff / 3600) });
  return t("usage.daysAgo", { count: Math.floor(diff / 86400) });
}
