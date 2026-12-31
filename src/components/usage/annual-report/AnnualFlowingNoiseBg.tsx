import { useEffect, useState } from "react";
import { motion } from "framer-motion";
import type { AnnualPosterThemeId } from "./annualReportModel";

export interface WrappedPalette {
  orbA: string;
  orbB: string;
  orbC: string;
  orbD: string;
  accent: string;
  accentSoft: string;
  ribbonA: string;
  ribbonB: string;
}

export const CHAPTER_PALETTES: readonly WrappedPalette[] = [
  // 00: Cover — Electric Ember × Hyper Magenta × Ultraviolet
  {
    orbA: "#FF5500",
    orbB: "#EC4899",
    orbC: "#7C3AED",
    orbD: "#FACC15",
    accent: "#FF6A1F",
    accentSoft: "rgba(255, 85, 0, 0.22)",
    ribbonA: "#FF5500",
    ribbonB: "#EC4899",
  },
  // 01: Compute Scale — Spotify Acid Lime × Emerald × Cobalt
  {
    orbA: "#A3E635",
    orbB: "#10B981",
    orbC: "#2563EB",
    orbD: "#22D3EE",
    accent: "#A3E635",
    accentSoft: "rgba(163, 230, 53, 0.2)",
    ribbonA: "#A3E635",
    ribbonB: "#22D3EE",
  },
  // 02: Temporal Rhythm — Solar Orange × Crimson × Warm Gold
  {
    orbA: "#F97316",
    orbB: "#F43F5E",
    orbC: "#FACC15",
    orbD: "#EA580C",
    accent: "#FB923C",
    accentSoft: "rgba(249, 115, 22, 0.22)",
    ribbonA: "#FACC15",
    ribbonB: "#F43F5E",
  },
  // 03: AI Stack — Cyber Cyan × Indigo × Neon Violet
  {
    orbA: "#06B6D4",
    orbB: "#6366F1",
    orbC: "#A855F7",
    orbD: "#38BDF8",
    accent: "#22D3EE",
    accentSoft: "rgba(6, 182, 212, 0.22)",
    ribbonA: "#06B6D4",
    ribbonB: "#A855F7",
  },
  // 04: Persona — Holographic Fuchsia × Cyan × Ember
  {
    orbA: "#D946EF",
    orbB: "#22D3EE",
    orbC: "#F97316",
    orbD: "#8B5CF6",
    accent: "#E879F9",
    accentSoft: "rgba(217, 70, 239, 0.22)",
    ribbonA: "#D946EF",
    ribbonB: "#22D3EE",
  },
  // 05: Poster Studio fallback (overridden by active posterTheme)
  {
    orbA: "#FF5500",
    orbB: "#EC4899",
    orbC: "#8B5CF6",
    orbD: "#F97316",
    accent: "#FF6A1F",
    accentSoft: "rgba(255, 85, 0, 0.22)",
    ribbonA: "#FF5500",
    ribbonB: "#8B5CF6",
  },
];

export const POSTER_THEME_PALETTES: Record<
  AnnualPosterThemeId,
  WrappedPalette & {
    swatchFrom: string;
    swatchTo: string;
    borderHex: string;
    glowRgba: string;
  }
