import { useTranslation } from "react-i18next";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";
import { cn } from "@/lib/utils";
import type {
  AnnualReportData,
  AnnualTokenPart,
  AnnualTokenPartId,
} from "../annualReportTypes";
import { HeroNumber } from "./shared/HeroNumber";
import { ScreenLayout } from "./shared/ScreenLayout";
import { useAnnualFormat } from "./shared/useAnnualFormat";

const PART_COLOR: Record<AnnualTokenPartId, string> = {
  cacheRead: "bg-[var(--ar-ink)] dark:bg-[var(--ar-red)]",
  cacheWrite: "bg-[var(--ar-yellow)]",
  input: "bg-[var(--ar-cream)]",
  output: "bg-[var(--ar-blue)]",
};

interface VolumeScreenProps {
  report: AnnualReportData;
  headingId: string;
}

export function VolumeScreen({ report, headingId }: VolumeScreenProps) {
  const { t } = useTranslation();
  const { moneyShort, usdHint } = useMoneyFormat();
  const { int, compact, compactParts, percent } = useAnnualFormat();

  const total = compactParts(report.summary.realTotalTokens);
  const shareOf = (id: AnnualTokenPartId) =>
    report.tokenParts.find((part) => part.id === id)?.share ?? 0;
  const cached = int(shareOf("cacheRead") * 100);
  const outputPer100 = shareOf("output") * 100;
  const partLabel = (part: AnnualTokenPart) =>
    t(`usage.annualReport.volume.parts.${part.id}`);
  const partPercent = (part: AnnualTokenPart) => percent(part.share, 1, 1);

  const rows = [
    {
      label: t("usage.annualReport.volume.requests"),
      value: t("usage.annualReport.volume.requestsValue", {
        value: int(report.summary.totalRequests),
      }),
    },
    {
      label: t("usage.annualReport.volume.output"),
      value: t("usage.annualReport.volume.outputValue", {
        value: compact(report.summary.totalOutputTokens),
        perDay: compact(report.outputPerDay),
      }),
    },
    {
      label: t("usage.annualReport.volume.cost"),
      value: moneyShort(report.totalCostUsd),
      title: usdHint(report.totalCostUsd, 2),
    },
  ];

  return (
    <ScreenLayout
      headingId={headingId}
      title={t("usage.annualReport.volume.title")}
      titleClassName="text-[28px] leading-[1.3] tracking-normal group-data-[density=compact]/report:text-[26px]"
      note={t("usage.annualReport.volume.note")}
    >
      {/* 余下的高度按 1:2 分在大数字上下 */}
      <div className="grid h-full grid-cols-1 grid-rows-[1fr_auto_2fr_auto] pt-2 group-data-[density=compact]/report:pt-3">
        <div className="row-start-2 flex items-end justify-between gap-12 group-data-[density=compact]/report:gap-7">
          <HeroNumber
            value={total.number}
            className="gap-4 [--hero-size:clamp(340px,26vw,400px)] [--hero-width:clamp(530px,44vw,640px)] group-data-[density=compact]/report:gap-3 group-data-[density=compact]/report:[--hero-size:330px] group-data-[density=compact]/report:[--hero-width:390px]"
          >
            <span className="text-[64px] font-bold leading-none group-data-[density=compact]/report:text-[52px]">
              {total.unit}
            </span>
          </HeroNumber>
          <div className="flex w-[404px] shrink-0 flex-col gap-5 group-data-[density=compact]/report:w-[352px] group-data-[density=compact]/report:gap-3.5">
            <p className="text-balance text-[28px] font-bold leading-[1.4] group-data-[density=compact]/report:text-[22px]">
              {outputPer100 < 1
                ? t("usage.annualReport.volume.headlineUnderOne", { cached })
                : t("usage.annualReport.volume.headline", {
                    cached,
                    output: int(outputPer100),
                  })}
            </p>
            <dl className="border-b border-[var(--ar-rule)]">
              {rows.map((row) => (
                <div
                  key={row.label}
                  className="flex items-baseline justify-between gap-4 border-t border-[var(--ar-rule)] py-2.5 text-[15px] leading-[1.4] group-data-[density=compact]/report:py-2 group-data-[density=compact]/report:text-[14px]"
                >
                  <dt className="shrink-0">{row.label}</dt>
                  <dd
                    title={row.title}
                    className="text-end font-bold tabular-nums"
                  >
                    {row.value}
                  </dd>
                </div>
              ))}
            </dl>
          </div>
        </div>

        <div className="row-start-4 flex flex-col gap-3.5 pt-4 group-data-[density=compact]/report:gap-3">
          <div
            role="img"
            aria-label={t("usage.annualReport.volume.compositionLabel", {
              parts: report.tokenParts
                .map((part) => `${partLabel(part)} ${partPercent(part)}`)
                .join(", "),
            })}
            className="flex h-[60px] border-2 border-[var(--ar-ink)] group-data-[density=compact]/report:h-[clamp(44px,9vh,56px)] dark:gap-0.5 dark:border-0"
          >
            {report.tokenParts
              .filter((part) => part.tokens > 0)
              .map((part) => (
                <div
                  key={part.id}
                  className={cn("min-w-1", PART_COLOR[part.id])}
                  style={{ flex: `${part.share} 1 0` }}
                />
              ))}
          </div>
          <ul className="flex flex-wrap items-center gap-x-9 gap-y-1 group-data-[density=compact]/report:gap-x-5">
            {report.tokenParts.map((part) => (
              <li
                key={part.id}
                className={cn(
                  "flex items-center gap-2.5 whitespace-nowrap group-data-[density=compact]/report:gap-[7px]",
                  part.id === "output" && "ml-auto",
                )}
              >
                <span
                  aria-hidden="true"
                  className={cn(
                    "h-3.5 w-3.5 border border-[var(--ar-ink)] dark:border-0",
                    PART_COLOR[part.id],
                  )}
                />
                <span className="text-[15px] font-bold leading-[1.4] group-data-[density=compact]/report:text-[14px]">
                  {partLabel(part)}
                </span>
                <span className="font-mono text-[13px]">
                  {compact(part.tokens)} · {partPercent(part)}
                </span>
              </li>
            ))}
          </ul>
        </div>
      </div>
    </ScreenLayout>
  );
}
