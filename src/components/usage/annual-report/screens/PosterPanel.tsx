import { useEffect, useMemo, useState } from "react";
import { ArrowLeft, Copy, Download, Loader2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { usageApi } from "@/lib/api/usage";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { joinNames } from "../../format";
import { PERSONA_HEADLINE_CLAUSES } from "../annualPersona";
import type { AnnualReportData } from "../annualReportTypes";
import {
  POSTER_HEIGHT,
  POSTER_WIDTH,
  renderAnnualPosterPng,
  type AnnualPosterContent,
  type AnnualPosterTheme,
} from "../annualPosterCanvas";
import { useAnnualReportYears } from "../useAnnualReport";
import { BADGE_SEALS } from "./shared/badgeSeals";
import { useAnnualFormat } from "./shared/useAnnualFormat";
import { useAnnualMetrics } from "./shared/useAnnualMetrics";

const POSTER_SEALS = 6;
const POSTER_KEY = "usage.annualReport.poster";
const ACTION_BUTTON =
  "flex h-12 items-center justify-center gap-2.5 border-2 border-[var(--ar-ink)] px-4 text-[16px] font-bold aria-disabled:opacity-50 group-data-[density=compact]/report:h-10 group-data-[density=compact]/report:text-[15px]";
const HOVER_INVERT =
  "hover:bg-[var(--ar-ink)] hover:text-[color:var(--ar-paper)]";

/** 海报只写可以公开的内容：不放花费、项目名和供应商名 */
function usePosterContent(report: AnnualReportData) {
  const { t } = useTranslation();
  const format = useAnnualFormat();
  const { copyText, metricValue } = useAnnualMetrics();
  const { years } = useAnnualReportYears(true);
  const usedBefore = years.some((year) => year < report.year);

  return useMemo(() => {
    const { heatmap, badges } = report;
    const passedDays = heatmap.days.filter((day) => !day.future);
    // 还没过完的年份写到今天为止
    const lastDay =
      passedDays[passedDays.length - 1]?.dateKey ?? `${report.year}-12-31`;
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
    const seals = badges.showcase
      .flatMap(({ id, tier }) => (tier === "locked" ? [] : [{ id, tier }]))
      .slice(0, POSTER_SEALS);

    const content: AnnualPosterContent = {
      title: t(`${POSTER_KEY}.posterTitle`),
      period: [`${report.year}-01-01`, lastDay]
        .map(format.monthDayShort)
        .join(" – "),
      year: String(report.year),
      months: Array.from({ length: 12 }, (_, i) => format.monthShort(i)),
      days: heatmap.days,
      startedOn: usedBefore
        ? null
        : (report.firstActiveDate?.replace(/\./g, "-") ?? null),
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
      seals: seals.map(({ id, tier }) => ({ text: BADGE_SEALS[id], tier })),
      persona: report.persona.clauses
        .slice(0, PERSONA_HEADLINE_CLAUSES)
        .map(({ headline }) => copyText(headline.neutral)),
      footer: t(`${POSTER_KEY}.footerSource`),
    };

    const alt = [
      t(`${POSTER_KEY}.previewAlt`, {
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
      }),
      seals.length > 0 &&
        t(`${POSTER_KEY}.previewBadges`, {
          badges: joinNames(
            seals.map(({ id }) => t(`usage.annualReport.badges.${id}`)),
            format.locale,
          ),
        }),
    ]
      .filter(Boolean)
      .join(" ");
    return { content, alt };
  }, [copyText, format, metricValue, report, t, usedBefore]);
}

interface PosterPanelProps {
  report: AnnualReportData;
  headingId: string;
  onBack: () => void;
}

/** 分享海报：左边选配色、保存、复制，右边是将要导出的那张图 */
export function PosterPanel({ report, headingId, onBack }: PosterPanelProps) {
  const { t } = useTranslation();
  const { content, alt } = usePosterContent(report);
  const [theme, setTheme] = useState<AnnualPosterTheme>(() =>
    document.documentElement.classList.contains("dark") ? "dark" : "light",
  );
  const [preview, setPreview] = useState<{ url: string } | { error: string }>();
  const [busy, setBusy] = useState<"save" | "copy" | null>(null);

  // 预览就是导出的图，不另画一份
  useEffect(() => {
    let cancelled = false;
    renderAnnualPosterPng({ content, theme }).then(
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
      const { base64 } = await renderAnnualPosterPng({ content, theme });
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
      const blob = renderAnnualPosterPng({ content, theme }).then(
        (result) => result.blob,
      );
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

  const themes: { value: AnnualPosterTheme; label: string }[] = [
    { value: "light", label: t(`${POSTER_KEY}.themeLight`) },
    { value: "dark", label: t(`${POSTER_KEY}.themeDark`) },
  ];

  return (
    <div className="flex h-full min-h-0 items-center justify-center gap-20 text-[color:var(--ar-ink)] group-data-[density=compact]/report:gap-10">
      <div className="flex w-[300px] shrink-0 flex-col gap-8 group-data-[density=compact]/report:w-[240px] group-data-[density=compact]/report:gap-6">
        <h2
          id={headingId}
          tabIndex={-1}
          className="text-balance text-[40px] font-bold leading-[1.2] tracking-[-0.01em] outline-none group-data-[density=compact]/report:text-[28px]"
        >
          {t(`${POSTER_KEY}.title`, { year: report.year })}
        </h2>
        <div
          role="group"
          aria-label={t(`${POSTER_KEY}.themeLabel`)}
          className="flex"
        >
          {themes.map(({ value, label }) => (
            <button
              key={value}
              type="button"
              aria-pressed={value === theme}
              onClick={() => setTheme(value)}
              className={cn(
                "h-11 border-2 border-[var(--ar-ink)] px-[18px] text-[15px] font-bold first:-mr-0.5 focus-visible:z-10 group-data-[density=compact]/report:h-10",
                value === theme
                  ? "bg-[var(--ar-ink)] text-[color:var(--ar-paper)]"
                  : HOVER_INVERT,
              )}
            >
              {label}
            </button>
          ))}
        </div>
        {/* 处理中用 aria-disabled 而不是 disabled，键盘焦点才会留在按钮上 */}
        <div className="flex flex-col gap-2">
          <button
            type="button"
            className={cn(
              ACTION_BUTTON,
              "bg-[var(--ar-ink)] text-[color:var(--ar-paper)] underline-offset-4 hover:underline",
            )}
            onClick={handleSave}
            aria-disabled={busy !== null}
            aria-busy={busy === "save"}
          >
            {busy === "save" ? (
              <Loader2 className="h-5 w-5 animate-spin" aria-hidden="true" />
            ) : (
              <Download className="h-5 w-5" aria-hidden="true" />
            )}
            {t(`${POSTER_KEY}.saveButton`)}
          </button>
          <button
            type="button"
            className={cn(ACTION_BUTTON, HOVER_INVERT)}
            onClick={handleCopy}
            aria-disabled={busy !== null}
            aria-busy={busy === "copy"}
          >
            {busy === "copy" ? (
              <Loader2 className="h-5 w-5 animate-spin" aria-hidden="true" />
            ) : (
              <Copy className="h-5 w-5" aria-hidden="true" />
            )}
            {t(`${POSTER_KEY}.copyButton`)}
          </button>
          <button
            type="button"
            className={cn(ACTION_BUTTON, HOVER_INVERT, "border-transparent")}
            onClick={onBack}
          >
            <ArrowLeft className="h-5 w-5" aria-hidden="true" />
            {t(`${POSTER_KEY}.back`)}
          </button>
        </div>
      </div>

      {/* 海报可能和界面同色，用粗线框出范围 */}
      <div className="box-content flex aspect-[4/5] h-[calc(100%-4px)] max-h-[900px] shrink-0 items-center justify-center border-2 border-[var(--ar-ink)]">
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
            <p role="alert" className="p-6 text-center text-[15px]">
              {t(`${POSTER_KEY}.previewFailed`, { error: preview.error })}
            </p>
          ))}
      </div>
    </div>
  );
}
