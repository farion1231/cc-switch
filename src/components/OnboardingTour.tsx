import {
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import {
  ArrowLeftRight,
  ChartColumn,
  KeyRound,
  LayoutGrid,
  PanelLeft,
  Plus,
  Route,
  Server,
  Settings,
  Sparkles,
  type LucideIcon,
} from "lucide-react";
import { ModalDragStrip } from "@/components/shell/AppPageHeader";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { isFeatureEnabled, type FeatureId } from "@/config/features";
import type { Settings as AppSettings } from "@/types";

/**
 * 界面上给教程指路的锚点：元素上写 `data-tour="<id>"`，教程按 id 找到它、把它圈出来。
 * 同一个 id 有多个元素时只取第一个（供应商卡片就是列表里的第一张）。
 */
export type TourAnchor =
  | "apps"
  | "nav-apps"
  | "provider-card"
  | "provider-empty"
  | "add-provider"
  | "mode-tabs"
  | "nav-mcp"
  | "nav-skills"
  | "nav-plugins"
  | "nav-prompts"
  | "nav-sessions"
  | "nav-auth"
  | "nav-usage"
  | "nav-settings"
  | "apps-row"
  | "apps-actions"
  | "usage-filters"
  | "usage-actions"
  | "auth-toggles"
  | "auth-refresh";

export type TourPage = "providers" | "apps" | "usage" | "auth";

interface TourTarget {
  /** 要圈出来的元素组：每个子数组圈成一个独立亮框（避免合并后误圈中间的其他按钮） */
  groups: TourAnchor[][];
  /** 匹配这一组时换用的正文；不给就用步骤的 bodyKeys */
  bodyKeys?: string[];
  /** 匹配这一组时的提示条；不给就用步骤的 calloutKey（传 null 可显式隐藏） */
  calloutKey?: string | null;
}

interface ModeGuideItem {
  mode: "direct" | "route" | "stack";
  titleKey: string;
  descKey: string;
}

interface TourStep {
  id: string;
  icon: LucideIcon;
  /** 需要切到对应全局页面再高亮的步骤；不填表示停在供应商主界面 */
  page?: Exclude<TourPage, "providers">;
  titleKey: string;
  /** 正文段落的 i18n key，按顺序各占一段 */
  bodyKeys: string[];
  /** 辅助提示条（放在浅底圆角框里，区分主操作说明和补充提示） */
  calloutKey?: string;
  /** 连接模式步骤的结构化说明项；功能关着的那种不列 */
  modeItems?: ModeGuideItem[];
  /**
   * 按顺序找，第一组在界面上的就圈它（比如有供应商时圈卡片，还没有时圈空列表）。
   * 空的或一组都找不到时不圈，卡片居中。
   */
  targets: TourTarget[];
  /** 一组都找不到时的提示条（比如当前应用没有模式切换） */
  missingCalloutKey?: string;
  /** 这一步讲的功能；全都被关掉（设置 → 通用）时跳过这一步 */
  features?: FeatureId[];
  /** 这一步顺便让用户选（见 TourSetup）时，用这里的文案和圈法 */
  choice?: {
    kind: TourChoice;
    titleKey: string;
    bodyKeys: string[];
    /** 讲的是在这一步跳过会怎样：选好往下走过一次就不再显示 */
    calloutKey: string;
    targets: TourTarget[];
  };
}

const MODE_GUIDE_ITEMS: ModeGuideItem[] = [
  {
    mode: "direct",
    titleKey: "tutorial.modes.directTitle",
    descKey: "tutorial.modes.directDesc",
  },
  {
    mode: "route",
    titleKey: "tutorial.modes.routeTitle",
    descKey: "tutorial.modes.routeDesc",
  },
  {
    mode: "stack",
    titleKey: "tutorial.modes.stackTitle",
    descKey: "tutorial.modes.stackDesc",
  },
];

const MODE_DOT_CLASS: Record<ModeGuideItem["mode"], string> = {
  direct: "bg-direct",
  route: "bg-route",
  stack: "bg-stack",
};

export const TOUR_STEPS: TourStep[] = [
  {
    id: "welcome",
    icon: Sparkles,
    titleKey: "firstRunNotice.title",
    bodyKeys: ["firstRunNotice.bodyDefault"],
    calloutKey: "firstRunNotice.bodyBackup",
    targets: [],
  },
  {
    id: "apps",
    icon: PanelLeft,
    titleKey: "tutorial.apps.title",
    bodyKeys: ["tutorial.apps.body"],
    targets: [{ groups: [["apps"], ["nav-apps"]] }],
    choice: {
      kind: "apps",
      titleKey: "tutorial.setup.appsTitle",
      bodyKeys: ["tutorial.setup.appsBody"],
      calloutKey: "tutorial.setup.appsCallout",
      targets: [{ groups: [["apps"], ["nav-apps"]] }],
    },
  },
  {
    id: "shared",
    icon: Server,
    titleKey: "tutorial.shared.title",
    bodyKeys: ["tutorial.shared.body"],
    features: ["mcp", "skills", "plugins", "prompts", "sessions"],
    targets: [
      {
        groups: [
          [
            "nav-mcp",
            "nav-skills",
            "nav-plugins",
            "nav-prompts",
            "nav-sessions",
          ],
        ],
      },
    ],
    choice: {
      kind: "features",
      titleKey: "tutorial.setup.featuresTitle",
      bodyKeys: ["tutorial.setup.featuresBody"],
      calloutKey: "tutorial.setup.featuresCallout",
      targets: [
        {
          groups: [
            [
              "nav-mcp",
              "nav-skills",
              "nav-plugins",
              "nav-prompts",
              "nav-sessions",
              "nav-auth",
              "nav-usage",
            ],
          ],
        },
      ],
    },
  },
  {
    id: "providers",
    icon: ArrowLeftRight,
    titleKey: "tutorial.providers.title",
    bodyKeys: ["tutorial.providers.body"],
    calloutKey: "firstRunNotice.bodyOfficial",
    targets: [
      { groups: [["provider-card"]] },
      // 新装、还没有供应商：圈空列表内容区，说明如何添加第一家
      {
        groups: [["provider-empty"]],
        bodyKeys: ["tutorial.providers.empty"],
        calloutKey: null,
      },
    ],
  },
  {
    id: "add",
    icon: Plus,
    titleKey: "tutorial.add.title",
    bodyKeys: ["tutorial.add.body"],
    targets: [{ groups: [["add-provider"]] }],
  },
  {
    id: "modes",
    icon: Route,
    titleKey: "tutorial.modes.title",
    bodyKeys: ["tutorial.modes.body"],
    modeItems: MODE_GUIDE_ITEMS,
    features: ["routing"],
    // 只有 Claude Code / Codex / Gemini CLI / Grok Build / Antigravity / Claude Desktop 有这组切换；
    // 其他应用没有时，卡片居中并用提示条说明去哪里找
    targets: [{ groups: [["mode-tabs"]] }],
    missingCalloutKey: "tutorial.modes.unavailable",
    choice: {
      kind: "modes",
      titleKey: "tutorial.modes.title",
      bodyKeys: ["tutorial.setup.modesBody"],
      calloutKey: "tutorial.setup.modesCallout",
      targets: [{ groups: [["mode-tabs"]] }],
    },
  },
  {
    id: "appsPage",
    icon: LayoutGrid,
    page: "apps",
    titleKey: "tutorial.appsPage.title",
    bodyKeys: ["tutorial.appsPage.body"],
    calloutKey: "tutorial.appsPage.callout",
    targets: [{ groups: [["apps-row"], ["apps-actions"]] }],
  },
  {
    id: "usage",
    icon: ChartColumn,
    page: "usage",
    titleKey: "tutorial.usage.title",
    bodyKeys: ["tutorial.usage.body"],
    features: ["usage"],
    calloutKey: "tutorial.usage.callout",
    targets: [{ groups: [["usage-filters"], ["usage-actions"]] }],
  },
  {
    id: "auth",
    icon: KeyRound,
    page: "auth",
    titleKey: "tutorial.auth.title",
    bodyKeys: ["tutorial.auth.body"],
    features: ["auth"],
    calloutKey: "tutorial.auth.callout",
    targets: [{ groups: [["auth-toggles"], ["auth-refresh"]] }],
  },
  {
    id: "more",
    icon: Settings,
    titleKey: "tutorial.more.title",
    bodyKeys: ["tutorial.more.body"],
    calloutKey: "tutorial.more.replay",
    targets: [{ groups: [["nav-settings"]] }],
  },
];

/** 让用户选的几步：管哪些应用、开哪些共用功能、用不用路由和聚合 */
export type TourChoice = "apps" | "features" | "modes";

/**
 * 自动弹出时，三步带上勾选（见 TourChoice），走到最后一步点主按钮才一起保存。
 * 中间随时可以来回改；只有应用没选好时，后面的步骤去不了。
 */
export interface TourSetup {
  /** 应用那一步的选择界面 */
  appsContent: ReactNode;
  /** 功能那一步的选择界面 */
  featuresContent: ReactNode;
  /** 连接模式那一步的选择界面 */
  modesContent: ReactNode;
  /** 应用选好了没有（至少勾了一个），没有就不能往下走 */
  canConfirmApps: boolean;
  /** 选好往下走过的几步：中途跳过教程，这几步选的照样保存 */
  confirmed: readonly TourChoice[];
  /** 从选择的那一步往下走 */
  onConfirm: (choice: TourChoice) => void;
  /** 全新安装：保存之后才从各应用导入，这之前供应商列表是空的 */
  importsOnFinish: boolean;
  /** 最后一步的主按钮：保存选择并结束教程。抛错时停在这一步 */
  onFinish: () => Promise<void>;
}

interface Rect {
  top: number;
  left: number;
  width: number;
  height: number;
}

interface Viewport {
  width: number;
  height: number;
}

/** 圈的范围比元素本身大一圈 */
const SPOT_PADDING = 6;
/** 卡片和圈之间的距离 */
const CARD_GAP = 14;
/** 切页面的步骤最多等这么久再显示卡片；页面上一直没有要圈的东西时，居中显示 */
const PAGE_SETTLE_MS = 400;
/** 卡片离窗口边缘至少留这么多 */
const VIEWPORT_MARGIN = 12;
const CLIPPING_OVERFLOW = new Set(["auto", "scroll", "hidden", "clip"]);

function findAnchor(anchor: TourAnchor): HTMLElement | null {
  return document.querySelector<HTMLElement>(`[data-tour="${anchor}"]`);
}

function readViewport(): Viewport {
  return { width: window.innerWidth, height: window.innerHeight };
}

/** 把元素矩形裁到可滚动 / 裁剪祖先的可见范围内，避免长列表的高亮框溢出到别的区块上 */
function getClippedElementRect(el: HTMLElement): Rect | null {
  const r = el.getBoundingClientRect();
  if (r.width === 0 && r.height === 0) return null;

  let top = r.top;
  let left = r.left;
  let right = r.right;
  let bottom = r.bottom;

  let parent = el.parentElement;
  while (
    parent &&
    parent !== document.body &&
    parent !== document.documentElement
  ) {
    const style = getComputedStyle(parent);
    if (
      CLIPPING_OVERFLOW.has(style.overflowY) ||
      CLIPPING_OVERFLOW.has(style.overflowX)
    ) {
      const pr = parent.getBoundingClientRect();
      if (CLIPPING_OVERFLOW.has(style.overflowY)) {
        top = Math.max(top, pr.top);
        bottom = Math.min(bottom, pr.bottom);
      }
      if (CLIPPING_OVERFLOW.has(style.overflowX)) {
        left = Math.max(left, pr.left);
        right = Math.min(right, pr.right);
      }
    }
    parent = parent.parentElement;
  }

  if (right <= left || bottom <= top) return null;
  return { top, left, width: right - left, height: bottom - top };
}

/** 量出这一组锚点要圈的范围（已裁到窗口内）；一个元素都没找到就是 null */
function measureAnchors(
  anchors: TourAnchor[],
  viewport: Viewport,
): Rect | null {
  let top = Infinity;
  let left = Infinity;
  let right = -Infinity;
  let bottom = -Infinity;

  for (const anchor of anchors) {
    const el = findAnchor(anchor);
    if (!el) continue;
    const r = getClippedElementRect(el);
    if (!r) continue;
    top = Math.min(top, r.top);
    left = Math.min(left, r.left);
    right = Math.max(right, r.left + r.width);
    bottom = Math.max(bottom, r.top + r.height);
  }
  if (top === Infinity) return null;

  top = Math.max(top - SPOT_PADDING, 0);
  left = Math.max(left - SPOT_PADDING, 0);
  right = Math.min(right + SPOT_PADDING, viewport.width);
  bottom = Math.min(bottom + SPOT_PADDING, viewport.height);
  if (right <= left || bottom <= top) return null;
  return { top, left, width: right - left, height: bottom - top };
}

function unionRect(rects: Rect[]): Rect | null {
  if (rects.length === 0) return null;
  let top = Infinity;
  let left = Infinity;
  let right = -Infinity;
  let bottom = -Infinity;
  for (const r of rects) {
    top = Math.min(top, r.top);
    left = Math.min(left, r.left);
    right = Math.max(right, r.left + r.width);
    bottom = Math.max(bottom, r.top + r.height);
  }
  return { top, left, width: right - left, height: bottom - top };
}

interface MeasuredTarget {
  /** 圈的是 targets 里的第几组；-1 表示一组都不在界面上 */
  match: number;
  rects: Rect[];
  /** 哪一步量出来的：刚换步骤的第一次渲染，手里还是上一步的结果 */
  stepId?: string;
}

const NO_TARGET: MeasuredTarget = { match: -1, rects: [] };

/** 按顺序找第一组在界面上的目标 */
function measureTargets(
  targets: TourTarget[],
  viewport: Viewport,
): MeasuredTarget {
  for (let i = 0; i < targets.length; i++) {
    const rects = targets[i].groups
      .map((group) => measureAnchors(group, viewport))
      .filter((rect): rect is Rect => rect !== null);
    if (rects.length > 0) return { match: i, rects };
  }
  return NO_TARGET;
}

function sameRects(a: Rect[], b: Rect[]): boolean {
  if (a.length !== b.length) return false;
  return a.every(
    (ra, idx) =>
      Math.abs(ra.top - b[idx].top) < 0.5 &&
      Math.abs(ra.left - b[idx].left) < 0.5 &&
      Math.abs(ra.width - b[idx].width) < 0.5 &&
      Math.abs(ra.height - b[idx].height) < 0.5,
  );
}

const clamp = (value: number, min: number, max: number) =>
  Math.max(min, Math.min(value, Math.max(min, max)));

type CardPlacement =
  | "center"
  | "right"
  | "bottom"
  | "left"
  | "top"
  | "fallback";

interface CardCaret {
  side: "left" | "top" | "right" | "bottom";
  offset: number;
}

interface CardPosition {
  top: number;
  left: number;
  placement: CardPlacement;
  caret: CardCaret | null;
}

function overlapArea(a: Rect, b: Rect): number {
  const x = Math.max(
    0,
    Math.min(a.left + a.width, b.left + b.width) - Math.max(a.left, b.left),
  );
  const y = Math.max(
    0,
    Math.min(a.top + a.height, b.top + b.height) - Math.max(a.top, b.top),
  );
  return x * y;
}

function computeCaret(
  spot: Rect,
  cardPos: { top: number; left: number },
  card: { width: number; height: number },
  placement: CardPlacement,
): CardCaret | null {
  const spotCenterX = spot.left + spot.width / 2;
  const spotCenterY = spot.top + spot.height / 2;
  const edgePadding = 22;

  switch (placement) {
    case "right":
      return {
        side: "left",
        offset: Math.round(
          clamp(
            spotCenterY - cardPos.top,
            edgePadding,
            card.height - edgePadding,
          ),
        ),
      };
    case "left":
      return {
        side: "right",
        offset: Math.round(
          clamp(
            spotCenterY - cardPos.top,
            edgePadding,
            card.height - edgePadding,
          ),
        ),
      };
    case "bottom":
      return {
        side: "top",
        offset: Math.round(
          clamp(
            spotCenterX - cardPos.left,
            edgePadding,
            card.width - edgePadding,
          ),
        ),
      };
    case "top":
      return {
        side: "bottom",
        offset: Math.round(
          clamp(
            spotCenterX - cardPos.left,
            edgePadding,
            card.width - edgePadding,
          ),
        ),
      };
    default:
      return null;
  }
}

/**
 * 卡片优先放在亮框右 / 下 / 左 / 上不重叠的一侧；若四侧空间都略紧，
 * 选与亮框重叠面积最小的位置，而不是硬压在内容区右下角。
 */
function placeCard(
  spot: Rect | null,
  card: { width: number; height: number },
  viewport: Viewport,
): CardPosition {
  const vw = viewport.width;
  const vh = viewport.height;
  const maxLeft = vw - card.width - VIEWPORT_MARGIN;
  const maxTop = vh - card.height - VIEWPORT_MARGIN;

  if (!spot) {
    return {
      top: Math.round(clamp((vh - card.height) / 2, VIEWPORT_MARGIN, maxTop)),
      left: Math.round(clamp((vw - card.width) / 2, VIEWPORT_MARGIN, maxLeft)),
      placement: "center",
      caret: null,
    };
  }

  const right = spot.left + spot.width;
  const bottom = spot.top + spot.height;
  const spotCenterX = spot.left + spot.width / 2;
  // 亮框偏左时卡片左对齐，偏右时右对齐，视觉连接更顺
  const alignedX = clamp(
    spotCenterX < vw / 2 ? spot.left : right - card.width,
    VIEWPORT_MARGIN,
    maxLeft,
  );

  const candidates: {
    placement: Exclude<CardPlacement, "center" | "fallback">;
    fits: boolean;
    top: number;
    left: number;
  }[] = [
    {
      placement: "right",
      fits: right + CARD_GAP + card.width <= vw - VIEWPORT_MARGIN,
      left: clamp(right + CARD_GAP, VIEWPORT_MARGIN, maxLeft),
      top: clamp(spot.top, VIEWPORT_MARGIN, maxTop),
    },
    {
      placement: "bottom",
      fits: bottom + CARD_GAP + card.height <= vh - VIEWPORT_MARGIN,
      top: clamp(bottom + CARD_GAP, VIEWPORT_MARGIN, maxTop),
      left: alignedX,
    },
    {
      placement: "left",
      fits: spot.left - CARD_GAP - card.width >= VIEWPORT_MARGIN,
      left: clamp(spot.left - CARD_GAP - card.width, VIEWPORT_MARGIN, maxLeft),
      top: clamp(spot.top, VIEWPORT_MARGIN, maxTop),
    },
    {
      placement: "top",
      fits: spot.top - CARD_GAP - card.height >= VIEWPORT_MARGIN,
      top: clamp(spot.top - CARD_GAP - card.height, VIEWPORT_MARGIN, maxTop),
      left: alignedX,
    },
  ];

  const exact = candidates.find((c) => c.fits);
  if (exact) {
    const pos = {
      top: Math.round(exact.top),
      left: Math.round(exact.left),
    };
    return {
      ...pos,
      placement: exact.placement,
      caret: computeCaret(spot, pos, card, exact.placement),
    };
  }

  // 四侧都放不下时按与亮框重叠面积最小择优
  let best = { top: maxTop, left: maxLeft, overlap: Infinity };
  for (const c of [...candidates, { top: maxTop, left: maxLeft }]) {
    const overlap = overlapArea(spot, {
      top: c.top,
      left: c.left,
      width: card.width,
      height: card.height,
    });
    if (overlap < best.overlap) {
      best = { top: c.top, left: c.left, overlap };
    }
  }

  return {
    top: Math.round(best.top),
    left: Math.round(best.left),
    placement: "fallback",
    caret: null,
  };
}

function caretStyle(caret: CardCaret): {
  className: string;
  style: CSSProperties;
} {
  const base = "pointer-events-none absolute h-2.5 w-2.5 rotate-45 bg-surface";
  switch (caret.side) {
    case "left":
      return {
        className: cn(
          base,
          "-left-[6px] -translate-y-1/2 border-b border-l border-border",
        ),
        style: { top: caret.offset },
      };
    case "right":
      return {
        className: cn(
          base,
          "-right-[6px] -translate-y-1/2 border-r border-t border-border",
        ),
        style: { top: caret.offset },
      };
    case "top":
      return {
        className: cn(
          base,
          "-top-[6px] -translate-x-1/2 border-l border-t border-border",
        ),
        style: { left: caret.offset },
      };
    case "bottom":
      return {
        className: cn(
          base,
          "-bottom-[6px] -translate-x-1/2 border-b border-r border-border",
        ),
        style: { left: caret.offset },
      };
  }
}

interface OnboardingTourProps {
  open: boolean;
  /** 跳过、关闭、完成、按 Esc 都走这里 */
  onClose: () => void;
  /** 切到应用 / 用量 / 授权中心步骤时联动切换页面，离开或关闭时回到供应商页 */
  onNavigatePage?: (page: TourPage) => void;
  /** 关掉的功能不讲：对应的步骤跳过 */
  disabledFeatures?: AppSettings["disabledFeatures"];
  /** 要用户做的选择，带在「应用」「共用功能」「连接模式」三步里 */
  setup?: TourSetup;
}

/**
 * 使用教程：压暗非关注区域，在真实界面元素上开出圆角亮框，旁边放置引导卡片。
 * 要圈的元素不在当前界面上时（比如当前应用没有模式切换），这一步退回居中卡片。
 * 首次启动时由 FirstRunNoticeDialog 打开，设置 → 关于页可随时重新打开。
 */
export function OnboardingTour({
  open,
  onClose,
  onNavigatePage,
  disabledFeatures,
  setup,
}: OnboardingTourProps) {
  const { t } = useTranslation();
  const titleId = useId();
  const descId = useId();
  const maskId = useId();
  // 按 id 记停在哪一步：功能全关掉时「共用功能」一步会消失，记序号就会多跳一步
  const [stepId, setStepId] = useState(TOUR_STEPS[0].id);
  const [target, setTarget] = useState<MeasuredTarget>(NO_TARGET);
  const [viewport, setViewport] = useState<Viewport>(readViewport);
  const [cardSize, setCardSize] = useState({ width: 360, height: 220 });
  const cardRef = useRef<HTMLDivElement>(null);
  const primaryRef = useRef<HTMLButtonElement>(null);
  const visitedSubPageRef = useRef(false);
  const pinnedRef = useRef<{ key: string; stepId: string; box: Rect } | null>(
    null,
  );
  const onNavigatePageRef = useRef(onNavigatePage);
  onNavigatePageRef.current = onNavigatePage;

  // 关掉时回到第一步、清掉亮框：重新打开时第一帧不会带着上次最后一步的圈
  useEffect(() => {
    if (open) return;
    setStepId(TOUR_STEPS[0].id);
    setTarget(NO_TARGET);
  }, [open]);

  const hasSetup = setup !== undefined;
  const [applying, setApplying] = useState(false);
  const importsOnFinish = setup?.importsOnFinish ?? false;
  const disabledKey = disabledFeatures?.join() ?? "";
  const steps = useMemo(
    () =>
      TOUR_STEPS.filter(
        (candidate) =>
          (hasSetup && candidate.choice) ||
          !candidate.features ||
          candidate.features.some((feature) =>
            isFeatureEnabled({ disabledFeatures }, feature),
          ),
      ).map((candidate): TourStep => {
        if (hasSetup && candidate.choice) {
          // 全新安装在「应用」一步跳过，只启用默认勾选的；其他人跳过不改现在的
          const choice =
            importsOnFinish && candidate.choice.kind === "apps"
              ? {
                  ...candidate.choice,
                  calloutKey: "tutorial.setup.appsCalloutNewInstall",
                }
              : candidate.choice;
          return { ...candidate, ...choice, choice };
        }
        if (hasSetup && candidate.id === "more") {
          return {
            ...candidate,
            bodyKeys: [...candidate.bodyKeys, "tutorial.more.replay"],
            calloutKey: "tutorial.setup.finishCallout",
          };
        }
        if (importsOnFinish && candidate.id === "providers") {
          return {
            ...candidate,
            targets: candidate.targets.map((item) =>
              item.bodyKeys
                ? { ...item, bodyKeys: ["tutorial.setup.providersPending"] }
                : item,
            ),
          };
        }
        // 聚合关着：标题和说明都不提它
        if (
          candidate.modeItems &&
          !isFeatureEnabled({ disabledFeatures }, "stack")
        ) {
          return {
            ...candidate,
            titleKey: "mode.tabsLabel",
            modeItems: candidate.modeItems.filter(
              (item) => item.mode !== "stack",
            ),
          };
        }
        return candidate;
      }),
    // 名单每次渲染可能是新数组，内容变没变看 disabledKey
    [disabledKey, hasSetup, importsOnFinish],
  );
  // 应用没选好时，那一步之后去不了
  const lastReachable =
    setup && !(setup.canConfirmApps && setup.confirmed.includes("apps"))
      ? steps.findIndex((candidate) => candidate.choice?.kind === "apps")
      : steps.length - 1;
  // 停着的那一步消失了（教程开着时功能开关变了）：停在同一个位置，也就是它的下一步
  const lastIndexRef = useRef(0);
  const foundIndex = steps.findIndex((candidate) => candidate.id === stepId);
  const index = Math.min(
    foundIndex >= 0 ? foundIndex : lastIndexRef.current,
    lastReachable,
  );
  useEffect(() => {
    lastIndexRef.current = index;
  }, [index]);
  const step = steps[index];
  const choice = hasSetup ? step.choice?.kind : undefined;
  const matchedTarget = target.match >= 0 ? step.targets[target.match] : null;
  const bodyKeys = matchedTarget?.bodyKeys ?? step.bodyKeys;
  const calloutKey = matchedTarget
    ? matchedTarget.calloutKey === undefined
      ? step.calloutKey
      : matchedTarget.calloutKey
    : (step.missingCalloutKey ?? step.calloutKey);
  const showCallout =
    calloutKey &&
    !(
      choice &&
      calloutKey === step.choice?.calloutKey &&
      setup?.confirmed.includes(choice)
    );
  const isFirst = index === 0;
  const isLast = index === steps.length - 1;
  const Icon = step.icon;

  // 走到「应用 / 用量统计 / 授权中心」步骤时自动切换页面；离开或关掉教程时回到供应商页
  useEffect(() => {
    if (!open) {
      if (visitedSubPageRef.current) {
        visitedSubPageRef.current = false;
        onNavigatePageRef.current?.("providers");
      }
      return;
    }
    if (step.page) {
      visitedSubPageRef.current = true;
      onNavigatePageRef.current?.(step.page);
    } else if (visitedSubPageRef.current) {
      visitedSubPageRef.current = false;
      onNavigatePageRef.current?.("providers");
    }
  }, [open, step]);

  // 换步骤时把焦点放到主按钮上
  useEffect(() => {
    if (!open) return;
    primaryRef.current?.focus();
  }, [open, step.id]);

  // 换步骤或懒加载页面挂载出锚点后，把要圈的元素滚进视野（赶在下面量位置之前）
  useLayoutEffect(() => {
    if (!open) return;
    const first = step.targets
      .flatMap((tItem) => tItem.groups.flat())
      .map(findAnchor)
      .find(Boolean);
    first?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [open, step, target.match]);

  // 切换步骤或匹配分支后，在绘制前同步量一次卡片尺寸，避免首帧位置跳变
  useLayoutEffect(() => {
    if (!open) return;
    const card = cardRef.current;
    if (!card) return;
    const w = card.offsetWidth;
    const h = card.offsetHeight;
    if (w > 0 && h > 0) {
      setCardSize((prev) =>
        prev.width === w && prev.height === h ? prev : { width: w, height: h },
      );
    }
  }, [open, index, target.match]);

  // 打开期间每帧同步亮框、窗口尺寸与卡片尺寸：侧栏收起展开、窗口缩放、懒加载晚到都能跟上。
  // 第一次在绘制前量好，新的一步直接出现在该在的位置
  useLayoutEffect(() => {
    if (!open) return;
    let frame = 0;
    let last: MeasuredTarget | undefined;
    let lastVp = readViewport();
    setViewport(lastVp);
    let lastW = 0;
    let lastH = 0;

    const tick = () => {
      const vp = readViewport();
      if (vp.width !== lastVp.width || vp.height !== lastVp.height) {
        lastVp = vp;
        setViewport(vp);
      }

      const next = measureTargets(step.targets, vp);
      if (
        !last ||
        next.match !== last.match ||
        !sameRects(next.rects, last.rects)
      ) {
        last = next;
        setTarget({ ...next, stepId: step.id });
      }

      const card = cardRef.current;
      if (card && (card.offsetWidth !== lastW || card.offsetHeight !== lastH)) {
        lastW = card.offsetWidth;
        lastH = card.offsetHeight;
        if (lastW > 0 && lastH > 0) {
          setCardSize({ width: lastW, height: lastH });
        }
      }
      frame = requestAnimationFrame(tick);
    };
    tick();
    return () => cancelAnimationFrame(frame);
  }, [open, step]);

  // 要切页面的步骤，新页面挂载出锚点之前卡片没处放：先不显示，免得在中间闪一下再跳过去
  const [settledStepId, setSettledStepId] = useState<string | null>(null);
  useEffect(() => {
    if (!open || !step.page) return;
    const timer = setTimeout(() => setSettledStepId(step.id), PAGE_SETTLE_MS);
    return () => {
      clearTimeout(timer);
      setSettledStepId(null);
    };
  }, [open, step]);
  const waitingForPage =
    step.page !== undefined && target.match < 0 && settledStepId !== step.id;

  const goTo = (next: number) => {
    // 从选择的那一步往下走（按钮、方向键、进度点）都算选好了
    if (setup && choice && next > index) {
      if (choice === "apps" && !setup.canConfirmApps) return;
      setup.onConfirm(choice);
    }
    setStepId(steps[clamp(next, 0, steps.length - 1)].id);
  };

  const finishSetup = async () => {
    if (!setup || applying) return;
    setApplying(true);
    try {
      await setup.onFinish();
    } catch {
      // 宿主自己提示；停在这一步，可以退回去改了再试
    } finally {
      setApplying(false);
    }
  };

  const goNext = () => {
    if (isLast && setup) void finishSetup();
    else if (isLast) onClose();
    else goTo(index + 1);
  };
  const goBack = () => goTo(index - 1);

  const keyState = {
    isFirst,
    isLast,
    onClose,
    goTo,
    index,
    canGoForward: choice === "apps" || index < lastReachable,
    // 最后一步要保存时得点按钮，方向键不替用户按
    savesOnFinish: hasSetup,
    applying,
  };
  const keyStateRef = useRef(keyState);
  keyStateRef.current = keyState;

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      const {
        isFirst: firstStep,
        isLast: lastStep,
        onClose: closeTour,
        goTo: goToStep,
        index: at,
        canGoForward,
        savesOnFinish,
        applying: applyingSetup,
      } = keyStateRef.current;
      // 正在保存初始设置：先别让人关掉或翻页，免得「跳过＝全部启用」和刚选的撞在一起
      if (applyingSetup) {
        if (["Escape", "ArrowLeft", "ArrowRight"].includes(event.key)) {
          event.preventDefault();
          event.stopPropagation();
        }
        return;
      }

      // 教程开启期间拦截会修改底层页面或布局的全局快捷键（如 Cmd/Ctrl+F、Cmd/Ctrl+,、Cmd/Ctrl+\）
      if (
        (event.metaKey || event.ctrlKey) &&
        ["f", ",", "\\"].includes(event.key.toLowerCase())
      ) {
        event.preventDefault();
        event.stopPropagation();
        return;
      }

      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        closeTour();
      } else if (event.key === "ArrowRight") {
        event.preventDefault();
        event.stopPropagation();
        if (lastStep) {
          if (!savesOnFinish) closeTour();
        } else if (canGoForward) goToStep(at + 1);
      } else if (event.key === "ArrowLeft" && !firstStep) {
        event.preventDefault();
        event.stopPropagation();
        goToStep(at - 1);
      } else if (event.key === "Tab") {
        // 焦点只在卡片里的按钮间打转，不会跑到压暗的界面上
        const buttons = Array.from(
          cardRef.current?.querySelectorAll<HTMLElement>(
            "button:not(:disabled), input:not(:disabled)",
          ) ?? [],
        );
        if (buttons.length === 0) return;
        const focused = buttons.indexOf(document.activeElement as HTMLElement);
        const next =
          focused === -1
            ? event.shiftKey
              ? buttons.length - 1
              : 0
            : event.shiftKey
              ? (focused <= 0 ? buttons.length : focused) - 1
              : (focused + 1) % buttons.length;
        event.preventDefault();
        event.stopPropagation();
        buttons[next].focus();
      }
    };

    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [open]);

  if (!open) return null;

  const spots = target.rects;
  const anchorBox = unionRect(spots);
  // 勾选时侧栏跟着增减，圈的范围会变：卡片按刚走到这一步时的范围放，不在鼠标底下挪动
  const pinKey = `${step.id}:${viewport.width}x${viewport.height}`;
  // 只管停在这一步的时候：离开再回来，要圈的可能已经不在了（比如关掉了路由）
  if (pinnedRef.current && pinnedRef.current.stepId !== step.id) {
    pinnedRef.current = null;
  }
  if (
    choice &&
    anchorBox &&
    target.stepId === step.id &&
    pinnedRef.current?.key !== pinKey
  ) {
    pinnedRef.current = { key: pinKey, stepId: step.id, box: anchorBox };
  }
  const pinnedBox =
    choice && pinnedRef.current?.key === pinKey ? pinnedRef.current.box : null;
  const cardPos = placeCard(pinnedBox ?? anchorBox, cardSize, viewport);
  const caret = cardPos.caret ? caretStyle(cardPos.caret) : null;

  return createPortal(
    <div className="fixed inset-0 z-[110]" data-testid="onboarding-tour">
      {/* 整片挡住点击：教程期间不让误点到下面的界面，也不让点击遮罩抢走按钮焦点 */}
      <div
        className="absolute inset-0"
        aria-hidden="true"
        data-testid="tour-backdrop"
        onMouseDown={(event) => event.preventDefault()}
      />

      {/* SVG 遮罩：支持同时挖出多个独立圆角亮框，且居中步骤无需出现缩放点 */}
      <svg
        aria-hidden="true"
        className="pointer-events-none fixed inset-0 h-full w-full"
      >
        <defs>
          <mask id={maskId}>
            <rect x="0" y="0" width="100%" height="100%" fill="white" />
            {spots.map((spot, i) => (
              <rect
                key={i}
                x={spot.left}
                y={spot.top}
                width={spot.width}
                height={spot.height}
                rx={10}
                ry={10}
                fill="black"
              />
            ))}
          </mask>
        </defs>
        <rect
          x="0"
          y="0"
          width="100%"
          height="100%"
          mask={`url(#${maskId})`}
          className="fill-black/45 dark:fill-black/60"
        />
      </svg>

      <ModalDragStrip />

      {/* 每个亮框自己的高亮描边与轻柔外发光 */}
      {spots.map((spot, i) => (
        <div
          key={i}
          aria-hidden="true"
          data-testid="tour-spotlight"
          className="pointer-events-none fixed rounded-[10px] ring-2 ring-action shadow-[0_0_0_4px_rgba(249,115,22,0.16)]"
          style={{
            top: spot.top,
            left: spot.left,
            width: spot.width,
            height: spot.height,
          }}
        />
      ))}

      {/* 位置不加过渡：宽高是瞬间变的，只让位置慢慢滑会看着像抖动 */}
      <div
        ref={cardRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={descId}
        tabIndex={-1}
        className={cn(
          "fixed flex max-h-[calc(100vh-24px)] max-w-[calc(100vw-24px)] flex-col rounded-dialog border border-border bg-surface text-fg-1 shadow-v7-lg focus:outline-none",
          choice === "features"
            ? "w-[580px]"
            : choice || (setup && isLast)
              ? "w-[440px]"
              : "w-[360px]",
          // 只是看不见：焦点和读屏照常
          waitingForPage && "opacity-0",
        )}
        style={{ top: cardPos.top, left: cardPos.left }}
      >
        {caret && (
          <span
            aria-hidden="true"
            className={caret.className}
            style={caret.style}
          />
        )}

        <div className="flex items-center gap-2.5 px-5 pb-2.5 pt-4">
          <span
            aria-hidden="true"
            className="flex h-7 w-7 shrink-0 items-center justify-center rounded-control bg-action-soft text-action-text"
          >
            <Icon className="h-4 w-4" />
          </span>
          <h2
            id={titleId}
            className="m-0 min-w-0 flex-1 text-title font-semibold text-fg-1"
          >
            {t(step.titleKey)}
          </h2>
          <span className="shrink-0 text-caption font-medium tabular-nums text-fg-3">
            {t("tutorial.stepCounter", {
              current: index + 1,
              total: steps.length,
              defaultValue: `${index + 1} / ${steps.length}`,
            })}
          </span>
          {!isLast && (
            <Button
              type="button"
              variant="quiet"
              size="compact"
              onClick={onClose}
              disabled={applying}
              className="-me-2 shrink-0 px-2 text-caption text-fg-3 hover:text-fg-1"
            >
              {t("tutorial.skip")}
            </Button>
          )}
        </div>

        <div
          id={descId}
          className="min-h-0 flex-auto space-y-2.5 overflow-y-auto px-5 pb-4 pt-1"
        >
          {bodyKeys.map((key) => (
            <p
              key={key}
              className="m-0 whitespace-pre-line text-body leading-relaxed text-fg-2"
            >
              {t(key)}
            </p>
          ))}

          {step.modeItems && choice !== "modes" && (
            <div className="divide-y divide-border overflow-hidden rounded-panel border border-border bg-muted/40">
              {step.modeItems.map((item) => (
                <div
                  key={item.mode}
                  className="flex items-start gap-2.5 px-3 py-2"
                >
                  <span
                    aria-hidden="true"
                    className={cn(
                      "mt-[6px] h-2 w-2 shrink-0 rounded-full",
                      MODE_DOT_CLASS[item.mode],
                    )}
                  />
                  <div className="min-w-0">
                    <div className="text-caption font-semibold text-fg-1">
                      {t(item.titleKey)}
                    </div>
                    <div className="text-caption leading-relaxed text-fg-2">
                      {t(item.descKey)}
                    </div>
                  </div>
                </div>
              ))}
            </div>
          )}

          {choice === "apps" && setup?.appsContent}
          {choice === "features" && setup?.featuresContent}
          {choice === "modes" && setup?.modesContent}

          {showCallout && (
            <div className="rounded-panel border border-border bg-muted/70 px-3 py-2 text-caption leading-relaxed text-fg-2">
              {t(calloutKey)}
            </div>
          )}
        </div>

        <div className="flex items-center justify-between gap-3 border-t border-border px-5 py-3">
          <div
            className="flex items-center gap-0.5"
            role="group"
            aria-label={t("tutorial.progress", {
              current: index + 1,
              total: steps.length,
            })}
          >
            {steps.map((s, i) => (
              <button
                key={s.id}
                type="button"
                disabled={i > lastReachable}
                onClick={() => goTo(i)}
                aria-label={t("tutorial.progress", {
                  current: i + 1,
                  total: steps.length,
                })}
                aria-current={i === index ? "step" : undefined}
                className="flex items-center justify-center px-0.5 py-1.5 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring rounded-sm"
              >
                <span
                  className={cn(
                    "h-1.5 rounded-full transition-all",
                    i === index
                      ? "w-4 bg-action"
                      : i > lastReachable
                        ? "w-1.5 bg-border"
                        : "w-1.5 bg-border-strong hover:bg-fg-3",
                  )}
                />
              </button>
            ))}
          </div>
          <div className="flex items-center gap-2">
            {!isFirst && (
              <Button
                variant="neutral"
                size="compact"
                onClick={goBack}
                disabled={applying}
              >
                {t("tutorial.back")}
              </Button>
            )}
            <Button
              ref={primaryRef}
              variant="solid"
              size="compact"
              onClick={goNext}
              disabled={
                applying || (choice === "apps" && !setup?.canConfirmApps)
              }
            >
              {t(
                !isLast
                  ? "tutorial.next"
                  : applying
                    ? "common.saving"
                    : setup
                      ? "tutorial.setup.finish"
                      : "tutorial.done",
              )}
            </Button>
          </div>
        </div>
      </div>
    </div>,
    document.body,
  );
}
