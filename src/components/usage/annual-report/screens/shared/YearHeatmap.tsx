import { cn } from "@/lib/utils";
import type { AnnualDayCell, AnnualHeatmap } from "../../annualReportTypes";
import { useAnnualFormat } from "./useAnnualFormat";

const LEVEL_COLOR: Record<AnnualDayCell["level"], string> = {
  0: "var(--bg-subtle)",
  1: "var(--heat-1)",
  2: "var(--heat-2)",
  3: "var(--heat-3)",
  4: "var(--heat-4)",
};

/** 只标一、三、五、日四行 */
const LABELED_WEEKDAYS = [0, 2, 4, 6];

interface YearHeatmapProps {
  heatmap: AnnualHeatmap;
  /** 读屏用的整句说明；格子本身不进无障碍树 */
  label: string;
  /** 画出月份和星期 */
  showAxis?: boolean;
  /** 圈出的那天（YYYY-MM-DD） */
  peakDateKey?: string | null;
  className?: string;
}

/** 全年热力图：一列一周，一格一天。宽度占满容器，格子保持正方形 */
export function YearHeatmap({
  heatmap,
  label,
  showAxis = false,
  peakDateKey,
  className,
}: YearHeatmapProps) {
  const { monthShort, weekdayShort } = useAnnualFormat();
  const firstColumn = showAxis ? 2 : 1;
  const firstRow = showAxis ? 2 : 1;

  return (
    <div
      role="img"
      aria-label={label}
      className={cn(
        "grid w-full items-center",
        showAxis ? "gap-[3px]" : "gap-[2px]",
        className,
      )}
      style={{
        gridTemplateColumns: `${showAxis ? "max-content " : ""}repeat(${heatmap.weekCount}, minmax(0, 1fr))`,
      }}
    >
      {showAxis &&
        heatmap.monthStarts.map((month) => (
          <span
            key={month.monthIndex}
            className="h-4 w-0 whitespace-nowrap text-[12px] font-medium leading-4 text-fg-3 group-data-[density=compact]/report:text-[11px]"
            style={{ gridRow: 1, gridColumn: month.weekIndex + firstColumn }}
          >
            {monthShort(month.monthIndex)}
          </span>
        ))}
      {showAxis &&
        LABELED_WEEKDAYS.map((weekday) => (
          <span
            key={weekday}
            className="h-0 pr-2 text-[12px] font-medium leading-[0] text-fg-3 group-data-[density=compact]/report:text-[11px]"
            style={{ gridRow: weekday + firstRow, gridColumn: 1 }}
          >
            {weekdayShort(weekday)}
          </span>
        ))}
      {heatmap.days.map((day) => (
        <span
          key={day.dateKey}
          data-level={day.level}
          className={cn(
            "aspect-square w-full",
            showAxis ? "rounded-[3px]" : "rounded-[2px]",
            day.dateKey === peakDateKey &&
              "outline outline-2 outline-offset-1 outline-action-hover",
          )}
          style={{
            gridRow: day.weekdayIndex + firstRow,
            gridColumn: day.weekIndex + firstColumn,
            background: LEVEL_COLOR[day.level],
          }}
        />
      ))}
    </div>
  );
}

/** 「少 □□□□□ 多」 */
export function HeatmapLegend({ less, more }: { less: string; more: string }) {
  return (
    <div
      aria-hidden="true"
      className="flex shrink-0 items-center gap-1.5 text-[12px] font-medium text-fg-3"
    >
      {less}
      {Object.values(LEVEL_COLOR).map((color) => (
        <span
          key={color}
          className="h-2.5 w-2.5 rounded-[2px]"
          style={{ background: color }}
        />
      ))}
      {more}
    </div>
  );
}
