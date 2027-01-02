import { useRef, useState, type MouseEvent } from "react";
import { useTranslation } from "react-i18next";
import type { AnnualDayCell } from "../../annualReportTypes";
import { useAnnualFormat } from "./useAnnualFormat";

const CELL_WIDTH = 26;
const ROW_HEIGHT = 34;
const LEFT = 48;
const TOP = 28;
const WIDTH = LEFT + CELL_WIDTH * 31 + 2;
const HEIGHT = TOP + ROW_HEIGHT * 12;
const LABELED_DAYS = [1, 5, 10, 15, 20, 25, 31];
/** 深夜不到巅峰日的这个比例就不画，太小看不出来 */
const MIN_NIGHT_RATIO = 0.004;

/** 小窗口整张图缩小，字要放大才不会小于 13px */
const AXIS_TEXT =
  "fill-[var(--ar-muted)] font-mono text-[13px] group-data-[density=compact]/report:text-[16.4px]";

interface DayDot {
  day: AnnualDayCell;
  x: number;
  y: number;
  /** null = 这天没有记录 */
  radius: number | null;
  nightRadius: number | null;
}

interface YearDotsProps {
  days: AnnualDayCell[];
  /** 整张图的说明；每一天的日期和数字另外能逐个读到 */
  label: string;
  /** 圈出的那天（YYYY-MM-DD） */
  peakDateKey?: string | null;
  className?: string;
}

/**
 * 全年点图：一行一个月，一格一天，点的面积对应用量（半径加一点底数，用得很少的日子也看得见）。
 * 有小时数据的日子，0–5 点的部分另画成叠上的蓝点。没到的日子不画。
 */
