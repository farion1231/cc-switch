import type { ReactNode } from "react";
import { cn } from "@/lib/utils";
import { useAnnualFormat } from "./useAnnualFormat";

const TICK_STEPS = [0.005, 0.01, 0.02, 0.03, 0.05, 0.1, 0.2, 0.25, 0.5];

/** 从 0 起最多三格，步长取整；最后一个刻度不小于最高的柱子 */
export function shareTicks(max: number): number[] {
  const step = TICK_STEPS.find((size) => size * 3 >= max) ?? 0.5;
  const count = Math.max(1, Math.ceil(max / step - 1e-9));
  return Array.from({ length: count + 1 }, (_, i) => i * step);
}

export interface ShareBar {
  key: string | number;
  /** 横轴文字 */
  label: string;
  /** 0..1 */
  share: number;
  /** 柱顶的数字，不传就不写 */
  valueText?: string;
  /** 横轴下第二行 */
  subLabel?: string;
}

interface ShareBarChartProps {
  /** 读屏用的整句说明；图内文字不进无障碍树 */
  label: string;
  bars: ShareBar[];
  /** 第二行横轴文字的行名 */
  subLabelTitle?: string;
  /** 在这一根上方挂一个标签 */
  highlight?: { index: number; text: string };
  /** 给连续几根铺底色并在左上角写说明：from 含，to 不含 */
  band?: { from: number; to: number; label: ReactNode };
  className?: string;
}

/** 占比柱图。高度占满容器（容器要有确定的高度），柱子数量不限 */
export function ShareBarChart({
  label,
  bars,
  subLabelTitle,
  highlight,
  band,
  className,
}: ShareBarChartProps) {
  const { percent } = useAnnualFormat();
  const ticks = shareTicks(Math.max(0, ...bars.map((bar) => bar.share)));
  const top = ticks[ticks.length - 1];
  const at = (share: number) => `${(share / top) * 100}%`;
  const slot = 100 / Math.max(1, bars.length);

  // 图上方留给柱顶数字、标签、底色说明的空间；标签落在底色段里时要和说明错开
  const hasValues = bars.some((bar) => bar.valueText);
  const highlightInBand =
    band != null &&
    highlight != null &&
    highlight.index < band.to + 2 &&
    highlight.index >= band.from;
  const headroom =
    (band ? 40 : 0) +
    (highlight && (!band || highlightInBand) ? 34 : 0) +
    (hasValues && !band && !highlight ? 18 : 0);

  return (
    <div
      role="img"
      aria-label={label}
      className={cn(
        "relative grid h-full min-h-0 grid-cols-[max-content_minmax(0,1fr)] grid-rows-[minmax(0,1fr)_auto] gap-x-2.5 text-[12px] leading-none tabular-nums text-fg-3 group-data-[density=compact]/report:text-[11px]",
        className,
      )}
    >
      {band && (
        <div className="relative col-start-2 row-span-2 row-start-1">
          <div
            className="absolute inset-y-0 rounded-md border-t-2 border-fg-1 bg-subtle"
            style={{
              left: `${band.from * slot}%`,
              width: `${(band.to - band.from) * slot}%`,
            }}
          >
            <div className="flex items-center gap-1.5 whitespace-nowrap px-3 pt-3 text-[13px] font-semibold leading-4 text-fg-1 group-data-[density=compact]/report:px-2 group-data-[density=compact]/report:text-[12px]">
              {band.label}
            </div>
          </div>
        </div>
      )}

      <div
        className="col-start-1 row-start-1 flex min-h-0 flex-col"
        style={{ paddingTop: headroom }}
      >
        <div className="relative min-h-0 flex-1">
          {/* 撑开列宽 */}
          <span className="invisible">{percent(top, 1)}</span>
          {ticks.map((tick) => (
            <span
              key={tick}
              className="absolute right-0 translate-y-1/2"
              style={{ bottom: at(tick) }}
            >
              {percent(tick, 1)}
            </span>
          ))}
        </div>
      </div>

      <div
        className="relative col-start-2 row-start-1 flex min-h-0 flex-col"
        style={{ paddingTop: headroom }}
      >
        <div className="relative min-h-0 flex-1">
          {ticks.map((tick) => (
            <span
              key={tick}
              className={cn(
                "absolute inset-x-0 h-px",
                tick === 0 ? "bg-border-strong" : "bg-chart-grid",
              )}
              style={{ bottom: at(tick) }}
            />
          ))}
          {bars.map((bar, index) => (
            <div
              key={bar.key}
              className="absolute inset-y-0 flex justify-center"
              style={{ left: `${index * slot}%`, width: `${slot}%` }}
            >
              <span
                className="absolute bottom-0 w-[70%] max-w-9 rounded-t-[3px] bg-chart-usage"
                style={{
                  height: at(bar.share),
                  minHeight: bar.share > 0 ? 2 : 0,
                }}
              />
              {bar.valueText && (
                <span
                  className="absolute whitespace-nowrap pb-[5px] text-fg-2"
                  style={{ bottom: at(bar.share) }}
                >
                  {bar.valueText}
                </span>
              )}
            </div>
          ))}
          {highlight && bars[highlight.index] && (
            <span
              className="absolute mb-[5px] whitespace-nowrap rounded-control bg-action px-2.5 py-1.5 text-[13px] font-semibold leading-4 text-fg-1 dark:text-inverse-fg group-data-[density=compact]/report:text-[12px]"
              style={{
                bottom: at(bars[highlight.index].share),
                // 靠边的柱子贴边放，标签不会伸出图外
                ...(highlight.index * slot < 15
                  ? { left: `${highlight.index * slot}%` }
                  : (highlight.index + 1) * slot > 85
                    ? { right: `${100 - (highlight.index + 1) * slot}%` }
                    : {
                        left: `${(highlight.index + 0.5) * slot}%`,
                        transform: "translateX(-50%)",
                      }),
              }}
            >
              {highlight.text}
            </span>
          )}
        </div>
      </div>

      <div className="relative col-start-2 row-start-2 flex pb-2 pt-2">
        {bars.map((bar) => (
          <div
            key={bar.key}
            className="flex min-w-0 flex-1 flex-col items-center gap-2 whitespace-nowrap"
          >
            <span>{bar.label}</span>
            {bar.subLabel && <span className="text-fg-2">{bar.subLabel}</span>}
          </div>
        ))}
      </div>
      {subLabelTitle && (
        <span className="col-start-1 row-start-2 self-end pb-2 text-end">
          {subLabelTitle}
        </span>
      )}
    </div>
  );
}
