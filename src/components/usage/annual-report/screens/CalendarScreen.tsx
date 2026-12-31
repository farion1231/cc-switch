import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { AnnualMonthPoint, AnnualReportData } from "../annualReportTypes";
import { ScreenLayout } from "./shared/ScreenLayout";
import { ShareBarChart } from "./shared/ShareBarChart";
import { useAnnualFormat } from "./shared/useAnnualFormat";
import { HeatmapLegend, YearHeatmap } from "./shared/YearHeatmap";

interface CalendarScreenProps {
  report: AnnualReportData;
  headingId: string;
}

/** 文案里用 <1>…</1> 标出要变成橙色的部分 */
function emphasize(text: string): ReactNode {
  const match = /^(.*)<1>(.*)<\/1>(.*)$/.exec(text);
  if (!match) return text;
  return (
    <>
      {match[1]}
      <span className="text-action-hover dark:text-action-text">
        {match[2]}
      </span>
      {match[3]}
    </>
  );
}

export function CalendarScreen({ report, headingId }: CalendarScreenProps) {
  const { t } = useTranslation();
  const { int, compact, monthDay, monthDayShort, monthShort, number } =
    useAnnualFormat();
  const { peakDay, longestStreakRange, quietestMonth, heatmap } = report;

  const futureMonths = new Set(
    heatmap.days
      .filter((day) => day.future && day.dateKey.endsWith("-01"))
      .map((day) => day.monthIndex),
  );
  const monthPercent = (month: AnnualMonthPoint) =>
    month.tokens > 0 && month.sharePercent < 0.1
      ? `<${number(0.1, 1)}`
      : number(month.sharePercent, 1, 1);
  const peakText =
    peakDay &&
    t("usage.annualReport.calendar.peakDay", {
      date: monthDay(peakDay.dateKey),
      tokens: compact(peakDay.tokens),
    });

  const facts: {
    id: string;
    value: string;
    unit?: string;
    label: string;
    detail: string;
  }[] = [];
  if (longestStreakRange) {
    facts.push({
      id: "streak",
      value: int(longestStreakRange.days),
      unit: t("usage.annualReport.calendar.daysUnit"),
      label: t("usage.annualReport.calendar.longestStreak"),
      detail: t("usage.annualReport.calendar.streakEnd", {
        date: monthDay(longestStreakRange.endKey),
      }),
    });
  }
  if (peakDay) {
    facts.push({
      id: "peak",
      value: monthDayShort(peakDay.dateKey),
      label: t("usage.annualReport.calendar.peakLabel"),
      detail: t("usage.annualReport.calendar.tokens", {
        tokens: compact(peakDay.tokens),
      }),
    });
  }
  if (quietestMonth) {
    facts.push({
      id: "quietest",
      value: monthShort(quietestMonth.monthIndex),
      label: t("usage.annualReport.calendar.quietestMonth"),
      detail: t("usage.annualReport.calendar.quietestDays", {
        count: quietestMonth.activeDays,
      }),
    });
  }

  return (
    <ScreenLayout
      headingId={headingId}
      title={emphasize(
        t("usage.annualReport.calendar.title", {
          elapsed: report.elapsedDays,
          active: report.activeDays,
        }),
      )}
      note={t("usage.annualReport.calendar.note")}
    >
      <div className="flex h-full flex-col justify-between gap-6 pt-6 group-data-[density=compact]/report:gap-3 group-data-[density=compact]/report:pt-3">
        <div className="flex shrink-0 flex-col gap-2.5 group-data-[density=compact]/report:gap-2">
          <YearHeatmap
            heatmap={heatmap}
            showAxis
            peakDateKey={peakDay?.dateKey}
            label={[
              t("usage.annualReport.calendar.heatmapLabel", {
                year: report.year,
                count: report.activeDays,
              }),
              peakText,
            ]
              .filter(Boolean)
              .join(" ")}
          />
          <div className="flex items-center justify-between gap-6">
            <div className="flex items-center gap-2 text-[12px] font-medium text-fg-2">
              {peakText && (
                <>
                  <span
                    aria-hidden="true"
                    className="ml-[3px] h-2.5 w-2.5 rounded-[2px] outline outline-2 outline-offset-1 outline-action-hover"
                    style={{ background: "var(--heat-4)" }}
                  />
                  {peakText}
                </>
              )}
            </div>
            <HeatmapLegend
              less={t("usage.annualReport.calendar.less")}
              more={t("usage.annualReport.calendar.more")}
            />
          </div>
        </div>

        <div className="flex min-h-0 flex-1 items-stretch gap-14 group-data-[density=compact]/report:gap-8">
          <section className="flex h-full max-h-[340px] min-w-0 flex-1 flex-col gap-1 self-end">
            <h3 className="shrink-0 text-[14px] font-semibold text-fg-1 group-data-[density=compact]/report:text-[13px]">
              {t("usage.annualReport.calendar.monthlyTitle")}
            </h3>
            <ShareBarChart
              className="flex-1"
              subLabelTitle={t("usage.annualReport.calendar.activeRow")}
              label={t("usage.annualReport.calendar.monthlyLabel", {
                months: report.monthly
                  .filter((month) => !futureMonths.has(month.monthIndex))
                  .map(
                    (month) =>
                      `${monthShort(month.monthIndex)} ${monthPercent(month)}%`,
                  )
                  .join(", "),
              })}
              bars={report.monthly.map((month) => {
                const future = futureMonths.has(month.monthIndex);
                return {
                  key: month.monthIndex,
                  label: monthShort(month.monthIndex),
                  share: month.share,
                  valueText: future ? undefined : monthPercent(month),
                  subLabel: future
                    ? "–"
                    : t("usage.annualReport.calendar.daysShort", {
                        count: month.activeDays,
                      }),
                };
              })}
            />
          </section>
          <dl className="w-[356px] shrink-0 self-end border-b border-border group-data-[density=compact]/report:w-[270px]">
            {facts.map((fact) => (
              <div
                key={fact.id}
                className="grid grid-cols-[132px_minmax(0,1fr)] items-center gap-4 border-t border-border py-3 group-data-[density=compact]/report:grid-cols-[96px_minmax(0,1fr)] group-data-[density=compact]/report:gap-3 group-data-[density=compact]/report:py-2"
              >
                <dt className="order-2 flex flex-col gap-0.5 leading-[1.35]">
                  <span className="text-[14px] font-semibold text-fg-1 group-data-[density=compact]/report:text-[13px]">
                    {fact.label}
                  </span>
                  <span className="text-[13px] text-fg-2 group-data-[density=compact]/report:text-[12px]">
                    {fact.detail}
                  </span>
                </dt>
                <dd className="order-1 flex items-baseline gap-1 whitespace-nowrap text-fg-1">
                  <span className="text-[40px] font-bold leading-none tracking-[-0.02em] tabular-nums group-data-[density=compact]/report:text-[28px]">
                    {fact.value}
                  </span>
                  {fact.unit && (
                    <span className="text-[15px] font-semibold group-data-[density=compact]/report:text-[13px]">
                      {fact.unit}
                    </span>
                  )}
                </dd>
              </div>
            ))}
          </dl>
        </div>
      </div>
    </ScreenLayout>
  );
}
