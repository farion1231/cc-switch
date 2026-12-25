import type { CSSProperties } from "react";
import { cn } from "@/lib/utils";
import type { QuotaDisplay, QuotaTone } from "./quotaRules";
import { isOverPace, type QuotaPace } from "./quotaPace";

export interface QuotaMeterProps {
  /** 填充条宽度百分比（0–100） */
  percent: number;
  /** 填充条基础色 class */
  fillClassName: string;
  /** 轨道底色 class */
  trackClassName?: string;
  /** 外层容器 class（负责宽度与布局） */
  className?: string;
  /** 时间进度基准线；为空时不显示闸刀 */
  pace?: QuotaPace | null;
  /** 进度条表示已用还是剩余 */
  display?: QuotaDisplay;
  /** 额度本身的告警级别（warning 时不再额外叠加同色超速橙段，但保留极快红段；danger 时不再叠加） */
  tone?: QuotaTone;
  /** 视觉变体：主界面卡片底色 vs 托盘毛玻璃底色 */
  variant?: "main" | "tray";
  /** 传入时启用无障碍 meter 角色 */
  ariaLabel?: string;
  /** 悬停说明 */
  title?: string;
}

/**
 * 额度进度条 + 时间进度基准线（闸刀）：
 * - 轨道保持 4px 圆角胶囊与唯一子 span（兼容既有结构与测试），外层提供 10px 垂直空间容纳突出刻度线；
 * - 「已用」模式未超速时，在 0%..闸刀 区间铺淡底纹，直观展示距离当前时间线还剩多少可用空间；
 * - 「已用」模式超速时，闸刀与超出闸刀的那一段填充条分级着色：偏快标琥珀橙、极快（≥20%）标警戒红；
 * - 「剩余」模式超速（剩余条缩至闸刀左侧）时，在缺口区间铺柔和琥珀/警戒红底纹并点亮同色闸刀。
 */
export function QuotaMeter({
  percent,
  fillClassName,
  trackClassName = "bg-chart-grid",
  className,
  pace = null,
  display = "left",
  tone = "normal",
  variant = "main",
  ariaLabel,
  title,
}: QuotaMeterProps) {
  const clampedPercent = Number.isFinite(percent)
    ? Math.max(0, Math.min(100, percent))
    : 0;
  // 留出 1% 边距避免 2px 闸刀在极小/极大进度时探出轨道两端
  // 周期还没开始时没有时间基准，不画闸刀
  const markerPos =
    pace && !pace.notStarted
      ? Math.max(1, Math.min(99, pace.markerPercent))
      : null;
  const overPace = pace ? isOverPace(pace.status) : false;
  const isFast = pace?.status === "fast";

  let trackStyle: CSSProperties | undefined;
  if (markerPos != null) {
    if (display === "used" && !overPace) {
      trackStyle = {
        backgroundImage: `linear-gradient(to right, var(--quota-pace-track) 0%, var(--quota-pace-track) ${markerPos}%, transparent ${markerPos}%)`,
      };
    } else if (display === "left" && overPace) {
      const deficitVar = isFast
        ? "var(--quota-pace-fast-deficit)"
        : "var(--quota-pace-deficit)";
      trackStyle = {
        backgroundImage: `linear-gradient(to right, ${deficitVar} 0%, ${deficitVar} ${markerPos}%, transparent ${markerPos}%)`,
      };
    }
  }

  let fillStyle: CSSProperties = { width: `${clampedPercent}%` };
  if (
    markerPos != null &&
    display === "used" &&
    overPace &&
    tone !== "danger" &&
    (isFast || tone !== "warning") &&
    clampedPercent > markerPos
  ) {
    const cut = (markerPos / clampedPercent) * 100;
    const overVar = isFast
      ? "var(--quota-pace-fast)"
      : "var(--quota-pace-over)";
    fillStyle = {
      ...fillStyle,
      backgroundImage: `linear-gradient(to right, transparent ${cut}%, ${overVar} ${cut}%)`,
    };
  }

  const meterA11y = ariaLabel
    ? {
        role: "meter" as const,
        "aria-label": ariaLabel,
        "aria-valuemin": 0,
        "aria-valuemax": 100,
        "aria-valuenow": Math.round(clampedPercent),
      }
    : undefined;

  return (
    <span
      {...meterA11y}
      title={title}
      className={cn("relative flex h-2.5 items-center", className)}
    >
      <span
        className={cn(
          "relative block h-1 w-full overflow-hidden rounded-full",
          trackClassName,
        )}
        style={trackStyle}
      >
        <span
          className={cn("block h-full rounded-full", fillClassName)}
          style={fillStyle}
        />
      </span>
      {pace && markerPos != null && (
        <span
          aria-hidden
          data-pace-marker={pace.status}
          className={cn(
            "pointer-events-none absolute top-1/2 h-2.5 w-[2px] -translate-x-1/2 -translate-y-1/2 rounded-full",
            isFast
              ? "bg-red-500 dark:bg-red-400"
              : overPace
                ? "bg-amber-500 dark:bg-amber-400"
                : "bg-foreground/75",
            variant === "tray"
              ? "shadow-[0_0_0_1px_rgba(246,246,248,0.65)] dark:shadow-[0_0_0_1px_rgba(24,24,27,0.75)]"
              : "shadow-[0_0_0_1px_var(--bg-card)]",
          )}
          style={{ left: `${markerPos}%` }}
        />
      )}
    </span>
  );
}
