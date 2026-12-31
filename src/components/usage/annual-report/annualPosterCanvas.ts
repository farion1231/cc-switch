import type { AnnualBadgeTier, AnnualDayCell } from "./annualReportTypes";

export const POSTER_WIDTH = 1080;
export const POSTER_HEIGHT = 1350;

export type AnnualPosterTheme = "light" | "dark";

interface PosterPalette {
  paper: string;
  ink: string;
  red: string;
  blue: string;
  yellow: string;
  /** 铜章的底色 */
  bronze: string;
  /** 金章上的字 */
  onYellow: string;
  /** 两色重叠处怎么混 */
  overlap: "multiply" | "screen";
}

/** 与 annualReport.css 的 --ar-* 同值：海报的深浅色可以和界面不同，不能从页面上读 */
export const POSTER_PALETTES: Record<AnnualPosterTheme, PosterPalette> = {
  light: {
    paper: "#eeebe3",
    ink: "#17140f",
    red: "#e8412f",
    blue: "#2438b8",
    yellow: "#f4c23c",
    bronze: "#ecbbb1",
    onYellow: "#17140f",
    overlap: "multiply",
  },
  dark: {
    paper: "#14120e",
    ink: "#eeebe3",
    red: "#ff5a45",
    blue: "#6f86ff",
    yellow: "#f4c23c",
    bronze: "#56261d",
    onYellow: "#14120e",
    overlap: "screen",
  },
};

