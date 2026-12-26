import { useId, type ComponentType, type SVGProps } from "react";
import { Layers, Zap } from "lucide-react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";

/**
 * 实心时钟，右下角一个箭头：向上是高峰价，向下是空闲价。指针和箭头周围用蒙版挖空，
 * 12px 下也分得清，深浅色背景都不用另配底色。
 */
function clockWithArrow(arrow: string) {
  return function ClockWithArrow(props: SVGProps<SVGSVGElement>) {
    const mask = useId();
    return (
      <svg
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeLinecap="round"
        strokeLinejoin="round"
        {...props}
      >
        <mask id={mask}>
          <rect width="24" height="24" fill="#fff" stroke="none" />
          <path d="M10 5v5.5l-3 2" stroke="#000" strokeWidth="2.4" />
          <path d={arrow} stroke="#000" strokeWidth="7" />
        </mask>
        <circle
          cx="10"
          cy="10"
          r="9.5"
          fill="currentColor"
          stroke="none"
          mask={`url(#${mask})`}
        />
        <path d={arrow} strokeWidth="2.6" />
      </svg>
    );
  };
}

/** 两个叠着的闪电（前面实心，后面只露出描边），和 ChatGPT / Codex 应用里的 Ultrafast 图标一样 */
function DoubleZap(props: SVGProps<SVGSVGElement>) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      {...props}
    >
      <path d="M12 2 1.5 13.5H8L6 22 16.5 10.5H10z" fill="currentColor" />
      <path d="M18 2 16 10.5h6.5L12 22" />
    </svg>
  );
}

/**
 * 请求日志里的计价小图标，新增一种标记就在这里加一行。放的位置按含义分：
 * 模型跑在哪一档（Fast、Ultrafast）跟在模型名后面，只影响单价的（长上下文、峰谷）跟在费用后面。
 * 统一用实心、12px、不带底色：同一种标记常常连着几十行都有，带底色会抢过数字。
 */
const MARKS = {
  // 和 ChatGPT / Codex 应用一样，用闪电标 Fast
  fast: { icon: Zap, labelKey: "usage.fastMode", className: "fill-current" },
  ultrafast: {
    icon: DoubleZap,
    labelKey: "usage.ultrafastMode",
    className: "",
  },
  longContext: {
    icon: Layers,
    labelKey: "usage.longContext",
    // 只填最上面一层：下面两层是开口线条，填了会糊成一团
    className: "text-fg-2 [&>path:first-child]:fill-current",
  },
  peak: {
    icon: clockWithArrow("M19 22v-9M15 16.5l4-4 4 4"),
    labelKey: "usage.peakPrice",
    className: "text-fg-2",
  },
  offPeak: {
    icon: clockWithArrow("M19 12.5v9M15 18l4 4 4-4"),
    labelKey: "usage.offPeakPrice",
    className: "text-fg-2",
  },
} satisfies Record<
  string,
  {
    icon: ComponentType<SVGProps<SVGSVGElement>>;
    labelKey: string;
    className: string;
  }
>;

export function PricingMark({ kind }: { kind: keyof typeof MARKS }) {
  const { t } = useTranslation();
  const { icon: Icon, labelKey, className } = MARKS[kind];
  return (
    <Icon
      className={cn("size-3 shrink-0", className)}
      aria-label={t(labelKey)}
      role="img"
    />
  );
}
