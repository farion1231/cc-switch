import { useState, type ReactNode } from "react";
import { ChevronDown } from "lucide-react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { TONE_TEXT, useNow } from "./QuotaLines";
import { QuotaPaceBadge } from "./QuotaPaceBadge";
import { formatQuotaPaceHint, quotaLinePace } from "./quotaPace";
import { useShowQuotaPace } from "./useQuotaPaceDisplay";
import {
  formatRelativeTime,
  hasPendingTimestamp,
  isExpiredDepleted,
  isValidTimestampMs,
  parseTimestampMs,
  resetText,
  type QuotaBreakdown,
  type QuotaBreakdownItem,
  type QuotaLine,
} from "./quotaRules";

/**
 * 一行写不下的额度（存下了好几次重置）：整行（卡片上是那一段）是按钮，点开逐条列出明细
 * （每一次的到期日，同一天到期的并成一条）。授权中心、卡片额度列和展开的额度条共用。
 * 不给 `line` 时标题右边不写值（卡片整列做成一个下拉时，列出的是好几档，没有一个总值）。
 *
 * `className` 给按钮，用调用方原来那一行的排版；左右各外扩 4px 留出悬停底色，文字不挪位。
 */
export function QuotaBreakdownRow({
  line,
  breakdown,
  queriedAt,
  liveNow,
  showUpdatedAt = false,
  className,
  align = "start",
  children,
}: {
  line?: QuotaLine;
  breakdown: QuotaBreakdown;
  queriedAt?: number | null;
  /** 外层已有活跃 useNow 定时器时透传，避免弹窗再开第二个不同步的定时器 */
  liveNow?: number;
  /** 在弹窗标题右侧显式标出「xx 更新」（用于历史快照下拉，无 line 总值时生效） */
  showUpdatedAt?: boolean;
  className?: string;
  /** 弹窗和按钮哪边对齐：卡片额度列靠右，用 end */
  align?: "start" | "end";
  children: ReactNode;
}) {
  const effectiveQueriedAt = breakdown.queriedAt ?? queriedAt;
  return (
    <Popover>
      <PopoverTrigger asChild>
        <button
          type="button"
          aria-label={breakdown.openLabel}
          // 卡片上别让点击冒到卡片
          onClick={(event) => event.stopPropagation()}
          className={cn(
            className,
            "group/breakdown -mx-1 rounded-control px-1 text-start transition-colors hover:bg-black/[0.05] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring data-[state=open]:bg-black/[0.05] dark:hover:bg-white/[0.08] dark:data-[state=open]:bg-white/[0.08]",
          )}
        >
          {children}
        </button>
      </PopoverTrigger>
      <PopoverContent
        align={align}
        sideOffset={6}
        aria-label={breakdown.title}
        className="w-max min-w-[236px] max-w-[400px] rounded-panel border-border bg-surface p-3 shadow-v7-md"
      >
        <BreakdownPopoverBody
          line={line}
          breakdown={breakdown}
          queriedAt={effectiveQueriedAt}
          liveNow={liveNow}
          showUpdatedAt={showUpdatedAt}
        />
      </PopoverContent>
    </Popover>
  );
}

/** 跟在说明文字后面的 ⌄，点开时翻过来 */
export function QuotaBreakdownChevron() {
  return (
    <ChevronDown
      aria-hidden
      className="h-3 w-3 shrink-0 transition-transform group-hover/breakdown:text-fg-1 group-data-[state=open]/breakdown:rotate-180"
      strokeWidth={1.5}
    />
  );
}

function itemResetsAt(item: QuotaBreakdownItem): string | null {
  for (const candidate of [item.resetsAt, item.paceLine?.resetsAt]) {
    if (parseTimestampMs(candidate) !== null) return candidate!.trim();
  }
  return null;
}

