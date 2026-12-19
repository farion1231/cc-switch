import { Layers, Zap, type LucideIcon } from "lucide-react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";

/**
 * 请求日志里的计价小图标，新增一种标记就在这里加一行。放的位置按含义分：
 * 模型跑在哪一档（Fast）跟在模型名后面，只影响单价的（长上下文）跟在费用后面。
 * 统一用实心、12px、不带底色：同一种标记常常连着几十行都有，带底色会抢过数字。
 */
const MARKS = {
  // 和 ChatGPT / Codex 应用一样，用闪电标 Fast
  fast: { icon: Zap, labelKey: "usage.fastMode", className: "fill-current" },
  longContext: {
    icon: Layers,
    labelKey: "usage.longContext",
    // 只填最上面一层：下面两层是开口线条，填了会糊成一团
    className: "text-fg-2 [&>path:first-child]:fill-current",
  },
} satisfies Record<
  string,
  { icon: LucideIcon; labelKey: string; className: string }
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
