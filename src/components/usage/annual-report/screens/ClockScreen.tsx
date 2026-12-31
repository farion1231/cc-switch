import { Moon } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { AnnualReportData } from "../annualReportTypes";
import { ScreenLayout } from "./shared/ScreenLayout";
import { ShareBarChart } from "./shared/ShareBarChart";
import { useAnnualFormat } from "./shared/useAnnualFormat";

/** 标题里的钟点：中文只给「晚上 10」，「点」在文案里；其余语言用当地写法 */
function spokenHour(locale: string, hour: number): string {
  const at = new Date(2026, 0, 5, hour);
  if (locale.startsWith("zh")) {
    const period = new Intl.DateTimeFormat(locale, {
      hour: "numeric",
      hour12: true,
      dayPeriod: "long",
    })
      .formatToParts(at)
      .find((part) => part.type === "dayPeriod")?.value;
    const clock = hour > 12 ? hour - 12 : hour;
    return period ? `${period} ${clock}` : String(hour);
  }
  const text = new Intl.DateTimeFormat(locale, { hour: "numeric" }).format(at);
  return /^\d+$/.test(text) ? `${hour}:00` : text;
}

interface ClockScreenProps {
  report: AnnualReportData;
  headingId: string;
}

export function ClockScreen({ report, headingId }: ClockScreenProps) {
  const { t } = useTranslation();
  const { locale, percent, fullDate, weekdayLong } = useAnnualFormat();
  const { hours, peakWeekday, weekendShare } = report;
  // 没有小时数据时外壳不登记这一屏
  if (!hours) return null;

  const night = percent(hours.nightShare, 1);
  const stats = [
    {
      label: t("usage.annualReport.clock.night"),
      value: night,
      hint: t("usage.annualReport.clock.nightHint"),
    },
    {
      label: t("usage.annualReport.clock.weekend"),
      value: percent(weekendShare, 1),
      hint: t("usage.annualReport.clock.weekendHint"),
    },
    ...(peakWeekday
      ? [
          {
            label: t("usage.annualReport.clock.weekday"),
            value: weekdayLong(peakWeekday.weekdayIndex),
            hint: t("usage.annualReport.clock.weekdayHint", {
              share: percent(peakWeekday.share, 1),
            }),
          },
        ]
      : []),
  ];

  return (
    <ScreenLayout
      headingId={headingId}
      title={t("usage.annualReport.clock.title", {
        time: spokenHour(locale, hours.busiest.hour),
      })}
      note={t("usage.annualReport.clock.note", { date: fullDate(hours.from) })}
    >
      <div className="flex h-full flex-col gap-7 pt-7 group-data-[density=compact]/report:flex-row group-data-[density=compact]/report:gap-6 group-data-[density=compact]/report:pt-4">
        <div className="min-h-0 min-w-0 flex-1">
          <ShareBarChart
            label={t("usage.annualReport.clock.chartLabel", {
              hour: hours.busiest.hour,
              share: night,
            })}
            bars={hours.points.map((point) => ({
              key: point.hour,
              label: String(point.hour),
              share: point.share,
            }))}
            highlight={{
              index: hours.busiest.hour,
              text: t("usage.annualReport.clock.peakTag", {
                hour: hours.busiest.hour,
              }),
            }}
            band={{
              from: 0,
              to: 5,
              label: (
                <>
                  <Moon className="h-4 w-4 shrink-0" />
                  <span>
                    <span className="group-data-[density=compact]/report:hidden">
                      {t("usage.annualReport.clock.night")} ·{" "}
                    </span>
                    {night}
                  </span>
                </>
              ),
            }}
          />
        </div>
        <dl className="grid shrink-0 auto-cols-fr grid-flow-col gap-6 group-data-[density=compact]/report:w-[212px] group-data-[density=compact]/report:grid-flow-row group-data-[density=compact]/report:content-between group-data-[density=compact]/report:gap-3">
          {stats.map((stat) => (
            <div
              key={stat.label}
              className="flex min-w-0 flex-col gap-1 border-l border-border pl-6 text-[14px] leading-[1.4] text-fg-2 first:border-l-0 first:pl-0 group-data-[density=compact]/report:border-l-0 group-data-[density=compact]/report:border-t group-data-[density=compact]/report:pl-0 group-data-[density=compact]/report:pt-3 group-data-[density=compact]/report:text-[12px]"
            >
              <dt>{stat.label}</dt>
              <dd className="whitespace-nowrap text-[44px] font-bold leading-[1.05] tracking-[-0.02em] tabular-nums text-fg-1 group-data-[density=compact]/report:text-[28px]">
                {stat.value}
              </dd>
              <dd>{stat.hint}</dd>
            </div>
          ))}
        </dl>
      </div>
    </ScreenLayout>
  );
}
