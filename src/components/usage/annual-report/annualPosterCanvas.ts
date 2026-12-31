import type {
  AnnualBadge,
  AnnualHeatLevel,
  AnnualHeatmap,
} from "./annualReportTypes";

export const POSTER_WIDTH = 1080;
export const POSTER_HEIGHT = 1350;

export type AnnualPosterTheme = "light" | "dark";

interface PosterPalette {
  background: string;
  text1: string;
  text2: string;
  text3: string;
  year: string;
  line: string;
  grid: string;
  bar: string;
  /** 0–4 档；半透明的档位已按底色算成实色 */
  heat: Record<AnnualHeatLevel, string>;
  pipOff: string;
  accent: string;
  onAccent: string;
  inverse: string;
  onInverse: string;
}

/**
 * 取值照抄 src/index.css 的令牌：海报的深浅色可以和界面不同，浅色值在深色界面里读不到。
 * tests/components/AnnualPoster.test.tsx 会核对两边一致。
 */
export const POSTER_PALETTES: Record<AnnualPosterTheme, PosterPalette> = {
  light: {
    background: "#ffffff", // --bg-app
    text1: "#18181b", // --text-1
    text2: "#52525b", // --text-2
    text3: "#65656e", // --text-3
    year: "#ea620a", // --action-hover
    line: "#cfcfd6", // --border-strong
    grid: "#ececf0", // --chart-grid
    bar: "#0891b2", // --chart-usage
    heat: {
      0: "#efeff2", // --bg-subtle
      1: "#b0dce6", // --heat-1
      2: "#66bbcf", // --heat-2
      3: "#0891b2", // --heat-3
      4: "#0e7490", // --heat-4
    },
    pipOff: "#e4e4ea", // --bg-selected
    accent: "#f97316", // --action-bg
    onAccent: "#18181b",
    inverse: "#18181b", // --inverse-bg
    onInverse: "#ffffff", // --inverse-fg
  },
  dark: {
    background: "#1c1c1e",
    text1: "#e4e4e7",
    text2: "#ababb3",
    text3: "#9a9aa2",
    year: "#fb923c", // --action-text
    line: "#4a4a52",
    grid: "#2c2c31",
    bar: "#38bdf8",
    heat: {
      0: "#26262a",
      1: "#244c5f",
      2: "#2a6c8b",
      3: "#3195c2",
      4: "#38bdf8",
    },
    pipOff: "#313136",
    accent: "#ea580c",
    onAccent: "#18181b",
    inverse: "#f4f4f5",
    onInverse: "#18181b",
  },
};

/** 海报上的全部文字和数字，已按界面语言写好 */
export interface AnnualPosterContent {
  title: string;
  period: string;
  year: string;
  heatmap: AnnualHeatmap;
  /** 圈出的那天（YYYY-MM-DD） */
  peakDateKey: string | null;
  peakLabel: string;
  /** 周一到周日 */
  weekdays: string[];
  /** 1 月到 12 月 */
  months: string[];
  legendLess: string;
  legendMore: string;
  monthlyTitle: string;
  /** 12 根柱子；share 是 0..1 */
  bars: { share: number; valueText: string }[];
  /** 从 0 起，最后一个是图的上沿 */
  ticks: { share: number; label: string }[];
  /** 固定 4 项 */
  stats: { number: string; unit: string; label: string }[];
  badges: Pick<AnnualBadge, "tier" | "tierIndex">[];
  /** 一句一行 */
  persona: string[];
  footerLeft: string;
  footerRight: string;
}

export interface RenderAnnualPosterResult {
  blob: Blob;
  dataUrl: string;
  base64: string;
}

const FONT_STACK =
  '-apple-system, BlinkMacSystemFont, "SF Pro Text", "PingFang SC", "Hiragino Sans GB", "Segoe UI Variable Text", "Segoe UI", "Microsoft YaHei UI", "Microsoft YaHei", Roboto, "Helvetica Neue", Arial, system-ui, sans-serif';
const font = (weight: number, size: number) =>
  `${weight} ${size}px ${FONT_STACK}`;

