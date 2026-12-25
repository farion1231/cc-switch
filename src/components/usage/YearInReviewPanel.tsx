import { useCallback, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  ChevronLeft,
  ChevronRight,
  Copy,
  Download,
  Loader2,
} from "lucide-react";
import { FullScreenPanel } from "@/components/common/FullScreenPanel";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { useYearInReview } from "@/lib/query/usage";
import { usageApi } from "@/lib/api/usage";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";
import { copyText } from "@/lib/clipboard";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import {
  KNOWN_APP_TYPES,
  type AppType,
  type YearInReview,
  type YearModel,
} from "@/types/usage";
import {
  fmtInt,
  formatTokensCompact,
  getLocaleFromLanguage,
  getResolvedLang,
} from "./format";

interface YearInReviewPanelProps {
  isOpen: boolean;
  onClose: () => void;
}

const POSTER_WIDTH = 1080;
const POSTER_HEIGHT = 1920;
const POSTER_FONT =
  "system-ui, -apple-system, 'Segoe UI', 'PingFang SC', 'Microsoft YaHei', sans-serif";

/** 这一年的天数（闰年 366） */
function daysInYear(year: number): number {
  return new Date(year, 1, 29).getMonth() === 1 ? 366 : 365;
}

/** 百分比：占比 ≥ 10% 取整，占比很小才留一位（0.4%） */
function formatShare(share: number): string {
  const percent = share * 100;
  return `${percent >= 10 ? Math.round(percent) : percent.toFixed(1)}%`;
}

/** YYYY-MM-DD → Date（本地时区，避免 UTC 解析把日期挪一天） */
function parseDay(value: string | null | undefined): Date | null {
  if (!value) return null;
  const [year, month, day] = value.slice(0, 10).split("-").map(Number);
  if (!year || !month || !day) return null;
  return new Date(year, month - 1, day);
}

/** 2026-10-25 → 「2026年10月25日」 */
function formatDay(locale: string, value: string | null | undefined): string {
  const date = parseDay(value);
  if (!date) return "—";
  return new Intl.DateTimeFormat(locale, {
    year: "numeric",
    month: "short",
    day: "numeric",
  }).format(date);
}

/**
 * 区间提示用的短日期（不带年份）。年度报告的数据本来就都在这一年里，
 * 两个端点各带一次年份会把「68 天」那张小卡挤成两行。
 */
function formatDayShort(
  locale: string,
  value: string | null | undefined,
): string {
  const date = parseDay(value);
  if (!date) return "—";
  return new Intl.DateTimeFormat(locale, {
    month: "short",
    day: "numeric",
  }).format(date);
}

function formatMonth(locale: string, month: number): string {
  return new Intl.DateTimeFormat(locale, { month: "short" }).format(
    new Date(2000, month - 1, 1),
  );
}

/** 一周里第几天（1 = 周一 … 7 = 周日）的名字，交给 Intl 按界面语言翻译 */
function weekdayName(
  locale: string,
  weekday: number,
  style: "long" | "narrow" = "long",
): string {
  // 2024-01-01 是周一，往后加天数就落到目标星期
  return new Intl.DateTimeFormat(locale, { weekday: style }).format(
    new Date(2024, 0, 1 + (weekday - 1)),
  );
}

