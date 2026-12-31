import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowLeft, Copy, Download, Loader2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { usageApi } from "@/lib/api/usage";
import { toast } from "@/lib/toast";
import { joinNames } from "../../format";
import type { AnnualReportData } from "../annualReportTypes";
import {
  POSTER_HEIGHT,
  POSTER_WIDTH,
  renderAnnualPosterPng,
  type AnnualPosterContent,
  type AnnualPosterTheme,
} from "../annualPosterCanvas";
import { BADGE_ICONS } from "./shared/badgeIcons";
import { shareTicks } from "./shared/ShareBarChart";
import { useAnnualFormat } from "./shared/useAnnualFormat";
import { useAnnualMetrics } from "./shared/useAnnualMetrics";

const POSTER_BADGES = 6;
const POSTER_KEY = "usage.annualReport.poster";

/** 海报只写可以公开的内容：不放花费、项目名和供应商名 */
function usePosterContent(report: AnnualReportData) {
  const { t } = useTranslation();
  const format = useAnnualFormat();
  const { copyText, metricValue } = useAnnualMetrics();

  return useMemo(() => {
    const { heatmap, badges, peakDay } = report;
    const passedDays = heatmap.days.filter((day) => !day.future);
    // 还没过完的年份写到今天为止
    const lastDay =
      passedDays[passedDays.length - 1]?.dateKey ?? `${report.year}-12-31`;
    const passedMonths = new Set(passedDays.map((day) => day.monthIndex));
    const tokens = format.compactParts(report.summary.realTotalTokens);
    const hitRate = format.percent(report.summary.cacheHitRate, 1);
    // 百分号在后面的语言里缩小；写在前面的（土耳其语）整个当数字
    const hitRateParts = /^(.*?\d)\s*(\D+)$/u.exec(hitRate);
    const daysUnit = new Intl.NumberFormat(format.locale, {
      style: "unit",
      unit: "day",
      unitDisplay: "long",
    })
      .formatToParts(report.activeDays)
      .find((part) => part.type === "unit");
    const levelTitle = t(`usage.annualReport.titles.${badges.level.titleId}`);
    const shown = badges.showcase.slice(0, POSTER_BADGES);

    const content: AnnualPosterContent = {
      title: t(`${POSTER_KEY}.posterTitle`),
      period: [`${report.year}-01-01`, lastDay]
        .map(format.monthDayShort)
        .join(" – "),
      year: String(report.year),
      heatmap,
      peakDateKey: peakDay?.dateKey ?? null,
      peakLabel: peakDay
        ? t(`${POSTER_KEY}.peakDay`, { date: format.monthDay(peakDay.dateKey) })
        : "",
      weekdays: Array.from({ length: 7 }, (_, i) => format.weekdayShort(i)),
      months: Array.from({ length: 12 }, (_, i) => format.monthShort(i)),
      legendLess: t("usage.annualReport.calendar.less"),
      legendMore: t("usage.annualReport.calendar.more"),
      monthlyTitle: t(`${POSTER_KEY}.monthlyShare`),
      bars: report.monthly.map((month) => ({
        share: month.share,
        valueText: !passedMonths.has(month.monthIndex)
          ? ""
          : month.tokens > 0 && month.sharePercent < 0.1
            ? `<${format.number(0.1, 1)}`
            : format.number(month.sharePercent, 1, 1),
      })),
      ticks: shareTicks(
        Math.max(0, ...report.monthly.map((month) => month.share)),
      ).map((share) => ({ share, label: format.percent(share, 1) })),
      stats: [
        { ...tokens, label: t(`${POSTER_KEY}.tokens`) },
        {
          number: format.int(report.activeDays),
          unit: daysUnit?.value ?? "",
          label: t(`${POSTER_KEY}.activeDays`),
        },
        {
          number: hitRateParts?.[1] ?? hitRate,
          unit: hitRateParts?.[2] ?? "",
          label: t(`${POSTER_KEY}.cacheHit`),
        },
        { number: `Lv.${badges.level.level}`, unit: "", label: levelTitle },
      ],
      badges: shown,
      persona: report.persona.clauses.map(({ headline }) =>
        copyText(headline.neutral),
      ),
      footerLeft: t(`${POSTER_KEY}.footerSource`),
      footerRight: t(`${POSTER_KEY}.footerNote`),
    };

    const alt = t(`${POSTER_KEY}.previewAlt`, {
      year: report.year,
      tokens: format.compact(report.summary.realTotalTokens),
      days: metricValue({
        metric: "activeDays",
        unit: "days",
        value: report.activeDays,
      }),
      hitRate,
      level: badges.level.level,
      levelTitle,
      badges: joinNames(
        shown.map((badge) => t(`usage.annualReport.badges.${badge.id}`)),
        format.locale,
      ),
    });
    return { content, alt, badgeIds: shown.map((badge) => badge.id) };
  }, [copyText, format, metricValue, report, t]);
}

interface PosterPanelProps {
  report: AnnualReportData;
  headingId: string;
  onBack: () => void;
}

