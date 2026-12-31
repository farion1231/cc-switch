import { cn } from "@/lib/utils";
import type { AnnualBadgeId, AnnualBadgeTier } from "../../annualReportTypes";
import { BADGE_ICONS } from "./badgeIcons";

/** 档位靠外形区分，不只靠颜色：外圈、实底、双线框、单线框、虚线框 */
const TIER_SHAPE: Record<AnnualBadgeTier, string> = {
  prismatic:
    "bg-action text-fg-1 shadow-[0_0_0_3px_var(--bg-app),0_0_0_5px_var(--action-bg)] dark:text-inverse-fg",
  gold: "bg-inverse text-inverse-fg",
  silver:
    "border-[1.5px] border-fg-1 text-fg-1 shadow-[inset_0_0_0_3px_var(--bg-app),inset_0_0_0_4.5px_var(--text-1)]",
  bronze: "border-[1.5px] border-fg-2 text-fg-1",
  locked: "border-[1.5px] border-dashed border-border-strong text-fg-3",
};

interface BadgeGlyphProps {
  tier: AnnualBadgeTier;
  /** 不传就只画档位外形，图例用 */
  id?: AnnualBadgeId;
  className?: string;
}

export function BadgeGlyph({ tier, id, className }: BadgeGlyphProps) {
  const Icon = id ? BADGE_ICONS[id] : null;
  return (
    <span
      aria-hidden="true"
      className={cn(
        "flex shrink-0 items-center justify-center",
        Icon
          ? "h-[54px] w-[54px] rounded-[15px] group-data-[density=compact]/report:h-11 group-data-[density=compact]/report:w-11 group-data-[density=compact]/report:rounded-[12px]"
          : "h-5 w-5 rounded-[5px]",
        TIER_SHAPE[tier],
        className,
      )}
    >
      {Icon && (
        <Icon
          strokeWidth={1.75}
          className="h-[25px] w-[25px] group-data-[density=compact]/report:h-5 group-data-[density=compact]/report:w-5"
        />
      )}
    </span>
  );
}