function BreakdownPopoverBody({
  line,
  breakdown,
  queriedAt,
  liveNow,
  showUpdatedAt,
}: {
  line?: QuotaLine;
  breakdown: QuotaBreakdown;
  queriedAt?: number | null;
  liveNow?: number;
  showUpdatedAt: boolean;
}) {
  const { t } = useTranslation();
  const [mountedAt] = useState(() => Date.now());
  const hasUpdatedAt =
    showUpdatedAt && !line && isValidTimestampMs(queriedAt) && queriedAt > 0;
  const hasPending =
    breakdown.items.some((item) => hasPendingTimestamp(itemResetsAt(item))) ||
    Boolean(
      breakdown.footer?.some((item) => hasPendingTimestamp(itemResetsAt(item))),
    );
  const ownNow = useNow(liveNow === undefined && (hasPending || hasUpdatedAt));
  const now = liveNow !== undefined ? Math.max(liveNow, mountedAt) : ownNow;

  return (
    <>
      <div className="mb-2 flex items-baseline justify-between gap-3 text-caption">
        <span className="font-medium text-fg-1">{breakdown.title}</span>
        {line ? (
          <span className="whitespace-nowrap tabular-nums text-fg-2">
            {line.value ?? line.text}
          </span>
        ) : hasUpdatedAt ? (
          <span className="whitespace-nowrap tabular-nums text-fg-3">
            {t("quota.updatedAt", {
              time: formatRelativeTime(queriedAt!, now, t),
            })}
          </span>
        ) : null}
      </div>
      <BreakdownItems items={breakdown.items} queriedAt={queriedAt} now={now} />
      {breakdown.footer && (
        <BreakdownItems
          items={breakdown.footer}
          queriedAt={queriedAt}
          now={now}
          className="mt-2 border-t border-border pt-2"
        />
      )}
    </>
  );
}

function BreakdownItems({
  items,
  queriedAt,
  now,
  className,
}: {
  items: QuotaBreakdownItem[];
  queriedAt?: number | null;
  now: number;
  className?: string;
}) {
  const { t } = useTranslation();
  const showQuotaPace = useShowQuotaPace();
  const activePace = (item: QuotaBreakdownItem) => {
    if (!showQuotaPace) return null;
    if (item.paceLine) {
      return quotaLinePace(item.paceLine, { now, queriedAt });
    }
    if (!item.pace) return null;
    const resetMs = parseTimestampMs(item.resetsAt);
    if (resetMs !== null && resetMs <= now) return null;
    return item.pace;
  };
  const itemHint = (item: QuotaBreakdownItem) => {
    const resetsAt = itemResetsAt(item);
    if (resetsAt) {
      return resetText(t, { resetsAt }, now) ?? undefined;
    }
    return item.hint;
  };
  const hasPace = items.some((item) => Boolean(activePace(item)));
  return (
    <ul
      className={cn(
        "grid gap-x-3 gap-y-1 text-caption",
        hasPace
          ? "grid-cols-[auto_minmax(0,1fr)_auto_auto]"
          : "grid-cols-[auto_minmax(0,1fr)_auto]",
        className,
      )}
    >
      {items.map((item) => {
        const pace = activePace(item);
        const hint = itemHint(item);
        const tone =
          item.tone === "danger" &&
          item.paceLine &&
          isExpiredDepleted(item.paceLine.left, itemResetsAt(item), now)
            ? "muted"
            : item.tone;
        return (
          <li
            key={item.key}
            title={formatQuotaPaceHint(t, pace) ?? undefined}
            className={cn(
              "grid grid-cols-subgrid items-center",
              hasPace ? "col-span-4" : "col-span-3",
            )}
          >
            <span
              className={cn(
                "whitespace-nowrap",
                tone === "normal" ? "text-fg-1" : TONE_TEXT[tone],
              )}
            >
              {item.label}
            </span>
            <span className="min-w-0 truncate whitespace-nowrap text-end font-mono tabular-nums text-fg-3">
              {hint}
            </span>
            <span className="whitespace-nowrap text-end tabular-nums text-fg-2">
              {item.value}
            </span>
            {hasPace && (
              <span className="flex justify-end">
                <QuotaPaceBadge pace={pace} showRunOut now={now} />
              </span>
            )}
          </li>
        );
      })}
    </ul>
  );
}
