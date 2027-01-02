import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import type { AppId } from "@/lib/api";
import type { AppType } from "@/types/usage";

export function isKnownRuntime(app: string): app is AppId {
  return Object.prototype.hasOwnProperty.call(APP_DISPLAY_NAME, app);
}

export function runtimeName(app: string): string {
  return isKnownRuntime(app) ? APP_DISPLAY_NAME[app] : app;
}

/**
 * 图表里各应用的颜色，深浅主题共用。能用图标色的用图标色，撞色的调开；黑白图标另选一个分得开的颜色。
 * 新应用要在这里补一个，和已有的太接近时 runtimePalette.test.ts 会报错。
 */
const APP_COLORS: Record<AppType, string> = {
  // 取自图标
  claude: "#d97757",
  gemini: "#3186ff",
  mcode: "#e2167e",
  omp: "#9b4dff",
  pi: "#f1be58",
  // 图标色和别家太近，调开了一些
  agy: "#a43c2f",
  dsh: "#494fcc",
  kimi: "#077fa8",
  workbuddy: "#38d080",
  // 图标是黑白的。Codex 用 ChatGPT 的绿，其余与品牌无关
  codex: "#10a37f",
  opencode: "#8cbde8",
  grokbuild: "#f985f0",
  copilot: "#952d9d",
  codebuddy: "#626a09",
  zcode: "#aa75b6",
  qoder: "#a69c13",
  stepcode: "#e4a2b0",
};

export function runtimeColor(app: string): string {
  const known = (APP_COLORS as Record<string, string | undefined>)[app];
  if (known) return known;
  let code = 0;
  for (const char of app) code += char.charCodeAt(0);
  return `oklch(65% 0.1 ${(code * 47) % 360})`;
}
