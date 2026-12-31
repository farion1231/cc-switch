import { POSTER_THEME_PALETTES } from "./AnnualFlowingNoiseBg";
import type {
  AnnualPosterThemeId,
  AnnualReportData,
} from "./annualReportModel";

export interface AnnualPosterLabels {
  brandHeader: string;
  personaTitle: string;
  personaEn: string;
  tokensUnit: string;
  activeStreakLabel: string;
  activeStreakValue: string;
  requestsCacheLabel: string;
  requestsCacheValue: string;
  topModelLabel: string;
  topModelValue: string;
  topAppPeakLabel: string;
  topAppPeakValue: string;
  footerLeft: string;
  footerRight: string;
}

export interface RenderAnnualPosterResult {
  blob: Blob;
  dataUrl: string;
  base64: string;
}

function drawRoundRect(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  r: number,
) {
  const radius = Math.min(r, w / 2, h / 2);
  ctx.beginPath();
  ctx.moveTo(x + radius, y);
  ctx.lineTo(x + w - radius, y);
  ctx.quadraticCurveTo(x + w, y, x + w, y + radius);
  ctx.lineTo(x + w, y + h - radius);
  ctx.quadraticCurveTo(x + w, y + h, x + w - radius, y + h);
  ctx.lineTo(x + radius, y + h);
  ctx.quadraticCurveTo(x, y + h, x, y + h - radius);
  ctx.lineTo(x, y + radius);
  ctx.quadraticCurveTo(x, y, x + radius, y);
  ctx.closePath();
}

function drawGlowOrb(
  ctx: CanvasRenderingContext2D,
  cx: number,
  cy: number,
  radius: number,
  hexColor: string,
  alpha: number,
) {
  const grad = ctx.createRadialGradient(cx, cy, 0, cx, cy, radius);
  grad.addColorStop(0, hexColor);
  grad.addColorStop(1, "rgba(7, 7, 10, 0)");
  ctx.save();
  ctx.globalAlpha = alpha;
  ctx.fillStyle = grad;
  ctx.fillRect(cx - radius, cy - radius, radius * 2, radius * 2);
  ctx.restore();
}

function truncateText(
  ctx: CanvasRenderingContext2D,
  text: string,
  maxWidth: number,
): string {
  if (ctx.measureText(text).width <= maxWidth) return text;
  const ellipsis = "…";
  let low = 0;
  let high = text.length;
  while (low < high) {
    const mid = Math.ceil((low + high) / 2);
    if (ctx.measureText(text.slice(0, mid) + ellipsis).width <= maxWidth) {
      low = mid;
    } else {
      high = mid - 1;
    }
  }
  return text.slice(0, Math.max(1, low)) + ellipsis;
}

const FONT_STACK =
  '-apple-system, BlinkMacSystemFont, "SF Pro Display", "Segoe UI Variable Display", "PingFang SC", "Microsoft YaHei UI", sans-serif';