const LEFT = 72;
const RIGHT = POSTER_WIDTH - 72;
const WIDTH = RIGHT - LEFT;

type Ctx = CanvasRenderingContext2D;

function roundRect(
  ctx: Ctx,
  x: number,
  y: number,
  w: number,
  h: number,
  r: number,
) {
  const radius = Math.min(r, w / 2, h / 2);
  ctx.beginPath();
  ctx.moveTo(x + radius, y);
  ctx.arcTo(x + w, y, x + w, y + h, radius);
  ctx.arcTo(x + w, y + h, x, y + h, radius);
  ctx.arcTo(x, y + h, x, y, radius);
  ctx.arcTo(x, y, x + w, y, radius);
  ctx.closePath();
}

function hLine(ctx: Ctx, x: number, y: number, w: number, color: string) {
  ctx.fillStyle = color;
  ctx.fillRect(x, y, w, 1);
}

interface TextStyle {
  weight?: number;
  size: number;
  /** 放不下时先缩到这个字号，还放不下才截断；默认不缩 */
  minSize?: number;
  color: string;
  align?: CanvasTextAlign;
  baseline?: CanvasTextBaseline;
  maxWidth?: number;
}

function truncate(ctx: Ctx, text: string, maxWidth: number): string {
  if (ctx.measureText(text).width <= maxWidth) return text;
  const chars = Array.from(text);
  while (
    chars.length > 1 &&
    ctx.measureText(`${chars.join("").trimEnd()}…`).width > maxWidth
  ) {
    chars.pop();
  }
  return `${chars.join("").trimEnd()}…`;
}

/** 返回实际画出的宽度 */
function drawText(
  ctx: Ctx,
  text: string,
  x: number,
  y: number,
  style: TextStyle,
): number {
  const { weight = 400, minSize = style.size, maxWidth = Infinity } = style;
  let size = style.size;
  ctx.font = font(weight, size);
  while (size > minSize && ctx.measureText(text).width > maxWidth) {
    size -= 1;
    ctx.font = font(weight, size);
  }
  const shown = truncate(ctx, text, maxWidth);
  ctx.fillStyle = style.color;
  ctx.textAlign = style.align ?? "left";
  ctx.textBaseline = style.baseline ?? "middle";
  ctx.fillText(shown, x, y);
  return ctx.measureText(shown).width;
}

/**
 * 年份大字：各系统字体宽窄不同，按墨迹缩到版心宽、固定高度以内，左边贴齐版心。
 * 墨迹从像素量：WebKit 的 actualBoundingBoxLeft 不含字形左侧的留白。
 */
function drawYear(ctx: Ctx, year: string, color: string) {
  const top = 130;
  const bottom = 404;
  const probe = 300;
  const digits = Array.from(year);

  const drawDigits = (target: Ctx) => {
    target.textAlign = "left";
    target.textBaseline = "alphabetic";
    target.font = font(800, probe);
    let x = 0;
    for (const digit of digits) {
      target.fillText(digit, x, 0);
      x += target.measureText(digit).width - probe * 0.045;
    }
  };

  const pad = probe / 2;
  const canvas = document.createElement("canvas");
  canvas.width = digits.length * probe + pad * 2;
  canvas.height = probe + pad * 2;
  const scratch = canvas.getContext("2d");
  if (!scratch) return;
  scratch.translate(pad, pad + probe);
  drawDigits(scratch);
  const { data } = scratch.getImageData(0, 0, canvas.width, canvas.height);
  const ink = { left: Infinity, right: 0, top: Infinity, bottom: 0 };
  for (let y = 0; y < canvas.height; y++) {
    for (let x = 0; x < canvas.width; x++) {
      if (data[(y * canvas.width + x) * 4 + 3] < 128) continue;
      ink.left = Math.min(ink.left, x);
      ink.right = Math.max(ink.right, x + 1);
      ink.top = Math.min(ink.top, y);
      ink.bottom = Math.max(ink.bottom, y + 1);
    }
  }
  if (ink.right === 0) return;

  const inkHeight = ink.bottom - ink.top;
  const scale = Math.min(
    WIDTH / (ink.right - ink.left),
    (bottom - top) / inkHeight,
  );
  ctx.save();
  // 宽度先到顶时字会矮一点，放在留出的高度中间
  ctx.translate(
    LEFT - (ink.left - pad) * scale,
    (top + bottom - inkHeight * scale) / 2 - (ink.top - pad - probe) * scale,
  );
  ctx.scale(scale, scale);
  ctx.fillStyle = color;
  drawDigits(ctx);
  ctx.restore();
}