> = {
  ember: {
    orbA: "#FF5500",
    orbB: "#EC4899",
    orbC: "#8B5CF6",
    orbD: "#F97316",
    accent: "#FF6A1F",
    accentSoft: "rgba(255, 85, 0, 0.22)",
    ribbonA: "#FF5500",
    ribbonB: "#EC4899",
    swatchFrom: "#FF5500",
    swatchTo: "#EC4899",
    borderHex: "rgba(255, 85, 0, 0.75)",
    glowRgba: "rgba(255, 85, 0, 0.35)",
  },
  acid: {
    orbA: "#A3E635",
    orbB: "#06B6D4",
    orbC: "#10B981",
    orbD: "#2563EB",
    accent: "#A3E635",
    accentSoft: "rgba(163, 230, 53, 0.2)",
    ribbonA: "#A3E635",
    ribbonB: "#06B6D4",
    swatchFrom: "#A3E635",
    swatchTo: "#06B6D4",
    borderHex: "rgba(163, 230, 53, 0.75)",
    glowRgba: "rgba(163, 230, 53, 0.32)",
  },
  aurora: {
    orbA: "#8B5CF6",
    orbB: "#22D3EE",
    orbC: "#EC4899",
    orbD: "#6366F1",
    accent: "#C084FC",
    accentSoft: "rgba(139, 92, 246, 0.24)",
    ribbonA: "#8B5CF6",
    ribbonB: "#22D3EE",
    swatchFrom: "#8B5CF6",
    swatchTo: "#22D3EE",
    borderHex: "rgba(139, 92, 246, 0.78)",
    glowRgba: "rgba(139, 92, 246, 0.35)",
  },
};

export function resolveChapterPalette(
  slideIndex: number,
  posterTheme: AnnualPosterThemeId,
): WrappedPalette {
  if (slideIndex === 5) return POSTER_THEME_PALETTES[posterTheme];
  return CHAPTER_PALETTES[slideIndex] ?? CHAPTER_PALETTES[0];
}

let cachedNoiseDataUrl: string | null | undefined;

function getGrainNoiseDataUrl(): string | null {
  if (cachedNoiseDataUrl !== undefined) return cachedNoiseDataUrl;
  if (typeof document === "undefined") {
    cachedNoiseDataUrl = null;
    return null;
  }
  try {
    const size = 128;
    const canvas = document.createElement("canvas");
    canvas.width = size;
    canvas.height = size;
    const ctx = canvas.getContext("2d");
    if (!ctx) {
      cachedNoiseDataUrl = null;
      return null;
    }
    const image = ctx.createImageData(size, size);
    const data = image.data;
    // 确定性伪随机（LCG）保证不同机器颗粒质感一致
    let seed = 0x51a9c3;
    for (let i = 0; i < data.length; i += 4) {
      seed = (seed * 1664525 + 1013904223) >>> 0;
      const lum = (seed >>> 24) & 0xff;
      data[i] = lum;
      data[i + 1] = lum;
      data[i + 2] = lum;
      data[i + 3] = 255;
    }
    ctx.putImageData(image, 0, 0);
    cachedNoiseDataUrl = canvas.toDataURL("image/png");
  } catch {
    cachedNoiseDataUrl = null;
  }
  return cachedNoiseDataUrl;
}

export function useGrainNoiseDataUrl(): string | null {
  const [noiseUrl, setNoiseUrl] = useState<string | null>(null);

  useEffect(() => {
    setNoiseUrl(getGrainNoiseDataUrl());
  }, []);

  return noiseUrl;
}

interface AnnualFlowingNoiseBgProps {
  slideIndex: number;
  posterTheme: AnnualPosterThemeId;
}

/**
 * Spotify Wrapped 风格流动撞色杂色背景：
 * - 基底深曜黑 `#07070A`
 * - 4 层 GPU transform 驱动的高饱和径向流体色块（互质周期形成有机轨迹）
 * - 低透明度动态几何声波流线
 * - 预烘焙 128×128 离屏胶片颗粒杂色贴图（`mix-blend-mode: overlay`）
 */