function Section({
  title,
  aside,
  children,
  className,
}: {
  title: string;
  aside?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  return (
    <section
      className={cn("rounded-panel border border-border px-5 py-4", className)}
    >
      <div className="mb-3.5 flex items-baseline justify-between gap-3">
        <h2 className="m-0 flex items-center gap-2 text-body font-semibold text-fg-1">
          <span
            aria-hidden="true"
            className="h-3 w-[3px] shrink-0 rounded-full"
            style={{ backgroundColor: "var(--chart-usage)" }}
          />
          {title}
        </h2>
        {aside ? (
          <span className="text-caption text-fg-3 tabular-nums">{aside}</span>
        ) : null}
      </div>
      {children}
    </section>
  );
}

function Stat({
  label,
  value,
  hint,
  /** 0–1 的进度条，纯装饰：把「21 小时 / 24 小时」这类比例画出来 */
  meter,
}: {
  label: string;
  value: ReactNode;
  hint?: ReactNode;
  meter?: number;
}) {
  const fill = meter === undefined ? null : Math.min(Math.max(meter, 0), 1);
  return (
    <div className="group relative overflow-hidden rounded-panel border border-border bg-surface px-4 py-3.5 transition-colors hover:border-border-strong">
      <div className="text-caption font-medium tracking-wide text-fg-3">
        {label}
      </div>
      <div className="mt-1.5 text-2xl leading-tight font-semibold tabular-nums text-fg-1">
        {value}
      </div>
      {hint ? <div className="mt-1 text-caption text-fg-3">{hint}</div> : null}
      {fill === null ? null : (
        <div className="mt-2.5 h-1 overflow-hidden rounded-full bg-subtle">
          <div
            className="h-full rounded-full"
            style={{
              width: `${fill * 100}%`,
              backgroundColor: "var(--chart-usage)",
            }}
          />
        </div>
      )}
    </div>
  );
}

/** 模型 / harness 的占比条：名字在左、条在中、token 与占比在右 */
function ShareRow({
  name,
  share,
  tokens,
  requests,
  leading,
  nameTitle,
  rank,
}: {
  name: string;
  share: number;
  tokens: number;
  requests: number;
  leading?: ReactNode;
  nameTitle?: string;
  rank?: number;
}) {
  const percent = Math.max(Math.min(share * 100, 100), 0.8);
  return (
    <div className="-mx-2 flex items-center gap-3 rounded-control px-2 py-1.5 transition-colors hover:bg-subtle">
      {rank === undefined ? null : (
        <span className="w-4 shrink-0 text-right text-caption font-medium tabular-nums text-fg-3">
          {rank}
        </span>
      )}
      {leading ? (
        <span className="flex shrink-0 items-center">{leading}</span>
      ) : null}
      <div
        className="w-36 shrink-0 truncate text-body text-fg-1"
        title={nameTitle ?? name}
      >
        {name}
      </div>
      <div className="h-2.5 flex-1 overflow-hidden rounded-full bg-subtle">
        <div
          className="h-full rounded-full"
          style={{
            width: `${percent}%`,
            backgroundImage:
              "linear-gradient(90deg, color-mix(in srgb, var(--chart-usage) 55%, transparent), var(--chart-usage))",
          }}
        />
      </div>
      <div className="w-20 shrink-0 text-right text-caption tabular-nums text-fg-2">
        {formatTokensCompact(tokens)}
      </div>
      <div className="w-12 shrink-0 text-right text-caption font-medium tabular-nums text-fg-3">
        {formatShare(share)}
      </div>
      <div className="hidden w-20 shrink-0 text-right text-caption tabular-nums text-fg-3 sm:block">
        {fmtInt(requests)}
      </div>
    </div>
  );
}

// ─── 分享图 ─────────────────────────────────────────────────────────────
// 不引第三方库：用量页本来只有 recharts，海报用 Canvas 2D 手绘，
// 1080×1920 直接发到聊天里不会被裁。

interface PosterText {
  size: number;
  weight?: number | string;
  color: string;
  align?: CanvasTextAlign;
  /** 字间距（px）；不支持 letterSpacing 的 WebView 会忽略 */
  spacing?: number;
}

function drawText(
  ctx: CanvasRenderingContext2D,
  value: string,
  x: number,
  y: number,
  { size, weight = 400, color, align = "left", spacing }: PosterText,
) {
  ctx.save();
  ctx.font = `${weight} ${size}px ${POSTER_FONT}`;
  ctx.fillStyle = color;
  ctx.textAlign = align;
  ctx.textBaseline = "alphabetic";
  if (spacing) {
    (ctx as unknown as { letterSpacing: string }).letterSpacing =
      `${spacing}px`;
  }
  ctx.fillText(value, x, y);
  ctx.restore();
}

/** 超出宽度就截断加省略号（模型名、应用名长度不可控）；按实际绘制字号测宽 */
function fitText(
  ctx: CanvasRenderingContext2D,
  value: string,
  maxWidth: number,
  size: number,
  weight: number | string = 400,
): string {
  ctx.save();
  ctx.font = `${weight} ${size}px ${POSTER_FONT}`;
  if (ctx.measureText(value).width <= maxWidth) {
    ctx.restore();
    return value;
  }
  let text = value;
  while (text.length > 1 && ctx.measureText(`${text}…`).width > maxWidth) {
    text = text.slice(0, -1);
  }
  ctx.restore();
  return `${text}…`;
}

function renderPoster(
  report: YearInReview,
  topModels: ReadonlyArray<{ name: string; share: number }>,
  locale: string,
  t: (key: string, options?: Record<string, unknown>) => string,
  /** 按界面选的显示币种格式化，海报和面板口径一致 */
  formatCost: (usd: number) => string,
): HTMLCanvasElement {
  const canvas = document.createElement("canvas");
  canvas.width = POSTER_WIDTH;
  canvas.height = POSTER_HEIGHT;
  const ctx = canvas.getContext("2d");
  if (!ctx) return canvas;

  const pad = 88;
  const contentWidth = POSTER_WIDTH - pad * 2;
  const ink = "#f2f5f8";
  const muted = "#8b95a3";
  const faint = "#5d6672";
  const accent = "#38bdf8";

  ctx.fillStyle = "#0b0e13";
  ctx.fillRect(0, 0, POSTER_WIDTH, POSTER_HEIGHT);

  const glow = ctx.createRadialGradient(
    POSTER_WIDTH - 120,
    120,
    0,
    POSTER_WIDTH - 120,
    120,
    900,
  );
  glow.addColorStop(0, "rgba(56, 189, 248, 0.16)");
  glow.addColorStop(1, "rgba(56, 189, 248, 0)");
  ctx.fillStyle = glow;
  ctx.fillRect(0, 0, POSTER_WIDTH, POSTER_HEIGHT);

  drawText(ctx, "CC SWITCH", pad, 150, {
    size: 32,
    weight: 600,
    color: muted,
    spacing: 8,
  });

  drawText(ctx, String(report.year), pad, 380, {
    size: 200,
    weight: 700,
    color: ink,
  });
  drawText(
    ctx,
    t("usage.yearInReview.posterSubtitle").toUpperCase(),
    pad,
    448,
    {
      size: 34,
      weight: 500,
      color: muted,
      spacing: 6,
    },
  );

  ctx.fillStyle = "rgba(255, 255, 255, 0.12)";
  ctx.fillRect(pad, 520, contentWidth, 2);

  drawText(
    ctx,
    formatTokensCompact(report.totals.totalTokens, locale),
    pad,
    690,
    { size: 116, weight: 700, color: ink },
  );
  drawText(
    ctx,
    t("usage.yearInReview.posterTokensLabel").toUpperCase(),
    pad,
    748,
    { size: 28, weight: 500, color: muted, spacing: 5 },
  );

  ctx.fillStyle = "rgba(255, 255, 255, 0.12)";
  ctx.fillRect(pad, 800, contentWidth, 2);

  const stats: Array<[string, string]> = [
    [
      t("usage.yearInReview.posterRequestsLabel").toUpperCase(),
      fmtInt(report.totals.requests, locale),
    ],
    [
      t("usage.yearInReview.posterCostLabel").toUpperCase(),
      formatCost(report.totals.costUsd),
    ],
    [
      t("usage.yearInReview.posterActiveDaysLabel").toUpperCase(),
      t("usage.yearInReview.daysUnit", { value: report.activeDays }),
    ],
    [
      t("usage.yearInReview.posterStreakLabel").toUpperCase(),
      t("usage.yearInReview.daysUnit", { value: report.longestStreak }),
    ],
    [
      t("usage.yearInReview.posterModelsLabel").toUpperCase(),
      fmtInt(report.modelCount, locale),
    ],
    [
      t("usage.yearInReview.posterHarnessesLabel").toUpperCase(),
      fmtInt(report.harnessCount, locale),
    ],
  ];
  const cellWidth = contentWidth / 2;
  stats.forEach(([label, value], index) => {
    const column = index % 2;
    const row = Math.floor(index / 2);
    const x = pad + column * cellWidth;
    const y = 890 + row * 138;
    drawText(ctx, label, x, y, {
      size: 26,
      weight: 500,
      color: faint,
      spacing: 3,
    });
    drawText(ctx, value, x, y + 62, { size: 58, weight: 700, color: ink });
  });

  ctx.fillStyle = "rgba(255, 255, 255, 0.12)";
  ctx.fillRect(pad, 1330, contentWidth, 2);

  drawText(
    ctx,
    t("usage.yearInReview.posterTopModelsLabel").toUpperCase(),
    pad,
    1392,
    {
      size: 26,
      weight: 500,
      color: faint,
      spacing: 3,
    },
  );

  topModels.slice(0, 3).forEach((model, index) => {
    const y = 1450 + index * 86;
    const barX = pad + 380;
    const barWidth = contentWidth - 380 - 150;
    drawText(ctx, fitText(ctx, model.name, 360, 34, 600), pad, y, {
      size: 34,
      weight: 600,
      color: ink,
    });
    ctx.fillStyle = "rgba(255, 255, 255, 0.1)";
    ctx.fillRect(barX, y - 16, barWidth, 12);
    ctx.fillStyle = accent;
    ctx.fillRect(barX, y - 16, Math.max(barWidth * model.share, 6), 12);
    drawText(ctx, formatShare(model.share), POSTER_WIDTH - pad, y, {
      size: 34,
      weight: 600,
      color: muted,
      align: "right",
    });
  });

  ctx.fillStyle = "rgba(255, 255, 255, 0.12)";
  ctx.fillRect(pad, 1760, contentWidth, 2);
  drawText(ctx, t("usage.yearInReview.posterFooter"), pad, 1820, {
    size: 28,
    color: faint,
  });
  drawText(
    ctx,
    t("usage.yearInReview.posterFooterRight", { year: report.year }),
    POSTER_WIDTH - pad,
    1820,
    { size: 28, color: faint, align: "right" },
  );

  return canvas;
}

/** Blob → Base64（不带 data: 前缀），走 IPC 传给后端写盘 */
function blobToBase64(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const result = String(reader.result ?? "");
      const comma = result.indexOf(",");
      resolve(comma >= 0 ? result.slice(comma + 1) : result);
    };
    reader.onerror = () => reject(new Error("readAsDataURL failed"));
    reader.readAsDataURL(blob);
  });
}