function drawHeatmap(ctx: Ctx, content: AnnualPosterContent, p: PosterPalette) {
  const { heatmap, peakDateKey } = content;
  const gridLeft = 109;
  const gridTop = 484;
  const gap = 3;
  // 54 列的年份（闰年且 1 月 1 日是周日）格子略小
  const cell = Math.min(
    14,
    (RIGHT - gridLeft - gap * (heatmap.weekCount - 1)) / heatmap.weekCount,
  );
  const pitch = cell + gap;

  heatmap.monthStarts.forEach(({ monthIndex, weekIndex }) =>
    drawText(
      ctx,
      content.months[monthIndex],
      gridLeft + weekIndex * pitch,
      472,
      { weight: 500, size: 13, color: p.text3, maxWidth: pitch * 4 - gap },
    ),
  );
  // 一、三、五、日四行标星期
  [0, 2, 4, 6].forEach((row) =>
    drawText(
      ctx,
      content.weekdays[row],
      LEFT,
      gridTop + row * pitch + cell / 2 + 0.5,
      {
        weight: 500,
        size: 13,
        minSize: 10,
        color: p.text3,
        maxWidth: gridLeft - LEFT - 4,
      },
    ),
  );

  let peakColor = p.heat[4];
  for (const day of heatmap.days) {
    const x = gridLeft + day.weekIndex * pitch;
    const y = gridTop + day.weekdayIndex * pitch;
    roundRect(ctx, x, y, cell, cell, 3);
    ctx.fillStyle = p.heat[day.level];
    ctx.fill();
    if (day.dateKey === peakDateKey) {
      peakColor = p.heat[day.level];
      drawPeakRing(ctx, x, y, cell, p.year);
    }
  }

  const legendY = 622;
  const swatch = 11;
  if (peakDateKey) {
    const y = legendY - swatch / 2;
    roundRect(ctx, gridLeft, y, swatch, swatch, 2);
    ctx.fillStyle = peakColor;
    ctx.fill();
    drawPeakRing(ctx, gridLeft, y, swatch, p.year);
    drawText(ctx, content.peakLabel, gridLeft + swatch + 8, legendY, {
      weight: 500,
      size: 14,
      color: p.text2,
      maxWidth: 480,
    });
  }
  const legendText = { weight: 500, size: 14, color: p.text3 } as const;
  let x =
    RIGHT -
    drawText(ctx, content.legendMore, RIGHT, legendY, {
      ...legendText,
      align: "right",
    });
  ([4, 3, 2, 1, 0] as const).forEach((level) => {
    x -= swatch + 6;
    roundRect(ctx, x, legendY - swatch / 2, swatch, swatch, 2);
    ctx.fillStyle = p.heat[level];
    ctx.fill();
  });
  drawText(ctx, content.legendLess, x - 6, legendY, {
    ...legendText,
    align: "right",
  });
}

function drawPeakRing(
  ctx: Ctx,
  x: number,
  y: number,
  size: number,
  color: string,
) {
  roundRect(ctx, x - 2, y - 2, size + 4, size + 4, 5);
  ctx.strokeStyle = color;
  ctx.lineWidth = 2;
  ctx.stroke();
}

