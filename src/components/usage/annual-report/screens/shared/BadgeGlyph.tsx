import { cn } from "@/lib/utils";
import type { AnnualBadgeId, AnnualBadgeTier } from "../../annualReportTypes";
import { BADGE_SEALS } from "./badgeSeals";

/** 档位靠底色和边框一起区分：错位双色、实底、白底框、空心框、虚线框 */
const TIER_STYLE: Record<AnnualBadgeTier, string> = {
  prismatic:
    "bg-[var(--ar-red)] text-[color:var(--ar-cream)] shadow-[6px_6px_0_var(--ar-blue)] dark:text-[color:var(--ar-black)] dark:shadow-[0_0_0_2px_var(--ar-paper),7px_7px_0_var(--ar-blue)]",
  gold: "bg-[var(--ar-black)] text-[color:var(--ar-yellow)] dark:bg-[var(--ar-yellow)] dark:text-[color:var(--ar-black)]",
  silver:
    "border-[3px] border-[var(--ar-black)] bg-[var(--ar-cream)] text-[color:var(--ar-black)] dark:border-0 dark:shadow-[inset_0_0_0_5px_var(--ar-cream),inset_0_0_0_8px_var(--ar-black)]",
  bronze: "border-[3px] border-[var(--ar-ink)]",
  locked:
    "border-2 border-dashed border-[var(--ar-ink)] text-[color:color-mix(in_srgb,var(--ar-ink)_40%,transparent)] dark:border-[color-mix(in_srgb,var(--ar-ink)_50%,var(--ar-paper))] dark:text-[color:color-mix(in_srgb,var(--ar-ink)_50%,var(--ar-paper))]",
};

interface BadgeGlyphProps {
  id: AnnualBadgeId;
  tier: AnnualBadgeTier;
  /** 用 --seal 定边长，字号和圆角按比例跟着变 */
  className?: string;
}

/** 徽章印章。汉字只作装饰，名称和档位要另外写成文字 */
export function BadgeGlyph({ id, tier, className }: BadgeGlyphProps) {
  return (
    <span
      aria-hidden="true"
      lang="zh-Hans"
      className={cn(
        "flex h-[var(--seal)] w-[var(--seal)] shrink-0 items-center justify-center rounded-[calc(var(--seal)*0.154)] text-[length:calc(var(--seal)*0.577)] font-bold leading-none",
        TIER_STYLE[tier],
        className,
      )}
    >
      {BADGE_SEALS[id]}
    </span>
  );
}