/** 分享海报：左边选配色、保存、复制，右边是将要导出的那张图 */
export function PosterPanel({ report, headingId, onBack }: PosterPanelProps) {
  const { t } = useTranslation();
  const { content, alt, badgeIds } = usePosterContent(report);
  const [theme, setTheme] = useState<AnnualPosterTheme>(() =>
    document.documentElement.classList.contains("dark") ? "dark" : "light",
  );
  const [preview, setPreview] = useState<{ url: string } | { error: string }>();
  const [busy, setBusy] = useState<"save" | "copy" | null>(null);
  const iconsRef = useRef<HTMLDivElement>(null);

  const renderPoster = (
    nextContent: AnnualPosterContent,
    nextTheme: AnnualPosterTheme,
  ) =>
    renderAnnualPosterPng({
      content: nextContent,
      theme: nextTheme,
      badgeIcons: Array.from(iconsRef.current?.querySelectorAll("svg") ?? []),
    });

  // 预览就是导出的图，不另画一份
  useEffect(() => {
    let cancelled = false;
    renderPoster(content, theme).then(
      ({ dataUrl }) => {
        if (!cancelled) setPreview({ url: dataUrl });
      },
      (error: unknown) => {
        if (!cancelled) setPreview({ error: String(error) });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [content, theme]);

  const handleSave = async () => {
    if (busy) return;
    setBusy("save");
    try {
      const { base64 } = await renderPoster(content, theme);
      const savedPath = await usageApi.saveUsagePoster(
        `cc-switch-${report.year}-${theme}.png`,
        base64,
      );
      // 在系统对话框里点了取消
      if (!savedPath) return;
      toast.success(t(`${POSTER_KEY}.saveSuccess`, { path: savedPath }));
    } catch (error) {
      toast.error(t(`${POSTER_KEY}.saveFailed`, { error: String(error) }));
    } finally {
      setBusy(null);
    }
  };

  const handleCopy = async () => {
    if (busy) return;
    if (typeof ClipboardItem === "undefined" || !navigator.clipboard?.write) {
      toast.error(t(`${POSTER_KEY}.copyUnsupported`));
      return;
    }
    setBusy("copy");
    try {
      // 必须在点击手势内同步调用 clipboard.write 并传入 Promise，
      // 否则 macOS WKWebView 在 await canvas.toBlob 后会拒绝写入剪贴板（NotAllowedError）。
      const blob = renderPoster(content, theme).then((result) => result.blob);
      await navigator.clipboard.write([
        new ClipboardItem({ "image/png": blob }),
      ]);
      toast.success(t(`${POSTER_KEY}.copySuccess`));
    } catch (error) {
      toast.error(t(`${POSTER_KEY}.copyFailed`, { error: String(error) }));
    } finally {
      setBusy(null);
    }
  };

  // 处理中用 aria-disabled 而不是 disabled，键盘焦点才会留在按钮上；
  // 焦点环和按钮隔开一点，橙色按钮上才看得见
  const buttonClass =
    "aria-disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-offset-2 focus-visible:ring-offset-app h-12 w-full rounded-[10px] text-[15px] font-semibold group-data-[density=compact]/report:h-10 group-data-[density=compact]/report:text-[14px]";

  return (
    <div className="flex h-full min-h-0 items-center justify-center gap-20 group-data-[density=compact]/report:gap-10">
      <div className="flex w-[300px] shrink-0 flex-col gap-8 group-data-[density=compact]/report:w-[240px] group-data-[density=compact]/report:gap-6">
        <h2
          id={headingId}
          tabIndex={-1}
          className="text-balance text-[40px] font-bold leading-[1.2] tracking-[-0.02em] text-fg-1 outline-none group-data-[density=compact]/report:text-[28px]"
        >
          {t(`${POSTER_KEY}.title`, { year: report.year })}
        </h2>
        <SegmentedControl
          aria-label={t(`${POSTER_KEY}.themeLabel`)}
          value={theme}
          onValueChange={setTheme}
          className="self-start"
          items={[
            { value: "light", label: t(`${POSTER_KEY}.themeLight`) },
            { value: "dark", label: t(`${POSTER_KEY}.themeDark`) },
          ]}
        />
        <div className="flex flex-col gap-2.5">
          <Button
            variant="solid"
            className={`${buttonClass} text-fg-1 dark:text-inverse-fg`}
            onClick={handleSave}
            aria-disabled={busy !== null}
            aria-busy={busy === "save"}
          >
            {busy === "save" ? (
              <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
            ) : (
              <Download className="h-4 w-4" aria-hidden="true" />
            )}
            {t(`${POSTER_KEY}.saveButton`)}
          </Button>
          <Button
            variant="neutral"
            className={buttonClass}
            onClick={handleCopy}
            aria-disabled={busy !== null}
            aria-busy={busy === "copy"}
          >
            {busy === "copy" ? (
              <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
            ) : (
              <Copy className="h-4 w-4" aria-hidden="true" />
            )}
            {t(`${POSTER_KEY}.copyButton`)}
          </Button>
          <Button variant="quiet" className={buttonClass} onClick={onBack}>
            <ArrowLeft className="h-4 w-4" aria-hidden="true" />
            {t(`${POSTER_KEY}.back`)}
          </Button>
        </div>
      </div>

      <div className="flex aspect-[4/5] h-full max-h-[900px] shrink-0 items-center justify-center overflow-hidden rounded-lg border bg-subtle">
        {preview &&
          ("url" in preview ? (
            <img
              src={preview.url}
              alt={alt}
              width={POSTER_WIDTH}
              height={POSTER_HEIGHT}
              className="h-full w-full"
            />
          ) : (
            <p role="alert" className="p-6 text-center text-body text-fg-2">
              {t(`${POSTER_KEY}.previewFailed`, { error: preview.error })}
            </p>
          ))}
      </div>

      {/* 画布从这里取图标的矢量路径 */}
      <div ref={iconsRef} hidden>
        {badgeIds.map((id) => {
          const Icon = BADGE_ICONS[id];
          return <Icon key={id} />;
        })}
      </div>
    </div>
  );
}
