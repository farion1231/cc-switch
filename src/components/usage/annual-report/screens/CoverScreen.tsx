import { useTranslation } from "react-i18next";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import type { AppId } from "@/lib/api/types";
import { cn } from "@/lib/utils";
import { getResolvedLang, joinNames } from "../../format";
import type { AnnualReportData } from "../annualReportTypes";
import { ScreenLayout } from "./shared/ScreenLayout";

const MAX_TOOLS_IN_NOTE = 3;

interface ArtShape {
  width: number;
  height: number;
  year: { size: number; width: number };
  blue: { cx: number; cy: number; r: number };
  yellow: { cx: number; cy: number; r: number };
}

/** 两种窗口各按自己的内容区比例画，年份才都能占满 */
const REGULAR_ART: ArtShape = {
  width: 1104,
  height: 542,
  year: { size: 540, width: 922 },
  blue: { cx: 914, cy: 138, r: 150 },
  yellow: { cx: 1048, cy: 276, r: 56 },
};
const COMPACT_ART: ArtShape = {
  width: 844,
  height: 442,
  year: { size: 460, width: 784 },
  blue: { cx: 712, cy: 108, r: 114 },
  yellow: { cx: 802, cy: 230, r: 42 },
};

/** 年份和压在最后一位上的两个圆。铺满标题和内容区，整体等比缩放、贴左下角 */
function CoverArt({
  year,
  shape,
  className,
}: {
  year: number;
  shape: ArtShape;
  className: string;
}) {
  const frame = {
    viewBox: `0 0 ${shape.width} ${shape.height}`,
    preserveAspectRatio: "xMinYMax meet",
  };
  const size = cn(
    "pointer-events-none absolute bottom-0 left-0 w-full overflow-visible",
    className,
  );
  const overlap = "mix-blend-multiply dark:mix-blend-screen";
  return (
    <>
      {/* 各平台的窄体宽窄不同，用 textLength 固定字宽，圆才总是压在最后一位上 */}
      <svg {...frame} className={size}>
        <text
          x="0"
          y={shape.height}
          fontSize={shape.year.size}
          textLength={shape.year.width}
          lengthAdjust="spacingAndGlyphs"
          className="fill-[var(--ar-red)] font-bold [font-family:var(--ar-display)]"
        >
          {year}
        </text>
      </svg>
      {/* 单独一层：混合模式写在 svg 上，才会叠到年份和底色上 */}
      <svg {...frame} className={cn(size, overlap)}>
        <circle {...shape.blue} className="fill-[var(--ar-blue)]" />
        <circle
          {...shape.yellow}
          className={cn("fill-[var(--ar-yellow)]", overlap)}
        />
      </svg>
    </>
  );
}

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
      titleClassName="max-w-[66%]"
      note={[range, tools, t("usage.annualReport.cover.source")]
        .filter(Boolean)
        .join(" · ")}
    >
      <div aria-hidden="true" className="relative h-full">
        <CoverArt
          year={report.year}
          shape={REGULAR_ART}
          className="h-[calc(100%+48px)] group-data-[density=compact]/report:hidden"
        />
        <CoverArt
          year={report.year}
          shape={COMPACT_ART}
          className="hidden h-[calc(100%+38px)] group-data-[density=compact]/report:block"
        />
      </div>
    </ScreenLayout>
  );
}