/** 海报上的全部文字和数字，已按界面语言写好 */
export interface AnnualPosterContent {
  title: string;
  period: string;
  year: string;
  /** 1 月到 12 月 */
  months: string[];
  /** 全年每天一项 */
  days: Pick<
    AnnualDayCell,
    "dateKey" | "monthIndex" | "tokens" | "nightTokens" | "future"
  >[];
  /** 第一次使用的日期（YYYY-MM-DD），之前的日子画空心点；以前年份就在用时为 null */
  startedOn: string | null;
  /** 固定 4 项 */
  stats: { number: string; unit: string; label: string }[];
  /** 点亮的徽章，最多 6 枚 */
  seals: { text: string; tier: Exclude<AnnualBadgeTier, "locked"> }[];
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

const TEXT_FONT =
  '-apple-system, BlinkMacSystemFont, "SF Pro Text", "PingFang SC", "Hiragino Sans GB", "Segoe UI Variable Text", "Segoe UI", "Microsoft YaHei UI", "Microsoft YaHei", Roboto, "Helvetica Neue", Arial, system-ui, sans-serif';
/** 大数字，与 --ar-display 相同 */
const DISPLAY_FONT =
  '"Barlow Condensed", "Avenir Next Condensed", "Bahnschrift Condensed", "Arial Narrow", sans-serif';
const MONO_FONT =
  'ui-monospace, "SF Mono", Menlo, Consolas, "PingFang SC", "Microsoft YaHei", monospace';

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

function rule(ctx: Ctx, x: number, y: number, w: number, color: string) {
  ctx.fillStyle = color;
  ctx.fillRect(x, y, w, 2);
}

function addCircle(path: Ctx | Path2D, x: number, y: number, r: number) {
  path.moveTo(x + r, y);
  path.arc(x, y, r, 0, Math.PI * 2);
}

interface TextStyle {
  family?: string;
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
  const {
    family = TEXT_FONT,
    weight = 400,
    minSize = style.size,
    maxWidth = Infinity,
  } = style;
  let size = style.size;
  ctx.font = `${weight} ${size}px ${family}`;
  while (size > minSize && ctx.measureText(text).width > maxWidth) {
    size -= 1;
    ctx.font = `${weight} ${size}px ${family}`;
  }
  const shown = truncate(ctx, text, maxWidth);
  ctx.fillStyle = style.color;
  ctx.textAlign = style.align ?? "left";
  ctx.textBaseline = style.baseline ?? "middle";
  ctx.fillText(shown, x, y);
  return ctx.measureText(shown).width;
}

/**
 * 年份大字：各系统字体宽窄不同，按墨迹缩到固定的宽高以内，左边贴齐版心。
 * 墨迹从像素量：WebKit 的 actualBoundingBoxLeft 不含字形左侧的留白。
 * 返回墨迹右边的位置。
 */
function drawYear(ctx: Ctx, year: string, color: string): number {
  const top = 152;
  const bottom = 391;
  // 再宽，右边的圆会碰到右上角的日期
  const maxWidth = 640;
  const probe = 300;
  const digits = Array.from(year);

  const drawDigits = (target: Ctx) => {
    target.textAlign = "left";
    target.textBaseline = "alphabetic";
    target.font = `700 ${probe}px ${DISPLAY_FONT}`;
    let x = 0;
    for (const digit of digits) {
      target.fillText(digit, x, 0);
      x += target.measureText(digit).width - probe * 0.01;
    }
  };

  const pad = probe / 2;
  const canvas = document.createElement("canvas");
  canvas.width = digits.length * probe + pad * 2;
  canvas.height = probe + pad * 2;
  const scratch = canvas.getContext("2d");
  if (!scratch) return LEFT;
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
  if (ink.right === 0) return LEFT;

  const inkHeight = ink.bottom - ink.top;
  const scale = Math.min(
    maxWidth / (ink.right - ink.left),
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
  return LEFT + (ink.right - ink.left) * scale;
}

/** 蓝圆压住年份最后一位，黄圆压住蓝圆 */
function drawYearCircles(ctx: Ctx, yearRight: number, p: PosterPalette) {
  ctx.save();
  ctx.globalCompositeOperation = p.overlap;
  for (const [x, y, r, color] of [
    [yearRight + 55, 204, 115, p.blue],
    [yearRight + 166, 313, 60, p.yellow],
  ] as const) {
    ctx.beginPath();
    addCircle(ctx, x, y, r);
    ctx.fillStyle = color;
    ctx.fill();
  }
  ctx.restore();
}

/** 一行一个月、一格一天：红圆越大用量越多，叠上的蓝圆是 0–5 点的部分 */
function drawCalendar(
  ctx: Ctx,
  content: AnnualPosterContent,
  p: PosterPalette,
) {
  const top = 465;
  const rowHeight = 34;
  const columnWidth = 28;
  const firstColumn = 146;
  content.months.forEach((month, i) =>
    drawText(ctx, month, LEFT, top + i * rowHeight, {
      family: MONO_FONT,
      size: 17,
      minSize: 12,
      color: p.ink,
      maxWidth: 54,
    }),
  );

  const used = new Path2D();
  const night = new Path2D();
  const idle = new Path2D();
  const notStarted = new Path2D();
  const peak = Math.max(1, ...content.days.map((day) => day.tokens));
  for (const day of content.days) {
    if (day.future) continue;
    const x = firstColumn + (Number(day.dateKey.slice(8)) - 1) * columnWidth;
    const y = top + day.monthIndex * rowHeight;
    if (content.startedOn && day.dateKey < content.startedOn) {
      addCircle(notStarted, x, y, 4.5);
      continue;
    }
    if (day.tokens <= 0) {
      addCircle(idle, x, y, 1.2);
      continue;
    }
    // 面积对应用量；半径加一点底数，用得很少的日子也看得见
    const nightShare = (day.nightTokens ?? 0) / peak;
    const restShare = Math.max(0, day.tokens / peak - nightShare);
    addCircle(used, x, y, 2 + 11 * Math.sqrt(restShare));
    if (nightShare > 0.004) {
      addCircle(night, x + 2.5, y + 2.5, 1.5 + 11 * Math.sqrt(nightShare));
    }
  }
  ctx.save();
  ctx.fillStyle = ctx.strokeStyle = p.ink;
  ctx.lineWidth = 1;
  ctx.globalAlpha = 0.4;
  ctx.fill(idle);
  ctx.globalAlpha = 0.45;
  ctx.stroke(notStarted);
  ctx.globalAlpha = 1;
  ctx.fillStyle = p.red;
  ctx.fill(used);
  ctx.globalCompositeOperation = p.overlap;
  ctx.fillStyle = p.blue;
  ctx.fill(night);
  ctx.restore();
}

function drawStats(ctx: Ctx, content: AnnualPosterContent, p: PosterPalette) {
  const gap = 28;
  const column = (WIDTH - gap * 3) / 4;
  content.stats.forEach((stat, i) => {
    const x = LEFT + i * (column + gap);
    rule(ctx, x, 918, column, p.ink);

    const measure = (scale: number) => {
      ctx.font = `700 ${76 * scale}px ${DISPLAY_FONT}`;
      const number = ctx.measureText(stat.number).width;
      ctx.font = `700 ${24 * scale}px ${TEXT_FONT}`;
      const unit = stat.unit ? ctx.measureText(stat.unit).width + 6 * scale : 0;
      return number + unit;
    };
    const scale = Math.min(1, column / measure(1));
    const numberWidth = drawText(ctx, stat.number, x, 1000, {
      family: DISPLAY_FONT,
      weight: 700,
      size: 76 * scale,
      color: p.ink,
      baseline: "alphabetic",
    });
    if (stat.unit) {
      drawText(ctx, stat.unit, x + numberWidth + 6 * scale, 1000, {
        weight: 700,
        size: 24 * scale,
        color: p.ink,
        baseline: "alphabetic",
      });
    }
    drawText(ctx, stat.label, x, 1028, {
      size: 20,
      minSize: 15,
      color: p.ink,
      maxWidth: column,
    });
  });
}

const SEAL_SIZE = 92;
const SEAL_PITCH = SEAL_SIZE + 18;

function drawSeals(ctx: Ctx, content: AnnualPosterContent, p: PosterPalette) {
  const top = 1099;
  const radius = 14;
  content.seals.forEach(({ text, tier }, i) => {
    const x = LEFT + i * SEAL_PITCH;
    const block = (color: string, offset = 0) => {
      roundRect(ctx, x + offset, top + offset, SEAL_SIZE, SEAL_SIZE, radius);
      ctx.fillStyle = color;
      ctx.fill();
    };
    let color = p.ink;
    switch (tier) {
      case "prismatic":
        block(p.blue, 6);
        block(p.red);
        color = p.paper;
        break;
      case "gold":
        block(p.yellow);
        color = p.onYellow;
        break;
      case "silver":
        roundRect(
          ctx,
          x + 1.5,
          top + 1.5,
          SEAL_SIZE - 3,
          SEAL_SIZE - 3,
          radius - 1.5,
        );
        ctx.strokeStyle = p.ink;
        ctx.lineWidth = 3;
        ctx.stroke();
        break;
      case "bronze":
        block(p.bronze);
        break;
    }
    drawText(ctx, text, x + SEAL_SIZE / 2, top + SEAL_SIZE / 2, {
      weight: 700,
      size: 52,
      color,
      align: "center",
    });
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

function drawPersona(
  ctx: Ctx,
  { persona, seals }: AnnualPosterContent,
  p: PosterPalette,
) {
  const maxWidth = Math.min(400, WIDTH - seals.length * SEAL_PITCH - 14);
  const maxHeight = 124;
  const lineHeight = 1.3;
  // 折行后两句之间多空半行，看得出哪几行是一句
  const clauseGap = 0.4;

  let size = 30;
  let clauses: string[][] = [];
  let height = 0;
  const attempt = (nextSize: number, split: boolean) => {
    size = nextSize;
    ctx.font = `700 ${size}px ${TEXT_FONT}`;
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
  let y = 1145 - height / 2 + (size * lineHeight) / 2;
  for (const lines of clauses) {
    for (const line of lines) {
      drawText(ctx, line, RIGHT, y, {
        weight: 700,
        size,
        color: p.ink,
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
}): Promise<RenderAnnualPosterResult> {
  const { content, theme } = args;
  const p = POSTER_PALETTES[theme];
  const canvas = document.createElement("canvas");
  canvas.width = POSTER_WIDTH;
  canvas.height = POSTER_HEIGHT;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("Canvas 2D context is unavailable");

  ctx.fillStyle = p.paper;
  ctx.fillRect(0, 0, POSTER_WIDTH, POSTER_HEIGHT);

  const periodWidth = drawText(ctx, content.period, RIGHT, 96, {
    family: MONO_FONT,
    size: 20,
    color: p.ink,
    align: "right",
    baseline: "alphabetic",
  });
  drawText(ctx, content.title, LEFT, 96, {
    weight: 700,
    size: 32,
    minSize: 24,
    color: p.ink,
    baseline: "alphabetic",
    maxWidth: WIDTH - periodWidth - 32,
  });
  drawYearCircles(ctx, drawYear(ctx, content.year, p.red), p);
  drawCalendar(ctx, content, p);
  drawStats(ctx, content, p);
  drawSeals(ctx, content, p);
  drawPersona(ctx, content, p);

  rule(ctx, LEFT, 1248, WIDTH, p.ink);
  const footer = { size: 18, minSize: 14, color: p.ink, maxWidth: 456 };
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
