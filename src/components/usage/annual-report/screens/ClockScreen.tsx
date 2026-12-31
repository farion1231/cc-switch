import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import type { AnnualHours, AnnualReportData } from "../annualReportTypes";
import { ScreenLayout } from "./shared/ScreenLayout";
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

/** 深夜是 0–5 点，不含 5 点 */
const isNight = (hour: number) => hour < 5;
const NIGHT_BAR = "bg-[var(--ar-red)] dark:bg-[var(--ar-yellow)]";
const REST_BAR = "bg-[var(--ar-blue)]";

function HourBars({ hours, label }: { hours: AnnualHours; label: string }) {
  const { t } = useTranslation();
  const { busiest, points } = hours;
  const ticks = [0, 6, 12, 18, busiest.hour];
  const columns =
    "grid grid-cols-[repeat(24,minmax(0,1fr))] gap-1.5 group-data-[density=compact]/report:gap-[5px]";
  const legend = [
    { color: NIGHT_BAR, text: t("usage.annualReport.clock.night") },
    { color: REST_BAR, text: t("usage.annualReport.clock.rest") },
  ];

  return (
    <div className="flex min-w-0 flex-1 flex-col gap-2.5 group-data-[density=compact]/report:gap-2">
      <div
        role="img"
        aria-label={label}
        className={cn(
          columns,
          "min-h-0 flex-1 items-end border-b-2 border-[var(--ar-ink)]",
        )}
      >
        {points.map(({ hour, share }) => (
          <div
            key={hour}
            className={cn(
              isNight(hour) ? NIGHT_BAR : REST_BAR,
              // 有用量就留一条线，不缩成空白
              share > 0 && "min-h-0.5",
            )}
            style={{ height: `${(share / busiest.share) * 100}%` }}
          />
        ))}
      </div>
      <div
        aria-hidden="true"
        className={cn(columns, "font-mono text-[13px] leading-[17px]")}
      >
        {points.map(({ hour }) => (
          <span key={hour} className="flex justify-center whitespace-nowrap">
            {ticks.includes(hour) && hour}
          </span>
        ))}
      </div>
      <div className="flex flex-wrap gap-x-7 gap-y-1 text-[14px] leading-5 group-data-[density=compact]/report:gap-x-6 group-data-[density=compact]/report:text-[13px]">
        {legend.map(({ color, text }) => (
          <span key={text} className="flex items-center gap-2">
            <span aria-hidden="true" className={cn("h-3.5 w-3.5", color)} />
            {text}
          </span>
        ))}
      </div>
    </div>
  );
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

  const { busiest } = hours;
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
        time: spokenHour(locale, busiest.hour),
        share: percent(busiest.share, 1),
      })}
      note={t("usage.annualReport.clock.note", { date: fullDate(hours.from) })}
    >
      {/* 宽版限高：750 高时柱图是设计稿的 336，窗口更高时跟着长 */}
      <div className="flex h-full max-h-[calc(421px+max(0px,min(100vh,900px)-750px))] gap-14 pt-7 group-data-[density=compact]/report:max-h-none group-data-[density=compact]/report:gap-8 group-data-[density=compact]/report:pt-4">
        <HourBars
          hours={hours}
          label={t("usage.annualReport.clock.chartLabel", {
            hour: busiest.hour,
            share: night,
          })}
        />
        <dl className="flex w-[280px] shrink-0 flex-col justify-end gap-[18px] group-data-[density=compact]/report:w-[204px] group-data-[density=compact]/report:justify-between group-data-[density=compact]/report:gap-3">
          {stats.map((stat) => (
            <div
              key={stat.label}
              className="flex flex-col gap-0.5 border-t border-[var(--ar-rule)] pt-3.5 text-[14px] leading-[1.4] group-data-[density=compact]/report:gap-px group-data-[density=compact]/report:pt-2.5 group-data-[density=compact]/report:text-[13px]"
            >
              <dt>{stat.label}</dt>
              <dd className="text-[30px] font-bold leading-[1.25] group-data-[density=compact]/report:text-[26px] group-data-[density=compact]/report:leading-[1.3]">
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