export async function renderAnnualPosterPng(args: {
  report: AnnualReportData;
  theme: AnnualPosterThemeId;
  formattedTotalTokens: string;
  labels: AnnualPosterLabels;
}): Promise<RenderAnnualPosterResult> {
  const { report, theme, formattedTotalTokens, labels } = args;
  const palette = POSTER_THEME_PALETTES[theme];

  const width = 1080;
  const height = 1350;
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;

  const ctx = canvas.getContext("2d");
  if (!ctx) {
    throw new Error("Canvas 2D context is unavailable");
  }

  // 1. 深曜黑基底
  ctx.fillStyle = "#07070A";
  ctx.fillRect(0, 0, width, height);

  // 2. 高饱和流体渐变光斑
  drawGlowOrb(ctx, 180, 180, 620, palette.orbA, 0.42);
  drawGlowOrb(ctx, 920, 420, 560, palette.orbB, 0.34);
  drawGlowOrb(ctx, 320, 1140, 600, palette.orbC, 0.32);
  drawGlowOrb(ctx, 880, 1180, 460, palette.orbD, 0.24);

  // 3. Spotify 风格动态流线轮廓
  ctx.save();
  ctx.strokeStyle = "rgba(255, 255, 255, 0.08)";
  ctx.lineWidth = 2;
  ctx.beginPath();
  ctx.moveTo(-60, 880);
  ctx.bezierCurveTo(260, 680, 520, 960, 1140, 460);
  ctx.stroke();
  ctx.beginPath();
  ctx.moveTo(-40, 940);
  ctx.bezierCurveTo(300, 740, 560, 1020, 1140, 530);
  ctx.stroke();
  ctx.restore();

  // 4. 细腻胶片颗粒杂色（128x128 离屏噪声平铺，overlay 混合）
  const grainSize = 128;
  const grainCanvas = document.createElement("canvas");
  grainCanvas.width = grainSize;
  grainCanvas.height = grainSize;
  const gctx = grainCanvas.getContext("2d");
  if (gctx) {
    const img = gctx.createImageData(grainSize, grainSize);
    let seed = 0x77b12f;
    for (let i = 0; i < img.data.length; i += 4) {
      seed = (seed * 1664525 + 1013904223) >>> 0;
      const lum = (seed >>> 24) & 0xff;
      img.data[i] = lum;
      img.data[i + 1] = lum;
      img.data[i + 2] = lum;
      img.data[i + 3] = 24;
    }
    gctx.putImageData(img, 0, 0);
    const pattern = ctx.createPattern(grainCanvas, "repeat");
    if (pattern) {
      ctx.save();
      ctx.globalCompositeOperation = "overlay";
      ctx.fillStyle = pattern;
      ctx.fillRect(0, 0, width, height);
      ctx.restore();
    }
  }

  // 5. 外框霓虹描边
  const pad = 42;
  const rimGrad = ctx.createLinearGradient(0, 0, width, height);
  rimGrad.addColorStop(0, palette.orbA);
  rimGrad.addColorStop(0.5, palette.orbB);
  rimGrad.addColorStop(1, palette.orbC);
  ctx.save();
  drawRoundRect(ctx, pad, pad, width - pad * 2, height - pad * 2, 40);
  ctx.lineWidth = 2.5;
  ctx.strokeStyle = rimGrad;
  ctx.globalAlpha = 0.72;
  ctx.stroke();
  ctx.restore();

  // 6. 顶部品牌栏
  const innerX = 96;
  const innerW = width - innerX * 2;
  ctx.fillStyle = palette.accent;
  ctx.beginPath();
  ctx.arc(innerX + 12, 126, 9, 0, Math.PI * 2);
  ctx.fill();

  ctx.font = `700 22px ${FONT_STACK}`;
  ctx.fillStyle = "rgba(255, 255, 255, 0.92)";
  ctx.textBaseline = "middle";
  ctx.fillText(labels.brandHeader, innerX + 36, 126);

  // 右上年份胶囊
  const yearBadge = String(report.year);
  ctx.font = `700 20px ${FONT_STACK}`;
  const ybW = Math.max(96, ctx.measureText(yearBadge).width + 44);
  drawRoundRect(ctx, innerX + innerW - ybW, 102, ybW, 48, 24);
  ctx.fillStyle = "rgba(255, 255, 255, 0.09)";
  ctx.fill();
  ctx.lineWidth = 1.5;
  ctx.strokeStyle = "rgba(255, 255, 255, 0.2)";
  ctx.stroke();
  ctx.fillStyle = "#FAFAFA";
  ctx.textAlign = "center";
  ctx.fillText(yearBadge, innerX + innerW - ybW / 2, 126);
  ctx.textAlign = "left";

  // 7. 背景巨幅叠层年份
  ctx.save();
  ctx.font = `800 230px ${FONT_STACK}`;
  ctx.fillStyle = "rgba(255, 255, 255, 0.04)";
  ctx.fillText(String(report.year), innerX - 10, 320);
  ctx.restore();

  // 8. 人格徽章
  const personaText = `${labels.personaTitle} · ${labels.personaEn}`;
  ctx.font = `600 22px ${FONT_STACK}`;
  const badgeW = Math.min(innerW, ctx.measureText(personaText).width + 54);
  drawRoundRect(ctx, innerX, 242, badgeW, 54, 27);
  ctx.fillStyle = palette.accentSoft;
  ctx.fill();
  ctx.lineWidth = 1.5;
  ctx.strokeStyle = palette.borderHex;
  ctx.stroke();
  ctx.fillStyle = "#FAFAFA";
  ctx.fillText(truncateText(ctx, personaText, badgeW - 36), innerX + 27, 269);

  // 9. 超大核心数字
  const heroGrad = ctx.createLinearGradient(innerX, 340, innerX + 680, 500);
  heroGrad.addColorStop(0, "#FFFFFF");
  heroGrad.addColorStop(0.55, "#FFFFFF");
  heroGrad.addColorStop(1, palette.accent);

  ctx.font = `800 132px ${FONT_STACK}`;
  ctx.fillStyle = heroGrad;
  ctx.textBaseline = "alphabetic";
  ctx.fillText(formattedTotalTokens, innerX, 468);

  ctx.font = `700 32px ${FONT_STACK}`;
  ctx.fillStyle = palette.accent;
  ctx.fillText(labels.tokensUnit, innerX, 522);

  // 10. 2x2 Bento 指标卡
  const gridTop = 585;
  const gap = 24;
  const cardW = (innerW - gap) / 2;
  const cardH = 166;
  const bentoItems = [
    { label: labels.activeStreakLabel, value: labels.activeStreakValue },
    { label: labels.requestsCacheLabel, value: labels.requestsCacheValue },
    { label: labels.topModelLabel, value: labels.topModelValue },
    { label: labels.topAppPeakLabel, value: labels.topAppPeakValue },
  ];

  bentoItems.forEach((item, idx) => {
    const col = idx % 2;
    const row = Math.floor(idx / 2);
    const x = innerX + col * (cardW + gap);
    const y = gridTop + row * (cardH + gap);

    drawRoundRect(ctx, x, y, cardW, cardH, 24);
    ctx.fillStyle = "rgba(18, 18, 26, 0.66)";
    ctx.fill();
    ctx.lineWidth = 1.5;
    ctx.strokeStyle = "rgba(255, 255, 255, 0.14)";
    ctx.stroke();

    ctx.textBaseline = "top";
    ctx.font = `600 20px ${FONT_STACK}`;
    ctx.fillStyle = "rgba(255, 255, 255, 0.6)";
    ctx.fillText(truncateText(ctx, item.label, cardW - 56), x + 28, y + 32);

    ctx.font = `700 28px ${FONT_STACK}`;
    ctx.fillStyle = "#FAFAFA";
    ctx.fillText(truncateText(ctx, item.value, cardW - 56), x + 28, y + 86);
  });

  // 11. 底部 12 月音频均衡器频谱柱
  const eqTop = 985;
  const eqBottom = 1160;
  const eqHeight = eqBottom - eqTop;
  const barGap = 14;
  const barW = (innerW - barGap * 11) / 12;

  ctx.strokeStyle = "rgba(255, 255, 255, 0.12)";
  ctx.lineWidth = 1.5;
  ctx.beginPath();
  ctx.moveTo(innerX, eqTop - 22);
  ctx.lineTo(innerX + innerW, eqTop - 22);
  ctx.stroke();

  report.monthly.forEach((point, i) => {
    const isPeak = report.peakMonth?.monthIndex === i && point.ratio > 0;
    const h = Math.max(14, Math.round(Math.max(0.08, point.ratio) * eqHeight));
    const bx = innerX + i * (barW + barGap);
    const by = eqBottom - h;

    drawRoundRect(ctx, bx, by, barW, h, 8);
    if (isPeak) {
      const peakGrad = ctx.createLinearGradient(bx, by, bx, eqBottom);
      peakGrad.addColorStop(0, "#FFFFFF");
      peakGrad.addColorStop(0.3, palette.orbA);
      peakGrad.addColorStop(1, palette.orbB);
      ctx.fillStyle = peakGrad;
    } else {
      ctx.fillStyle =
        point.ratio > 0 ? palette.orbB : "rgba(255, 255, 255, 0.12)";
      ctx.globalAlpha = point.ratio > 0 ? 0.42 + point.ratio * 0.45 : 1;
    }
    ctx.fill();
    ctx.globalAlpha = 1;
  });

  // 12. 页脚
  ctx.textBaseline = "middle";
  ctx.font = `600 20px ${FONT_STACK}`;
  ctx.fillStyle = "rgba(255, 255, 255, 0.56)";
  ctx.fillText(labels.footerLeft, innerX, 1236);
  ctx.textAlign = "right";
  ctx.fillText(labels.footerRight, innerX + innerW, 1236);
  ctx.textAlign = "left";

  const dataUrl = canvas.toDataURL("image/png");
  const base64 = dataUrl.replace(/^data:image\/png;base64,/, "");
  const blob = await new Promise<Blob>((resolve, reject) => {
    canvas.toBlob((result) => {
      if (result) resolve(result);
      else reject(new Error("Failed to encode PNG blob"));
    }, "image/png");
  });

  return { blob, dataUrl, base64 };
}
