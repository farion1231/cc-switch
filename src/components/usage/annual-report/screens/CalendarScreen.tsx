import { useTranslation } from "react-i18next";
import type { AnnualReportData } from "../annualReportTypes";
import { ScreenLayout } from "./shared/ScreenLayout";
import { useAnnualFormat } from "./shared/useAnnualFormat";
import { YearDots } from "./shared/YearDots";

interface CalendarScreenProps {
  report: AnnualReportData;
  headingId: string;
}

export function CalendarScreen({ report, headingId }: CalendarScreenProps) {
  const { t } = useTranslation();
  const { int, compact, monthDay, monthDayMedium, monthShort, fullDate } =
    useAnnualFormat();
  const { peakDay, longestStreakRange, peakMonth, heatmap } = report;
  // 全年没有深夜用量时，红点就是当天总量，不提深夜
  const hasNight = heatmap.days.some((day) => day.nightTokens);

  const facts: { id: string; label: string; value: string; detail: string }[] =
    [];
  if (longestStreakRange) {
    facts.push({
      id: "streak",
      label: t("usage.annualReport.calendar.longestStreak"),
      value: `${int(longestStreakRange.days)} ${t("usage.annualReport.calendar.daysUnit")}`,
      // 只连了一天时起止是同一天，写一个日期就够
      detail:
        longestStreakRange.startKey === longestStreakRange.endKey
          ? monthDay(longestStreakRange.endKey)
          : t("usage.annualReport.calendar.streakRange", {
              start: monthDay(longestStreakRange.startKey),
              end: monthDay(longestStreakRange.endKey),
            }),
    });
  }
  if (peakDay) {
    facts.push({
      id: "peak",
      label: t("usage.annualReport.calendar.peakLabel"),
      value: monthDayMedium(peakDay.dateKey),
      detail: t("usage.annualReport.calendar.spent", {
        tokens: compact(peakDay.tokens),
      }),
    });
  }
  if (peakMonth) {
    facts.push({
      id: "busiest",
      label: t("usage.annualReport.calendar.busiestMonth"),
      value: monthShort(peakMonth.monthIndex),
      detail: t("usage.annualReport.calendar.spent", {
        tokens: compact(peakMonth.tokens),
      }),
    });
  }

  return (
    <ScreenLayout
      headingId={headingId}
      title={t("usage.annualReport.calendar.title", {
        elapsed: report.elapsedDays,
        active: report.activeDays,
      })}
      note={
        hasNight && heatmap.hourlyFrom
          ? t("usage.annualReport.calendar.noteNight", {
              date: fullDate(heatmap.hourlyFrom),
            })
          : t("usage.annualReport.calendar.note")
      }
    >
      <div className="flex h-full flex-col gap-3.5 pt-3.5 group-data-[density=compact]/report:gap-2.5 group-data-[density=compact]/report:pt-2.5">
        <div className="flex min-h-0 flex-1 gap-10 group-data-[density=compact]/report:gap-5">
          <YearDots
            days={heatmap.days}
            peakDateKey={peakDay?.dateKey}
            label={t("usage.annualReport.calendar.yearLabel", {
              year: report.year,
              count: report.activeDays,
            })}
            className="min-h-0 min-w-0 flex-1"
          />
          <dl className="flex w-[208px] shrink-0 flex-col gap-[26px] pt-6 text-[14px] leading-[1.4] text-[color:var(--ar-muted)] group-data-[density=compact]/report:w-[146px] group-data-[density=compact]/report:gap-6 group-data-[density=compact]/report:pt-5 group-data-[density=compact]/report:text-[13px]">
            {facts.map((fact) => (
              <div
                key={fact.id}
                className="flex flex-col gap-0.5 border-t border-[var(--ar-rule)] pt-3.5 group-data-[density=compact]/report:gap-px group-data-[density=compact]/report:pt-2.5"
              >
                <dt>{fact.label}</dt>
                <dd className="text-[30px] font-bold leading-[1.25] text-[color:var(--ar-ink)] group-data-[density=compact]/report:text-[26px] group-data-[density=compact]/report:leading-[1.3]">
                  {fact.value}
                </dd>
                <dd>{fact.detail}</dd>
              </div>
            ))}
          </dl>
        </div>
        <ul className="flex shrink-0 flex-wrap items-center gap-x-7 gap-y-1 text-[14px] leading-[18px] group-data-[density=compact]/report:gap-x-[22px] group-data-[density=compact]/report:text-[13px]">
          <li className="flex items-center gap-2">
            <span
              aria-hidden="true"
              className="h-3.5 w-3.5 rounded-full bg-[var(--ar-red)]"
            />
            {t(
              hasNight
                ? "usage.annualReport.calendar.daytime"
                : "usage.annualReport.calendar.wholeDay",
            )}
          </li>
          {hasNight && (
            <li className="flex items-center gap-2">
              <span aria-hidden="true" className="relative h-[18px] w-[18px]">
                <span className="absolute left-0 top-0 h-3.5 w-3.5 rounded-full bg-[var(--ar-red)]" />
                <span className="absolute bottom-0 right-0 hidden h-2.5 w-2.5 rounded-full shadow-[0_0_0_1px_var(--ar-paper)] dark:block" />
                <span className="absolute bottom-0 right-0 h-2.5 w-2.5 rounded-full bg-[var(--ar-blue)] mix-blend-multiply dark:mix-blend-screen" />
              </span>
              {t("usage.annualReport.calendar.night")}
            </li>
          )}
          <li className="flex items-center gap-2">
            <span
              aria-hidden="true"
              className="h-1 w-1 rounded-full bg-[var(--ar-ink)] opacity-40 dark:opacity-50"
            />
            {t("usage.annualReport.calendar.noRecord")}
          </li>
          <li className="text-[color:var(--ar-muted)]">
            {t("usage.annualReport.calendar.sizeHint")}
          </li>
        </ul>
      </div>
    </ScreenLayout>
  );
}