export function YearDots({
  days,
  label,
  peakDateKey,
  className,
}: YearDotsProps) {
  const { t } = useTranslation();
  const { compact, monthDay, monthShort } = useAnnualFormat();
  const wrapperRef = useRef<HTMLDivElement>(null);
  const [hover, setHover] = useState<{
    day: AnnualDayCell;
    x: number;
    y: number;
    /** 0..1，横向在图里的位置 */
    ratio: number;
  } | null>(null);

  const peakTokens = Math.max(1, ...days.map((day) => day.tokens));
  const dots = days
    .filter((day) => !day.future)
    .map((day): DayDot => {
      const night = (day.nightTokens ?? 0) / peakTokens;
      const rest = Math.max(0, day.tokens / peakTokens - night);
      return {
        day,
        x: LEFT + (Number(day.dateKey.slice(8)) - 0.5) * CELL_WIDTH,
        y: TOP + (day.monthIndex + 0.5) * ROW_HEIGHT,
        radius:
          day.tokens > 0 || day.requests > 0 ? 2 + 10 * Math.sqrt(rest) : null,
        nightRadius:
          night > MIN_NIGHT_RATIO ? 1.5 + 10 * Math.sqrt(night) : null,
      };
    });
  const nights = dots.filter((dot) => dot.nightRadius !== null);
  const peak = dots.find((dot) => dot.day.dateKey === peakDateKey);

  const describe = (day: AnnualDayCell): string[] => {
    const date = monthDay(day.dateKey);
    if (day.tokens <= 0 && day.requests <= 0) {
      return [t("usage.annualReport.calendar.dayEmpty", { date })];
    }
    const lines = [
      t("usage.annualReport.calendar.dayTokens", {
        date,
        tokens: compact(day.tokens),
      }),
    ];
    if (day.nightTokens) {
      lines.push(
        t("usage.annualReport.calendar.dayNight", {
          tokens: compact(day.nightTokens),
        }),
      );
    }
    return lines;
  };

  const showTip = (day: AnnualDayCell, event: MouseEvent<SVGRectElement>) => {
    const box = wrapperRef.current?.getBoundingClientRect();
    if (!box) return;
    const cell = event.currentTarget.getBoundingClientRect();
    const x = cell.left + cell.width / 2 - box.left;
    setHover({ day, x, y: cell.top - box.top, ratio: x / box.width });
  };

  return (
    <div ref={wrapperRef} className={`relative ${className ?? ""}`}>
      <svg
        role="group"
        aria-label={label}
        viewBox={`0 0 ${WIDTH} ${HEIGHT}`}
        preserveAspectRatio="xMinYMin meet"
        className="h-full w-full overflow-visible"
        onMouseLeave={() => setHover(null)}
      >
        <g aria-hidden="true">
          {Array.from({ length: 12 }, (_, month) => (
            <text
              key={month}
              x="0"
              y={TOP + (month + 0.5) * ROW_HEIGHT + 5}
              className={AXIS_TEXT}
            >
              {/* 有的语言缩写带句点，去掉才不碰到 1 号的点 */}
              {monthShort(month).replace(/\.$/, "")}
            </text>
          ))}
          {LABELED_DAYS.map((day) => (
            <text
              key={day}
              x={LEFT + (day - 0.5) * CELL_WIDTH}
              y="14"
              textAnchor="middle"
              className={AXIS_TEXT}
            >
              {day}
            </text>
          ))}
          {dots.map(({ day, x, y, radius }) =>
            radius === null ? (
              <circle
                key={day.dateKey}
                cx={x}
                cy={y}
                r="1.2"
                className="fill-[var(--ar-ink)] opacity-40 dark:opacity-50"
              />
            ) : (
              <circle
                key={day.dateKey}
                data-usage={day.dateKey}
                cx={x}
                cy={y}
                r={radius}
                className="fill-[var(--ar-red)]"
              />
            ),
          )}
          {/* 深色下叠色变浅，用底色描一圈才和红点分得开 */}
          {nights.map(({ day, x, y, nightRadius }) => (
            <circle
              key={day.dateKey}
              cx={x + 2.5}
              cy={y + 2.5}
              r={nightRadius! + 0.5}
              className="hidden fill-none stroke-[var(--ar-paper)] dark:inline"
            />
          ))}
          {nights.map(({ day, x, y, nightRadius }) => (
            <circle
              key={day.dateKey}
              data-night={day.dateKey}
              cx={x + 2.5}
              cy={y + 2.5}
              r={nightRadius!}
              className="fill-[var(--ar-blue)] mix-blend-multiply dark:mix-blend-screen"
            />
          ))}
          {peak && (
            <circle
              data-peak={peak.day.dateKey}
              cx={peak.x}
              cy={peak.y}
              r="16"
              strokeWidth="2"
              className="fill-none stroke-[var(--ar-ink)]"
            />
          )}
        </g>
        {/* 悬停区；有记录的日子同时给读屏念 */}
        {dots.map(({ day, x, y, radius }) => (
          <rect
            key={day.dateKey}
            x={x - CELL_WIDTH / 2}
            y={y - ROW_HEIGHT / 2}
            width={CELL_WIDTH}
            height={ROW_HEIGHT}
            fill="transparent"
            {...(radius === null
              ? { "aria-hidden": true }
              : { role: "img", "aria-label": describe(day).join(" ") })}
            data-day={day.dateKey}
            onMouseEnter={(event) => showTip(day, event)}
          />
        ))}
      </svg>
      {hover && (
        <div
          role="tooltip"
          className="pointer-events-none absolute z-10 whitespace-nowrap bg-[var(--ar-ink)] px-3 py-2 text-[13px] leading-[1.5] text-[color:var(--ar-paper)]"
          style={{
            left: hover.x,
            top: hover.y,
            // 靠边时往里收
            transform: `translate(${hover.ratio < 0.2 ? "-15%" : hover.ratio > 0.8 ? "-85%" : "-50%"}, -100%)`,
          }}
        >
          {describe(hover.day).map((line, index) => (
            <div key={index} className={index === 0 ? "font-bold" : undefined}>
              {line}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
