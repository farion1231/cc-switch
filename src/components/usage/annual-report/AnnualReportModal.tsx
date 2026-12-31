import { useCallback, useEffect, useRef, useState } from "react";
import * as DialogPrimitive from "@radix-ui/react-dialog";
import { AnimatePresence, motion } from "framer-motion";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import {
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Copy,
  Download,
  Loader2,
  Pause,
  Play,
  RotateCcw,
  Sparkles,
  Trophy,
  X,
} from "lucide-react";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";
import { usageApi } from "@/lib/api/usage";
import type { AppId } from "@/lib/api/types";
import { cn } from "@/lib/utils";
import {
  fmtInt,
  formatHitRatePercent,
  formatTokensCompact,
  getLocaleFromLanguage,
  getResolvedLang,
} from "../format";
import {
  AnnualFlowingNoiseBg,
  POSTER_THEME_PALETTES,
  resolveChapterPalette,
} from "./AnnualFlowingNoiseBg";
import { renderAnnualPosterPng } from "./annualPosterCanvas";
import { resolveDefaultYear } from "./annualReportModel";
import type {
  AnnualPersonaId,
  AnnualPosterThemeId,
  AnnualReportData,
} from "./annualReportModel";
import { useAnnualReportData, useAnnualReportYears } from "./useAnnualReport";

const TOTAL_SLIDES = 6;
const AUTO_ADVANCE_MS = 7500;
const POSTER_THEMES: readonly AnnualPosterThemeId[] = [
  "ember",
  "acid",
  "aurora",
];
const MODEL_BAR_GRADIENTS = [
  "linear-gradient(90deg, #06B6D4 0%, #22D3EE 60%, #E0F2FE 100%)",
  "linear-gradient(90deg, #6366F1 0%, #A855F7 100%)",
  "linear-gradient(90deg, #EC4899 0%, #F472B6 100%)",
  "linear-gradient(90deg, #F97316 0%, #FACC15 100%)",
  "linear-gradient(90deg, rgba(255,255,255,0.45) 0%, rgba(255,255,255,0.8) 100%)",
] as const;

interface AnnualReportModalProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

function getPersonaCopy(
  t: ReturnType<typeof useTranslation>["t"],
  personaId: AnnualPersonaId,
): { title: string; en: string; rarity: string; quote: string } {
  switch (personaId) {
    case "cacheAlchemist":
      return {
        title: t("usage.annualReport.personas.cacheAlchemist.title"),
        en: t("usage.annualReport.personas.cacheAlchemist.en"),
        rarity: t("usage.annualReport.personas.cacheAlchemist.rarity"),
        quote: t("usage.annualReport.personas.cacheAlchemist.quote"),
      };
    case "polyglotConductor":
      return {
        title: t("usage.annualReport.personas.polyglotConductor.title"),
        en: t("usage.annualReport.personas.polyglotConductor.en"),
        rarity: t("usage.annualReport.personas.polyglotConductor.rarity"),
        quote: t("usage.annualReport.personas.polyglotConductor.quote"),
      };
    case "marathonBuilder":
      return {
        title: t("usage.annualReport.personas.marathonBuilder.title"),
        en: t("usage.annualReport.personas.marathonBuilder.en"),
        rarity: t("usage.annualReport.personas.marathonBuilder.rarity"),
        quote: t("usage.annualReport.personas.marathonBuilder.quote"),
      };
    case "weekendMaverick":
      return {
        title: t("usage.annualReport.personas.weekendMaverick.title"),
        en: t("usage.annualReport.personas.weekendMaverick.en"),
        rarity: t("usage.annualReport.personas.weekendMaverick.rarity"),
        quote: t("usage.annualReport.personas.weekendMaverick.quote"),
      };
    case "hyperscaleArchitect":
      return {
        title: t("usage.annualReport.personas.hyperscaleArchitect.title"),
        en: t("usage.annualReport.personas.hyperscaleArchitect.en"),
        rarity: t("usage.annualReport.personas.hyperscaleArchitect.rarity"),
        quote: t("usage.annualReport.personas.hyperscaleArchitect.quote"),
      };
    case "sparkExplorer":
      return {
        title: t("usage.annualReport.personas.sparkExplorer.title"),
        en: t("usage.annualReport.personas.sparkExplorer.en"),
        rarity: t("usage.annualReport.personas.sparkExplorer.rarity"),
        quote: t("usage.annualReport.personas.sparkExplorer.quote"),
      };
  }
}

function getPosterThemeLabel(
  t: ReturnType<typeof useTranslation>["t"],
  theme: AnnualPosterThemeId,
): { title: string; en: string } {
  switch (theme) {
    case "ember":
      return {
        title: t("usage.annualReport.poster.themes.ember"),
        en: "Ember Pulse",
      };
    case "acid":
      return {
        title: t("usage.annualReport.poster.themes.acid"),
        en: "Acid Lime",
      };
    case "aurora":
      return {
        title: t("usage.annualReport.poster.themes.aurora"),
        en: "Ultraviolet Aurora",
      };
  }
}

function formatAppName(appType: string): string {
  return APP_DISPLAY_NAME[appType as AppId] ?? appType;
}

function formatMonthLabel(monthIndex: number, locale: string): string {
  return new Intl.DateTimeFormat(locale, { month: "short" }).format(
    new Date(2026, monthIndex, 1),
  );
}

function formatWeekdayLabel(weekdayIndex: number, locale: string): string {
  // 2026-01-05 is Monday
  return new Intl.DateTimeFormat(locale, { weekday: "short" }).format(
    new Date(2026, 0, 5 + weekdayIndex),
  );
}