function drawMonthlyChart(
  ctx: Ctx,
  content: AnnualPosterContent,
  p: PosterPalette,
) {
  const plotLeft = 116;
  const base = 844;
  const height = 120;
  const top = content.ticks[content.ticks.length - 1].share;
  const heightOf = (share: number) => (share / top) * height;

  // 柱顶数字高出图的上沿时，标题上移让开
  const tallest = Math.max(0, ...content.bars.map((bar) => bar.share));
  const overflow = Math.max(0, heightOf(tallest) + 19 - height);
  drawText(ctx, content.monthlyTitle, LEFT, 700 - overflow, {
    weight: 600,
    size: 16,
    color: p.text2,
    maxWidth: WIDTH,
  });

  content.ticks.forEach((tick, i) => {
    const y = base - heightOf(tick.share);
    hLine(ctx, plotLeft, y, RIGHT - plotLeft, i === 0 ? p.line : p.grid);
    drawText(ctx, tick.label, plotLeft - 10, y, {
      size: 14,
      minSize: 11,
      color: p.text3,
      align: "right",
      maxWidth: plotLeft - 10 - LEFT,
    });
  });

  const slot = (RIGHT - plotLeft) / content.bars.length;
  content.bars.forEach((bar, i) => {
    const center = plotLeft + slot * (i + 0.5);
    const barHeight = bar.share > 0 ? Math.max(2, heightOf(bar.share)) : 0;
    if (barHeight > 0) {
      // 只圆上面两个角：下半截画在基线以下再裁掉
      ctx.save();
      ctx.beginPath();
      ctx.rect(center - 18, base - barHeight, 36, barHeight);
      ctx.clip();
      roundRect(ctx, center - 18, base - barHeight, 36, barHeight + 6, 3);
      ctx.fillStyle = p.bar;
      ctx.fill();
      ctx.restore();
    }
    drawText(ctx, bar.valueText, center, base - barHeight - 5, {
      size: 14,
      color: p.text2,
      align: "center",
      baseline: "alphabetic",
      maxWidth: slot - 4,
    });
    drawText(ctx, content.months[i], center, 860, {
      size: 14,
      minSize: 11,
      color: p.text3,
      align: "center",
      maxWidth: slot - 4,
    });
  });
}

function drawStats(ctx: Ctx, content: AnnualPosterContent, p: PosterPalette) {
  const gap = 28;
  const column = (WIDTH - gap * 3) / 4;
  content.stats.forEach((stat, i) => {
    const x = LEFT + i * (column + gap);
    hLine(ctx, x, 926, column, p.line);

    const measure = (scale: number) => {
      ctx.font = font(700, 68 * scale);
      const number = ctx.measureText(stat.number).width;
      ctx.font = font(700, 24 * scale);
      const unit = stat.unit ? ctx.measureText(stat.unit).width + 6 * scale : 0;
      return number + unit;
    };
    const scale = Math.min(1, column / measure(1));
    const numberWidth = drawText(ctx, stat.number, x, 1000, {
      weight: 700,
      size: 68 * scale,
      color: p.text1,
      baseline: "alphabetic",
    });
    if (stat.unit) {
      drawText(ctx, stat.unit, x + numberWidth + 6 * scale, 1000, {
        weight: 700,
        size: 24 * scale,
        color: p.text1,
        baseline: "alphabetic",
      });
    }
    drawText(ctx, stat.label, x, 1028, {
      size: 20,
      minSize: 15,
      color: p.text2,
      maxWidth: column,
    });
  });
}

/** 把 lucide 图标的 SVG 子元素画到 24×24 的坐标系里 */
function drawSvgIcon(ctx: Ctx, svg: SVGElement) {
  for (const el of Array.from(svg.children)) {
    const num = (name: string) => Number(el.getAttribute(name) ?? 0);
    ctx.beginPath();
    switch (el.tagName.toLowerCase()) {
      case "path":
        ctx.stroke(new Path2D(el.getAttribute("d") ?? ""));
        continue;
      case "circle":
        ctx.arc(num("cx"), num("cy"), num("r"), 0, Math.PI * 2);
        break;
      case "ellipse":
        ctx.ellipse(
          num("cx"),
          num("cy"),
          num("rx"),
          num("ry"),
          0,
          0,
          Math.PI * 2,
        );
        break;
      case "rect":
        roundRect(
          ctx,
          num("x"),
          num("y"),
          num("width"),
          num("height"),
          num("rx"),
        );
        break;
      case "line":
        ctx.moveTo(num("x1"), num("y1"));
        ctx.lineTo(num("x2"), num("y2"));
        break;
      case "polyline":
      case "polygon": {
        const values = (el.getAttribute("points") ?? "")
          .trim()
          .split(/[\s,]+/)
          .map(Number);
        for (let i = 0; i + 1 < values.length; i += 2) {
          ctx.lineTo(values[i], values[i + 1]);
        }
        if (el.tagName.toLowerCase() === "polygon") ctx.closePath();
        break;
      }
    }
    ctx.stroke();
  }
}