/**
 * 画海报并让用户选保存位置，返回保存后的路径；取消选择返回 null。
 *
 * 不用 `<a download>`：Tauri 的 WebView 对 download 属性支持不一致，
 * 静默不落盘时用户会以为已经导出。走后端对话框，成功才有提示。
 */
async function exportPoster(
  canvas: HTMLCanvasElement,
  defaultName: string,
): Promise<string | null> {
  const blob = await new Promise<Blob | null>((resolve) =>
    canvas.toBlob(resolve, "image/png"),
  );
  if (!blob) throw new Error("canvas.toBlob returned null");
  return usageApi.saveYearInReviewImage(defaultName, await blobToBase64(blob));
}

export function YearInReviewPanel({ isOpen, onClose }: YearInReviewPanelProps) {
  const { t, i18n } = useTranslation();
  const locale = getLocaleFromLanguage(getResolvedLang(i18n));
  const money = useMoneyFormat();
  const [year, setYear] = useState(() => new Date().getFullYear());
  const [exporting, setExporting] = useState(false);
  const {
    data: report,
    isLoading,
    isError,
    refetch,
  } = useYearInReview(year, isOpen);

  const currentYear = new Date().getFullYear();
  const canGoPrevious = report?.previousYear != null;
  const canGoNext = year < currentYear;

  /** `unknown` 是没记下模型名的请求：显示成「未记录」，别让用户以为真有个模型叫 unknown */
  const modelLabel = useCallback(
    (model: YearModel) =>
      model.model === "unknown"
        ? t("usage.yearInReview.unknownModel")
        : model.model,
    [t],
  );

  // 排名按真实占比排：未记录模型名的用量常常是最大的一档，
  // 固定在末尾会把「用得最多的模型」说错。
  const modelRows = useMemo(() => {
    if (!report) return [] as YearModel[];
    const rows = [...report.topModels];
    if (report.unknownModel.totalTokens > 0) rows.push(report.unknownModel);
    return rows.sort((a, b) => b.totalTokens - a.totalTokens);
  }, [report]);

  const posterModels = useMemo(
    () =>
      modelRows.slice(0, 3).map((model) => ({
        name: modelLabel(model),
        share: model.share,
      })),
    [modelRows, modelLabel],
  );

  const summaryText = useMemo(() => {
    if (!report) return "";
    const lines = [
      t("usage.yearInReview.title") + " " + report.year,
      t("usage.yearInReview.summaryTokens", {
        tokens: formatTokensCompact(report.totals.totalTokens, locale),
      }),
      t("usage.yearInReview.summaryRequests", {
        value: fmtInt(report.totals.requests, locale),
      }),
      t("usage.yearInReview.summaryCost", {
        cost: money.moneyCompact(report.totals.costUsd),
      }),
      t("usage.yearInReview.summaryActiveDays", {
        value: fmtInt(report.activeDays, locale),
      }),
      t("usage.yearInReview.summaryStreak", {
        value: fmtInt(report.longestStreak, locale),
      }),
      t("usage.yearInReview.summaryModels", {
        value: fmtInt(report.modelCount, locale),
      }),
      t("usage.yearInReview.summaryHarnesses", {
        value: fmtInt(report.harnessCount, locale),
      }),
    ];
    if (report.peakDay) {
      lines.push(
        t("usage.yearInReview.summaryPeakDay", {
          date: formatDay(locale, report.peakDay.date),
          tokens: formatTokensCompact(report.peakDay.totalTokens, locale),
        }),
      );
    }
    return lines.join("\n");
  }, [report, locale, money, t]);

  const handleCopy = useCallback(async () => {
    if (!summaryText) return;
    try {
      await copyText(summaryText);
      toast.success(t("usage.yearInReview.copied"));
    } catch {
      toast.error(t("usage.yearInReview.copyFailed"));
    }
  }, [summaryText, t]);

  const handleExport = useCallback(async () => {
    if (!report || exporting) return;
    setExporting(true);
    try {
      const canvas = renderPoster(report, posterModels, locale, t, (usd) =>
        money.moneyCompact(usd),
      );
      const saved = await exportPoster(
        canvas,
        `cc-switch-${report.year}-year-in-review.png`,
      );
      // 取消选择（null）不算失败，也不提示
      if (saved) toast.success(t("usage.yearInReview.exported"));
    } catch (error) {
      toast.error(
        t("usage.yearInReview.exportFailed", {
          error: error instanceof Error ? error.message : String(error),
        }),
      );
    } finally {
      setExporting(false);
    }
  }, [report, exporting, posterModels, locale, money, t]);

  const hasData = (report?.totals.requests ?? 0) > 0;

  const actions = (
    <div className="flex items-center gap-2">
      {canGoPrevious ? (
        <HoverTip
          content={t("usage.yearInReview.prevYear", { year: year - 1 })}
        >
          <Button
            type="button"
            variant="quiet"
            size="icon-compact"
            aria-label={t("usage.yearInReview.prevYear", { year: year - 1 })}
            onClick={() => setYear(year - 1)}
          >
            <ChevronLeft className="h-4 w-4" strokeWidth={1.5} />
          </Button>
        </HoverTip>
      ) : null}
      {canGoNext ? (
        <HoverTip
          content={t("usage.yearInReview.nextYear", { year: year + 1 })}
        >
          <Button
            type="button"
            variant="quiet"
            size="icon-compact"
            aria-label={t("usage.yearInReview.nextYear", { year: year + 1 })}
            onClick={() => setYear(year + 1)}
          >
            <ChevronRight className="h-4 w-4" strokeWidth={1.5} />
          </Button>
        </HoverTip>
      ) : null}
      {hasData ? (
        <>
          <HoverTip content={t("usage.yearInReview.copySummary")}>
            <Button
              type="button"
              variant="quiet"
              size="icon-compact"
              aria-label={t("usage.yearInReview.copySummary")}
              onClick={() => void handleCopy()}
            >
              <Copy className="h-4 w-4" strokeWidth={1.5} />
            </Button>
          </HoverTip>
          <Button
            type="button"
            variant="neutral"
            size="compact"
            disabled={exporting}
            onClick={() => void handleExport()}
          >
            {exporting ? (
              <Loader2 className="h-3.5 w-3.5 motion-safe:animate-spin" />
            ) : (
              <Download className="h-3.5 w-3.5" strokeWidth={1.5} />
            )}
            {t("usage.yearInReview.exportImage")}
          </Button>
        </>
      ) : null}
    </div>
  );

  const peakDayHint = report?.peakDay
    ? t("usage.yearInReview.peakValue", {
        tokens: formatTokensCompact(report.peakDay.totalTokens, locale),
        requests: fmtInt(report.peakDay.requests, locale),
      })
    : undefined;

  return (
    <FullScreenPanel
      isOpen={isOpen}
      onClose={onClose}
      title={t("usage.yearInReview.title")}
      subtitle={t("usage.yearInReview.subtitle", { year })}
      actions={actions}
      contentClassName="mx-auto w-full max-w-5xl"
    >
      {isLoading ? (
        <div className="flex h-64 items-center justify-center gap-2 text-fg-2">
          <Loader2 className="h-4 w-4 motion-safe:animate-spin" />
          {t("usage.yearInReview.loading", { year })}
        </div>
      ) : isError ? (
        <div className="flex h-64 flex-col items-center justify-center gap-3 text-fg-2">
          <p className="m-0">{t("usage.yearInReview.loadFailed", { year })}</p>
          <Button
            type="button"
            variant="neutral"
            size="compact"
            onClick={() => refetch()}
          >
            {t("usage.yearInReview.retry")}
          </Button>
        </div>
      ) : !report || !hasData ? (
        <div className="flex h-64 flex-col items-center justify-center gap-2 text-center">
          <p className="m-0 text-body font-medium text-fg-1">
            {t("usage.yearInReview.emptyTitle", { year })}
          </p>
          <p className="m-0 text-caption text-fg-2">
            {t("usage.yearInReview.emptyBody", { year })}
          </p>
        </div>
      ) : (
        <div className="space-y-5">
          {/* Hero：年份水印 + 渐变主数字 + 全宽全年趋势，做成一张「年终总结」的头版 */}
          <section className="relative isolate overflow-hidden rounded-xl border border-border bg-surface">
            <div
              aria-hidden="true"
              className="pointer-events-none absolute inset-0 -z-10"
              style={{
                backgroundImage:
                  "radial-gradient(120% 90% at 6% -10%, color-mix(in srgb, var(--chart-usage) 24%, transparent) 0%, transparent 62%), radial-gradient(80% 70% at 100% 115%, color-mix(in srgb, var(--stack-fill) 16%, transparent) 0%, transparent 58%)",
              }}
            />
            <span
              aria-hidden="true"
              className="pointer-events-none absolute top-1 right-4 text-[6.5rem] leading-none font-bold tracking-tighter tabular-nums select-none"
              style={{
                color: "color-mix(in srgb, var(--text-1) 7%, transparent)",
              }}
            >
              {report.year}
            </span>
            <div className="relative px-6 pt-6">
              <div className="text-caption font-medium tracking-[0.16em] text-fg-3">
                {t("usage.yearInReview.tokens")}
              </div>
              <div
                className="mt-1 w-fit text-6xl leading-none font-semibold tracking-tight"
                style={{
                  backgroundImage:
                    "linear-gradient(115deg, var(--text-1) 6%, var(--chart-usage) 94%)",
                  WebkitBackgroundClip: "text",
                  backgroundClip: "text",
                  color: "transparent",
                }}
              >
                {formatTokensCompact(report.totals.totalTokens, locale)}
              </div>
              <div className="mt-3 flex flex-wrap items-center gap-x-3 gap-y-1 text-caption text-fg-2">
                <span
                  className="tabular-nums"
                  title={fmtInt(report.totals.totalTokens, locale)}
                >
                  {fmtInt(report.totals.totalTokens, locale)}
                </span>
                <span aria-hidden="true">·</span>
                <span className="tabular-nums">
                  {t("usage.yearInReview.requests")}{" "}
                  {fmtInt(report.totals.requests, locale)}
                </span>
                <span aria-hidden="true">·</span>
                <span className="tabular-nums">
                  {t("usage.yearInReview.cost")}{" "}
                  {money.moneyCompact(report.totals.costUsd)}
                </span>
              </div>
            </div>
            <div className="relative mt-4 px-6 pb-5">
              <DailySparkline report={report} />
            </div>
            {report.previousYear ? (
              <p className="relative m-0 px-6 pb-5 text-caption text-fg-2">
                {t("usage.yearInReview.vsLastYear", {
                  year: year - 1,
                  percent: formatShare(
                    Math.abs(
                      report.totals.totalTokens -
                        report.previousYear.totalTokens,
                    ) / Math.max(report.previousYear.totalTokens, 1),
                  ),
                  direction:
                    report.totals.totalTokens >= report.previousYear.totalTokens
                      ? t("usage.yearInReview.more")
                      : t("usage.yearInReview.fewer"),
                })}
              </p>
            ) : null}
          </section>

          {/* 一年概览 */}
          <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
            <Stat
              label={t("usage.yearInReview.activeDays")}
              value={fmtInt(report.activeDays, locale)}
              hint={t("usage.yearInReview.activeDaysHint", {
                total: daysInYear(year),
                percent: formatShare(report.activeDays / daysInYear(year)),
              })}
            />
            <Stat
              label={t("usage.yearInReview.requests")}
              value={fmtInt(report.totals.requests, locale)}
              hint={
                report.activeDays > 0
                  ? t("usage.yearInReview.perActiveDay", {
                      value: fmtInt(
                        report.totals.requests / report.activeDays,
                        locale,
                      ),
                    })
                  : undefined
              }
            />
            <Stat
              label={t("usage.yearInReview.cost")}
              value={money.moneyCompact(report.totals.costUsd)}
              hint={money.usdHint(report.totals.costUsd)}
            />
            <Stat
              label={t("usage.yearInReview.longestStreak")}
              value={t("usage.yearInReview.daysUnit", {
                value: fmtInt(report.longestStreak, locale),
              })}
              hint={
                report.longestStreakStart && report.longestStreakEnd
                  ? t("usage.yearInReview.range", {
                      from: formatDayShort(locale, report.longestStreakStart),
                      to: formatDayShort(locale, report.longestStreakEnd),
                    })
                  : undefined
              }
            />
            <Stat
              label={t("usage.yearInReview.currentStreak")}
              value={t("usage.yearInReview.daysUnit", {
                value: fmtInt(report.currentStreak, locale),
              })}
              hint={t("usage.yearInReview.currentStreakHint", {
                date: formatDay(locale, report.lastDay),
              })}
            />
            <Stat
              label={t("usage.yearInReview.modelsUsed")}
              value={fmtInt(report.modelCount, locale)}
              hint={t("usage.yearInReview.harnessCount", {
                value: fmtInt(report.harnessCount, locale),
              })}
            />
            <Stat
              label={t("usage.yearInReview.busiestDay")}
              value={
                report.peakDay ? formatDay(locale, report.peakDay.date) : "—"
              }
              hint={peakDayHint}
            />
            <Stat
              label={t("usage.yearInReview.busiestMonth")}
              value={
                report.peakMonth
                  ? formatMonth(locale, report.peakMonth.month)
                  : "—"
              }
              hint={
                report.peakMonth
                  ? formatTokensCompact(report.peakMonth.totalTokens, locale)
                  : undefined
              }
            />
          </div>

          {/* 全天在线 */}
          <Section
            title={t("usage.yearInReview.alwaysOn")}
            aside={
              report.hourlyFrom && report.hourlyTo
                ? t("usage.yearInReview.hourlyCoverage", {
                    from: report.hourlyFrom.replace("T", " "),
                    to: report.hourlyTo.replace("T", " "),
                  })
                : undefined
            }
          >
            <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
              <Stat
                label={t("usage.yearInReview.fullDays")}
                value={fmtInt(report.fullDayCount, locale)}
                hint={
                  report.fullDays.length > 0
                    ? formatDay(locale, report.fullDays[0])
                    : undefined
                }
                meter={report.fullDayCount / Math.max(report.activeDays, 1)}
              />
              <Stat
                label={t("usage.yearInReview.wideDays")}
                value={fmtInt(report.wideDayCount, locale)}
                meter={report.wideDayCount / Math.max(report.activeDays, 1)}
              />
              <Stat
                label={t("usage.yearInReview.maxHoursInDay")}
                value={t("usage.yearInReview.hoursShort", {
                  value: fmtInt(report.maxHoursInDay, locale),
                })}
                hint={formatDay(locale, report.maxHoursDay)}
                meter={report.maxHoursInDay / 24}
              />
              <Stat
                label={t("usage.yearInReview.longestHourRun")}
                value={t("usage.yearInReview.hoursShort", {
                  value: fmtInt(report.longestHourRun, locale),
                })}
                hint={formatDay(locale, report.longestHourRunDay)}
                meter={report.longestHourRun / 24}
              />
            </div>
            {report.hourlyFrom ? null : (
              <p className="m-0 mt-3 text-caption text-fg-3">
                {t("usage.yearInReview.hourlyNone", { year })}
              </p>
            )}
          </Section>

          {/* 模型 */}
          <Section
            title={t("usage.yearInReview.topModels")}
            aside={t("usage.yearInReview.modelCount", {
              value: fmtInt(report.modelCount, locale),
            })}
          >
            <div className="space-y-2.5">
              {modelRows.map((model, index) => (
                <ShareRow
                  rank={index + 1}
                  key={model.model}
                  name={modelLabel(model)}
                  nameTitle={
                    model.model === "unknown"
                      ? t("usage.yearInReview.unknownModelHint")
                      : model.model
                  }
                  share={model.share}
                  tokens={model.totalTokens}
                  requests={model.requests}
                />
              ))}
            </div>
            {report.unknownModel.totalTokens > 0 ? (
              <p className="m-0 mt-3 text-caption text-fg-3">
                {t("usage.yearInReview.unknownModelHint")}
              </p>
            ) : null}
          </Section>

          {/* harness */}
          <Section
            title={t("usage.yearInReview.harnesses")}
            aside={t("usage.yearInReview.harnessCount", {
              value: fmtInt(report.harnessCount, locale),
            })}
          >
            <div className="space-y-2.5">
              {report.harnesses.map((harness, index) => {
                const known = KNOWN_APP_TYPES.includes(
                  harness.appType as AppType,
                );
                const app = harness.appType as AppType;
                return (
                  <ShareRow
                    rank={index + 1}
                    key={harness.appType}
                    name={
                      known ? APP_DISPLAY_NAME[app] : harness.appType || "—"
                    }
                    share={harness.share}
                    tokens={harness.totalTokens}
                    requests={harness.requests}
                    leading={
                      known ? <AppGlyph app={app} size={16} /> : undefined
                    }
                  />
                );
              })}
            </div>
          </Section>

          {/* 月度趋势 */}
          <Section title={t("usage.yearInReview.monthlyTrend")}>
            <MonthlyBars report={report} locale={locale} />
          </Section>

          {/* 一周七天 / 一天 24 小时 */}
          <div className="grid gap-5 lg:grid-cols-2">
            <Section title={t("usage.yearInReview.busiestWeekday")}>
              {report.busiestWeekday ? (
                <>
                  <div className="flex items-baseline gap-2.5">
                    <span className="text-xl font-semibold text-fg-1">
                      {weekdayName(locale, report.busiestWeekday.weekday)}
                    </span>
                    <span className="text-caption tabular-nums text-fg-3">
                      {formatTokensCompact(
                        report.busiestWeekday.totalTokens,
                        locale,
                      )}
                    </span>
                  </div>
                  {report.weekdays.length > 0 ? (
                    <MiniBars
                      values={report.weekdays.map((day) => day.totalTokens)}
                      labels={report.weekdays.map((day) =>
                        weekdayName(locale, day.weekday, "narrow"),
                      )}
                      highlight={report.busiestWeekday.weekday - 1}
                      locale={locale}
                    />
                  ) : null}
                </>
              ) : (
                <span className="text-caption text-fg-3">—</span>
              )}
            </Section>
            <Section title={t("usage.yearInReview.busiestHour")}>
              {report.busiestHour ? (
                <>
                  <div className="flex items-baseline gap-2.5">
                    <span className="text-xl font-semibold tabular-nums text-fg-1">
                      {t("usage.yearInReview.hourLabel", {
                        hour: report.busiestHour.hour,
                      })}
                    </span>
                    <span className="text-caption tabular-nums text-fg-3">
                      {formatTokensCompact(
                        report.busiestHour.totalTokens,
                        locale,
                      )}
                    </span>
                  </div>
                  {report.hours.length > 0 ? (
                    <MiniBars
                      values={report.hours.map((hour) => hour.totalTokens)}
                      labels={report.hours.map((hour) =>
                        hour.hour % 6 === 0 ? String(hour.hour) : "",
                      )}
                      highlight={report.busiestHour.hour}
                      locale={locale}
                    />
                  ) : null}
                </>
              ) : (
                <span className="text-caption text-fg-3">—</span>
              )}
            </Section>
          </div>

          <p className="m-0 text-caption text-fg-3">
            {t("usage.yearInReview.footnote")}
          </p>
        </div>
      )}
    </FullScreenPanel>
  );
}

