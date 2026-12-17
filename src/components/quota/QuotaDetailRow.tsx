import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { TONE_TEXT, useNow } from "./QuotaLines";
import { QuotaPaceBadge } from "./QuotaPaceBadge";
import {
  formatDailyPercent,
  formatPaceDeltaDuration,
  formatResetDateTime,
  quotaLinePace,
  type QuotaPace,
  type QuotaPaceStatus,
} from "./quotaPace";
import {
  countdownStr,
  formatRelativeTime,
  hasPendingTimestamp,
  isValidTimestampMs,
  parseTimestampMs,
  type QuotaLine,
} from "./quotaRules";

/** 快照年龄超过此时长后在弹窗底行显示查询基准时刻（无节奏时显示更新时间） */
const SNAPSHOT_FOOTER_MIN_AGE_MS = 5 * 60 * 1000;
/** 快照年龄超过此时长后附带「数据较旧」提示 */
const SNAPSHOT_STALE_AGE_MS = 60 * 60 * 1000;

const DELTA_TONE: Record<QuotaPaceStatus, string> = {
  behind: "text-success-text",
  on_pace: "text-fg-2",
  ahead: "text-warning-text",
  fast: "text-danger-text",
};

function hasValidReset(resetsAt: string | null | undefined): boolean {
  return parseTimestampMs(resetsAt) !== null;
}

/** 哪些额度行升级为可点击详情弹窗：不含 breakdown / caption，且带节奏、有效重置时间或次数明细 */
export function hasQuotaDetail(
  line: Pick<QuotaLine, "breakdown" | "caption" | "resetsAt" | "countText">,
  pace: QuotaPace | null | undefined,
): boolean {
  return Boolean(
    !line.breakdown &&
      !line.caption &&
      (pace || hasValidReset(line.resetsAt) || line.countText),
  );
}

/**
 * 额度进度行点击弹窗（授权中心与多套餐 `QuotaBars` 共用）：
 * - 整行（档名 + 进度条 + 百分比 + 倒计时）为无边框按钮，沿用 `QuotaBreakdownRow` 的悬停/打开底色与 `-mx-1 px-1` 对齐方式，不额外加 chevron；
 * - 弹窗使用简洁 KV 结构（最多 4 行 + 可选快照基准时刻底行），随 `display`（剩余 / 已用）对齐文案；
 * - 节奏与衍生指标按查询时刻 `queriedAt` 锚定计算，快照超过 5 分钟时在底行明确提示「按 X 前查询时计算」（超 1 小时附「数据较旧」）；
 * - `PopoverContent` 添加 `.selectable` 解锁文字选中与原生右键复制。
 */
export function QuotaDetailRow({
  label,
  line,
  pace,
  queriedAt,
  now,
  liveNow,
  align = "start",
  className,
  children,
}: {
  label: string;
  line: QuotaLine;
  /** 与 `now` 一并传入时直接复用外层算好的节奏；未传 `now` 时按实时时钟重算 */
  pace?: QuotaPace | null;
  queriedAt?: number | null;
  /** 静态时间快照（主要用于测试）；与 `liveNow` 互斥 */
  now?: number;
  /** 外层已有活跃 useNow 定时器时透传，避免弹窗再开第二个不同步的定时器 */
  liveNow?: number;
  /** 授权中心右对齐列用 end，`QuotaBars` 左对齐用 start */
  align?: "start" | "end";
  className?: string;
  children: ReactNode;
}) {
  const { t } = useTranslation();

  return (
    <Popover>
      <PopoverTrigger asChild>
        <button
          type="button"
          aria-label={t("quota.detail.openLabel", { label })}
          onClick={(event) => event.stopPropagation()}
          className={cn(
            className,
            "-mx-1 cursor-pointer rounded-control px-1 text-start transition-colors hover:bg-black/[0.05] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring data-[state=open]:bg-black/[0.05] dark:hover:bg-white/[0.08] dark:data-[state=open]:bg-white/[0.08]",
          )}
        >
          {children}
        </button>
      </PopoverTrigger>
      <PopoverContent
        align={align}
        sideOffset={6}
        aria-label={label}
        className="selectable w-max min-w-[236px] max-w-[360px] rounded-panel border-border bg-surface p-3 shadow-v7-md"
      >
        <QuotaDetailContent
          label={label}
          line={line}
          pace={pace}
          queriedAt={queriedAt}
          now={now}
          liveNow={liveNow}
        />
      </PopoverContent>
    </Popover>
  );
}