/** 档位除颜色外还有外形区别：虚线框、单线框、双线框、实心块、实心块加外环 */
function drawBadges(
  ctx: Ctx,
  content: AnnualPosterContent,
  icons: readonly (SVGElement | null)[],
  p: PosterPalette,
) {
  const size = 76;
  const radius = 21;
  const top = 1101;
  const outline = (x: number, inset: number, color: string, width = 1.5) => {
    roundRect(
      ctx,
      x + inset,
      top + inset,
      size - inset * 2,
      size - inset * 2,
      radius - inset,
    );
    ctx.strokeStyle = color;
    ctx.lineWidth = width;
    ctx.stroke();
  };
  const block = (x: number, color: string) => {
    roundRect(ctx, x, top, size, size, radius);
    ctx.fillStyle = color;
    ctx.fill();
  };

  content.badges.forEach((badge, i) => {
    const x = LEFT + 5 + i * (size + 22);
    let iconColor = p.text1;
    switch (badge.tier) {
      case "locked":
        ctx.save();
        ctx.setLineDash([4.5, 4]);
        outline(x, 0.75, p.line);
        ctx.restore();
        iconColor = p.text3;
        break;
      case "bronze":
        outline(x, 0.75, p.text2);
        break;
      case "silver":
        outline(x, 0.75, p.text1);
        outline(x, 5.25, p.text1);
        break;
      case "gold":
        block(x, p.inverse);
        iconColor = p.onInverse;
        break;
      case "prismatic":
        block(x, p.accent);
        outline(x, -4, p.accent, 2);
        iconColor = p.onAccent;
        break;
    }

    const icon = icons[i];
    if (icon) {
      const iconSize = 35;
      ctx.save();
      ctx.translate(x + (size - iconSize) / 2, top + (size - iconSize) / 2);
      ctx.scale(iconSize / 24, iconSize / 24);
      ctx.strokeStyle = iconColor;
      ctx.lineWidth = 1.75;
      ctx.lineCap = "round";
      ctx.lineJoin = "round";
      drawSvgIcon(ctx, icon);
      ctx.restore();
    }

    for (let step = 0; step < 4; step++) {
      roundRect(ctx, x + 9.5 + step * 15, top + size + 12, 12, 4, 2);
      ctx.fillStyle = step < badge.tierIndex ? p.text1 : p.pipOff;
      ctx.fill();
    }
  });
}

/** 一句拆成长度最接近的两行；没有能断的地方时原样返回 */
function splitInTwo(ctx: Ctx, text: string): string[] {
  // 中日文可以在任意两字之间断，其余只在空格处断
  const pieces =
    text.match(
      /[\u3040-\u30ff\u3400-\u9fff][，。、！？]?|\s+|[^\s\u3040-\u30ff\u3400-\u9fff]+/g,
    ) ?? [];
  let best = [text];
  let bestWidth = Infinity;
  for (let i = 1; i < pieces.length; i++) {
    const lines = [
      pieces.slice(0, i).join("").trim(),
      pieces.slice(i).join("").trim(),
    ];
    if (!lines[0] || !lines[1]) continue;
    const width = Math.max(...lines.map((l) => ctx.measureText(l).width));
    if (width < bestWidth) {
      best = lines;
      bestWidth = width;
    }
  }
  return best;
}