export function AnnualFlowingNoiseBg({
  slideIndex,
  posterTheme,
}: AnnualFlowingNoiseBgProps) {
  const palette = resolveChapterPalette(slideIndex, posterTheme);
  const noiseUrl = useGrainNoiseDataUrl();

  const paletteKey = `${slideIndex}:${slideIndex === 5 ? posterTheme : "c"}`;

  return (
    <div
      aria-hidden="true"
      className="annual-noise-bg pointer-events-none absolute inset-0 overflow-hidden bg-[#07070A]"
    >
      {/* 4 组无缝流体渐变光斑，使用 closest-side 杜绝矩形边缘截断接缝 */}
      <motion.div
        key={paletteKey}
        initial={{ opacity: 0.55 }}
        animate={{ opacity: 1 }}
        transition={{ duration: 0.75, ease: [0.22, 1, 0.36, 1] }}
        className="absolute inset-0"
      >
        <div
          className="annual-orb annual-orb-1"
          style={{
            background: `radial-gradient(ellipse closest-side at 50% 50%, ${palette.orbA} 0%, ${palette.orbA}40 44%, transparent 100%)`,
          }}
        />
        <div
          className="annual-orb annual-orb-2"
          style={{
            background: `radial-gradient(ellipse closest-side at 50% 50%, ${palette.orbB} 0%, ${palette.orbB}38 44%, transparent 100%)`,
          }}
        />
        <div
          className="annual-orb annual-orb-3"
          style={{
            background: `radial-gradient(ellipse closest-side at 50% 50%, ${palette.orbC} 0%, ${palette.orbC}38 44%, transparent 100%)`,
          }}
        />
        <div
          className="annual-orb annual-orb-4"
          style={{
            background: `radial-gradient(ellipse closest-side at 50% 50%, ${palette.orbD} 0%, ${palette.orbD}2E 46%, transparent 100%)`,
          }}
        />
      </motion.div>

      {/* Spotify Wrapped 几何声波流线暗纹 */}
      <svg
        className="annual-ribbon-drift absolute -inset-[8%] h-[116%] w-[116%] opacity-[0.075]"
        fill="none"
        preserveAspectRatio="none"
        viewBox="0 0 1120 760"
      >
        <defs>
          <linearGradient
            id={`wrapped-ribbon-${slideIndex}`}
            x1="0%"
            x2="100%"
            y1="80%"
            y2="15%"
          >
            <stop offset="0%" stopColor={palette.ribbonA} />
            <stop offset="50%" stopColor="#FFFFFF" stopOpacity="0.85" />
            <stop offset="100%" stopColor={palette.ribbonB} />
          </linearGradient>
        </defs>
        <path
          d="M-80 560 C 180 420, 390 640, 680 430 C 900 280, 1020 200, 1200 130"
          stroke={`url(#wrapped-ribbon-${slideIndex})`}
          strokeWidth="2.4"
        />
        <path
          d="M-60 612 C 210 470, 420 680, 720 475 C 930 330, 1040 245, 1220 175"
          stroke={`url(#wrapped-ribbon-${slideIndex})`}
          strokeWidth="1.4"
        />
        <path
          d="M-40 660 C 240 520, 460 720, 760 520 C 960 380, 1060 295, 1240 225"
          stroke={`url(#wrapped-ribbon-${slideIndex})`}
          strokeWidth="0.9"
        />
        <path
          d="M-90 210 C 150 90, 370 280, 640 130 C 860 10, 990 140, 1200 45"
          stroke={`url(#wrapped-ribbon-${slideIndex})`}
          strokeWidth="1.5"
        />
      </svg>

      {/* 暗角压边，强化中心内容对比度 */}
      <div
        className="absolute inset-0"
        style={{
          background:
            "radial-gradient(ellipse 85% 78% at 50% 48%, transparent 25%, rgba(7, 7, 10, 0.56) 100%)",
        }}
      />

      {/* 预烘焙胶片颗粒杂色层（Canvas PNG DataURL，无实时 SVG filter 开销） */}
      {noiseUrl ? (
        <div
          className="annual-grain-layer"
          style={{
            backgroundImage: `url(${noiseUrl})`,
          }}
        />
      ) : (
        <div
          className="absolute inset-0 opacity-[0.06]"
          style={{
            backgroundImage:
              "radial-gradient(rgba(255,255,255,0.45) 0.75px, transparent 0.75px)",
            backgroundSize: "14px 14px",
          }}
        />
      )}
    </div>
  );
}