export function AnnualReportModal({
  open,
  onOpenChange,
}: AnnualReportModalProps) {
  const { t, i18n } = useTranslation();
  const locale = getLocaleFromLanguage(getResolvedLang(i18n));
  const { moneyShort } = useMoneyFormat();

  const { years, isLoading: yearsLoading } = useAnnualReportYears(open);
  // 手动选过的年份；没选过（或选的那年不在列表里）就按默认规则走
  const [pickedYear, setPickedYear] = useState<number | null>(null);
  const selectedYear =
    pickedYear !== null && years.includes(pickedYear)
      ? pickedYear
      : resolveDefaultYear(years);
  const [slideIndex, setSlideIndex] = useState(0);
  const [direction, setDirection] = useState(1);
  const [isPaused, setIsPaused] = useState(false);
  const [elapsedMs, setElapsedMs] = useState(0);
  const [posterTheme, setPosterTheme] = useState<AnnualPosterThemeId>("ember");
  const [savingPoster, setSavingPoster] = useState(false);
  const [copyingPoster, setCopyingPoster] = useState(false);
  const [hoveredMonth, setHoveredMonth] = useState<number | null>(null);

  const holoCardRef = useRef<HTMLDivElement>(null);

  // 打开时重置到第一页与 0% 进度，并保持所选年份有效
  useEffect(() => {
    if (open) {
      setSlideIndex(0);
      setDirection(1);
      setIsPaused(false);
      setElapsedMs(0);
      setHoveredMonth(null);
    }
  }, [open]);

  // 等可选年份查到再取报告：1 月的默认年份要看上一年有没有记录，先取就取错年了
  const { data: report, isLoading: reportLoading } = useAnnualReportData(
    selectedYear,
    open && !yearsLoading,
  );
  const isLoading = yearsLoading || reportLoading;
  const palette = resolveChapterPalette(slideIndex, posterTheme);

  const goToSlide = useCallback(
    (nextIndex: number) => {
      const clamped = Math.max(0, Math.min(TOTAL_SLIDES - 1, nextIndex));
      if (clamped === slideIndex) return;
      setDirection(clamped > slideIndex ? 1 : -1);
      setSlideIndex(clamped);
      setElapsedMs(0);
    },
    [slideIndex],
  );

  const goPrev = useCallback(() => {
    if (slideIndex > 0) goToSlide(slideIndex - 1);
  }, [goToSlide, slideIndex]);

  const goNext = useCallback(() => {
    if (slideIndex < TOTAL_SLIDES - 1) goToSlide(slideIndex + 1);
  }, [goToSlide, slideIndex]);

  const isPlaying =
    open && !isLoading && report != null && !report.isEmpty && !isPaused;

  // 基于真实时间差累加进度条（50ms 一跳，支持暂停/续播，不因鼠标在弹窗内而锁死）
  useEffect(() => {
    if (!isPlaying) return;
    let lastTick = Date.now();
    const timer = window.setInterval(() => {
      const now = Date.now();
      const delta = Math.max(0, now - lastTick);
      lastTick = now;
      setElapsedMs((prev) => Math.min(AUTO_ADVANCE_MS, prev + delta));
    }, 50);
    return () => window.clearInterval(timer);
  }, [isPlaying, slideIndex, selectedYear]);

  // 当前章节进度满 100% 时自动推进下一页；末屏停在 100% 并切换为暂停态
  useEffect(() => {
    if (!isPlaying || elapsedMs < AUTO_ADVANCE_MS) return;
    if (slideIndex < TOTAL_SLIDES - 1) {
      setDirection(1);
      setSlideIndex((prev) => Math.min(TOTAL_SLIDES - 1, prev + 1));
      setElapsedMs(0);
    } else {
      setIsPaused(true);
    }
  }, [elapsedMs, isPlaying, slideIndex]);

  const handleTogglePlay = useCallback(() => {
    if (isPaused) {
      if (slideIndex === TOTAL_SLIDES - 1 && elapsedMs >= AUTO_ADVANCE_MS) {
        setDirection(-1);
        setSlideIndex(0);
        setElapsedMs(0);
      }
      setIsPaused(false);
    } else {
      setIsPaused(true);
    }
  }, [elapsedMs, isPaused, slideIndex]);

  // 键盘导航
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      const inInteractive =
        target?.tagName === "BUTTON" ||
        target?.tagName === "INPUT" ||
        target?.tagName === "TEXTAREA" ||
        target?.getAttribute("role") === "menuitem";

      if (event.key === "ArrowLeft") {
        event.preventDefault();
        goPrev();
      } else if (event.key === "ArrowRight") {
        event.preventDefault();
        goNext();
      } else if (event.key === " " && !inInteractive) {
        event.preventDefault();
        goNext();
      } else if (/^[1-6]$/.test(event.key) && !inInteractive) {
        goToSlide(Number(event.key) - 1);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [goNext, goPrev, goToSlide, open]);

  const buildPosterPayload = useCallback(async () => {
    if (!report) return null;
    const persona = getPersonaCopy(t, report.personaId);
    const topModel = report.topModels[0];
    const topApp = report.topApps[0];
    const activeStreakValue = t("usage.annualReport.poster.activeStreakValue", {
      activeDays: report.activeDays,
      streak: report.longestStreak,
    });
    const requestsCacheValue = t(
      "usage.annualReport.poster.requestsCacheValue",
      {
        requests: fmtInt(report.summary.totalRequests, locale),
        hitRate: formatHitRatePercent(report.summary.cacheHitRate),
      },
    );
    const topModelValue = topModel ? topModel.model : "--";
    const topAppPeakValue = topApp
      ? report.peakDay
        ? t("usage.annualReport.poster.topAppPeakValue", {
            app: formatAppName(topApp.appType),
            date: report.peakDay.shortDateLabel,
          })
        : formatAppName(topApp.appType)
      : "--";

    return renderAnnualPosterPng({
      report,
      theme: posterTheme,
      formattedTotalTokens: formatTokensCompact(
        report.summary.realTotalTokens,
        locale,
      ),
      labels: {
        brandHeader: `CC SWITCH · ${report.year} WRAPPED`,
        personaTitle: persona.title,
        personaEn: persona.en,
        tokensUnit: "TOKENS",
        activeStreakLabel: t("usage.annualReport.poster.activeStreakLabel"),
        activeStreakValue,
        requestsCacheLabel: t("usage.annualReport.poster.requestsCacheLabel"),
        requestsCacheValue,
        topModelLabel: t("usage.annualReport.poster.topModelLabel"),
        topModelValue,
        topAppPeakLabel: t("usage.annualReport.poster.topAppPeakLabel"),
        topAppPeakValue,
        footerLeft: `CC Switch · ${t("usage.annualReport.subtitle")}`,
        footerRight: t("usage.annualReport.poster.periodRange"),
      },
    });
  }, [locale, posterTheme, report, t]);

  const handleSavePoster = async () => {
    if (!report || savingPoster) return;
    setSavingPoster(true);
    try {
      const rendered = await buildPosterPayload();
      if (!rendered) return;
      const fileName = `cc-switch-${report.year}-wrapped.png`;
      const savedPath = await usageApi.saveUsagePoster(
        fileName,
        rendered.base64,
      );
      if (savedPath) {
        toast.success(
          t("usage.annualReport.poster.saveSuccess", { path: savedPath }),
        );
      }
    } catch (error) {
      toast.error(
        t("usage.annualReport.poster.saveFailed", { error: String(error) }),
      );
    } finally {
      setSavingPoster(false);
    }
  };

  const handleCopyPoster = async () => {
    if (!report || copyingPoster) return;
    if (typeof ClipboardItem === "undefined" || !navigator.clipboard?.write) {
      toast.error(t("usage.annualReport.poster.copyUnsupported"));
      return;
    }
    setCopyingPoster(true);
    try {
      // 必须在点击手势内同步调用 clipboard.write 并传入 Promise，
      // 否则 macOS WKWebView 在 await canvas.toBlob 后会拒绝写入剪贴板（NotAllowedError）。
      const blobPromise = buildPosterPayload().then((rendered) => {
        if (!rendered) throw new Error("poster unavailable");
        return rendered.blob;
      });
      await navigator.clipboard.write([
        new ClipboardItem({ "image/png": blobPromise }),
      ]);
      toast.success(t("usage.annualReport.poster.copySuccess"));
    } catch (error) {
      toast.error(
        t("usage.annualReport.poster.copyFailed", { error: String(error) }),
      );
    } finally {
      setCopyingPoster(false);
    }
  };

  const handleHoloMove = (event: React.MouseEvent<HTMLDivElement>) => {
    const card = holoCardRef.current;
    if (!card) return;
    const rect = card.getBoundingClientRect();
    const x = event.clientX - rect.left;
    const y = event.clientY - rect.top;
    const cx = rect.width / 2;
    const cy = rect.height / 2;
    const rx = ((y - cy) / cy) * -9;
    const ry = ((x - cx) / cx) * 9;
    card.style.transform = `perspective(900px) rotateX(${rx.toFixed(2)}deg) rotateY(${ry.toFixed(2)}deg) scale3d(1.02, 1.02, 1.02)`;
    card.style.setProperty("--mx", `${((x / rect.width) * 100).toFixed(1)}%`);
    card.style.setProperty("--my", `${((y / rect.height) * 100).toFixed(1)}%`);
  };

  const handleHoloLeave = () => {
    const card = holoCardRef.current;
    if (!card) return;
    card.style.transform =
      "perspective(900px) rotateX(0deg) rotateY(0deg) scale3d(1, 1, 1)";
  };

  const persona = report ? getPersonaCopy(t, report.personaId) : null;
  const pageText = `${String(slideIndex + 1).padStart(2, "0")} / ${String(TOTAL_SLIDES).padStart(2, "0")}`;

  const renderSlide = (data: AnnualReportData) => {
    const totalTokensText = formatTokensCompact(
      data.summary.realTotalTokens,
      locale,
    );
    const outputTokensText = formatTokensCompact(
      data.summary.totalOutputTokens,
      locale,
    );
    const totalRequestsText = fmtInt(data.summary.totalRequests, locale);
    const cacheHitText = formatHitRatePercent(data.summary.cacheHitRate);
    const totalCostText = moneyShort(data.summary.totalCost);
    const activePersona = getPersonaCopy(t, data.personaId);

    switch (slideIndex) {
      case 0:
        return (
          <div className="relative my-auto flex w-full flex-col justify-center overflow-hidden py-1 sm:py-2">
            <div
              aria-hidden="true"
              className="pointer-events-none absolute -right-2 top-1/2 -translate-y-1/2 select-none overflow-hidden sm:-right-4"
            >
              <span className="annual-ghost-year block -rotate-3 text-[120px] font-bold leading-[0.82] tracking-[-0.06em] tabular-nums sm:text-[180px] lg:text-[240px]">
                {data.year}
              </span>
            </div>

            <div className="relative z-10 max-w-2xl">
              <div className="inline-flex items-center gap-2 rounded-full border border-white/15 bg-white/[0.08] px-3 py-1 backdrop-blur-md sm:px-3.5 sm:py-1.5">
                <Sparkles
                  aria-hidden="true"
                  className="h-3.5 w-3.5 shrink-0"
                  style={{ color: palette.accent }}
                />
                <span className="text-[10px] font-semibold uppercase tracking-[0.14em] text-white/90 sm:text-[11px]">
                  {t("usage.annualReport.brandBadge")}
                </span>
              </div>

              <h2 className="mt-4 text-[28px] font-bold leading-[1.1] tracking-[-0.03em] text-white sm:mt-5 sm:text-[38px] lg:text-[48px]">
                {t("usage.annualReport.coverTitle", { year: data.year })}
              </h2>
              <p className="mt-2.5 text-[14px] font-normal text-white/70 sm:mt-3 sm:text-[16px] lg:text-[17px]">
                {t("usage.annualReport.subtitle")}
              </p>
            </div>

            <div className="relative z-10 mt-6 grid w-full max-w-[540px] grid-cols-1 gap-3 rounded-2xl border border-white/[0.12] bg-white/[0.05] px-5 py-4 shadow-[inset_0_1px_0_rgba(255,255,255,0.08),0_18px_42px_rgba(0,0,0,0.34)] backdrop-blur-xl sm:mt-8 sm:grid-cols-3 sm:gap-0 sm:divide-x sm:divide-white/10 sm:px-6 sm:py-4">
              <div className="flex flex-1 flex-col gap-0.5 sm:gap-1 sm:pr-5">
                <span className="text-[11px] font-medium text-white/55 sm:text-[12px]">
                  {t("usage.annualReport.cover.firstActive")}
                </span>
                <span className="text-[18px] font-bold tracking-tight tabular-nums text-white sm:text-[20px] lg:text-[22px]">
                  {data.firstActiveDate ?? "--"}
                </span>
              </div>
              <div className="flex flex-1 flex-col gap-0.5 sm:gap-1 sm:px-5">
                <span className="text-[11px] font-medium text-white/55 sm:text-[12px]">
                  {t("usage.annualReport.cover.activeDays")}
                </span>
                <span
                  className="text-[18px] font-bold tracking-tight tabular-nums sm:text-[20px] lg:text-[22px]"
                  style={{ color: "#FF7A33" }}
                >
                  {t("usage.annualReport.units.days", {
                    count: data.activeDays,
                  })}
                </span>
              </div>
              <div className="flex flex-1 flex-col gap-0.5 sm:gap-1 sm:pl-5">
                <span className="text-[11px] font-medium text-white/55 sm:text-[12px]">
                  {t("usage.annualReport.cover.longestStreak")}
                </span>
                <span
                  className="text-[18px] font-bold tracking-tight tabular-nums sm:text-[20px] lg:text-[22px]"
                  style={{ color: "#F472B6" }}
                >
                  {t("usage.annualReport.units.days", {
                    count: data.longestStreak,
                  })}
                </span>
              </div>
            </div>
          </div>
        );

      case 1: {
        const ringRadius = 22;
        const circumference = 2 * Math.PI * ringRadius;
        const hitClamped = Math.max(0, Math.min(1, data.summary.cacheHitRate));
        const dashOffset = circumference * (1 - hitClamped);
        const waveBars = [28, 46, 68, 86, 54, 96, 72, 42, 82, 60, 38, 52];

        return (
          <div className="my-auto grid w-full grid-cols-1 items-center gap-4 py-1 sm:gap-6 md:grid-cols-12 lg:gap-8">
            <div className="relative flex flex-col items-start md:col-span-6">
              <span
                className="text-[11px] font-semibold uppercase tracking-[0.14em] sm:text-[12px]"
                style={{ color: "#A3E635" }}
              >
                {t("usage.annualReport.scale.chapter")}
              </span>

              <div className="relative mt-3 sm:mt-4">
                <div
                  aria-hidden="true"
                  className="pointer-events-none absolute -inset-x-2 top-1/2 flex h-16 -translate-y-1/2 items-center justify-between gap-1.5 opacity-20 sm:h-24 sm:gap-2"
                >
                  {waveBars.map((h, i) => (
                    <span
                      key={i}
                      className="w-1 rounded-full bg-gradient-to-t from-[#10B981] to-[#A3E635] sm:w-1.5"
                      style={{ height: `${h}%` }}
                    />
                  ))}
                </div>
                <div
                  className="relative text-[48px] font-bold leading-none tracking-[-0.045em] tabular-nums sm:text-[68px] lg:text-[88px]"
                  style={{
                    backgroundImage:
                      "linear-gradient(125deg, #FFFFFF 0%, #D9F99D 48%, #22D3EE 100%)",
                    WebkitBackgroundClip: "text",
                    color: "transparent",
                  }}
                >
                  {totalTokensText}
                </div>
              </div>

              <p className="mt-2 text-[14px] font-medium text-white/75 sm:mt-3 sm:text-[16px] lg:text-[18px]">
                {t("usage.annualReport.scale.subtitle")}
              </p>

              <div className="mt-4 flex flex-wrap items-center gap-2 sm:mt-5 sm:gap-2.5">
                {data.yoyTokensPercent != null && (
                  <span className="inline-flex items-center gap-1.5 rounded-full border border-[#A3E635]/40 bg-[#A3E635]/15 px-3 py-1 text-[11px] font-semibold tabular-nums text-[#D9F99D] sm:px-3.5 sm:py-1.5 sm:text-[12px]">
                    <span>
                      {data.yoyTokensPercent >= 0 ? "+" : ""}
                      {data.yoyTokensPercent}%
                    </span>
                    <span className="text-white/75">
                      {t("usage.annualReport.scale.yoyLabel")}
                    </span>
                  </span>
                )}
                {data.equivalentBooks > 0 && (
                  <span className="inline-flex items-center gap-1.5 rounded-full border border-white/15 bg-white/[0.08] px-3 py-1 text-[11px] font-medium text-white/85 backdrop-blur-md sm:px-3.5 sm:py-1.5 sm:text-[12px]">
                    <Sparkles
                      aria-hidden="true"
                      className="h-3.5 w-3.5 shrink-0 text-[#A3E635]"
                    />
                    {t("usage.annualReport.scale.booksEquivalent", {
                      count: data.equivalentBooks,
                    })}
                  </span>
                )}
              </div>
            </div>

            <div className="grid grid-cols-2 gap-3 sm:gap-3.5 md:col-span-6 lg:gap-4">
              <div className="relative flex min-h-[104px] flex-col justify-between overflow-hidden rounded-2xl border border-white/[0.10] bg-white/[0.04] p-4 shadow-[inset_0_1px_0_rgba(255,255,255,0.06)] backdrop-blur-xl sm:min-h-[126px] sm:p-5 lg:min-h-[148px]">
                <div
                  aria-hidden="true"
                  className="pointer-events-none absolute -right-8 -top-8 h-24 w-24 rounded-full bg-white/[0.05] blur-2xl"
                />
                <span className="relative text-[11px] font-medium text-white/60 sm:text-[12px]">
                  {t("usage.annualReport.scale.totalRequests")}
                </span>
                <span className="relative truncate pb-0.5 text-[24px] font-bold leading-[1.2] tracking-[-0.025em] tabular-nums text-white sm:text-[30px] lg:text-[36px]">
                  {totalRequestsText}
                </span>
              </div>

              <div className="relative flex min-h-[104px] flex-col justify-between overflow-hidden rounded-2xl border border-white/[0.10] bg-white/[0.04] p-4 shadow-[inset_0_1px_0_rgba(255,255,255,0.06)] backdrop-blur-xl sm:min-h-[126px] sm:p-5 lg:min-h-[148px]">
                <div
                  aria-hidden="true"
                  className="pointer-events-none absolute -bottom-8 -right-8 h-24 w-24 rounded-full bg-[#22D3EE]/15 blur-2xl"
                />
                <span className="relative text-[11px] font-medium text-white/60 sm:text-[12px]">
                  {t("usage.annualReport.scale.outputTokens")}
                </span>
                <span className="relative truncate pb-0.5 text-[24px] font-bold leading-[1.2] tracking-[-0.025em] tabular-nums text-white sm:text-[30px] lg:text-[36px]">
                  {outputTokensText}
                </span>
              </div>

              <div className="relative flex min-h-[104px] flex-col justify-between overflow-hidden rounded-2xl border border-[#A3E635]/30 bg-[#A3E635]/[0.05] p-4 shadow-[inset_0_1px_0_rgba(163,230,53,0.16)] backdrop-blur-xl sm:min-h-[126px] sm:p-5 lg:min-h-[148px]">
                <div
                  aria-hidden="true"
                  className="pointer-events-none absolute -right-10 -top-10 h-28 w-28 rounded-full bg-[#A3E635]/20 blur-2xl"
                />
                <div className="relative flex items-center justify-between gap-2">
                  <span className="text-[11px] font-medium text-white/65 sm:text-[12px]">
                    {t("usage.annualReport.scale.cacheHitRate")}
                  </span>
                  <svg
                    aria-hidden="true"
                    className="h-9 w-9 shrink-0 -rotate-90 sm:h-11 sm:w-11"
                    viewBox="0 0 56 56"
                  >
                    <circle
                      cx="28"
                      cy="28"
                      r={ringRadius}
                      fill="none"
                      stroke="rgba(255,255,255,0.12)"
                      strokeWidth="4.5"
                    />
                    <circle
                      cx="28"
                      cy="28"
                      r={ringRadius}
                      fill="none"
                      stroke="#A3E635"
                      strokeDasharray={circumference}
                      strokeDashoffset={dashOffset}
                      strokeLinecap="round"
                      strokeWidth="4.5"
                      style={{
                        filter: "drop-shadow(0 0 6px rgba(163,230,53,0.6))",
                      }}
                    />
                  </svg>
                </div>
                <span className="relative truncate pb-0.5 text-[24px] font-bold leading-[1.2] tracking-[-0.025em] tabular-nums text-[#D9F99D] sm:text-[30px] lg:text-[36px]">
                  {cacheHitText}
                </span>
              </div>

              <div className="relative flex min-h-[104px] flex-col justify-between overflow-hidden rounded-2xl border border-[#10B981]/25 bg-white/[0.04] p-4 shadow-[inset_0_1px_0_rgba(16,185,129,0.14)] backdrop-blur-xl sm:min-h-[126px] sm:p-5 lg:min-h-[148px]">
                <div
                  aria-hidden="true"
                  className="pointer-events-none absolute -bottom-10 -right-10 h-32 w-32 rounded-full bg-[#10B981]/22 blur-2xl"
                />
                <span className="relative text-[11px] font-medium text-white/60 sm:text-[12px]">
                  {t("usage.annualReport.scale.estimatedCost")}
                </span>
                <span className="relative truncate pb-0.5 text-[24px] font-bold leading-[1.2] tracking-[-0.025em] tabular-nums text-white sm:text-[30px] lg:text-[36px]">
                  {totalCostText}
                </span>
              </div>
            </div>
          </div>
        );
      }

      case 2: {
        const peakMonthLabel = data.peakMonth
          ? formatMonthLabel(data.peakMonth.monthIndex, locale)
          : "--";
        const activeMonth =
          hoveredMonth != null ? data.monthly[hoveredMonth] : data.peakMonth;
        const activeMonthLabel = activeMonth
          ? formatMonthLabel(activeMonth.monthIndex, locale)
          : "--";

        return (
          <div className="my-auto flex w-full flex-col justify-center gap-3 py-1 sm:gap-4">
            <div className="flex flex-wrap items-end justify-between gap-2 sm:gap-4">
              <div className="min-w-0">
                <span className="text-[11px] font-semibold uppercase tracking-[0.14em] text-[#FDBA74] sm:text-[12px]">
                  {t("usage.annualReport.rhythm.chapter")}
                </span>
                <h2 className="mt-1 text-[20px] font-bold leading-tight tracking-[-0.025em] text-white sm:text-[25px] lg:text-[30px]">
                  {data.peakMonth
                    ? t("usage.annualReport.rhythm.headline", {
                        month: peakMonthLabel,
                      })
                    : t("usage.annualReport.rhythm.emptyHeadline")}
                </h2>
              </div>
              {activeMonth && activeMonth.tokens > 0 && (
                <div className="shrink-0 rounded-full border border-white/15 bg-white/[0.08] px-3 py-1 text-[11px] font-semibold tabular-nums text-white/90 backdrop-blur-md sm:px-3.5 sm:py-1.5 sm:text-[12px]">
                  {activeMonthLabel} ·{" "}
                  {formatTokensCompact(activeMonth.tokens, locale)} ·{" "}
                  {t("usage.annualReport.units.requests", {
                    count: activeMonth.requests,
                  })}
                </div>
              )}
            </div>

            {/* 12 月 Spotify 音频均衡器柱状图 */}
            <div className="relative rounded-2xl border border-white/[0.10] bg-white/[0.04] px-3.5 pb-3.5 pt-11 shadow-[inset_0_1px_0_rgba(255,255,255,0.06)] backdrop-blur-xl sm:px-6 sm:pb-4 sm:pt-12">
              <div className="flex h-[112px] items-end justify-between gap-1.5 sm:h-[138px] sm:gap-2.5 lg:h-[164px]">
                {data.monthly.map((point) => {
                  const isPeak =
                    data.peakMonth?.monthIndex === point.monthIndex &&
                    point.ratio > 0;
                  const isHovered = hoveredMonth === point.monthIndex;
                  const heightPct =
                    point.ratio > 0
                      ? Math.max(10, Math.round(point.ratio * 100))
                      : 5;
                  return (
                    <div
                      key={point.monthIndex}
                      className="relative flex h-full min-w-0 flex-1 flex-col items-center justify-end gap-1.5 sm:gap-2"
                      onMouseEnter={() => setHoveredMonth(point.monthIndex)}
                      onMouseLeave={() => setHoveredMonth(null)}
                    >
                      {isPeak && (
                        <div className="absolute -top-8 left-1/2 -translate-x-1/2 whitespace-nowrap rounded-full border border-[#FDBA74]/50 bg-[#FF5500] px-2 py-0.5 text-[10px] font-bold tabular-nums text-white shadow-[0_0_18px_rgba(255,85,0,0.65)] sm:-top-8 sm:px-2.5 sm:text-[11px]">
                          PEAK · {formatTokensCompact(point.tokens, locale)}
                        </div>
                      )}
                      <div
                        className={cn(
                          "w-full max-w-[34px] rounded-full transition-transform duration-200",
                          isHovered && "scale-x-110",
                          isPeak && "shadow-[0_0_24px_rgba(249,115,22,0.5)]",
                        )}
                        style={{
                          height: `${heightPct}%`,
                          background:
                            point.ratio > 0
                              ? isPeak || isHovered
                                ? "linear-gradient(180deg, #FDE047 0%, #F97316 54%, #F43F5E 100%)"
                                : "linear-gradient(180deg, rgba(250,204,21,0.85) 0%, rgba(249,115,22,0.72) 55%, rgba(244,63,94,0.62) 100%)"
                              : "rgba(255,255,255,0.10)",
                        }}
                      />
                      <span
                        className={cn(
                          "truncate text-[10px] font-medium uppercase tracking-wide sm:text-[11px]",
                          isPeak || isHovered
                            ? "font-bold text-white"
                            : "text-white/50",
                        )}
                      >
                        {formatMonthLabel(point.monthIndex, locale)}
                      </span>
                    </div>
                  );
                })}
              </div>
            </div>

            {/* 下半部双栏：巅峰之日 + 全年星期节律（无 24H 小时指标） */}
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:gap-4">
              <div className="relative flex flex-col justify-between overflow-hidden rounded-2xl border border-[#F97316]/30 bg-white/[0.04] p-4 shadow-[inset_0_1px_0_rgba(251,146,60,0.18)] backdrop-blur-xl sm:p-4 lg:p-5">
                <div
                  aria-hidden="true"
                  className="pointer-events-none absolute -bottom-10 -left-10 h-32 w-32 rounded-full bg-[#F97316]/20 blur-2xl"
                />
                <div className="relative flex flex-wrap items-center justify-between gap-2">
                  <span className="text-[11px] font-semibold uppercase tracking-wider text-white/60 sm:text-[12px]">
                    {t("usage.annualReport.rhythm.peakDay")}
                  </span>
                  <div className="flex flex-wrap items-center gap-1.5">
                    {data.currentStreak > 0 && (
                      <span className="rounded-full border border-[#FACC15]/35 bg-[#FACC15]/12 px-2 py-0.5 text-[10px] font-semibold tabular-nums text-[#FDE047] sm:px-2.5 sm:text-[11px]">
                        {t("usage.annualReport.rhythm.currentStreakPill", {
                          count: data.currentStreak,
                        })}
                      </span>
                    )}
                    <span className="rounded-full border border-[#F97316]/40 bg-[#F97316]/15 px-2 py-0.5 text-[10px] font-semibold tabular-nums text-[#FDBA74] sm:px-2.5 sm:text-[11px]">
                      {t("usage.annualReport.rhythm.longestStreakPill", {
                        count: data.longestStreak,
                      })}
                    </span>
                  </div>
                </div>
                <div className="relative mt-3 flex flex-wrap items-baseline justify-between gap-2">
                  <span className="text-[24px] font-bold tracking-tight tabular-nums text-white sm:text-[28px] lg:text-[32px]">
                    {data.peakDay?.dateLabel ?? "--"}
                  </span>
                  <span className="text-[12px] font-medium tabular-nums text-white/70 sm:text-[13px]">
                    {data.peakDay
                      ? `${t("usage.annualReport.units.requests", { count: data.peakDay.requests })} · ${formatTokensCompact(data.peakDay.tokens, locale)}`
                      : "--"}
                  </span>
                </div>
              </div>

              <div className="flex flex-col justify-between rounded-2xl border border-white/[0.10] bg-white/[0.04] p-4 shadow-[inset_0_1px_0_rgba(255,255,255,0.06)] backdrop-blur-xl sm:p-4 lg:p-5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-[11px] font-semibold uppercase tracking-wider text-white/60 sm:text-[12px]">
                    {t("usage.annualReport.rhythm.weeklyRhythm")}
                  </span>
                  <span className="rounded-full border border-white/[0.12] bg-white/[0.07] px-2 py-0.5 text-[10px] font-semibold tabular-nums text-white/90 sm:px-2.5 sm:text-[11px]">
                    {t("usage.annualReport.rhythm.weekendShare", {
                      percent: formatHitRatePercent(data.weekendShare),
                    })}
                  </span>
                </div>
                <div className="mt-3 flex h-[62px] items-end justify-between gap-2 sm:h-[68px] sm:gap-2.5">
                  {data.weekdays.map((day) => {
                    const isPeakDay =
                      data.peakWeekday?.weekdayIndex === day.weekdayIndex &&
                      day.ratio > 0;
                    const barHeight =
                      day.ratio > 0
                        ? Math.max(18, Math.round(day.ratio * 100))
                        : 8;
                    return (
                      <div
                        key={day.weekdayIndex}
                        className="flex h-full min-w-0 flex-1 flex-col items-center justify-end gap-1.5"
                      >
                        <div className="flex h-full w-full max-w-[14px] items-end overflow-hidden rounded-full bg-white/[0.07]">
                          <div
                            className="w-full rounded-full"
                            style={{
                              height: `${barHeight}%`,
                              background: isPeakDay
                                ? "linear-gradient(180deg, #FDE047 0%, #F97316 100%)"
                                : day.weekdayIndex >= 5
                                  ? "rgba(255,255,255,0.28)"
                                  : "rgba(255,255,255,0.48)",
                              boxShadow: isPeakDay
                                ? "0 0 12px rgba(249,115,22,0.55)"
                                : undefined,
                            }}
                          />
                        </div>
                        <span
                          className={cn(
                            "truncate text-[10px] font-medium uppercase",
                            isPeakDay
                              ? "font-bold text-white"
                              : "text-white/50",
                          )}
                        >
                          {formatWeekdayLabel(day.weekdayIndex, locale)}
                        </span>
                      </div>
                    );
                  })}
                </div>
              </div>
            </div>
          </div>
        );
      }

      case 3: {
        const topModel = data.topModels[0];
        return (
          <div className="my-auto grid w-full grid-cols-1 items-stretch gap-3.5 py-1 md:grid-cols-12 lg:gap-5">
            {/* 左侧 #1 年度模型黑胶英雄卡 */}
            <div className="relative flex flex-col justify-between overflow-hidden rounded-2xl border border-[#22D3EE]/25 bg-white/[0.045] p-5 shadow-[inset_0_1px_0_rgba(34,211,238,0.16)] backdrop-blur-xl sm:p-6 md:col-span-5">
              <div
                aria-hidden="true"
                className="pointer-events-none absolute -right-12 -top-12 h-52 w-52 rounded-full bg-[#06B6D4]/20 blur-3xl"
              />
              {/* 唱片纹圆盘背景装饰 */}
              <div
                aria-hidden="true"
                className="annual-vinyl-spin pointer-events-none absolute -bottom-10 -right-10 flex h-36 w-36 items-center justify-center rounded-full border border-white/10 opacity-35 sm:h-44 sm:w-44"
                style={{
                  background:
                    "conic-gradient(from 0deg, #09090D, #1E1B4B, #06B6D4, #09090D, #A855F7, #09090D)",
                }}
              >
                <span className="flex h-20 w-20 items-center justify-center rounded-full border border-white/15 bg-transparent sm:h-24 sm:w-24">
                  <span className="h-9 w-9 rounded-full border border-white/30 bg-[#07070A] sm:h-11 sm:w-11" />
                </span>
              </div>

              <div className="relative flex items-center justify-between gap-2">
                <span className="inline-flex items-center gap-1.5 rounded-full border border-[#22D3EE]/35 bg-[#06B6D4]/15 px-3 py-1 text-[10px] font-semibold tracking-wider text-[#67E8F9] sm:text-[11px]">
                  <Trophy aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
                  {t("usage.annualReport.stack.topModelBadge")}
                </span>
              </div>

              <div className="relative my-auto py-4 sm:py-5">
                <p className="text-[11px] font-medium uppercase tracking-[0.12em] text-white/50 sm:text-[12px]">
                  {t("usage.annualReport.stack.chapter")}
                </p>
                <h3 className="mt-1.5 break-words text-[22px] font-bold leading-snug tracking-tight text-white sm:mt-2 sm:text-[24px] lg:text-[26px]">
                  {topModel ? topModel.model : "--"}
                </h3>
                <div className="mt-4 flex flex-wrap items-baseline gap-2.5">
                  <span className="text-[40px] font-bold leading-none tracking-[-0.04em] tabular-nums text-white sm:text-[48px] lg:text-[56px]">
                    {topModel ? formatHitRatePercent(topModel.share) : "--"}
                  </span>
                  <span className="text-[12px] font-medium text-white/60 sm:text-[13px]">
                    {t("usage.annualReport.stack.shareLabel")}
                  </span>
                </div>
              </div>

              <div className="relative flex flex-wrap items-center gap-1.5 sm:gap-2">
                {topModel && (
                  <>
                    <span className="rounded-full border border-white/[0.10] bg-white/[0.06] px-2.5 py-1 text-[11px] font-semibold tabular-nums text-white/90 sm:px-3">
                      {formatTokensCompact(topModel.tokens, locale)} Tokens
                    </span>
                    <span className="rounded-full border border-white/[0.10] bg-white/[0.06] px-2.5 py-1 text-[11px] font-semibold tabular-nums text-white/90 sm:px-3">
                      {t("usage.annualReport.units.requests", {
                        count: topModel.requests,
                      })}
                    </span>
                    {topModel.tps && (
                      <span className="rounded-full border border-[#22D3EE]/35 bg-[#06B6D4]/15 px-2.5 py-1 text-[11px] font-semibold tabular-nums text-[#67E8F9] sm:px-3">
                        {topModel.tps} tok/s
                      </span>
                    )}
                  </>
                )}
              </div>
            </div>

            {/* 右侧 Top 5 模型榜 + CLI 工具阵容 */}
            <div className="flex flex-col gap-3 md:col-span-7 lg:gap-4">
              <div className="flex flex-1 flex-col justify-between rounded-2xl border border-white/[0.10] bg-white/[0.04] p-4 shadow-[inset_0_1px_0_rgba(255,255,255,0.06)] backdrop-blur-xl sm:p-5">
                <div className="flex items-center justify-between">
                  <h3 className="text-[13px] font-semibold text-white sm:text-[14px]">
                    {t("usage.annualReport.stack.topModelsTitle")}
                  </h3>
                  <span className="text-[10px] font-semibold uppercase tracking-[0.16em] text-white/45">
                    TOKENS · SHARE
                  </span>
                </div>

                <div className="mt-3 flex flex-col gap-3 sm:mt-3.5 sm:gap-3.5">
                  {data.topModels.map((item, idx) => (
                    <div key={item.model} className="flex flex-col gap-1.5">
                      <div className="flex items-center justify-between gap-3 text-[12px] sm:text-[13px]">
                        <div className="flex min-w-0 items-center gap-2 sm:gap-2.5">
                          <span className="w-5 shrink-0 font-mono text-[11px] font-semibold tabular-nums text-white/45 sm:text-[12px]">
                            {String(idx + 1).padStart(2, "0")}
                          </span>
                          <span className="truncate font-semibold text-white">
                            {item.model}
                          </span>
                        </div>
                        <div className="flex shrink-0 items-baseline gap-2 tabular-nums">
                          <span className="font-semibold text-white/90">
                            {formatTokensCompact(item.tokens, locale)}
                          </span>
                          <span className="w-10 text-right text-[11px] text-white/45">
                            {formatHitRatePercent(item.share)}
                          </span>
                        </div>
                      </div>
                      <div className="h-2 w-full overflow-hidden rounded-full bg-white/[0.08]">
                        <div
                          className="h-full rounded-full"
                          style={{
                            width: `${Math.max(4, Math.round(item.barRatio * 100))}%`,
                            background:
                              MODEL_BAR_GRADIENTS[idx] ??
                              MODEL_BAR_GRADIENTS[4],
                            boxShadow:
                              idx === 0
                                ? "0 0 12px rgba(34,211,238,0.45)"
                                : undefined,
                          }}
                        />
                      </div>
                    </div>
                  ))}
                </div>
              </div>

              <div className="rounded-2xl border border-white/[0.10] bg-white/[0.04] p-3.5 shadow-[inset_0_1px_0_rgba(255,255,255,0.06)] backdrop-blur-xl sm:p-4">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <h3 className="text-[12px] font-semibold text-white sm:text-[13px]">
                    {t("usage.annualReport.stack.topAppsTitle")}
                  </h3>
                  <span className="text-[11px] tabular-nums text-white/50 sm:text-[12px]">
                    {t("usage.annualReport.stack.providersCount", {
                      count: data.distinctProviderCount,
                    })}
                  </span>
                </div>
                <div className="mt-2.5 flex flex-wrap items-center gap-1.5 sm:mt-3 sm:gap-2">
                  {data.topApps.slice(0, 4).map((app, idx) => (
                    <span
                      key={app.appType}
                      className="inline-flex items-center gap-1.5 rounded-full border border-white/[0.10] bg-white/[0.06] px-2.5 py-1 text-[11px] font-semibold tabular-nums text-white sm:gap-2 sm:px-3 sm:py-1.5 sm:text-[12px]"
                    >
                      <span className="text-white/45">#{idx + 1}</span>
                      <AppGlyph
                        app={app.appType as AppId}
                        size={14}
                        badgeClassName="bg-[#181822] text-white/80"
                      />
                      <span>{formatAppName(app.appType)}</span>
                      <span className="text-white/55">
                        {formatHitRatePercent(app.share)}
                      </span>
                    </span>
                  ))}
                </div>
              </div>
            </div>
          </div>
        );
      }

      case 4:
        return (
          <div className="my-auto grid w-full grid-cols-1 items-center gap-5 py-1 md:grid-cols-12 lg:gap-8">
            {/* 左侧 3D 全息收藏卡 */}
            <div className="flex items-center justify-center md:col-span-5">
              <div
                ref={holoCardRef}
                onMouseMove={handleHoloMove}
                onMouseLeave={handleHoloLeave}
                className="relative aspect-[4/4.6] w-full max-w-[208px] rounded-[22px] p-[1.5px] shadow-[0_28px_72px_-16px_rgba(0,0,0,0.85)] transition-transform duration-150 ease-out sm:max-w-[248px] sm:rounded-[24px] lg:max-w-[288px]"
                style={{
                  background:
                    "linear-gradient(145deg, rgba(232,121,249,0.75) 0%, rgba(34,211,238,0.5) 50%, rgba(249,115,22,0.65) 100%)",
                }}
              >
                <div className="relative flex h-full w-full flex-col justify-between overflow-hidden rounded-[20.5px] bg-[#0C0C14] p-4 sm:rounded-[22.5px] sm:p-5">
                  <div
                    aria-hidden="true"
                    className="annual-holo-sheen pointer-events-none absolute inset-0 z-20"
                  />
                  <div
                    aria-hidden="true"
                    className="pointer-events-none absolute -left-12 -top-12 h-48 w-48 rounded-full bg-[#D946EF]/35 blur-3xl"
                  />
                  <div
                    aria-hidden="true"
                    className="pointer-events-none absolute -bottom-12 -right-12 h-48 w-48 rounded-full bg-[#22D3EE]/30 blur-3xl"
                  />
                  <div
                    aria-hidden="true"
                    className="pointer-events-none absolute left-1/2 top-1/2 h-36 w-36 -translate-x-1/2 -translate-y-1/2 rounded-full bg-[#F97316]/18 blur-2xl"
                  />

                  <div className="relative z-10 flex items-center justify-between gap-1">
                    <span className="text-[10px] font-semibold tracking-[0.14em] text-white/65 sm:text-[11px]">
                      CC SWITCH · 05
                    </span>
                    <span className="rounded-full border border-[#E879F9]/45 bg-[#D946EF]/20 px-2 py-0.5 text-[9px] font-bold tracking-wider text-[#F5D0FE] sm:text-[10px]">
                      HOLO EDITION
                    </span>
                  </div>

                  <div className="relative z-10 my-auto flex h-28 items-center justify-center sm:h-36 lg:h-40">
                    <div className="annual-vinyl-spin absolute h-24 w-24 rounded-full border border-dashed border-[#E879F9]/45 sm:h-32 sm:w-32 lg:h-36 lg:w-36" />
                    <div className="absolute h-20 w-20 rounded-full border border-[#22D3EE]/30 sm:h-24 sm:w-24 lg:h-28 lg:w-28" />
                    <div className="relative flex h-14 w-14 items-center justify-center sm:h-16 sm:w-16 lg:h-20 lg:w-20">
                      <div
                        className="absolute inset-0 rotate-45 rounded-xl shadow-[0_0_36px_rgba(217,70,239,0.55)] sm:rounded-2xl"
                        style={{
                          background:
                            "linear-gradient(135deg, #E879F9 0%, #22D3EE 52%, #FB923C 100%)",
                        }}
                      />
                      <div className="relative flex h-10 w-10 rotate-45 items-center justify-center rounded-lg border border-white/40 bg-[#0A0A12]/80 backdrop-blur-md sm:h-12 sm:w-12 sm:rounded-xl lg:h-14 lg:w-14">
                        <Sparkles
                          aria-hidden="true"
                          className="h-4 w-4 -rotate-45 text-white sm:h-5 sm:w-5 lg:h-6 lg:w-6"
                        />
                      </div>
                    </div>
                  </div>

                  <div className="relative z-10 border-t border-white/10 pt-2.5 sm:pt-3">
                    <p className="truncate text-[9px] font-semibold uppercase tracking-[0.16em] text-[#67E8F9]/90 sm:text-[10px]">
                      {activePersona.en}
                    </p>
                    <p className="mt-0.5 truncate text-[16px] font-bold text-white sm:text-[18px] lg:text-[20px]">
                      {activePersona.title}
                    </p>
                  </div>
                </div>
              </div>
            </div>

            {/* 右侧编辑部揭晓 */}
            <div className="flex flex-col items-start gap-3 sm:gap-3.5 md:col-span-7 lg:gap-4">
              <span className="text-[11px] font-semibold uppercase tracking-[0.14em] text-white/60 sm:text-[12px]">
                {t("usage.annualReport.persona.chapter")}
              </span>

              <span className="inline-flex items-center gap-1.5 rounded-full border border-[#E879F9]/45 bg-[#D946EF]/15 px-3 py-1 text-[11px] font-semibold tracking-wider text-[#F5D0FE] sm:px-3.5 sm:text-[12px]">
                <Sparkles aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
                {activePersona.rarity}
              </span>

              <div>
                <h2 className="text-[30px] font-bold leading-none tracking-[-0.03em] text-white sm:text-[40px] lg:text-[48px]">
                  {activePersona.title}
                </h2>
                <p className="mt-2 text-[13px] font-semibold uppercase tracking-[0.2em] text-[#67E8F9] sm:mt-2.5 sm:text-[16px] lg:text-[18px]">
                  {activePersona.en}
                </p>
              </div>

              <div className="flex flex-wrap gap-2 pt-0.5 sm:gap-2.5">
                {data.personaTraits.map((trait, idx) => {
                  const dotColors = ["#E879F9", "#22D3EE", "#FF7A33"];
                  const label =
                    trait.key === "cacheHit"
                      ? t("usage.annualReport.persona.traits.cacheHit", {
                          value: trait.value,
                        })
                      : trait.key === "modelVariety"
                        ? t("usage.annualReport.persona.traits.modelVariety", {
                            value: trait.value,
                          })
                        : t("usage.annualReport.persona.traits.streak", {
                            value: trait.value,
                          });
                  return (
                    <span
                      key={trait.key}
                      className="inline-flex items-center gap-1.5 rounded-full border border-white/15 bg-white/[0.08] px-3 py-1 text-[11px] font-semibold text-white backdrop-blur-md sm:gap-2 sm:px-3.5 sm:py-1.5 sm:text-[12px]"
                    >
                      <span
                        className="h-1.5 w-1.5 rounded-full"
                        style={{ backgroundColor: dotColors[idx % 3] }}
                      />
                      {label}
                    </span>
                  );
                })}
              </div>

              <blockquote className="mt-1 border-l-2 border-[#E879F9]/75 pl-3.5 text-[13px] italic leading-relaxed text-white/80 sm:mt-2 sm:pl-4 sm:text-[14px] lg:text-[15px]">
                {activePersona.quote}
              </blockquote>
            </div>
          </div>
        );

      case 5: {
        const themePalette = POSTER_THEME_PALETTES[posterTheme];
        const topModel = data.topModels[0];
        const topApp = data.topApps[0];

        return (
          <div className="my-auto grid w-full grid-cols-1 items-center gap-5 py-1 md:grid-cols-12 lg:gap-7">
            {/* 左侧 4:5 实时海报预览卡 */}
            <div className="flex items-center justify-center md:col-span-7">
              <div
                className="w-full max-w-[330px] rounded-[20px] p-[1.5px] transition-all duration-300 sm:max-w-[376px] sm:rounded-[22px] lg:max-w-[404px]"
                style={{
                  background: `linear-gradient(135deg, ${themePalette.orbA}, ${themePalette.orbB}, ${themePalette.orbC})`,
                  boxShadow: `0 24px 64px -18px ${themePalette.glowRgba}`,
                }}
              >
                <div className="relative overflow-hidden rounded-[18.5px] bg-[#0B0B10] p-3.5 sm:rounded-[20.5px] sm:p-4 lg:p-5">
                  <div
                    aria-hidden="true"
                    className="pointer-events-none absolute -top-16 left-1/2 h-48 w-80 -translate-x-1/2 rounded-full blur-3xl transition-colors duration-500"
                    style={{
                      background: `radial-gradient(circle, ${themePalette.orbA}55 0%, ${themePalette.orbB}38 55%, transparent 100%)`,
                    }}
                  />
                  <div className="relative z-10 flex items-center justify-between gap-2">
                    <div className="flex min-w-0 items-center gap-2">
                      <span
                        className="h-2 w-2 shrink-0 rounded-full"
                        style={{ backgroundColor: themePalette.accent }}
                      />
                      <span className="truncate text-[10px] font-bold tracking-[0.14em] text-white sm:text-[11px]">
                        CC SWITCH · {data.year} WRAPPED
                      </span>
                    </div>
                    <span className="shrink-0 rounded-full border border-white/15 bg-white/[0.08] px-2 py-0.5 text-[10px] font-semibold tabular-nums text-white/75">
                      {data.year}
                    </span>
                  </div>

                  <div className="relative z-10 mt-3.5 sm:mt-4 lg:mt-5">
                    <span
                      className="inline-flex max-w-full items-center gap-1.5 truncate rounded-full border px-2.5 py-1 text-[10px] font-semibold tracking-wider text-white"
                      style={{
                        borderColor: themePalette.borderHex,
                        backgroundColor: themePalette.accentSoft,
                      }}
                    >
                      <Sparkles
                        aria-hidden="true"
                        className="h-3 w-3 shrink-0"
                      />
                      <span className="truncate">
                        {activePersona.title} · {activePersona.en}
                      </span>
                    </span>
                    <div className="mt-2.5 flex items-baseline gap-2 sm:mt-3">
                      <span className="text-[34px] font-bold leading-none tracking-[-0.035em] tabular-nums text-white sm:text-[40px] lg:text-[44px]">
                        {totalTokensText}
                      </span>
                      <span
                        className="text-[15px] font-bold tracking-tight sm:text-[17px]"
                        style={{ color: themePalette.accent }}
                      >
                        TOKENS
                      </span>
                    </div>
                  </div>

                  <div className="relative z-10 mt-3 grid grid-cols-2 gap-2 sm:mt-4 sm:gap-2.5">
                    <div className="rounded-xl border border-white/10 bg-white/[0.05] px-2.5 py-2 sm:px-3 sm:py-2.5">
                      <p className="truncate text-[10px] font-medium text-white/55">
                        {t("usage.annualReport.poster.activeStreakLabel")}
                      </p>
                      <p className="mt-0.5 truncate text-[11px] font-semibold tabular-nums text-white sm:text-[12px]">
                        {t("usage.annualReport.poster.activeStreakValue", {
                          activeDays: data.activeDays,
                          streak: data.longestStreak,
                        })}
                      </p>
                    </div>
                    <div className="rounded-xl border border-white/10 bg-white/[0.05] px-2.5 py-2 sm:px-3 sm:py-2.5">
                      <p className="truncate text-[10px] font-medium text-white/55">
                        {t("usage.annualReport.poster.requestsCacheLabel")}
                      </p>
                      <p className="mt-0.5 truncate text-[11px] font-semibold tabular-nums text-white sm:text-[12px]">
                        {t("usage.annualReport.poster.requestsCacheValue", {
                          requests: totalRequestsText,
                          hitRate: cacheHitText,
                        })}
                      </p>
                    </div>
                    <div className="rounded-xl border border-white/10 bg-white/[0.05] px-2.5 py-2 sm:px-3 sm:py-2.5">
                      <p className="truncate text-[10px] font-medium text-white/55">
                        {t("usage.annualReport.poster.topModelLabel")}
                      </p>
                      <p className="mt-0.5 truncate text-[11px] font-semibold text-white sm:text-[12px]">
                        {topModel ? topModel.model : "--"}
                      </p>
                    </div>
                    <div className="rounded-xl border border-white/10 bg-white/[0.05] px-2.5 py-2 sm:px-3 sm:py-2.5">
                      <p className="truncate text-[10px] font-medium text-white/55">
                        {t("usage.annualReport.poster.topAppPeakLabel")}
                      </p>
                      <p className="mt-0.5 truncate text-[11px] font-semibold tabular-nums text-white sm:text-[12px]">
                        {topApp
                          ? data.peakDay
                            ? t("usage.annualReport.poster.topAppPeakValue", {
                                app: formatAppName(topApp.appType),
                                date: data.peakDay.shortDateLabel,
                              })
                            : formatAppName(topApp.appType)
                          : "--"}
                      </p>
                    </div>
                  </div>

                  <div className="relative z-10 mt-3 border-t border-white/10 pt-2.5 sm:mt-4 sm:pt-3">
                    <div className="flex h-7 items-end justify-between gap-1 sm:h-9">
                      {data.monthly.map((point) => {
                        const isPeak =
                          data.peakMonth?.monthIndex === point.monthIndex &&
                          point.ratio > 0;
                        return (
                          <div
                            key={point.monthIndex}
                            className="flex-1 rounded-t-sm"
                            style={{
                              height: `${point.ratio > 0 ? Math.max(14, Math.round(point.ratio * 100)) : 10}%`,
                              background: isPeak
                                ? `linear-gradient(180deg, #FFFFFF 0%, ${themePalette.orbA} 55%, ${themePalette.orbB} 100%)`
                                : point.ratio > 0
                                  ? themePalette.orbB
                                  : "rgba(255,255,255,0.12)",
                              opacity:
                                point.ratio > 0
                                  ? isPeak
                                    ? 1
                                    : 0.45 + point.ratio * 0.45
                                  : 1,
                            }}
                          />
                        );
                      })}
                    </div>
                    <div className="mt-2 flex items-center justify-between text-[10px] font-medium text-white/45">
                      <span>CC Switch · {data.year}</span>
                      <span>{t("usage.annualReport.poster.periodRange")}</span>
                    </div>
                  </div>
                </div>
              </div>
            </div>

            {/* 右侧控制工坊 */}
            <aside className="flex flex-col justify-between gap-4 md:col-span-5 lg:gap-5">
              <div>
                <h2 className="text-[22px] font-bold leading-tight tracking-[-0.02em] text-white sm:text-[26px] lg:text-[28px]">
                  {t("usage.annualReport.poster.title", { year: data.year })}
                </h2>
                <p className="mt-1.5 text-[13px] text-white/65 sm:text-[14px]">
                  {t("usage.annualReport.poster.subtitle")}
                </p>

                <div className="mt-4 lg:mt-6">
                  <span className="mb-2 block text-[11px] font-semibold uppercase tracking-[0.12em] text-white/55 sm:mb-2.5">
                    {t("usage.annualReport.poster.themeLabel")}
                  </span>
                  <div className="grid grid-cols-3 gap-2 sm:gap-2.5">
                    {POSTER_THEMES.map((themeId) => {
                      const active = posterTheme === themeId;
                      const sw = POSTER_THEME_PALETTES[themeId];
                      const label = getPosterThemeLabel(t, themeId);
                      return (
                        <button
                          key={themeId}
                          type="button"
                          aria-pressed={active}
                          onClick={() => setPosterTheme(themeId)}
                          className={cn(
                            "flex flex-col items-start gap-1.5 rounded-xl border p-2.5 text-left transition-all duration-200 active:scale-95 sm:gap-2 sm:p-3",
                            active
                              ? "bg-white/[0.11] text-white"
                              : "border-white/10 bg-white/[0.04] text-white/65 hover:border-white/25 hover:text-white",
                          )}
                          style={
                            active ? { borderColor: sw.borderHex } : undefined
                          }
                        >
                          <span
                            className="h-2.5 w-full rounded-full"
                            style={{
                              background: `linear-gradient(90deg, ${sw.swatchFrom}, ${sw.swatchTo})`,
                            }}
                          />
                          <span className="text-[11px] font-semibold leading-tight">
                            {label.title}
                          </span>
                          <span className="text-[10px] leading-tight opacity-65">
                            {label.en}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                </div>
              </div>

              <div className="flex flex-col gap-2 sm:gap-2.5">
                <button
                  type="button"
                  disabled={savingPoster}
                  onClick={() => void handleSavePoster()}
                  className="flex w-full items-center justify-center gap-2 rounded-full px-5 py-2.5 text-[13px] font-bold text-white transition-all duration-200 hover:brightness-110 active:scale-[0.98] disabled:opacity-60 sm:text-[14px] lg:py-3"
                  style={{
                    background: `linear-gradient(90deg, ${themePalette.swatchFrom}, ${themePalette.swatchTo})`,
                    boxShadow: `0 0 28px -6px ${themePalette.glowRgba}`,
                  }}
                >
                  {savingPoster ? (
                    <Loader2 className="h-4 w-4 animate-spin" />
                  ) : (
                    <Download className="h-4 w-4" />
                  )}
                  <span>{t("usage.annualReport.poster.saveButton")}</span>
                </button>

                <button
                  type="button"
                  disabled={copyingPoster}
                  onClick={() => void handleCopyPoster()}
                  className="flex w-full items-center justify-center gap-2 rounded-full border border-white/15 bg-white/[0.08] px-5 py-2.5 text-[13px] font-semibold text-white backdrop-blur-md transition-all duration-200 hover:border-white/30 hover:bg-white/[0.12] active:scale-[0.98] disabled:opacity-60 sm:text-[14px] lg:py-3"
                >
                  {copyingPoster ? (
                    <Loader2 className="h-4 w-4 animate-spin" />
                  ) : (
                    <Copy className="h-4 w-4" />
                  )}
                  <span>{t("usage.annualReport.poster.copyButton")}</span>
                </button>

                <button
                  type="button"
                  onClick={() => {
                    setDirection(-1);
                    setSlideIndex(0);
                    setElapsedMs(0);
                    setIsPaused(false);
                  }}
                  className="flex w-full items-center justify-center gap-1.5 rounded-full px-4 py-1.5 text-[12px] font-medium text-white/60 transition-colors hover:bg-white/[0.06] hover:text-white sm:py-2 sm:text-[13px]"
                >
                  <RotateCcw className="h-3.5 w-3.5" />
                  <span>{t("usage.annualReport.poster.replayButton")}</span>
                </button>
              </div>
            </aside>
          </div>
        );
      }

      default:
        return null;
    }
  };

  return (
    <DialogPrimitive.Root open={open} onOpenChange={onOpenChange}>
      <DialogPrimitive.Portal>
        <DialogPrimitive.Overlay className="fixed inset-0 z-50 bg-black/75 backdrop-blur-md data-[state=open]:animate-in data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=open]:fade-in-0" />
        <DialogPrimitive.Content className="fixed left-1/2 top-1/2 z-50 h-[min(680px,92vh)] min-h-[340px] w-[min(1040px,95vw)] -translate-x-1/2 -translate-y-1/2 overflow-hidden rounded-[20px] border border-white/15 bg-[#07070A] shadow-[0_36px_110px_rgba(0,0,0,0.88)] focus:outline-none sm:rounded-[24px] data-[state=open]:animate-in data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=open]:fade-in-0 data-[state=closed]:zoom-out-95 data-[state=open]:zoom-in-95">
          <DialogPrimitive.Title className="sr-only">
            {t("usage.annualReport.coverTitle", { year: selectedYear })}
          </DialogPrimitive.Title>
          <DialogPrimitive.Description className="sr-only">
            {t("usage.annualReport.subtitle")}
          </DialogPrimitive.Description>

          <AnnualFlowingNoiseBg
            slideIndex={slideIndex}
            posterTheme={posterTheme}
          />

          <div className="relative z-10 flex h-full flex-col px-4 py-3.5 sm:px-7 sm:py-5 lg:px-9 lg:py-6">
            {/* 顶部 6 段快拍进度条 + 年份与控制（独立层叠上下文，永不被内容遮挡） */}
            <header className="relative z-20 flex shrink-0 flex-col gap-2.5 pb-2 sm:gap-3.5 sm:pb-3">
              <div
                role="tablist"
                aria-label={t("usage.annualReport.progressLabel")}
                className="grid grid-cols-6 gap-1.5 sm:gap-2"
              >
                {Array.from({ length: TOTAL_SLIDES }, (_, idx) => {
                  const completed = idx < slideIndex;
                  const active = idx === slideIndex;
                  const fillPct = completed
                    ? 100
                    : active
                      ? Math.max(
                          0,
                          Math.min(100, (elapsedMs / AUTO_ADVANCE_MS) * 100),
                        )
                      : 0;
                  return (
                    <button
                      key={idx}
                      type="button"
                      role="tab"
                      aria-selected={active}
                      aria-label={t("usage.annualReport.goToSlide", {
                        index: idx + 1,
                        total: TOTAL_SLIDES,
                      })}
                      onClick={() => goToSlide(idx)}
                      className="group relative h-3 cursor-pointer py-1 focus-visible:outline-none"
                    >
                      <span className="block h-[3px] w-full overflow-hidden rounded-full bg-white/20 transition-colors group-hover:bg-white/35">
                        {completed && (
                          <span
                            data-testid={`annual-progress-fill-${idx}`}
                            className="block h-full w-full rounded-full bg-white"
                          />
                        )}
                        {active && (
                          <span
                            data-testid={`annual-progress-fill-${idx}`}
                            className="block h-full rounded-full transition-[width] duration-75 ease-linear"
                            style={{
                              width: `${fillPct.toFixed(2)}%`,
                              background: `linear-gradient(90deg, #FFFFFF 0%, ${palette.accent} 100%)`,
                              boxShadow:
                                fillPct > 0
                                  ? `0 0 10px ${palette.accent}`
                                  : undefined,
                            }}
                          />
                        )}
                      </span>
                    </button>
                  );
                })}
              </div>

              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  {years.length > 1 ? (
                    <DropdownMenu>
                      <DropdownMenuTrigger asChild>
                        <button
                          type="button"
                          className="inline-flex items-center gap-2 rounded-full border border-white/15 bg-white/[0.08] px-3 py-1 text-[12px] font-semibold tabular-nums text-white backdrop-blur-md transition-colors hover:bg-white/[0.14] sm:px-3.5 sm:py-1.5"
                        >
                          <span
                            className="h-1.5 w-1.5 rounded-full"
                            style={{ backgroundColor: palette.accent }}
                          />
                          <span>{selectedYear}</span>
                          <ChevronDown className="h-3.5 w-3.5 text-white/60" />
                        </button>
                      </DropdownMenuTrigger>
                      <DropdownMenuContent
                        align="start"
                        className="z-[60] min-w-[110px] rounded-xl border-white/15 bg-[#16161E]/95 text-white backdrop-blur-xl"
                      >
                        {years.map((yearOption) => (
                          <DropdownMenuItem
                            key={yearOption}
                            onClick={() => {
                              setPickedYear(yearOption);
                              setSlideIndex(0);
                              setElapsedMs(0);
                            }}
                            className={cn(
                              "cursor-pointer tabular-nums focus:bg-white/10 focus:text-white",
                              yearOption === selectedYear && "font-bold",
                            )}
                          >
                            {yearOption}
                          </DropdownMenuItem>
                        ))}
                      </DropdownMenuContent>
                    </DropdownMenu>
                  ) : (
                    <div className="inline-flex items-center gap-2 rounded-full border border-white/15 bg-white/[0.08] px-3 py-1 text-[12px] font-semibold tabular-nums text-white backdrop-blur-md sm:px-3.5 sm:py-1.5">
                      <span
                        className="h-1.5 w-1.5 rounded-full"
                        style={{ backgroundColor: palette.accent }}
                      />
                      <span>{selectedYear}</span>
                    </div>
                  )}

                  {report && !report.isEmpty && (
                    <button
                      type="button"
                      aria-label={
                        isPaused
                          ? t("usage.annualReport.resumeAutoplay")
                          : t("usage.annualReport.pauseAutoplay")
                      }
                      onClick={handleTogglePlay}
                      className="inline-flex h-8 w-8 items-center justify-center rounded-full border border-white/15 bg-white/[0.08] text-white/80 backdrop-blur-md transition-colors hover:bg-white/[0.15] hover:text-white"
                    >
                      {isPaused ? (
                        <Play className="h-3.5 w-3.5" />
                      ) : (
                        <Pause className="h-3.5 w-3.5" />
                      )}
                    </button>
                  )}
                </div>

                <DialogPrimitive.Close
                  aria-label={t("usage.annualReport.close")}
                  className="inline-flex h-8 w-8 items-center justify-center rounded-full border border-white/15 bg-white/[0.08] text-white/75 backdrop-blur-md transition-colors hover:bg-white/[0.16] hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white/40 sm:h-9 sm:w-9"
                >
                  <X className="h-4 w-4" />
                </DialogPrimitive.Close>
              </div>
            </header>

            {/* 主舞台：强制裁切并启用暗色细滚动条，彻底杜绝内容溢出遮挡顶栏/底栏 */}
            <main className="annual-stage-scroll relative z-10 min-h-0 flex-1 overflow-y-auto overflow-x-hidden py-1 pr-1">
              {isLoading ? (
                <div className="flex min-h-full flex-col items-center justify-center gap-3 text-white/75">
                  <Loader2 className="h-7 w-7 animate-spin" />
                  <span className="text-[14px]">
                    {t("usage.annualReport.loading")}
                  </span>
                </div>
              ) : !report || report.isEmpty ? (
                <div className="flex min-h-full flex-col items-center justify-center gap-4 text-center">
                  <div className="flex h-14 w-14 items-center justify-center rounded-2xl border border-white/15 bg-white/[0.08] backdrop-blur-md">
                    <Sparkles
                      className="h-6 w-6"
                      style={{ color: palette.accent }}
                    />
                  </div>
                  <div>
                    <h2 className="text-[22px] font-bold text-white sm:text-[26px]">
                      {t("usage.annualReport.emptyTitle", {
                        year: selectedYear,
                      })}
                    </h2>
                    <p className="mt-2 max-w-md text-[13px] text-white/65 sm:text-[14px]">
                      {t("usage.annualReport.emptyDescription")}
                    </p>
                  </div>
                  {years.length > 1 && (
                    <div className="flex flex-wrap justify-center gap-2 pt-2">
                      {years
                        .filter((y) => y !== selectedYear)
                        .map((otherYear) => (
                          <button
                            key={otherYear}
                            type="button"
                            onClick={() => {
                              setPickedYear(otherYear);
                              setElapsedMs(0);
                            }}
                            className="rounded-full border border-white/15 bg-white/[0.08] px-4 py-1.5 text-[13px] font-semibold tabular-nums text-white transition-colors hover:bg-white/[0.16]"
                          >
                            {otherYear}
                          </button>
                        ))}
                    </div>
                  )}
                </div>
              ) : (
                <AnimatePresence mode="wait" initial={false}>
                  <motion.div
                    key={`${selectedYear}-${slideIndex}`}
                    initial={{ opacity: 0, x: direction * 28 }}
                    animate={{ opacity: 1, x: 0 }}
                    exit={{ opacity: 0, x: direction * -28 }}
                    transition={{ duration: 0.28, ease: [0.22, 1, 0.36, 1] }}
                    className="flex min-h-full flex-col"
                  >
                    {renderSlide(report)}
                  </motion.div>
                </AnimatePresence>
              )}
            </main>

            {/* 底部导航 */}
            {report && !report.isEmpty && (
              <footer className="relative z-20 flex shrink-0 items-center justify-between gap-2 pt-2 sm:pt-3">
                <button
                  type="button"
                  disabled={slideIndex === 0}
                  aria-label={t("usage.annualReport.prev")}
                  onClick={goPrev}
                  className={cn(
                    "inline-flex h-9 w-9 shrink-0 items-center justify-center rounded-full border backdrop-blur-md transition-all sm:h-10 sm:w-10",
                    slideIndex === 0
                      ? "cursor-not-allowed border-white/10 bg-white/[0.04] text-white/25"
                      : "border-white/15 bg-white/[0.08] text-white hover:bg-white/[0.16] active:scale-95",
                  )}
                >
                  <ChevronLeft className="h-5 w-5" />
                </button>

                {slideIndex === 0 ? (
                  <button
                    type="button"
                    onClick={goNext}
                    className="inline-flex items-center gap-2 rounded-full bg-white px-5 py-2 text-[13px] font-bold text-[#07070A] shadow-[0_0_28px_rgba(255,85,0,0.35)] transition-all duration-200 hover:bg-[#FF5500] hover:text-white active:scale-95 sm:px-8 sm:py-2.5 sm:text-[14px]"
                  >
                    <span>{t("usage.annualReport.startButton")}</span>
                  </button>
                ) : slideIndex === 4 && persona ? (
                  <button
                    type="button"
                    onClick={goNext}
                    className="inline-flex items-center gap-2 rounded-full border border-white/15 bg-white/[0.09] px-4 py-1.5 text-[12px] font-semibold text-white backdrop-blur-md transition-all hover:bg-white/[0.16] active:scale-95 sm:px-5 sm:py-2 sm:text-[13px]"
                  >
                    <span>{t("usage.annualReport.persona.toPoster")}</span>
                  </button>
                ) : (
                  <span className="text-[11px] font-semibold tracking-[0.2em] tabular-nums text-white/55 sm:text-[12px]">
                    {pageText}
                  </span>
                )}

                <div className="flex shrink-0 items-center gap-2 sm:gap-3">
                  {slideIndex === 0 && (
                    <span className="hidden text-[12px] font-semibold tracking-[0.18em] tabular-nums text-white/55 sm:inline">
                      {pageText}
                    </span>
                  )}
                  <button
                    type="button"
                    disabled={slideIndex === TOTAL_SLIDES - 1}
                    aria-label={t("usage.annualReport.next")}
                    onClick={goNext}
                    className={cn(
                      "inline-flex h-9 w-9 items-center justify-center rounded-full border transition-all sm:h-10 sm:w-10",
                      slideIndex === TOTAL_SLIDES - 1
                        ? "pointer-events-none opacity-0"
                        : "border-white/20 bg-white/[0.1] text-white backdrop-blur-md hover:bg-white/[0.18] active:scale-95",
                    )}
                  >
                    <ChevronRight className="h-5 w-5" />
                  </button>
                </div>
              </footer>
            )}
          </div>
        </DialogPrimitive.Content>
      </DialogPrimitive.Portal>
    </DialogPrimitive.Root>
  );
}