function drawPersona(ctx: Ctx, persona: string[], p: PosterPalette) {
  const maxWidth = 333;
  const maxHeight = 124;
  const lineHeight = 1.3;
  // 折行后两句之间多空半行，看得出哪几行是一句
  const clauseGap = 0.4;

  let size = 30;
  let clauses: string[][] = [];
  let height = 0;
  const attempt = (nextSize: number, split: boolean) => {
    size = nextSize;
    ctx.font = font(700, size);
    clauses = persona.map((line) =>
      split && ctx.measureText(line).width > maxWidth
        ? splitInTwo(ctx, line)
        : [line],
    );
    const lines = clauses.flat();
    const wrapped = lines.length > clauses.length;
    height =
      (lines.length * lineHeight +
        (wrapped ? (clauses.length - 1) * clauseGap : 0)) *
      size;
    return (
      height <= maxHeight &&
      lines.every((line) => ctx.measureText(line).width <= maxWidth)
    );
  };
  // 先缩一点保住「一句一行」，再允许折成两行继续缩，最后才截断
  const steps: [number, boolean][] = [
    ...[30, 28, 26, 24].map((s): [number, boolean] => [s, false]),
    ...[28, 26, 24, 22, 20, 18, 16].map((s): [number, boolean] => [s, true]),
  ];
  steps.some(([nextSize, split]) => attempt(nextSize, split));

  const extraGap = clauses.some((lines) => lines.length > 1)
    ? clauseGap * size
    : 0;
  let y = 1148 - height / 2 + (size * lineHeight) / 2;
  for (const lines of clauses) {
    for (const line of lines) {
      drawText(ctx, line, RIGHT, y, {
        weight: 700,
        size,
        color: p.text1,
        align: "right",
        maxWidth,
      });
      y += size * lineHeight;
    }
    y += extraGap;
  }
}

export async function renderAnnualPosterPng(args: {
  content: AnnualPosterContent;
  theme: AnnualPosterTheme;
  /** 与 content.badges 一一对应的图标 */
  badgeIcons: readonly (SVGElement | null)[];
}): Promise<RenderAnnualPosterResult> {
  const { content, theme, badgeIcons } = args;
  const p = POSTER_PALETTES[theme];
  const canvas = document.createElement("canvas");
  canvas.width = POSTER_WIDTH;
  canvas.height = POSTER_HEIGHT;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("Canvas 2D context is unavailable");

  ctx.fillStyle = p.background;
  ctx.fillRect(0, 0, POSTER_WIDTH, POSTER_HEIGHT);

  const periodWidth = drawText(ctx, content.period, RIGHT, 95, {
    size: 20,
    color: p.text2,
    align: "right",
    baseline: "alphabetic",
  });
  drawText(ctx, content.title, LEFT, 95, {
    weight: 700,
    size: 32,
    minSize: 24,
    color: p.text1,
    baseline: "alphabetic",
    maxWidth: WIDTH - periodWidth - 32,
  });
  drawYear(ctx, content.year, p.year);
  drawHeatmap(ctx, content, p);
  drawMonthlyChart(ctx, content, p);
  drawStats(ctx, content, p);
  drawBadges(ctx, content, badgeIcons, p);
  drawPersona(ctx, content.persona, p);

  hLine(ctx, LEFT, 1250, WIDTH, p.line);
  const footer = { size: 18, minSize: 14, color: p.text2, maxWidth: 456 };
  drawText(ctx, content.footerLeft, LEFT, 1282, footer);
  drawText(ctx, content.footerRight, RIGHT, 1282, {
    ...footer,
    align: "right",
  });

  const dataUrl = canvas.toDataURL("image/png");
  const blob = await new Promise<Blob>((resolve, reject) => {
    canvas.toBlob((result) => {
      if (result) resolve(result);
      else reject(new Error("Failed to encode PNG blob"));
    }, "image/png");
  });
  return {
    blob,
    dataUrl,
    base64: dataUrl.replace(/^data:image\/png;base64,/, ""),
  };
}
