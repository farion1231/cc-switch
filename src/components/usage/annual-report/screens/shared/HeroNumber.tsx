import {
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";
import { cn } from "@/lib/utils";

interface HeroNumberProps {
  /** 只放数字；单位放 children */
  value: string;
  /** 单位等跟在数字后面的小字，颜色跟随数字 */
  children?: ReactNode;
  /** 用 --hero-size（最大字号）和 --hero-width（数字最多多宽）定大小 */
  className?: string;
}

/**
 * 屏上最大的那个数字。--ar-display 在各平台落到不同的窄体，宽窄不一，
 * 所以量出实际字宽，再缩到不超过 --hero-width。
 */
export function HeroNumber({ value, children, className }: HeroNumberProps) {
  const ref = useRef<HTMLSpanElement>(null);
  // 量之前按窄体数字的大致宽度估；在绘制前就会换成实际宽度
  const [widthInEm, setWidthInEm] = useState(value.length * 0.5);

  useLayoutEffect(() => {
    if (!ref.current) return;
    const fontSize = parseFloat(getComputedStyle(ref.current).fontSize);
    const { width } = ref.current.getBoundingClientRect();
    if (fontSize > 0 && width > 0) setWidthInEm(width / fontSize);
  }, [value]);

  return (
    <div
      className={cn(
        "flex items-baseline whitespace-nowrap text-[color:var(--ar-hero)]",
        className,
      )}
      style={{ "--hero-em": widthInEm } as CSSProperties}
    >
      <span
        ref={ref}
        className="font-bold leading-[0.8] [font-family:var(--ar-display)] [font-size:min(var(--hero-size),calc(var(--hero-width)/var(--hero-em)))]"
      >
        {value}
      </span>
      {children}
    </div>
  );
}