/** 柱子的渐变：亮色在下、淡色在上，深色和亮色主题都读得出来 */
const BAR_FILL =
  "linear-gradient(180deg, color-mix(in srgb, var(--chart-usage) 45%, transparent), var(--chart-usage))";

/** 12 个月的 token 柱状图：手画 div，不引图表库，缩放和导出都不失真 */
function MonthlyBars({
  report,
  locale,
}: {
  report: YearInReview;
  locale: string;
}) {
  const peak = report.peakMonth?.month;
  const max = Math.max(...report.monthly.map((month) => month.totalTokens), 1);
  return (
    <div>
      <div className="relative h-44">
        <div
          aria-hidden="true"
          className="absolute inset-0 flex flex-col justify-between"
        >
          {[0, 1, 2, 3, 4].map((line) => (
            <div
              key={line}
              className="border-t border-dashed"
              style={{ borderColor: "var(--chart-grid)" }}
            />
          ))}
        </div>
        <div className="relative flex h-full items-end gap-2">
          {report.monthly.map((month) => {
            const isPeak = month.month === peak && month.totalTokens > 0;
            // 没用量的月份不画柱子：留一条灰线看着像渲染残影
            const height =
              month.totalTokens > 0
                ? Math.max((month.totalTokens / max) * 100, 3)
                : 0;
            return (
              <div
                key={month.month}
                className="group flex h-full flex-1 items-end"
                title={`${formatMonth(locale, month.month)}: ${formatTokensCompact(month.totalTokens, locale)}`}
              >
                <div
                  className="w-full rounded-t-[3px] transition-opacity group-hover:opacity-75"
                  style={{
                    height: `${height}%`,
                    backgroundImage: isPeak ? BAR_FILL : undefined,
                    backgroundColor: isPeak
                      ? undefined
                      : month.totalTokens > 0
                        ? "color-mix(in srgb, var(--chart-usage) 55%, transparent)"
                        : "var(--bg-subtle)",
                  }}
                />
              </div>
            );
          })}
        </div>
      </div>
      <div className="mt-2 flex gap-2">
        {report.monthly.map((month) => (
          <span
            key={month.month}
            className="flex-1 text-center text-[10px] leading-none text-fg-3"
          >
            {formatMonth(locale, month.month)}
          </span>
        ))}
      </div>
    </div>
  );
}