/** 弹窗打开后才挂载，避免关闭状态下对每行重复构造 Intl.DateTimeFormat 并保证独立打开时时钟新鲜 */
function QuotaDetailContent({
  label,
  line,
  pace: paceProp,
  queriedAt,
  now: nowProp,
  liveNow,
}: {
  label: string;
  line: QuotaLine;
  /** 与 `now` 一并传入时直接复用外层算好的节奏；未传 `now` 时按实时时钟重算 */
  pace?: QuotaPace | null;
  queriedAt?: number | null;
  now?: number;
  liveNow?: number;
}) {
  const { t, i18n } = useTranslation();
  const [mountedAt] = useState(() => Date.now());
  const hasQueriedAt = isValidTimestampMs(queriedAt) && queriedAt > 0;
  const needsLive = hasPendingTimestamp(line.resetsAt) || hasQueriedAt;
  const ownNow = useNow(
    nowProp === undefined && liveNow === undefined && needsLive,
  );
  const now =
    nowProp !== undefined
      ? nowProp
      : liveNow !== undefined
        ? Math.max(liveNow, mountedAt)
        : ownNow;
  const pace =
    paceProp !== undefined && nowProp !== undefined
      ? paceProp
      : quotaLinePace(line, { now, queriedAt });
  const display = line.display ?? pace?.display ?? "left";

  const usedRounded = Math.max(0, Math.min(100, Math.round(100 - line.left)));
  const leftRounded = 100 - usedRounded;
  const currentPercent = display === "used" ? usedRounded : leftRounded;

  let deltaText: string | null = null;
  if (pace && pace.status !== "on_pace") {
    const deltaParams = {
      diff: Math.abs(pace.deltaPercent),
      duration: formatPaceDeltaDuration(t, pace),
    };
    deltaText =
      pace.status === "behind"
        ? t("quota.detail.deltaBehind", deltaParams)
        : t(
            display === "used"
              ? "quota.detail.deltaOverUsed"
              : "quota.detail.deltaOverLeft",
            deltaParams,
          );
  }

  const dailyBudgetText =
    pace && pace.dailyBudgetPercent != null && pace.evenDailyPercent != null
      ? t("quota.detail.dailyBudgetValue", {
          daily: formatDailyPercent(pace.dailyBudgetPercent),
          even: formatDailyPercent(pace.evenDailyPercent),
        })
      : null;

  const resetMs = parseTimestampMs(line.resetsAt);
  const resetFormatted =
    resetMs !== null && line.resetsAt
      ? formatResetDateTime(line.resetsAt, i18n.language, now)
      : null;
  const resetExpired = resetMs !== null && resetMs <= now;
  const resetCountdown =
    !resetExpired && line.resetsAt ? countdownStr(line.resetsAt, now) : null;
  const resetValue = resetFormatted
    ? resetExpired
      ? `${resetFormatted} · ${t("quota.detail.mayHaveReset")}`
      : resetCountdown
        ? `${resetFormatted} · ${resetCountdown}`
        : resetFormatted
    : null;

  const snapshotAgeMs = hasQueriedAt ? Math.max(0, now - queriedAt) : null;
  const showFooter =
    snapshotAgeMs != null && snapshotAgeMs >= SNAPSHOT_FOOTER_MIN_AGE_MS;
  const isStale =
    snapshotAgeMs != null && snapshotAgeMs >= SNAPSHOT_STALE_AGE_MS;

  return (
    <>
      <div className="mb-2 flex items-center justify-between gap-3 text-caption">
        <span className="font-medium text-fg-1">{label}</span>
        <QuotaPaceBadge pace={pace} />
      </div>
      <dl className="grid grid-cols-[auto_minmax(0,1fr)] items-baseline gap-x-4 gap-y-1.5 text-caption">
        {pace ? (
          <>
            <dt className="whitespace-nowrap text-fg-3">
              {t(
                display === "used"
                  ? "quota.detail.currentElapsed"
                  : "quota.detail.currentExpectedLeft",
              )}
            </dt>
            <dd className="whitespace-nowrap text-end tabular-nums">
              <span
                className={cn(
                  "font-medium",
                  line.tone === "normal" ? "text-fg-1" : TONE_TEXT[line.tone],
                )}
              >
                {currentPercent}%
              </span>
              <span className="text-fg-3"> / </span>
              <span className="text-fg-2">
                {display === "used" ? pace.elapsedRounded : pace.markerRounded}%
              </span>
            </dd>
          </>
        ) : (
          <>
            <dt className="whitespace-nowrap text-fg-3">
              {t("quota.detail.current")}
            </dt>
            <dd
              className={cn(
                "break-words text-end font-medium tabular-nums",
                line.tone === "normal" ? "text-fg-1" : TONE_TEXT[line.tone],
              )}
            >
              {line.value ?? line.text}
            </dd>
          </>
        )}

        {pace && deltaText && (
          <>
            <dt className="whitespace-nowrap text-fg-3">
              {t("quota.detail.paceDelta")}
            </dt>
            <dd
              className={cn(
                "break-words text-end font-medium tabular-nums",
                DELTA_TONE[pace.status],
              )}
            >
              {deltaText}
            </dd>
          </>
        )}

        {dailyBudgetText && (
          <>
            <dt className="whitespace-nowrap text-fg-3">
              {t("quota.detail.dailyBudget")}
            </dt>
            <dd className="break-words text-end tabular-nums text-fg-2">
              {dailyBudgetText}
            </dd>
          </>
        )}

        {line.countText && (
          <>
            <dt className="whitespace-nowrap text-fg-3">
              {t("quota.detail.count")}
            </dt>
            <dd className="break-words text-end tabular-nums text-fg-2">
              {line.countText}
            </dd>
          </>
        )}

        {resetValue && (
          <>
            <dt className="whitespace-nowrap text-fg-3">
              {t("quota.detail.resetTime")}
            </dt>
            <dd
              className={cn(
                "break-words text-end tabular-nums",
                resetExpired ? "text-fg-3" : "text-fg-2",
              )}
            >
              {resetValue}
            </dd>
          </>
        )}
      </dl>

      {showFooter && hasQueriedAt && (
        <div className="mt-2 border-t border-border pt-2 text-[11px] leading-[15px] text-fg-3">
          {t(pace ? "quota.detail.calculatedAtQuery" : "quota.updatedAt", {
            time: formatRelativeTime(queriedAt, now, t),
          })}
          {isStale && ` · ${t("quota.detail.staleData")}`}
        </div>
      )}
    </>
  );
}
