import { Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import { useGrainNoiseDataUrl } from "./AnnualFlowingNoiseBg";

interface AnnualReportEntryButtonProps {
  onClick: () => void;
  className?: string;
}

/**
 * 流动杂色（Flowing Multicolor Mesh + Film-Grain Noise）年度报告入口按钮。
 */
export function AnnualReportEntryButton({
  onClick,
  className,
}: AnnualReportEntryButtonProps) {
  const { t } = useTranslation();
  const noiseUrl = useGrainNoiseDataUrl();

  return (
    <button
      type="button"
      aria-haspopup="dialog"
      title={t("usage.annualReport.entryTip")}
      onClick={onClick}
      className={cn(
        "annual-flow-btn relative inline-flex h-control-sm shrink-0 items-center justify-center gap-1.5 overflow-hidden whitespace-nowrap rounded-control px-3 text-body font-semibold text-white transition-[filter,box-shadow,scale] duration-200 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-1 active:scale-[0.96]",
        className,
      )}
    >
      <span aria-hidden="true" className="annual-flow-btn-mesh-a" />
      <span aria-hidden="true" className="annual-flow-btn-mesh-b" />
      <span
        aria-hidden="true"
        className="annual-flow-btn-grain"
        style={
          noiseUrl
            ? { backgroundImage: `url(${noiseUrl})` }
            : {
                backgroundImage:
                  "radial-gradient(rgba(255,255,255,0.55) 0.75px, transparent 0.75px)",
                backgroundSize: "6px 6px",
              }
        }
      />
      <span
        aria-hidden="true"
        className="pointer-events-none absolute inset-0 bg-gradient-to-b from-white/15 via-transparent to-black/10"
      />
      <Sparkles
        aria-hidden="true"
        className="relative z-10 h-3.5 w-3.5 shrink-0 text-white drop-shadow-[0_1px_2px_rgba(0,0,0,0.4)]"
      />
      <span className="relative z-10 drop-shadow-[0_1px_2px_rgba(0,0,0,0.45)]">
        {t("usage.annualReport.entryButton")}
      </span>
    </button>
  );
}