/** 一周七天 / 一天 24 小时的小柱状图：最高的那根用实心亮色 */
function MiniBars({
  values,
  labels,
  highlight,
  locale,
}: {
  values: number[];
  labels: string[];
  highlight: number;
  locale: string;
}) {
  const max = Math.max(...values, 1);
  return (
    <div className="mt-3 flex h-24 items-end gap-1.5">
      {values.map((value, index) => (
        <div
          key={index}
          className="flex h-full flex-1 flex-col"
          title={`${labels[index]}: ${formatTokensCompact(value, locale)}`}
        >
          {/* 柱子画在自己的区域里：百分比不能把下面的标签也算进去 */}
          <div className="flex min-h-0 flex-1 items-end">
            <div
              className="w-full rounded-t-[2px]"
              style={{
                height: `${value > 0 ? Math.max((value / max) * 100, 4) : 0}%`,
                backgroundColor:
                  index === highlight
                    ? "var(--chart-usage)"
                    : "color-mix(in srgb, var(--chart-usage) 30%, transparent)",
              }}
            />
          </div>
          <span className="mt-1.5 truncate text-center text-[10px] leading-none text-fg-3">
            {labels[index]}
          </span>
        </div>
      ))}
    </div>
  );
}

/**
 * 全年每日 token 的迷你面积图。只画形状，不标数值——具体数字上面已经有了。
 * 按「一年中的第几天」定位，没用量的一天就是 0，断档看得出来。
 */
