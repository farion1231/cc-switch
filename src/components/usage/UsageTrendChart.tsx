import {
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import { flushSync } from "react-dom";
import { useTranslation } from "react-i18next";
import {
  Area,
  AreaChart,
  Bar,
  BarChart,
  CartesianGrid,
  Tooltip,
  type TooltipContentProps,
  XAxis,
  YAxis,
} from "recharts";
import { useUsageTrends } from "@/lib/query/usage";
import { Loader2 } from "lucide-react";
import {
  fmtInt,
  formatHitRatePercent,
  getLocaleFromLanguage,
  parseFiniteNumber,
  resolveTrendChartType,
} from "./format";
import { resolveUsageRange } from "@/lib/usageRange";
import type {
  ModelTrendStats,
  RuntimeTrendStats,
  UsageRangeSelection,
} from "@/types/usage";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";
import { useSettingsQuery } from "@/lib/query/settings";
import type { UsageBreakdown, UsageMetric } from "./rememberedChoice";
import { runtimeColor, runtimeName } from "./runtimePalette";
import { UsageAppLabel, UsageAppLegend } from "./UsageAppLegend";
import type { AppSpotlight } from "./useAppSpotlight";
import { buildModelTrendSeries, modelTrendMetric } from "./modelTrendSeries";
import {
  UsageBreakdownControl,
  effectiveBreakdown,
} from "./UsageBreakdownControl";

interface UsageTrendChartProps {
  range: UsageRangeSelection;
  /** 画哪个指标：由上方指标条选 */
  metric: UsageMetric;
  appType?: string;
  providerName?: string;
  model?: string;
  refreshIntervalMs: number;
  /** 嵌在热力图折叠抽屉里时收紧外边距，避免与外层卡片留白叠加 */
  embedded?: boolean;
  /** 拆分方式；不传 onBreakdownChange 就不显示切换（嵌在热力图详情里时跟着外面走） */
  breakdown?: UsageBreakdown;
  onBreakdownChange?: (breakdown: UsageBreakdown) => void;
  spotlight?: AppSpotlight;
}

export interface UsageTrendStatLike {
  date: string;
  requestCount?: number;
  totalInputTokens: number;
  totalOutputTokens: number;
  totalCacheCreationTokens: number;
  totalCacheReadTokens: number;
  totalCost: string | number;
  runtimeStats?: RuntimeTrendStats[];
  modelStats?: ModelTrendStats[];
}

export interface UsageTrendChartPoint {
  /** Unique category key for Recharts — must not collide across years. */
  xKey: string;
  rawDate: string;
  /** Short tick label shown on the X axis. */
  label: string;
  /** Fuller label used by the tooltip. */
  tooltipLabel: string;
  hour: number;
  inputTokens: number;
  outputTokens: number;
  cacheCreationTokens: number;
  cacheReadTokens: number;
  /** 请求数（「请求」指标） */
  requests: number;
  /** 真实消耗 Tokens = 新增输入 + 输出 + 缓存写入 + 缓存命中（和指标卡同口径） */
  tokens: number;
  cost: number | null;
  /** 缓存命中率（0–1）= 缓存命中 ÷（新增输入 + 缓存写入 + 缓存命中），和指标条同口径；没有输入时为 null */
  hitRate: number | null;
  runtimeStats: Record<string, TrendMetrics>;
  modelStats?: ModelTrendStats[];
}

type TrendMetrics = Pick<UsageTrendChartPoint, UsageMetric>;
const DEFAULT_COLOR = "var(--chart-usage)";

export function trendMetricsOf(
  stat: Omit<UsageTrendStatLike, "date" | "runtimeStats">,
): TrendMetrics {
  return {
    requests: stat.requestCount ?? 0,
    tokens:
      stat.totalInputTokens +
      stat.totalOutputTokens +
      stat.totalCacheCreationTokens +
      stat.totalCacheReadTokens,
    cost: parseFiniteNumber(stat.totalCost) ?? null,
    hitRate: hitRateOf(stat),
  };
}

/** 缓存命中率（0–1）；分母（新增输入 + 缓存写入 + 缓存命中）为 0 时没有意义，返回 null */
export function hitRateOf(
  stat: Pick<
    UsageTrendStatLike,
    "totalInputTokens" | "totalCacheCreationTokens" | "totalCacheReadTokens"
  >,
): number | null {
  const cacheable =
    stat.totalInputTokens +
    stat.totalCacheCreationTokens +
    stat.totalCacheReadTokens;
  return cacheable > 0 ? stat.totalCacheReadTokens / cacheable : null;
}

/**
 * 命中率 Y 轴的下限：命中率通常都在 90% 以上，从 0 画起柱子几乎一样高。
 * 取这批数据的最低值，往下再留半个「最低值到 100%」的距离（至少 2 个百分点）当余量，
 * 再向下取整到 5% 的整数档；上限固定 100%。没有数据、或算出来低于 50% 时从 0 画。Exported for unit tests.
 */
export function hitRateAxisFloor(rates: (number | null)[]): number {
  const known = rates.filter((rate): rate is number => rate != null);
  if (known.length === 0) return 0;
  const min = Math.min(...known);
  const padded = min - Math.max((1 - min) / 2, 0.02);
  // 加一点容差：0.95 * 20 在浮点下是 18.999…，直接取整会多掉一档
  const floor = Math.floor(padded * 20 + 1e-9) / 20;
  // 数据本身跨度很大（最低值远低于 50%）时截断已无意义，照常从 0 画
  return floor < 0.5 ? 0 : floor;
}

/** Build chart rows from backend trend stats. Exported for unit tests. */
export function buildUsageTrendChartData(
  trends: UsageTrendStatLike[] | undefined,
  options: {
    isHourly: boolean;
    dateLocale: string;
    /** Inclusive range endpoints (unix seconds). Used to decide year labels. */
    startDate: number;
    endDate: number;
  },
): UsageTrendChartPoint[] {
  if (!trends?.length) return [];
  const { isHourly, dateLocale, startDate, endDate } = options;
  const startYear = new Date(startDate * 1000).getFullYear();
  const endYear = new Date(endDate * 1000).getFullYear();
  const spansMultipleYears = startYear !== endYear;
  // 按小时时刻度只写钟点（日期在标题和时间范围里已经有）；跨天的范围在 0 点那格写日期，标出换日
  const spansMultipleDays =
    new Date(startDate * 1000).toDateString() !==
    new Date(endDate * 1000).toDateString();

  // Share native ICU state within a dataset, but recreate for the next batch
  // so changes to the system timezone are reflected.
  const tooltipFormatter = new Intl.DateTimeFormat(dateLocale, {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    ...(isHourly ? { hour: "2-digit", minute: "2-digit" } : {}),
  });
  const dateOptions: Intl.DateTimeFormatOptions = {
    ...(spansMultipleYears && !isHourly ? { year: "2-digit" } : {}),
    month: "2-digit",
    day: "2-digit",
  };
  const dateFormatter = new Intl.DateTimeFormat(dateLocale, dateOptions);
  const timeFormatter = isHourly
    ? new Intl.DateTimeFormat(dateLocale, {
        hour: "2-digit",
        minute: "2-digit",
        hourCycle: "h23",
      })
    : undefined;

  return (
    trends?.map((stat) => {
      const pointDate = new Date(stat.date);
      // Prefer a stable unique key from the source timestamp / date string.
      // Falling back to ISO keeps categories unique even if the backend
      // returns sparse points that share the same local MM/DD across years.
      const xKey = stat.date;
      const validDate = Number.isFinite(pointDate.getTime());
      const tooltipLabel = validDate
        ? tooltipFormatter.format(pointDate)
        : "Invalid Date";
      const label = !validDate
        ? "Invalid Date"
        : isHourly && !(spansMultipleDays && pointDate.getHours() === 0)
          ? timeFormatter!.format(pointDate)
          : dateFormatter.format(pointDate);

      return {
        xKey,
        rawDate: stat.date,
        label,
        tooltipLabel,
        hour: pointDate.getHours(),
        inputTokens: stat.totalInputTokens,
        outputTokens: stat.totalOutputTokens,
        cacheCreationTokens: stat.totalCacheCreationTokens,
        cacheReadTokens: stat.totalCacheReadTokens,
        ...trendMetricsOf(stat),
        modelStats: stat.modelStats,
        runtimeStats: Object.fromEntries(
          (stat.runtimeStats ?? []).map((runtime) => [
            runtime.appType,
            trendMetricsOf(runtime),
          ]),
        ),
      };
    }) || []
  );
}

/** Resolve a tick label by the unique category key (not by filtered tick index). */
export function formatUsageTrendTickLabel(
  xKey: string,
  chartData: UsageTrendChartPoint[],
): string {
  const point = chartData.find((row) => row.xKey === xKey);
  return point?.label ?? xKey;
}

export interface UsageTrendTokenTickFormatter {
  format(value: number): string;
}

/**
 * 中日文的「万」「亿」各管四位数，5000万、2000亿 比英文的 50M、200B 宽一截，
 * 会把纵轴撑宽；这两段改写成 5千万、2千亿。
 */
function cjkThousandUnits(locale: string): Array<[number, string]> | null {
  if (locale === "zh-TW") {
    return [
      [1e11, "千億"],
      [1e7, "千萬"],
    ];
  }
  if (locale === "zh" || locale.startsWith("zh-")) {
    return [
      [1e11, "千亿"],
      [1e7, "千万"],
    ];
  }
  if (locale === "ja" || locale.startsWith("ja-")) {
    return [
      [1e11, "千億"],
      [1e7, "千万"],
    ];
  }
  return null;
}

export function createUsageTrendTokenTickFormatter(
  locale: string,
): UsageTrendTokenTickFormatter {
  // 不支持的语言统一退回英文，避免 Intl 隐式使用系统语言（例如中文单位）。
  locale = Intl.NumberFormat.supportedLocalesOf(locale)[0] ?? "en-US";
  const compact = new Intl.NumberFormat(locale, {
    notation: "compact",
    compactDisplay: "short",
    maximumFractionDigits: 1,
  });
  const units = cjkThousandUnits(locale);
  if (!units) return compact;
  const plain = new Intl.NumberFormat(locale, { maximumFractionDigits: 1 });
  return {
    format(value) {
      const abs = Math.abs(value);
      for (const [size, unit] of units) {
        if (abs < size || abs >= size * 10) continue;
        const scaled = Number((value / size).toFixed(1));
        // 9.96 千万这类进位到 10 的，交回原格式（9960万）
        if (Math.abs(scaled) < 10) return `${plain.format(scaled)}${unit}`;
      }
      return compact.format(value);
    },
  };
}

export function formatUsageTrendTokenTickLabel(
  value: unknown,
  formatter: UsageTrendTokenTickFormatter,
): string {
  const num = parseFiniteNumber(value);
  if (num == null) return "--";

  return formatter.format(num);
}

const AXIS_TICK = { fill: "var(--text-3)", fontSize: 11 };

/**
 * 量容器宽度给图表用，不用 Recharts 的 ResponsiveContainer / responsive：它们在 ResizeObserver 回调里排一次异步渲染，
 * 侧栏开合时图表会按旧宽度多画一帧，右边缘先错位再跳回来。ResizeObserver 回调在绘制前执行，
 * 这里用 flushSync 当场按新宽度重画，屏幕上第一帧就是对的。
 */
function useContainerWidth() {
  const ref = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    setWidth(Math.round(el.getBoundingClientRect().width));
    const observer = new ResizeObserver(([entry]) => {
      const next = Math.round(entry.contentRect.width);
      flushSync(() => setWidth(next));
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  return [ref, width] as const;
}

function TrendTooltip({
  chartBoxRef,
  coordinate,
  children,
}: {
  chartBoxRef: RefObject<HTMLDivElement>;
  coordinate: { x: number; y: number };
  children: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const chart = chartBoxRef.current;
    const tooltip = ref.current;
    if (!chart || !tooltip) return;

    const position = () => {
      const { left, top } = chart.getBoundingClientRect();
      const { width, height } = tooltip.getBoundingClientRect();
      const margin = 8;
      const x = left + coordinate.x;
      const y = top + coordinate.y;
      const right = window.innerWidth - width - margin;
      const nextX = x + margin <= right ? x + margin : x - width - margin;
      const translateX = Math.max(margin, Math.min(nextX, right));
      const translateY = Math.max(
        margin,
        Math.min(y + margin, window.innerHeight - height - margin),
      );
      // A custom Recharts portal owns its positioning and transition. Snap on first hover.
      if (tooltip.style.transform) tooltip.dataset.positioned = "";
      tooltip.style.transform = `translate(${translateX}px, ${translateY}px)`;
    };
    position();
    window.addEventListener("scroll", position, true);
    window.addEventListener("resize", position);
    return () => {
      window.removeEventListener("scroll", position, true);
      window.removeEventListener("resize", position);
    };
  }, [chartBoxRef, coordinate, children]);

  return (
    <div
      ref={ref}
      role="tooltip"
      className="relative w-max max-w-[calc(100vw-16px)] rounded-[8px] border border-border bg-surface px-3 py-2 text-caption text-fg-1 shadow-v7-md motion-safe:data-[positioned]:[transition:transform_400ms_ease]"
    >
      {children}
    </div>
  );
}

export function UsageTrendChart({
  range,
  metric,
  appType,
  providerName,
  model,
  refreshIntervalMs,
  embedded = false,
  breakdown = "total",
  onBreakdownChange,
  spotlight,
}: UsageTrendChartProps) {
  const { t, i18n } = useTranslation();
  const { money, moneyTick, rate } = useMoneyFormat();
  // 柱形图 / 曲线面积图在用量「设置」里选
  const { data: settings } = useSettingsQuery();
  const chartType = resolveTrendChartType(settings?.usageDisplay);
  const { startDate, endDate } = resolveUsageRange(range);
  const selectedModelMetric = modelTrendMetric[metric];
  const mode = effectiveBreakdown(breakdown, metric, appType);
  const { data: trends, isLoading } = useUsageTrends(
    range,
    { appType, providerName, model },
    {
      refetchInterval: refreshIntervalMs > 0 ? refreshIntervalMs : false,
    },
  );

  const durationSeconds = Math.max(endDate - startDate, 0);
  const isHourly = durationSeconds <= 24 * 60 * 60;
  const language = i18n.resolvedLanguage || i18n.language || "en";
  const dateLocale = getLocaleFromLanguage(language);
  const tokenTickFormatter = useMemo(
    () => createUsageTrendTokenTickFormatter(dateLocale),
    [dateLocale],
  );

  const chartData = useMemo(
    () =>
      buildUsageTrendChartData(trends, {
        isHourly,
        dateLocale,
        startDate,
        endDate,
      }),
    [trends, isHourly, dateLocale, startDate, endDate],
  );

  // 单指标：图只画指标条选中的那一个，单 Y 轴，标题和 tooltip 跟着走。
  const metricLabel = {
    cost: t("usage.trend.cost"),
    requests: t("usage.trend.requestsLegend"),
    tokens: t("usage.trend.tokens"),
    hitRate: t("usage.cacheHitRate"),
  }[metric];

  const formatMetric = (value: unknown) => {
    if (metric === "cost") return money(value, 4);
    if (metric === "hitRate") {
      const rate = parseFiniteNumber(value);
      return rate == null ? "—" : formatHitRatePercent(rate);
    }
    return fmtInt(value, dateLocale);
  };
  const formatYTick = (value: unknown) => {
    if (metric === "cost") return moneyTick(value);
    // 下限常是 95% 这类，中间刻度会落在 97.5%，留一位小数
    if (metric === "hitRate")
      return `${+((Number(value) || 0) * 100).toFixed(1)}%`;
    return formatUsageTrendTokenTickLabel(value, tokenTickFormatter);
  };

  const runtimes = useMemo(
    () =>
      Array.from(
        new Set(chartData.flatMap((point) => Object.keys(point.runtimeStats))),
      ).sort(),
    [chartData],
  );
  const activeApp =
    mode === "app" &&
    spotlight?.active !== undefined &&
    runtimes.includes(spotlight.active)
      ? spotlight.active
      : undefined;
  const modelSeries = useMemo(
    () =>
      mode === "model" && selectedModelMetric
        ? buildModelTrendSeries(chartData, selectedModelMetric)
        : [],
    [chartData, mode, selectedModelMetric],
  );
  const breakdownSeries =
    mode === "app"
      ? runtimes.map((app) => ({
          key: app,
          name: runtimeName(app),
          color: runtimeColor(app),
          value: (point: UsageTrendChartPoint) =>
            point.runtimeStats[app]?.[metric],
        }))
      : modelSeries.map((series) => ({
          ...series,
          name:
            series.model === null
              ? t("usage.trend.otherModels")
              : series.model || t("usage.trend.unknownModel"),
        }));
  const hasBreakdown = breakdownSeries.length > 0;
  const series = hasBreakdown
    ? breakdownSeries
    : [
        {
          key: "total",
          name: metricLabel,
          color: DEFAULT_COLOR,
          value: (point: UsageTrendChartPoint) => point[metric],
        },
      ];
  const hitRateFloor = useMemo(
    () =>
      hitRateAxisFloor(
        chartData.flatMap((point) =>
          mode === "app"
            ? [
                point.hitRate,
                ...Object.values(point.runtimeStats).map(
                  (stats) => stats.hitRate,
                ),
              ]
            : [point.hitRate],
        ),
      ),
    [chartData, mode],
  );
  const Chart = chartType === "bar" ? BarChart : AreaChart;
  const [chartBoxRef, chartWidth] = useContainerWidth();
  const renderValueRow = (
    key: string,
    label: string,
    value: unknown,
    color?: string,
    app?: string,
  ) => (
    <div key={key} className="flex items-center gap-2 tabular-nums">
      {color && (
        <span
          aria-hidden="true"
          className="h-2 w-2 shrink-0 rounded-[2px]"
          style={{ background: color }}
        />
      )}
      <span className="inline-flex min-w-0 items-center gap-1.5 break-words text-fg-2">
        {app === undefined ? label : <UsageAppLabel app={app} />}
      </span>
      <span className="ms-auto ps-3">{formatMetric(value)}</span>
    </div>
  );
  const renderTooltip = ({
    active,
    payload,
    coordinate,
  }: TooltipContentProps<number, string>) => {
    if (!active || !coordinate || !payload.length) return null;
    const point = payload[0]?.payload as UsageTrendChartPoint | undefined;
    if (!point) return null;
    return (
      <TrendTooltip chartBoxRef={chartBoxRef} coordinate={coordinate}>
        <p className="mb-1 font-semibold">{point.tooltipLabel}</p>
        {renderValueRow(
          "total",
          metricLabel,
          point[metric],
          hasBreakdown ? undefined : DEFAULT_COLOR,
        )}
        {breakdownSeries.map(({ key, name, color, value }) => {
          const amount = value(point);
          return amount === undefined || (mode === "model" && amount === 0)
            ? null
            : renderValueRow(
                key,
                name,
                amount,
                color,
                mode === "app" ? key : undefined,
              );
        })}
      </TrendTooltip>
    );
  };

  const titleId = embedded ? "usage-heatmap-trend-title" : "usage-trend-title";

  return (
    <section
      aria-labelledby={titleId}
      className={embedded ? "pt-2" : "px-4 pb-2.5 pt-5"}
    >
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1">
        <h2
          id={titleId}
          className="m-0 min-h-7 whitespace-nowrap text-caption font-semibold leading-7 text-fg-2"
        >
          {t("usage.trend.titleMetric", {
            metric: metricLabel,
            granularity: isHourly
              ? t("usage.trend.hourly")
              : t("usage.trend.daily"),
          })}
        </h2>
        {onBreakdownChange && (
          <UsageBreakdownControl
            value={mode}
            onValueChange={onBreakdownChange}
            metric={metric}
            appType={appType}
          />
        )}
      </div>

      {mode === "app" && (
        <UsageAppLegend
          apps={runtimes}
          spotlight={spotlight}
          testId="usage-trend-legend"
        />
      )}
      {mode === "model" && hasBreakdown && (
        <ul
          data-testid="usage-trend-legend"
          className="m-0 flex flex-wrap gap-x-4 gap-y-1 p-0 text-caption text-fg-2"
        >
          {breakdownSeries.map(({ key, color, name }) => (
            <li key={key} className="flex min-w-0 items-center gap-1.5">
              <span
                aria-hidden="true"
                className="h-2 w-2 rounded-[2px]"
                style={{ background: color }}
              />
              <span className="min-w-0 break-words">{name}</span>
            </li>
          ))}
        </ul>
      )}
      <div ref={chartBoxRef} className="mt-1 h-[132px] w-full">
        {isLoading ? (
          <div className="flex h-full items-center justify-center">
            <Loader2 className="h-5 w-5 animate-spin text-fg-3" />
          </div>
        ) : (
          <Chart
            width={chartWidth}
            height={132}
            data={chartData}
            // Parallel hit-rate bars share a narrow date bucket; keep the space for the bars.
            barGap={
              chartType === "bar" && metric === "hitRate" && hasBreakdown
                ? 0
                : undefined
            }
            margin={{ top: 6, right: 0, left: 0, bottom: 0 }}
          >
            <CartesianGrid
              vertical={false}
              stroke="var(--chart-grid)"
              strokeWidth={1}
            />
            {/* 🔴 分类键必须是后端 RFC3339 桶时间戳（xKey），不能用显示文字，否则跨年错位 */}
            <XAxis
              dataKey="xKey"
              axisLine={false}
              tickLine={false}
              tick={AXIS_TICK}
              tickMargin={6}
              minTickGap={12}
              tickFormatter={(value) =>
                formatUsageTrendTickLabel(String(value), chartData)
              }
              allowDuplicatedCategory={false}
            />
            <YAxis
              width="auto"
              axisLine={false}
              tickLine={false}
              tick={AXIS_TICK}
              tickCount={3}
              domain={metric === "hitRate" ? [hitRateFloor, 1] : undefined}
              tickFormatter={formatYTick}
            />
            <Tooltip
              // Escape card clipping and use the shared tooltip layer above dialogs.
              portal={document.body}
              wrapperStyle={{
                position: "fixed",
                inset: "0 auto auto 0",
                pointerEvents: "none",
                zIndex: 130,
              }}
              content={renderTooltip}
              cursor={
                chartType === "bar"
                  ? { fill: "var(--bg-subtle)" }
                  : { stroke: "var(--text-3)", strokeDasharray: "3 3" }
              }
            />
            {series.map(({ key, name, color, value }) => {
              const opacity =
                activeApp !== undefined && key !== activeApp ? 0.22 : 1;
              const stackId =
                hasBreakdown &&
                metric !== "hitRate" &&
                (mode === "app" || chartType === "bar")
                  ? "usage"
                  : undefined;
              const dataKey = (point: UsageTrendChartPoint) => {
                const amount = value(point);
                if (amount == null) return stackId ? 0 : null;
                return metric === "cost" ? amount * rate : amount;
              };
              return chartType === "bar" ? (
                <Bar
                  key={key}
                  dataKey={dataKey}
                  name={name}
                  stackId={stackId}
                  fill={color}
                  fillOpacity={opacity}
                  radius={stackId ? undefined : [3, 3, 0, 0]}
                  maxBarSize={36}
                  isAnimationActive={false}
                />
              ) : (
                <Area
                  key={key}
                  type="monotone"
                  dataKey={dataKey}
                  name={name}
                  stackId={stackId}
                  stroke={color}
                  strokeOpacity={opacity}
                  strokeWidth={2}
                  fill={color}
                  fillOpacity={(stackId ? 0.3 : 0.16) * opacity}
                  dot={chartData.length === 1 ? { r: 3, opacity } : false}
                  activeDot={{ r: 4, opacity }}
                  isAnimationActive={false}
                />
              );
            })}
          </Chart>
        )}
      </div>
    </section>
  );
}
