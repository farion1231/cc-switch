import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

/** 系统字体粗体下一个字符约占多少 em（已算上收紧的字距） */
function widthInEm(text: string): number {
  return [...text].reduce(
    (sum, char) => sum + (/[.,'\s]/.test(char) ? 0.26 : 0.6),
    0,
  );
}

interface HeroNumberProps {
  /** 只放数字；单位放 children */
  value: string;
  /** 单位等跟在数字后面的小字 */
  children?: ReactNode;
  /** 用 --hero-size（最大字号）和 --hero-width（数字最多多宽）定大小 */
  className?: string;
}

/** 屏上最大的那个橙色数字：位数多时自动缩小，不会伸出 --hero-width */
export function HeroNumber({ value, children, className }: HeroNumberProps) {
  return (
    <div className={cn("flex items-baseline whitespace-nowrap", className)}>
      <span
        className="-ml-[0.03em] font-extrabold leading-[0.8] tracking-[-0.045em] text-action-hover dark:text-action-text"
        style={{
          fontSize: `min(var(--hero-size), calc(var(--hero-width) / ${widthInEm(value)}))`,
        }}
      >
        {value}
      </span>
      {children}
    </div>
  );
}
