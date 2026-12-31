import { useTranslation } from "react-i18next";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import type { AppId } from "@/lib/api/types";
import { getResolvedLang, joinNames } from "../../format";
import type { AnnualReportData } from "../annualReportTypes";
import { ScreenLayout } from "./shared/ScreenLayout";
import { YearHeatmap } from "./shared/YearHeatmap";

const MAX_TOOLS_IN_NOTE = 3;

interface CoverScreenProps {
  report: AnnualReportData;
  headingId: string;
}

export function CoverScreen({ report, headingId }: CoverScreenProps) {
  const { t, i18n } = useTranslation();
  const lang = getResolvedLang(i18n);

  const lastDay = report.heatmap.days.filter((day) => !day.future).pop();
  const range = `${report.year}.01.01 – ${(lastDay?.dateKey ?? `${report.year}-12-31`).slice(5).replace("-", ".")}`;
  const names = joinNames(
    report.topApps
      .slice(0, MAX_TOOLS_IN_NOTE)
      .map((app) => APP_DISPLAY_NAME[app.appType as AppId] ?? app.appType),
    lang,
  );
  const tools =
    report.topApps.length > MAX_TOOLS_IN_NOTE
      ? t("usage.annualReport.cover.moreTools", {
          names,
          count: report.topApps.length,
        })
      : names;

  return (
    <ScreenLayout
      headingId={headingId}
      title={t("usage.annualReport.cover.title", { year: report.year })}
      titleClassName="max-w-[50%]"
      note={[range, tools, t("usage.annualReport.cover.source")]
        .filter(Boolean)
        .join(" · ")}
    >
      <div className="relative flex h-full flex-col">
        <div className="absolute right-0 top-[-40px] flex w-[528px] max-w-[48%] flex-col items-end gap-2.5 text-[13px] text-fg-3 group-data-[density=compact]/report:top-[-28px] group-data-[density=compact]/report:gap-2 group-data-[density=compact]/report:text-[12px]">
          <YearHeatmap
            heatmap={report.heatmap}
            label={t("usage.annualReport.cover.heatmapLabel", {
              year: report.year,
              count: report.activeDays,
            })}
          />
          <span>
            {t("usage.annualReport.cover.heatmapCaption", {
              count: report.activeDays,
            })}
          </span>
        </div>
        {/* 用 SVG 固定字宽：各平台系统字体粗细宽窄不同，年份总是正好占满一行 */}
        <svg
          aria-hidden="true"
          viewBox="0 0 1104 316"
          preserveAspectRatio="xMinYMax meet"
          className="mt-[72px] min-h-0 w-full flex-1 overflow-visible group-data-[density=compact]/report:mt-[84px]"
        >
          <text
            x="-14"
            y="312"
            textLength="1110"
            lengthAdjust="spacingAndGlyphs"
            className="fill-action-hover font-sans text-[430px] font-extrabold tracking-[-0.045em] dark:fill-action-text"
          >
            {report.year}
          </text>
        </svg>
      </div>
    </ScreenLayout>
  );
}