function DailySparkline({ report }: { report: YearInReview }) {
  const total = daysInYear(report.year);
  const values = new Array<number>(total).fill(0);
  let peakValue = 0;
  const yearStart = new Date(report.year, 0, 1).getTime();
  for (const day of report.daily) {
    const date = parseDay(day.date);
    if (!date) continue;
    const index = Math.round((date.getTime() - yearStart) / 86_400_000);
    if (index < 0 || index >= total) continue;
    values[index] = day.totalTokens;
    if (day.totalTokens > peakValue) {
      peakValue = day.totalTokens;
    }
  }
  const max = Math.max(peakValue, 1);
  const width = 100;
  const height = 32;
  const step = total > 1 ? width / (total - 1) : width;
  const y = (value: number) => height - (value / max) * (height - 3) - 1.5;
  const line = values
    .map(
      (value, index) => `${(index * step).toFixed(2)},${y(value).toFixed(2)}`,
    )
    .join(" L");
  return (
    <svg
      aria-hidden="true"
      viewBox={`0 0 ${width} ${height}`}
      preserveAspectRatio="none"
      className="h-20 w-full"
    >
      <defs>
        <linearGradient id="yir-spark-fill" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="var(--chart-usage)" stopOpacity="0.46" />
          <stop offset="100%" stopColor="var(--chart-usage)" stopOpacity="0" />
        </linearGradient>
      </defs>
      <path
        d={`M${line} L${width},${height} L0,${height} Z`}
        fill="url(#yir-spark-fill)"
      />
      <path
        d={`M${line}`}
        fill="none"
        stroke="var(--chart-usage)"
        strokeWidth="1"
        strokeLinejoin="round"
        vectorEffect="non-scaling-stroke"
      />
      {/* 不画峰值圆点：preserveAspectRatio="none" 会把 circle 拉成椭圆 */}
    </svg>
  );
}
