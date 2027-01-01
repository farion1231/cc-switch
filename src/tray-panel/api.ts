import { invoke } from "@tauri-apps/api/core";
import type { AppId } from "@/lib/api/types";
import type { AppMode } from "@/types/proxy";

/** 面板文案（后端 `tray_panel::PanelTexts`），随方位一起下发。 */
export interface PanelTexts {
  switchProvider: string;
  searchPlaceholder: string;
  inUse: string;
  noMatch: string;
  openMain: string;
  quit: string;
  settings: string;
  lightweightMode: string;
  openPanel: string;
  configTab: string;
  usageTab: string;
  /** 某一档还有多久重置：`{when}` 是下面几个单位拼出的时长 */
  resetsIn: string;
  /** 时长单位：`{n}` 是数字；最多取两级，中间用 `durationSep` 隔开 */
  durationDays: string;
  durationHours: string;
  durationMinutes: string;
  durationSep: string;
  /** 可用的额度重置次数：`{count}` */
  resetCredits: string;
  /** 额度时间进度对比提示：`{elapsed}` 时间已过百分比，`{diff}` 差值百分点 */
  paceBehind?: string;
  paceAhead?: string;
  paceFast?: string;
  paceOnPace?: string;
}

export interface PanelLink {
  id: string;
  text: string;
}

export interface PanelQuotaLine {
  text: string;
  /** 托盘面板专用的紧凑短档名（如 `5h`、`7d`、`30d`、`Gemini`、`Claude`） */
  shortLabel?: string | null;
  /** 剩余百分比；余额这种没有总额的为空 */
  left: number | null;
  warn: boolean;
  /** 这一档什么时候重置（ISO 8601） */
  resetsAt: string | null;
  /** 这一档的周期总秒数（用于绘制时间进度闸刀）；非周期档位缺省 */
  windowSeconds?: number | null;
  /** `text` 里要突出的数值（余额金额，含 0 / 欠费；以及未预警时的 Key 限额金额） */
  emphasis: string | null;
}

export interface PanelQuota {
  lines: PanelQuotaLine[];
  note: string | null;
  /** ChatGPT 订阅（Codex）可用的额度重置次数 */
  resetCredits: number | null;
  /** 百分比是否按「已用」展示 */
  showsUsed?: boolean;
  /** 是否隐藏时间进度基准线和悬停提示（设置里关闭了「显示额度消耗节奏」时为 true） */
  hidePace?: boolean;
  /** 本份额度数据的查询时间戳（Unix 毫秒），用于把时间进度锚定到查询时刻 */
  queriedAt?: number | null;
}

export interface PanelProvider {
  name: string;
  hint: string | null;
  /** `hint` 里的 ChatGPT workspace 名称；只有同一邮箱登录了多个 workspace 时才有 */
  workspace?: string | null;
  icon: string | null;
  iconColor: string | null;
  quota: PanelQuota | null;
}

export interface PanelRow {
  kind: "provider" | "check" | "item" | "label" | "separator";
  id: string;
  text: string;
  enabled: boolean;
  checked: boolean;
  provider: PanelProvider | null;
}

export interface PanelApp {
  app: AppId;
  name: string;
  current: string | null;
  /** 有同名的卡时，在用的是哪个 ChatGPT workspace */
  currentWorkspace?: string | null;
  mode: string;
  modeKind: AppMode;
  header: string | null;
  /** 勾着的那行写什么；为空时写「使用中」 */
  checkedText: string | null;
  attention: string | null;
  quota: PanelQuota | null;
  addId: string | null;
  addText: string;
  rows: PanelRow[];
}

/** 托盘面板的数据（后端 `tray::PanelModel`）。 */
export interface TrayPanelState {
  /** 自动更新已下好新版本：点了重启安装 */
  update?: PanelLink | null;
  problems: PanelLink[];
  feedback: string | null;
  apps: PanelApp[];
  lightweight: boolean;
  quitHint: string | null;
  /** 用量统计功能开着；关着时不显示「用量」页。旧数据里没有这个字段时当成开着 */
  usageEnabled?: boolean;
}

/** 这次弹出的方位和文案（后端 `tray_panel::PanelPlacement`），坐标为逻辑像素。 */
export interface PanelPlacement {
  seq: number;
  /** Linux 原生菜单的临时入口。moreApps 为一级菜单已列出的应用数。 */
  target?: "addProvider" | { moreApps: number };
  platform: string;
  /** 图标所在显示器的 DPI 缩放；可能与 WebView 的 devicePixelRatio 不同。 */
  scaleFactor: number;
  side: "left" | "right";
  edge: "top" | "bottom";
  boundsTop: number;
  boundsBottom: number;
  mainWidth: number;
  subWidth: number;
  gap: number;
  radius: number;
  layout: "floating" | "joined";
  glass: "native" | "wayland-blur" | "frosted";
  texts: PanelTexts;
}

export interface CardRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface PanelLayout {
  seq: number;
  width: number;
  height: number;
  offsetX: number;
  offsetY: number;
  cards: CardRect[];
  dark: boolean | null;
}

export const SHOW_EVENT = "tray-panel-show";
export const GLASS_EVENT = "tray-panel-glass";
export const HIDE_EVENT = "tray-panel-hide";
export const CHANGED_EVENT = "tray-panel-changed";

export const trayPanelApi = {
  state: () => invoke<TrayPanelState>("tray_panel_state"),
  placement: () => invoke<PanelPlacement | null>("tray_panel_placement"),
  layout: (layout: PanelLayout) =>
    invoke<void>("tray_panel_layout", { layout }),
  hide: () => invoke<void>("tray_panel_hide"),
  action: (id: string) => invoke<void>("tray_panel_action", { id }),
};
