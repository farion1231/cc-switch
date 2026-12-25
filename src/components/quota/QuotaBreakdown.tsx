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
  hasPendingTimestamp,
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
  className,
  align = "start",
  children,
}: {
  line?: QuotaLine;
  breakdown: QuotaBreakdown;
  queriedAt?: number | null;
  /** 外层已有活跃 useNow 定时器时透传，避免弹窗再开第二个不同步的定时器 */
  liveNow?: number;
  className?: string;
  /** 弹窗和按钮哪边对齐：卡片额度列靠右，用 end */
  align?: "start" | "end";
  children: ReactNode;
}) {
  const effectiveQueriedAt = breakdown.queriedAt ?? queriedAt;
  return (
    <QuotaPopoverRow
      line={line}
      title={breakdown.title}
      openLabel={breakdown.openLabel}
      align={align}
      className={className}
      content={
        <>
          <BreakdownItems
            items={breakdown.items}
            queriedAt={effectiveQueriedAt}
            liveNow={liveNow}
          />
          {breakdown.footer && (
            <BreakdownItems
              items={breakdown.footer}
              queriedAt={effectiveQueriedAt}
              liveNow={liveNow}
              className="mt-2 border-t border-border pt-2"
            />
          )}
        </>
      }
    >
      {children}
    </QuotaPopoverRow>
  );
}

/** 弹层关闭时不挂载内容，避免为授权中心每一行都查一次数据库。 */
export function QuotaPopoverRow({
  line,
  title,
  openLabel,
  hint,
  className,
  align = "start",
  content,
  children,
}: {
  line?: QuotaLine;
  title: string;
  openLabel: string;
  hint?: string;
  className?: string;
  align?: "start" | "end";
  content: ReactNode;
  children: ReactNode;
}) {
  return (
    <Popover>
      <PopoverTrigger asChild>
        <button
          type="button"
          aria-label={openLabel}
          title={hint}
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
        collisionPadding={8}
        aria-label={title}
        className="max-h-[var(--radix-popover-content-available-height)] w-max min-w-[236px] max-w-[400px] overflow-y-auto rounded-panel border-border bg-surface p-3 shadow-v7-md"
      >
        <div className="mb-2 flex items-baseline justify-between gap-3 text-caption">
          <span className="font-medium text-fg-1">{title}</span>
          {line && (
            <span className="whitespace-nowrap tabular-nums text-fg-2">
              {line.value ?? line.text}
            </span>
          )}
        </div>
        {content}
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

function BreakdownItems({
  items,
  queriedAt,
  liveNow,
  className,
}: {
  items: QuotaBreakdownItem[];
  queriedAt?: number | null;
  liveNow?: number;
  className?: string;
}) {
  const { t } = useTranslation();
  const showQuotaPace = useShowQuotaPace();
  const [mountedAt] = useState(() => Date.now());
  const hasPending = items.some((item) =>
    hasPendingTimestamp(itemResetsAt(item)),
  );
  const ownNow = useNow(liveNow === undefined && hasPending);
  const now = liveNow !== undefined ? Math.max(liveNow, mountedAt) : ownNow;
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
                item.tone === "normal" ? "text-fg-1" : TONE_TEXT[item.tone],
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
