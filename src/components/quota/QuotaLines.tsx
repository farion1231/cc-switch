import {
  useEffect,
  useRef,
  useState,
  type MouseEvent,
  type ReactNode,
} from "react";
import { Check, Clock, RefreshCw, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import { HoverTip } from "@/components/ui/hover-tip";
import {
  barPercent,
  cardRows,
  FAILED_LINE_KEY,
  countdownStr,
  formatRelativeTime,
  hasLiveQuotaLine,
  isValidTimestampMs,
  lineHint,
  resetText,
  resolveQuotaLine,
  type QuotaBreakdown,
  type QuotaLine,
  type QuotaTone,
} from "./quotaRules";
import { QuotaBreakdownChevron, QuotaBreakdownRow } from "./QuotaBreakdown";
import { QuotaMeter } from "./QuotaMeter";
import { QuotaPaceSlot } from "./QuotaPaceBadge";
import {
  formatQuotaPaceHint,
  quotaLinePace,
  type QuotaPaceStatus,
} from "./quotaPace";
import { useShowQuotaPace } from "./useQuotaPaceDisplay";

/** 沿用 v3 的绿 / 橙 / 红：全灰时几档额度看不出差别（用户反馈） */
export const TONE_TEXT: Record<QuotaTone, string> = {
  normal: "text-green-600 dark:text-green-400",
  muted: "text-fg-3",
  warning: "text-orange-500 dark:text-orange-400",
  danger: "text-red-500 dark:text-red-400",
  plain: "",
};

export const TONE_FILL: Record<QuotaTone, string> = {
  normal: "bg-chart-1",
  muted: "bg-fg-3",
  warning: "bg-warning",
  danger: "bg-danger",
  plain: "bg-chart-1",
};

/**
 * 只给数值上色（「5 小时剩余 88%」里的「88%」），档名和「剩余」跟外层的灰字；
 * 句子里没有单独的数值（用完、过期、没查到）时整句上色。className 不传时不上色
 */
export function TonedText({
  text,
  line,
  className = TONE_TEXT[line.tone],
}: {
  text: string;
  line: Pick<QuotaLine, "tone" | "emphasis">;
  className?: string;
}) {
  if (!className) return <>{text}</>;
  const at = line.emphasis ? text.lastIndexOf(line.emphasis) : -1;
  if (at < 0) return <span className={className}>{text}</span>;
  const end = at + line.emphasis!.length;
  return (
    <>
      {text.slice(0, at)}
      <span className={className}>{line.emphasis}</span>
      {text.slice(end)}
    </>
  );
}

/**
 * 额度列的几行排成一张表（档名 | 数值 | 后缀 | 徽标 | 倒计时）：整块靠右，档名左对齐、数值右对齐，
 * 「81%」和「100%」个位对齐；每行用 `contents` 把格子直接交给这张表，空格子也要渲染，列才不错位。
 */
const ROWS_GRID =
  "relative grid max-w-full grid-cols-[minmax(0,max-content)_auto_auto_auto_auto] items-center text-start";

/**
 * 一行的文字格：单档的百分比行以上色的数值（emphasis）为界拆成「档名 | 数值 | 后缀」三格（后缀如英文的 left）；
 * 合并行（「每周 75% · Fable 5%」）、没有数值的行（「已用完」）和余额、积分等其他行不拆，一格占满三列。
 * 窄了先截档名，数值留着。
 */
function RowTextCells({
  row,
  mergedText,
  className,
}: {
  row: QuotaLine[];
  /** 合并行里每段写的字 */
  mergedText: (line: QuotaLine) => string;
  className?: string;
}) {
  const line = row[0];
  // 只拆按档的百分比行；余额、积分到期这类上色的是金额 / 日期，拆开和百分比对不齐
  const at =
    row.length === 1 && line.tierName && line.emphasis?.endsWith("%")
      ? line.text.lastIndexOf(line.emphasis)
      : -1;
  if (at < 0) {
    return (
      <span className={cn("col-span-3 min-w-0 truncate", className)}>
        {row.length === 1 ? (
          <TonedText text={line.text} line={line} />
        ) : (
          row.map((part, index) => (
            <span key={part.key}>
              {index > 0 && " · "}
              <TonedText text={mergedText(part)} line={part} />
            </span>
          ))
        )}
      </span>
    );
  }
  // 原句的空格留在格子里：格子首尾的空白排版时会折叠掉，间距由 ps-1 给；
  // 整行的 textContent 仍是原句，复制、读屏不会变成「剩余88%」
  const label = line.text.slice(0, at);
  const suffix = line.text.slice(at + line.emphasis!.length);
  return (
    <>
      <span className={cn("min-w-0 truncate", className)}>{label}</span>
      <span
        className={cn("justify-self-end", label.trim() && "ps-1", className)}
      >
        <TonedText text={line.emphasis!} line={line} />
      </span>
      <span className={cn(suffix.trim() && "ps-1", className)}>{suffix}</span>
    </>
  );
}

/** 每 30 秒刷新一次「x 分钟前」和重置倒计时 */
export function useNow(active: boolean) {
  const isActive = Boolean(active);
  const [tick, setTick] = useState(() => ({
    active: isActive,
    now: Date.now(),
  }));
  let now = tick.now;
  if (tick.active !== isActive) {
    now = Date.now();
    setTick({ active: isActive, now });
  }
  useEffect(() => {
    if (!isActive) return;
    const timer = setInterval(
      () => setTick({ active: true, now: Date.now() }),
      30_000,
    );
    return () => clearInterval(timer);
  }, [isActive]);
  return isActive ? now : Date.now();
}

/** 一行里最早到点的那次重置（合并行几档各有各的，写最近的那个）；都没有或都过了为 null */
function rowCountdown(row: QuotaLine[], now: number) {
  let earliest: string | null = null;
  for (const line of row) {
    if (!countdownStr(line.resetsAt, now)) continue;
    if (!earliest || Date.parse(line.resetsAt!) < Date.parse(earliest)) {
      earliest = line.resetsAt!;
    }
  }
  return countdownStr(earliest, now);
}

/** 一列里各单档行徽标的状态（去重、按行序）；不显示节奏时为空 */
function columnPaceStatuses(
  rows: QuotaLine[][],
  showQuotaPace: boolean,
  now: number,
  queriedAt: number | null | undefined,
): QuotaPaceStatus[] {
  if (!showQuotaPace) return [];
  const statuses: QuotaPaceStatus[] = [];
  for (const row of rows) {
    // 带明细的段在拆分布局里不画徽标（和 showPace 同口径）
    if (row.length !== 1 || row[0].breakdown) continue;
    const status = quotaLinePace(row[0], { now, queriedAt })?.status;
    if (status && !statuses.includes(status)) statuses.push(status);
  }
  return statuses;
}

/**
 * 额度行后面的「⏱ 2h30m」（卡片、授权中心）：定宽、内容靠左，几行的时钟上下对齐；
 * 这一行没有重置时间时留空占位，免得各行右边缘错开
 */
export function ResetSlot({
  countdown,
  className = "ms-1.5",
}: {
  countdown: string | null;
  className?: string;
}) {
  const { t } = useTranslation();
  return (
    <span
      className={cn(
        "inline-flex w-[var(--w-quota-reset,52px)] shrink-0 items-center gap-0.5 text-fg-3",
        className,
      )}
    >
      {countdown && (
        <>
          <Clock aria-hidden className="h-2.5 w-2.5 shrink-0" strokeWidth={2} />
          <span className="sr-only">
            {t("subscription.resetsIn", { time: countdown })}
          </span>
          <span aria-hidden className="font-mono">
            {countdown}
          </span>
        </>
      )}
    </span>
  );
}

/** 点一下重查后图标至少转这么久：请求常常不到一秒，太短了看不出来查过 */
export const MIN_REFRESH_SPIN_MS = 600;
/** 查完后 ✓ / ✗ 停留多久 */
export const REFRESH_RESULT_MS = 1000;

type RefreshPhase =
  | { kind: "idle" }
  | {
      kind: "spinning";
      since: number;
      /** onRefresh 返回的 Promise 有结果了（没返回 Promise 时一开始就算有） */
      settled: boolean;
      /** 这次请求本身失败了 */
      rejected: boolean;
    }
  | { kind: "succeeded" }
  | { kind: "failed" };

/** react-query refetch() 的结果：请求失败时 isError 为真（即使界面还留着上次成功的值） */
function isRejectedResult(result: unknown): boolean {
  return (
    typeof result === "object" &&
    result !== null &&
    (result as { isError?: unknown }).isError === true
  );
}

/**
 * 点击触发的重查：从点下去开始转，直到查完且满 MIN_REFRESH_SPIN_MS，再按结果换成 ✓ 或 ✗
 * 停一会儿。✗ 不能省：本来就没查到、再点又失败时，红字前后一模一样，没有它就像没点过。
 *
 * 成败两头看：额度列换成了「额度查询失败」，或 refetch() 的结果是失败——后者管的是
 * 「保留上次成功值」窗口里的瞬时失败（界面照旧显示旧值，只看额度行会误打 ✓）。
 * 要等 Promise 有结果且 loading 落下（新的额度行已渲染）两件事都到，才下结论。
 *
 * 只认点击，后台轮询 / 窗口聚焦的重查不转（照旧只变淡），免得几张卡片一起闪
 */
function useClickRefreshFeedback(loading: boolean, failed: boolean) {
  const [phase, setPhase] = useState<RefreshPhase>({ kind: "idle" });
  useEffect(() => {
    if (phase.kind === "idle") return;
    if (phase.kind === "spinning") {
      if (loading || !phase.settled) return;
      const wait = Math.max(0, phase.since + MIN_REFRESH_SPIN_MS - Date.now());
      const outcome = failed || phase.rejected ? "failed" : "succeeded";
      const timer = setTimeout(() => setPhase({ kind: outcome }), wait);
      return () => clearTimeout(timer);
    }
    const timer = setTimeout(
      () => setPhase({ kind: "idle" }),
      REFRESH_RESULT_MS,
    );
    return () => clearTimeout(timer);
  }, [phase, loading, failed]);

  const start = (result: unknown) => {
    const since = Date.now();
    const thenable =
      typeof (result as PromiseLike<unknown> | undefined)?.then === "function";
    setPhase({ kind: "spinning", since, settled: !thenable, rejected: false });
    if (!thenable) return;
    const settle = (rejected: boolean) =>
      setPhase((current) =>
        current.kind === "spinning" && current.since === since
          ? { ...current, settled: true, rejected }
          : current,
      );
    Promise.resolve(result).then(
      (value) => settle(isRejectedResult(value)),
      () => settle(true),
    );
  };

  return { phase: phase.kind, start };
}

interface QuotaLinesProps {
  lines: QuotaLine[];
  max?: number;
  queriedAt?: number | null;
  loading?: boolean;
  /** 返回 refetch() 的 Promise 时，点击后的 ✓ / ✗ 也认请求本身的成败 */
  onRefresh?: () => unknown;
  /** 不可刷新时悬停说明原因（替代「点击重新查询」） */
  refreshHint?: string;
  /** 历史快照下拉明细弹窗标题右侧标出「xx 更新」 */
  showUpdatedAt?: boolean;
  /** 历史快照卡片省略行尾重置倒计时（保留在悬停提示与明细弹窗中），避免多张快照卡因过期与否左右错位 */
  hideReset?: boolean;
  /** 卡片上放不下的各档：整列做成一个下拉（Antigravity 四档，见 tierBreakdown） */
  breakdown?: QuotaBreakdown;
}

/**
 * 卡片右侧的额度列（v7）：最多两行、右对齐、平时灰色；档数多时第一行写窗口最短的那档，
 * 其余并成一行、每段各自上色（cardRows）。点一下重查，悬停说明每档、更新时间和重置时间。
 * 能重查时，悬停 / 键盘聚焦在第一行左边露出 ↻，点了之后它转到查完，再按结果换成 ✓ / ✗ 停一秒。
 * 给了 `breakdown`（卡片只写得下其中几档）时整列是一个下拉，点开逐档列出；能重查时 ↻ 独立挂在下拉左侧，
 * 不可重查时仍保留下拉弹窗。
 */
export function QuotaLines({
  lines,
  max = 2,
  queriedAt,
  loading = false,
  onRefresh,
  refreshHint,
  showUpdatedAt = false,
  hideReset = false,
  breakdown,
}: QuotaLinesProps) {
  const { t, i18n } = useTranslation();
  const showQuotaPace = useShowQuotaPace();
  const locale = i18n?.language;
  const hasQueriedAt = isValidTimestampMs(queriedAt) && queriedAt > 0;
  const clockActive =
    hasQueriedAt || lines.some((line) => hasLiveQuotaLine(line));
  const now = useNow(clockActive);
  const liveNow = clockActive ? now : undefined;
  const resolvedLines = lines.flatMap((line) => {
    const resolved = resolveQuotaLine(t, line, now, locale);
    return resolved ? [resolved] : [];
  });
  const refresh = useClickRefreshFeedback(
    loading,
    resolvedLines.some((line) => line.key === FAILED_LINE_KEY),
  );
  const spinning = refresh.phase === "spinning";
  // 点过之后，鼠标移出 / 焦点离开之前不再露 ↻：否则 ✓ 一消失，还停在上面的鼠标又把 ↻ 叫出来
  const [quiet, setQuiet] = useState(false);
  // 拆开布局时刷新区不止一块，悬停改用状态记（见下）
  const [hovered, setHovered] = useState(false);
  const ResultIcon = refresh.phase === "failed" ? X : Check;
  const rows = cardRows(resolvedLines, max);
  const split = rows.some((row) => row.some((line) => line.breakdown));
  const layoutKind =
    rows.length === 0
      ? "empty"
      : breakdown
        ? "dropdown"
        : split
          ? "split"
          : onRefresh
            ? "single"
            : "static";
  // 实时到期把 SplitQuotaColumn 收回单按钮时，旧节点卸载不会触发 mouseleave，切布局时清掉悬停/静默态
  const prevLayoutRef = useRef(layoutKind);
  useEffect(() => {
    if (prevLayoutRef.current !== layoutKind) {
      prevLayoutRef.current = layoutKind;
      setHovered(false);
      setQuiet(false);
    }
  }, [layoutKind]);
  if (rows.length === 0) return null;

  const title = [
    ...resolvedLines.map((line) =>
      [
        lineHint(t, line, now),
        showQuotaPace
          ? formatQuotaPaceHint(t, quotaLinePace(line, { now, queriedAt }))
          : null,
      ]
        .filter(Boolean)
        .join(" · "),
    ),
    queriedAt
      ? t("quota.updatedAt", { time: formatRelativeTime(queriedAt, now, t) })
      : null,
    onRefresh ? t("quota.clickToRefresh") : refreshHint || null,
  ]
    .filter(Boolean)
    .join("\n");

  // 有一档带重置时间且未显式隐藏，每行后面就都留出倒计时那一格（v7 原来只放进悬停说明，看不到）
  const showReset = !hideReset && rows.some((row) => rowCountdown(row, now));
  // 有单档行带有效时间进度徽标时，为列宽额外预留 --w-quota-pace，避免长档名或非中文截断百分比
  const showPace =
    showQuotaPace &&
    rows.some(
      (row) =>
        row.length === 1 &&
        !row[0].breakdown &&
        quotaLinePace(row[0], { now, queriedAt }) !== null,
    );
  const resetSlot = (row: QuotaLine[]) =>
    showReset ? <ResetSlot countdown={rowCountdown(row, now)} /> : null;
  // 这一列各行徽标的状态：徽标格按其中最宽的那个定宽，没有徽标的行也留同宽空位，百分比竖着对齐
  const paceStatuses = columnPaceStatuses(rows, showQuotaPace, now, queriedAt);

  const rowNodes = rows.map((row) => {
    const singlePace =
      showQuotaPace && row.length === 1
        ? quotaLinePace(row[0], { now, queriedAt })
        : null;
    return (
      <span
        key={row.map((line) => line.key).join("+")}
        data-quota-row
        className="contents"
      >
        <RowTextCells
          row={row}
          mergedText={(line) => line.short ?? line.text}
          className="text-fg-2"
        />
        <span className="flex">
          <QuotaPaceSlot
            pace={singlePace}
            columnStatuses={paceStatuses}
            className="ms-1"
          />
        </span>
        <span className="flex">{resetSlot(row)}</span>
      </span>
    );
  });
  // 几行排成一张表：整块靠右，块里文字左对齐（多一位数的「100%」不再往左伸出），徽标、倒计时各占一列

  const className = cn(
    "flex shrink-0 flex-col items-end text-caption leading-[18px] tabular-nums whitespace-nowrap",
    "w-[calc(var(--w-quota-text)+var(--pace-slot,0px)+var(--reset-slot,0px)+var(--chevron-slot,0px))]",
    showPace && "[--pace-slot:var(--w-quota-pace)]",
    showReset && "[--reset-slot:calc(var(--w-quota-reset)+6px)]",
    breakdown && "[--chevron-slot:14px]",
    loading && !spinning && "opacity-60",
  );

  // 用 aria-disabled 不用 disabled：禁用的按钮在 Chromium 里可能收不到 mouseleave，
  // 转圈时把鼠标移走，quiet 就解不开了
  const busy = loading || spinning;
  const refreshProps: RefreshProps | undefined = onRefresh
    ? {
        "aria-busy": busy,
        "aria-disabled": busy,
        onClick: (event: MouseEvent) => {
          event.stopPropagation();
          if (busy) return;
          setQuiet(true);
          refresh.start(onRefresh());
        },
        onMouseEnter: () => setHovered(true),
        onMouseLeave: () => {
          setHovered(false);
          setQuiet(false);
        },
        onBlur: () => setQuiet(false),
      }
    : undefined;
  const icon = onRefresh ? (
    refresh.phase === "succeeded" || refresh.phase === "failed" ? (
      <ResultIcon
        aria-hidden
        data-testid={`quota-refresh-${refresh.phase}`}
        className={cn(
          "h-[11px] w-[11px] shrink-0 motion-safe:animate-in motion-safe:fade-in-0 motion-safe:zoom-in-75",
          refresh.phase === "failed" ? "text-danger-text" : "text-fg-3",
        )}
        strokeWidth={2}
      />
    ) : (
      <RefreshCw
        aria-hidden
        data-testid="quota-refresh-icon"
        className={cn(
          "h-[11px] w-[11px] shrink-0 text-fg-3 group-hover:text-fg-2",
          spinning
            ? "motion-safe:animate-spin"
            : quiet
              ? "hidden"
              : split
                ? hovered
                  ? "block"
                  : "hidden group-focus-visible:block"
                : "hidden group-hover:block group-focus-visible:block",
        )}
        strokeWidth={1.75}
      />
    )
  ) : null;

  if (breakdown) {
    return (
      <DropdownQuotaColumn
        rows={rows}
        now={now}
        liveNow={liveNow}
        queriedAt={queriedAt}
        showUpdatedAt={showUpdatedAt}
        breakdown={breakdown}
        className={className}
        title={title}
        icon={icon}
        paceStatuses={paceStatuses}
        resetSlot={resetSlot}
        refreshProps={refreshProps}
      />
    );
  }

  if (split) {
    return (
      <SplitQuotaColumn
        rows={rows}
        now={now}
        liveNow={liveNow}
        queriedAt={queriedAt}
        className={className}
        title={title}
        icon={icon}
        paceStatuses={paceStatuses}
        showReset={showReset}
        resetSlot={resetSlot}
        refreshProps={refreshProps}
      />
    );
  }

  if (!refreshProps) {
    return (
      <span className={className} title={title}>
        <span className={ROWS_GRID}>{rowNodes}</span>
      </span>
    );
  }

  // ↻ 贴在表格左边、不占宽度：列是右对齐的，它出现 / 消失只占左侧空白，文字不挪位置
  return (
    <button
      type="button"
      className={cn(
        className,
        "group rounded-control text-end transition-opacity focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
      )}
      title={title}
      {...refreshProps}
    >
      <span className={ROWS_GRID}>
        <span className="absolute end-full top-0 me-1 flex h-[18px] items-center">
          {icon}
        </span>
        {rowNodes}
      </span>
    </button>
  );
}

interface RefreshProps {
  "aria-busy": boolean;
  "aria-disabled": boolean;
  onClick: (event: MouseEvent) => void;
  onMouseEnter: () => void;
  onMouseLeave: () => void;
  onBlur: () => void;
}

/**
 * 整列一个下拉：点文字打开各档明细，⌄ 跟在第一行文字后面（其余行留同宽的空位，数字仍竖着对齐）。
 * 下拉里不能再套按钮，↻ 单独做成下拉左边的小按钮（不占宽度），悬停整列时露出来。
 */
function DropdownQuotaColumn({
  rows,
  now,
  liveNow,
  queriedAt,
  showUpdatedAt,
  breakdown,
  className,
  title,
  icon,
  paceStatuses,
  resetSlot,
  refreshProps,
}: {
  rows: QuotaLine[][];
  now: number;
  liveNow?: number;
  queriedAt?: number | null;
  showUpdatedAt?: boolean;
  breakdown: QuotaBreakdown;
  className: string;
  title: string;
  icon?: ReactNode;
  paceStatuses: readonly QuotaPaceStatus[];
  resetSlot: (row: QuotaLine[]) => ReactNode;
  refreshProps?: RefreshProps;
}) {
  const { t } = useTranslation();
  const showQuotaPace = useShowQuotaPace();
  return (
    <div
      className={cn(className, "flex-row items-start justify-end")}
      title={refreshProps ? undefined : title}
      onMouseEnter={refreshProps?.onMouseEnter}
      onMouseLeave={refreshProps?.onMouseLeave}
    >
      <span className="relative flex min-w-0">
        {refreshProps && (
          /* 绝对定位贴在下拉左边、不占宽度：me-1 对齐下拉的 -mx-1 左缘（无悬停断层），pe-1 给 ↻ 留出 4px 视觉间距 */
          <button
            type="button"
            title={title}
            aria-label={t("quota.clickToRefresh")}
            className="group absolute end-full top-0 me-1 flex h-[18px] items-center rounded-control pe-1 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            {...refreshProps}
            // 悬停交给整列：移出这个小按钮、还在列上时 ↻ 不能消失
            onMouseEnter={undefined}
            onMouseLeave={undefined}
          >
            {icon}
          </button>
        )}
        <QuotaBreakdownRow
          breakdown={breakdown}
          queriedAt={queriedAt}
          liveNow={liveNow}
          showUpdatedAt={showUpdatedAt}
          align="end"
          // 和 ROWS_GRID 同一张表，多一列放 ⌄
          className="grid min-w-0 grid-cols-[minmax(0,max-content)_auto_auto_auto_auto_auto] items-center text-fg-2"
        >
          {rows.map((row, rowIndex) => {
            const singlePace =
              showQuotaPace && row.length === 1
                ? quotaLinePace(row[0], { now, queriedAt })
                : null;
            return (
              <span
                key={row.map((line) => line.key).join("+")}
                data-quota-row
                className="contents"
              >
                <RowTextCells
                  row={row}
                  mergedText={(line) => line.short || line.text}
                />
                <span className="flex">
                  <QuotaPaceSlot
                    pace={singlePace}
                    columnStatuses={paceStatuses}
                    className="ms-1"
                  />
                </span>
                <span className="flex">{resetSlot(row)}</span>
                <span className="ms-0.5 flex w-3 shrink-0">
                  {rowIndex === 0 && <QuotaBreakdownChevron />}
                </span>
              </span>
            );
          })}
        </QuotaBreakdownRow>
      </span>
    </div>
  );
}

/**
 * 有一段能点开明细时（「每周 64% · 重置 3 次 ⌄」）：那一段单独做成下拉，其余照旧点了重查。
 * 按钮里不能再套按钮，所以整列拆成几块：第一块刷新是真按钮（键盘、读屏都认它），
 * 后面的刷新块只接鼠标点击，下拉段自己是按钮。
 * 下拉段独占一行且留了倒计时格时，⌄ 放进那一格，和上一行的 ⏱ 竖着对齐。
 */
function SplitQuotaColumn({
  rows,
  now,
  liveNow,
  queriedAt,
  className,
  title,
  icon,
  paceStatuses,
  showReset,
  resetSlot,
  refreshProps,
}: {
  rows: QuotaLine[][];
  now: number;
  liveNow?: number;
  queriedAt?: number | null;
  className: string;
  title: string;
  icon?: ReactNode;
  paceStatuses: readonly QuotaPaceStatus[];
  showReset: boolean;
  resetSlot: (row: QuotaLine[]) => ReactNode;
  refreshProps?: RefreshProps;
}) {
  const { t } = useTranslation();
  const showQuotaPace = useShowQuotaPace();
  const refreshText = rows
    .flat()
    .filter((line) => !line.breakdown)
    .map((line) => line.text)
    .join(", ");
  let mainPlaced = false;

  return (
    <div className={className}>
      {rows.map((row, rowIndex) => {
        const merged = row.length > 1;
        // 这一行只有下拉段：⌄ 占倒计时格的图标位，余下的宽度留空
        const chevronInSlot = showReset && !merged && Boolean(row[0].breakdown);
        // 连续的普通段并成一块刷新区，带明细的段单独成块
        const parts: { breakdown: boolean; lines: QuotaLine[] }[] = [];
        for (const line of row) {
          const last = parts[parts.length - 1];
          if (!line.breakdown && last && !last.breakdown) last.lines.push(line);
          else
            parts.push({ breakdown: Boolean(line.breakdown), lines: [line] });
        }
        let segment = 0;
        const segmentText = (line: QuotaLine) => {
          const node = (
            <span key={line.key}>
              {segment > 0 && " · "}
              <TonedText
                text={(merged && line.short) || line.text}
                line={line}
              />
            </span>
          );
          segment += 1;
          return node;
        };

        return (
          <span
            key={row.map((line) => line.key).join("+")}
            className="flex max-w-full items-center justify-end text-fg-2"
          >
            {parts.map((part) => {
              if (part.breakdown) {
                const line = part.lines[0];
                const separator = segment > 0;
                segment += 1;
                return (
                  <span key={line.key} className="flex shrink-0 items-center">
                    {separator && <span>&nbsp;·&nbsp;</span>}
                    <QuotaBreakdownRow
                      line={line}
                      breakdown={line.breakdown!}
                      queriedAt={queriedAt}
                      liveNow={liveNow}
                      align="end"
                      className="flex items-center gap-0.5"
                    >
                      <TonedText
                        text={(merged && line.short) || line.text}
                        line={line}
                      />
                      {chevronInSlot ? (
                        <span className="ms-1 flex">
                          <QuotaBreakdownChevron />
                        </span>
                      ) : (
                        <QuotaBreakdownChevron />
                      )}
                    </QuotaBreakdownRow>
                    {/* 和上一行的「ms-1.5 + 倒计时格」等宽：gap-0.5 + ms-1 + ⌄ 12 + (--w-quota-reset - 12) */}
                    {chevronInSlot && (
                      <span className="w-[calc(var(--w-quota-reset,52px)-12px)]" />
                    )}
                  </span>
                );
              }
              const key = part.lines.map((line) => line.key).join("+");
              const text = part.lines.map(segmentText);
              const singlePace =
                showQuotaPace && !merged && part.lines.length === 1
                  ? quotaLinePace(part.lines[0], { now, queriedAt })
                  : null;
              if (!refreshProps) {
                return (
                  <span
                    key={key}
                    title={title}
                    className="flex min-w-0 items-center gap-1"
                  >
                    <span className="min-w-0 truncate">{text}</span>
                    <QuotaPaceSlot
                      pace={singlePace}
                      columnStatuses={paceStatuses}
                    />
                  </span>
                );
              }
              if (!mainPlaced) {
                mainPlaced = true;
                return (
                  <button
                    key={key}
                    type="button"
                    title={title}
                    aria-label={`${refreshText} · ${t("quota.clickToRefresh")}`}
                    className="group flex min-w-0 items-center gap-1 rounded-control text-end focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                    {...refreshProps}
                  >
                    {rowIndex === 0 && icon}
                    <span className="min-w-0 truncate">{text}</span>
                    <QuotaPaceSlot
                      pace={singlePace}
                      columnStatuses={paceStatuses}
                    />
                  </button>
                );
              }
              return (
                <span
                  key={key}
                  aria-hidden
                  title={title}
                  className="flex min-w-0 cursor-pointer items-center gap-1"
                  onClick={refreshProps.onClick}
                  onMouseEnter={refreshProps.onMouseEnter}
                  onMouseLeave={refreshProps.onMouseLeave}
                >
                  <span className="min-w-0 truncate">{text}</span>
                  <QuotaPaceSlot
                    pace={singlePace}
                    columnStatuses={paceStatuses}
                  />
                </span>
              );
            })}
            {!chevronInSlot && resetSlot(row)}
          </span>
        );
      })}
    </div>
  );
}

interface QuotaBarsProps {
  /** 每档的名字和那一行（名字单独一列） */
  rows: { label: string; line: QuotaLine; note?: string }[];
  title?: ReactNode;
  queriedAt?: number | null;
  loading?: boolean;
  onRefresh?: () => void;
  footer?: ReactNode;
  className?: string;
}

const BAR_ROW_CLASS = "flex h-[18px] items-center gap-2 text-caption";

/** 展开的额度条（授权中心、多套餐展开）：条长跟着数值（剩余或已用，见 barPercent） */
export function QuotaBars({
  rows,
  title,
  queriedAt,
  loading = false,
  onRefresh,
  footer,
  className,
}: QuotaBarsProps) {
  const { t, i18n } = useTranslation();
  const showQuotaPace = useShowQuotaPace();
  const locale = i18n?.language;
  const clockActive =
    Boolean(queriedAt) || rows.some(({ line }) => hasLiveQuotaLine(line));
  const now = useNow(clockActive);
  const liveNow = clockActive ? now : undefined;
  const resolvedRows = rows.flatMap((row) => {
    const line = resolveQuotaLine(t, row.line, now, locale);
    return line ? [{ ...row, line }] : [];
  });

  return (
    <div
      className={cn(
        "rounded-panel border border-border bg-surface px-3.5 py-2.5",
        className,
      )}
    >
      {(title || queriedAt || onRefresh) && (
        <div className="mb-1.5 flex items-center justify-between gap-2 text-caption">
          <span className="font-medium text-fg-2">{title}</span>
          <span className="flex items-center gap-1 text-fg-3">
            {queriedAt
              ? t("quota.updatedAt", {
                  time: formatRelativeTime(queriedAt, now, t),
                })
              : null}
            {onRefresh && (
              <HoverTip content={t("subscription.refresh")}>
                <button
                  type="button"
                  onClick={onRefresh}
                  disabled={loading}
                  className="rounded-control p-1 text-fg-3 hover:bg-subtle hover:text-fg-1 disabled:opacity-50"
                  aria-label={t("subscription.refresh")}
                >
                  <RefreshCw
                    className={cn("h-3 w-3", loading && "animate-spin")}
                  />
                </button>
              </HoverTip>
            )}
          </span>
        </div>
      )}
      <div className="flex flex-col gap-1">
        {resolvedRows.map(({ label, line, note }) => {
          const width = barPercent(line);
          const pace = showQuotaPace
            ? quotaLinePace(line, { now, queriedAt })
            : null;
          const paceHint = formatQuotaPaceHint(t, pace);
          const rowTitle =
            [line.detail, paceHint].filter(Boolean).join(" · ") || undefined;
          // 展开时地方够，重置时间直接写在数值后面（卡片上只在悬停说明里）
          const trailing = [resetText(t, line, now), note]
            .filter(Boolean)
            .join(" · ");
          const cells = (
            <>
              <span className="w-[72px] shrink-0 truncate text-fg-2">
                {label}
              </span>
              {line.caption ? (
                <span className="flex w-[120px] shrink-0 items-center gap-0.5 text-fg-3">
                  <span className="truncate">{line.caption}</span>
                  {line.breakdown && <QuotaBreakdownChevron />}
                </span>
              ) : (
                <QuotaMeter
                  percent={width}
                  fillClassName={TONE_FILL[line.tone]}
                  className="w-[120px] shrink-0"
                  pace={pace}
                  display={line.display ?? "left"}
                  tone={line.tone}
                  ariaLabel={`${label}: ${line.value ?? line.text}`}
                />
              )}
              {/* 旁边已有额度条，正常时数值不上色 */}
              <span className="shrink-0 text-end tabular-nums whitespace-nowrap text-fg-1">
                <TonedText
                  text={line.value ?? line.text}
                  line={line}
                  className={line.tone === "normal" ? "" : TONE_TEXT[line.tone]}
                />
              </span>
              {trailing && (
                <span className="min-w-0 truncate text-fg-3">{trailing}</span>
              )}
            </>
          );
          return line.breakdown ? (
            <QuotaBreakdownRow
              key={line.key}
              line={line}
              breakdown={line.breakdown}
              queriedAt={queriedAt}
              liveNow={liveNow}
              className={BAR_ROW_CLASS}
            >
              {cells}
            </QuotaBreakdownRow>
          ) : (
            <div key={line.key} className={BAR_ROW_CLASS} title={rowTitle}>
              {cells}
            </div>
          );
        })}
      </div>
      {footer}
    </div>
  );
}
