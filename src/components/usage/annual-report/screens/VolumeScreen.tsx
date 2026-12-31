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
  cacheRead: "var(--chart-usage)",
  cacheWrite: "var(--heat-2)",
  input: "var(--heat-1)",
  output: "var(--text-1)",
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
      titleClassName="text-[28px] leading-[1.3] tracking-[-0.01em] group-data-[density=compact]/report:text-[22px]"
      note={t("usage.annualReport.volume.note")}
    >
      <div className="flex h-full flex-col justify-between gap-5 pt-[18px]">
        <div className="flex items-end justify-between gap-12 group-data-[density=compact]/report:gap-8">
          <HeroNumber
            value={total.number}
            className="gap-3.5 [--hero-size:clamp(340px,26vw,400px)] [--hero-width:clamp(530px,44vw,640px)] group-data-[density=compact]/report:gap-2.5 group-data-[density=compact]/report:[--hero-size:230px] group-data-[density=compact]/report:[--hero-width:380px]"
          >
            <span className="text-[64px] font-bold leading-none text-fg-1 group-data-[density=compact]/report:text-[44px]">
              {total.unit}
            </span>
          </HeroNumber>
          <div className="flex w-[404px] shrink-0 flex-col gap-5 pb-1.5 group-data-[density=compact]/report:w-[330px] group-data-[density=compact]/report:gap-3.5 group-data-[density=compact]/report:pb-0">
            <p className="text-balance text-[26px] font-bold leading-[1.4] tracking-[-0.01em] text-fg-1 group-data-[density=compact]/report:text-[20px]">
              {outputPer100 < 1
                ? t("usage.annualReport.volume.headlineUnderOne", { cached })
                : t("usage.annualReport.volume.headline", {
                    cached,
                    output: int(outputPer100),
                  })}
            </p>
            <dl className="border-b border-border">
              {rows.map((row) => (
                <div
                  key={row.label}
                  className="flex items-baseline justify-between gap-4 border-t border-border py-[11px] text-[15px] leading-[1.4] group-data-[density=compact]/report:py-2 group-data-[density=compact]/report:text-[13px]"
                >
                  <dt className="shrink-0 text-fg-2">{row.label}</dt>
                  <dd
                    title={row.title}
                    className="text-end font-semibold tabular-nums text-fg-1"
                  >
                    {row.value}
                  </dd>
                </div>
              ))}
            </dl>
          </div>
        </div>

        <div className="flex flex-col gap-3">
          <div
            role="img"
            aria-label={t("usage.annualReport.volume.compositionLabel", {
              parts: report.tokenParts
                .map((part) => `${partLabel(part)} ${partPercent(part)}`)
                .join(", "),
            })}
            className="flex h-14 gap-0.5 overflow-hidden rounded-control group-data-[density=compact]/report:h-11"
          >
            {report.tokenParts
              .filter((part) => part.tokens > 0)
              .map((part) => (
                <div
                  key={part.id}
                  className="flex min-w-1 items-center overflow-hidden whitespace-nowrap text-[15px] font-semibold text-fg-1 dark:text-inverse-fg group-data-[density=compact]/report:text-[13px]"
                  style={{
                    flex: `${part.share} 1 0`,
                    background: PART_COLOR[part.id],
                  }}
                >
                  {part.id === "cacheRead" && part.share > 0.3 && (
                    <span className="pl-4">
                      {partLabel(part)} {partPercent(part)}
                    </span>
                  )}
                </div>
              ))}
          </div>
          <ul className="flex flex-wrap items-center gap-x-8 gap-y-1 group-data-[density=compact]/report:gap-x-5">
            {report.tokenParts.map((part) => (
              <li
                key={part.id}
                className={cn(
                  "flex items-center gap-2 whitespace-nowrap text-[13px] group-data-[density=compact]/report:gap-1.5 group-data-[density=compact]/report:text-[12px]",
                  part.id === "output" && "ml-auto",
                )}
              >
                <span
                  aria-hidden="true"
                  className="h-3 w-3 rounded-[3px]"
                  style={{ background: PART_COLOR[part.id] }}
                />
                <span className="text-[14px] font-semibold text-fg-1 group-data-[density=compact]/report:text-[12px]">
                  {partLabel(part)}
                </span>
                <span className="tabular-nums text-fg-2">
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
