import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from "react";
import { listen } from "@tauri-apps/api/event";
import { useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  Check,
  ChevronLeft,
  ChevronRight,
  Download,
  ExternalLink,
  Feather,
  Loader2,
  Plus,
  Power,
  Search,
  Settings,
} from "lucide-react";
import { AppGlyph } from "@/components/shell/AppGlyph";
import { ProviderIcon } from "@/components/ProviderIcon";
import { QuotaMeter } from "@/components/quota/QuotaMeter";
import { computeQuotaPace, type QuotaPace } from "@/components/quota/quotaPace";
import {
  isLanguage,
  languageFromLocale,
  syncDocumentLanguage,
} from "@/i18n/languages";
import { cn } from "@/lib/utils";
import type { AppMode } from "@/types/proxy";
import {
  CHANGED_EVENT,
  GLASS_EVENT,
  HIDE_EVENT,
  SHOW_EVENT,
  trayPanelApi,
  type CardRect,
  type PanelApp,
  type PanelPlacement,
  type PanelQuota,
  type PanelRow,
  type PanelTexts,
  type TrayPanelState,
} from "./api";
import { aimingAt, type Point } from "./menuAim";
import { usePanelTheme } from "./usePanelTheme";

const LANGUAGE_KEY = "language";

const LazyUsageTab = lazy(async () => {
  const [{ i18nReady, syncLanguageFromSettings }, { UsageTab }] =
    await Promise.all([import("@/i18n"), import("./UsageTab")]);
  await i18nReady;
  try {
    const stored = window.localStorage.getItem(LANGUAGE_KEY);
    if (stored) {
      await syncLanguageFromSettings(stored);
    }
  } catch {
    // 读不到沿用当前语言
  }
  return { default: UsageTab };
});

type Tab = "config" | "usage";
const TAB_KEY = "cc-switch-tray-tab";
/** 使用固定画布时，窗口在一次弹出里的最大高度 */
const CANVAS_MAX_HEIGHT = 760;
/**
 * 主面板最高可以撑满画布：应用行带着额度条，几个应用就能超过 620，
 * 屏幕放得下时不该让最后一行藏在滚动区里（#10034）。屏幕更矮时仍按可用高度收。
 */
const MAIN_MAX_HEIGHT = CANVAS_MAX_HEIGHT;
/** 分开摆时窗口四周留的透明边距，给卡片的阴影（系统窗口阴影已关掉） */
const SHADOW_MARGIN = 16;
const SUB_MAX_HEIGHT = 480;
/** 悬停多久展开子面板；已经展开时换应用不等，只有鼠标正朝子面板移动才暂缓 */
const HOVER_OPEN_MS = 50;
/** 正朝子面板移动时隔这么久再看一次：鼠标停下了或偏离了就切换 */
const AIM_RECHECK_MS = 120;
/**
 * 冷开（还没有上次的内容）时最多等数据这么久：平时几十毫秒就到，首帧就是完整内容；
 * 库被长事务占着（启动期的会话用量导入）时等满就不再等，先出头部和底栏，「退出」不能等它。
 */
const COLD_DATA_WAIT_MS = 100;
/** 鼠标停在主面板里不是应用行的项上（`hovered` 的取值） */
const OTHER_ITEM = "";

const ROW_HOVER = "hover:bg-black/[0.06] dark:hover:bg-white/[0.08]";
const FOCUS_RING =
  "outline-none focus-visible:ring-2 focus-visible:ring-blue-500/60";

function readTab(): Tab {
  try {
    return window.localStorage.getItem(TAB_KEY) === "usage"
      ? "usage"
      : "config";
  } catch {
    return "config";
  }
}

/** 分开摆时窗口的纵向范围（相对贴图标那条边）。 */
function floatingCanvas(p: PanelPlacement, maxHeight = CANVAS_MAX_HEIGHT) {
  return p.edge === "top"
    ? { top: 0, bottom: Math.min(p.boundsBottom, maxHeight) }
    : { top: Math.max(p.boundsTop, -maxHeight), bottom: 0 };
}

function clamp(value: number, min: number, max: number) {
  return Math.min(Math.max(value, min), Math.max(min, max));
}

// ─── 额度 ────────────────────────────────────────────────────────────────────

/**
 * 还有多久重置，写短：最多两级（天+小时、小时+分、分），零的那级不写；
 * 不足一分钟按一分钟算，已经过了的不写。
 */
export function formatResetIn(
  iso: string,
  now: Date,
  texts: PanelTexts,
): string | null {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime()) || at <= now) return null;
  const totalMinutes = Math.max(
    1,
    Math.floor((at.getTime() - now.getTime()) / 60_000),
  );
  const days = Math.floor(totalMinutes / 1440);
  const hours = Math.floor((totalMinutes % 1440) / 60);
  const minutes = totalMinutes % 60;
  const unit = (template: string, n: number) =>
    template.replace("{n}", String(n));
  const parts =
    days > 0
      ? [
          unit(texts.durationDays, days),
          hours > 0 && unit(texts.durationHours, hours),
        ]
      : hours > 0
        ? [
            unit(texts.durationHours, hours),
            minutes > 0 && unit(texts.durationMinutes, minutes),
          ]
        : [unit(texts.durationMinutes, minutes)];
  return texts.resetsIn.replace(
    "{when}",
    parts.filter(Boolean).join(texts.durationSep),
  );
}

/**
 * 紧凑重置倒计时（如 `1d7h`、`4h47m`、`12m`，与主界面 `countdownStr` 风格一致），
 * 统一列宽、避免挤压进度条；完整本地化文案仍通过 `formatResetIn` 挂在 `title` 上。
 */
export function formatResetCompact(iso: string, now: Date): string | null {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime()) || at <= now) return null;
  const totalMinutes = Math.max(
    1,
    Math.floor((at.getTime() - now.getTime()) / 60_000),
  );
  const days = Math.floor(totalMinutes / 1440);
  const hours = Math.floor((totalMinutes % 1440) / 60);
  const minutes = totalMinutes % 60;
  if (days > 0) return hours > 0 ? `${days}d${hours}h` : `${days}d`;
  if (hours > 0) return minutes > 0 ? `${hours}h${minutes}m` : `${hours}h`;
  return `${minutes}m`;
}

function quotaHasReset(
  quota: PanelQuota | null | undefined,
  now: Date,
): boolean {
  if (!quota) return false;
  return quota.lines.some(
    (line) => line.resetsAt && formatResetCompact(line.resetsAt, now),
  );
}

/**
 * 短档名列宽：同一块面板里的各应用 / 各账号共用一个宽度，进度条才对得齐；
 * 按其中最长的短档名放宽（Antigravity 的「Gemini 7d」、Kimi 的「Mo total」），至少 50px。
 * `ch` 按额度网格的字号算，多留 1ch 给粗体。
 */
function shortLabelWidth(quotas: Array<PanelQuota | null | undefined>): string {
  const longest = Math.max(
    0,
    ...quotas.flatMap(
      (quota) => quota?.lines.map((line) => line.shortLabel?.length ?? 0) ?? [],
    ),
  );
  return `max(50px, ${longest + 1}ch)`;
}

/** 进度条画多长：「已用」显示时画已用的部分，同主界面额度条。 */
function barPercent(left: number, showsUsed: boolean | undefined): number {
  return Math.max(showsUsed ? 100 - left : left, 2);
}

/** 托盘面板悬停提示里的进度对比说明 */
function formatTrayPaceHint(
  texts: PanelTexts,
  pace: QuotaPace | null,
): string | null {
  if (!pace) return null;
  const template =
    pace.status === "fast"
      ? (texts.paceFast ?? texts.paceAhead)
      : pace.status === "ahead"
        ? texts.paceAhead
        : pace.status === "behind"
          ? texts.paceBehind
          : texts.paceOnPace;
  if (!template) return null;
  return template
    .replace("{elapsed}", String(pace.elapsedRounded))
    .replace("{diff}", String(Math.abs(pace.deltaPercent)));
}

/** 单行余额（含 0 / 欠费）收进标题行右侧纵向居中展示，省去一整行高度。 */
function singleInlineBalance(quota: PanelQuota | null) {
  if (!quota || quota.note || (quota.resetCredits ?? 0) > 0) return null;
  if (quota.lines.length !== 1) return null;
  const line = quota.lines[0];
  if (line.left != null || !line.emphasis) return null;
  return line;
}

function ResetCreditsBadge({
  count,
  texts,
}: {
  count: number;
  texts: PanelTexts;
}) {
  return (
    <span
      title={texts.resetCredits.replace("{count}", String(count))}
      className="shrink-0 rounded bg-black/[0.06] px-1.5 py-px text-[10.5px] font-medium tabular-nums text-muted-foreground dark:bg-white/[0.1]"
    >
      ↻×{count}
    </span>
  );
}

/** 只给未预警时的数值上绿色（「余额 82.10 CNY」里的金额），和主界面 `TONE_TEXT.normal` 同色。 */
function EmphasizedText({
  text,
  emphasis,
  warn = false,
}: {
  text: string;
  emphasis: string | null;
  warn?: boolean;
}) {
  const at = !warn && emphasis ? text.lastIndexOf(emphasis) : -1;
  if (!emphasis || at < 0) return <>{text}</>;
  return (
    <>
      {text.slice(0, at)}
      <span className="text-green-600 dark:text-green-400">{emphasis}</span>
      {text.slice(at + emphasis.length)}
    </>
  );
}

/** 托盘面板保持打开时每 30 秒刷新一次当前时刻，跨过重置点后自动隐藏过期倒计时与时间进度线 */
function usePanelClock(active: boolean) {
  const [, setTick] = useState(0);
  useEffect(() => {
    if (!active) return;
    const timer = setInterval(() => setTick((n) => n + 1), 30_000);
    return () => clearInterval(timer);
  }, [active]);
}

function QuotaBlock({
  quota,
  texts,
  now,
  compact = false,
  inlineResetCredits = false,
  reserveResetCol = false,
  labelWidth = "50px",
}: {
  quota: PanelQuota;
  texts: PanelTexts;
  now: Date;
  /** 子面板里：间距更紧 */
  compact?: boolean;
  /** 重置次数已内联到标题行，不再单独占一行 */
  inlineResetCredits?: boolean;
  /** 同面板有其它应用带重置时间时，无重置时间的块也保留第四列让进度条对齐 */
  reserveResetCol?: boolean;
  /** 短档名列宽（`shortLabelWidth`），同一面板共用 */
  labelWidth?: string;
}) {
  const showResetCredits =
    !inlineResetCredits && quota.resetCredits != null && quota.resetCredits > 0;
  if (quota.lines.length === 0 && !quota.note && !showResetCredits) {
    return null;
  }
  const nowMs = now.getTime();
  const display = quota.showsUsed ? "used" : "left";
  // 每档都显示，同主界面卡片（Antigravity 有 4–5 档，截断会丢掉周限）；面板超高时滚动
  const lines = quota.lines.map((line) => {
    const pace = quota.hidePace
      ? null
      : computeQuotaPace({
          left: line.left,
          resetsAt: line.resetsAt,
          windowMs:
            line.windowSeconds != null && line.windowSeconds > 0
              ? line.windowSeconds * 1000
              : null,
          now: nowMs,
          queriedAt: quota.queriedAt,
          display,
        });
    const when = line.resetsAt
      ? formatResetIn(line.resetsAt, now, texts)
      : null;
    const paceHint = formatTrayPaceHint(texts, pace);
    const barTitle = [when, paceHint].filter(Boolean).join(" · ") || undefined;
    return {
      ...line,
      pace,
      barTitle,
      when,
      whenCompact: line.resetsAt
        ? formatResetCompact(line.resetsAt, now)
        : null,
    };
  });
  const allCompactTiers =
    lines.length > 0 &&
    lines.every((line) => line.shortLabel && line.left != null);
  const hasWhen = lines.some((line) => line.when);
  const showResetCol = hasWhen || reserveResetCol;

  if (allCompactTiers) {
    return (
      <div
        data-quota-grid={showResetCol ? "4col" : "3col"}
        className={cn(
          // 字号同短档名，`labelWidth` 里的 ch 才按它算
          "grid items-center gap-x-2 gap-y-1 text-[11.5px]",
          compact ? "mt-1" : "mt-1.5",
        )}
        style={{
          gridTemplateColumns: `${labelWidth} minmax(1.5rem,1fr) 34px${
            showResetCol ? " 60px" : ""
          }`,
        }}
      >
        {lines.map((line, index) => {
          const left = line.left ?? 0;
          const displayPct = Math.round(quota.showsUsed ? 100 - left : left);
          return (
            <div key={index} className="contents">
              <span
                title={line.text}
                className={cn(
                  "truncate text-[11.5px] font-medium",
                  line.warn ? "text-amber-500" : "text-muted-foreground",
                )}
              >
                {line.shortLabel}
              </span>
              <QuotaMeter
                percent={barPercent(left, quota.showsUsed)}
                fillClassName={
                  left <= 0
                    ? "bg-red-500"
                    : line.warn
                      ? "bg-amber-500"
                      : "bg-blue-500"
                }
                trackClassName="bg-black/10 dark:bg-white/10"
                pace={line.pace}
                display={display}
                tone={left <= 0 ? "danger" : line.warn ? "warning" : "normal"}
                variant="tray"
                title={line.barTitle}
              />
              <span
                className={cn(
                  "text-right text-[11.5px] font-medium tabular-nums",
                  line.warn ? "text-amber-500" : "text-foreground/80",
                )}
              >
                {displayPct}%
              </span>
              {showResetCol && (
                <span
                  title={line.barTitle ?? line.when ?? undefined}
                  className="justify-self-end whitespace-nowrap font-mono text-[12px] tabular-nums text-muted-foreground"
                >
                  {line.whenCompact ? `↻${line.whenCompact}` : ""}
                </span>
              )}
            </div>
          );
        })}
        {showResetCredits && (
          <span className="col-span-full text-[11px] text-muted-foreground">
            {texts.resetCredits.replace("{count}", String(quota.resetCredits))}
          </span>
        )}
        {quota.note && (
          <span className="col-span-full text-[11px] text-amber-500">
            {quota.note}
          </span>
        )}
      </div>
    );
  }

  // 非标准档位（余额、自定义脚本、无短档名数据）：沿用原三列排版
  return (
    <div
      className={cn(
        "grid items-center gap-x-2 gap-y-1",
        hasWhen
          ? "grid-cols-[auto_minmax(1.5rem,1fr)_auto]"
          : "grid-cols-[auto_minmax(1.5rem,1fr)]",
        compact ? "mt-1" : "mt-1.5",
      )}
    >
      {lines.map((line, index) => {
        return (
          <div key={index} className="contents">
            <span
              className={cn(
                "whitespace-nowrap text-[11.5px] tabular-nums",
                line.warn ? "text-amber-500" : "text-muted-foreground",
              )}
            >
              <EmphasizedText
                text={line.text}
                emphasis={line.emphasis}
                warn={line.warn}
              />
            </span>
            {line.left == null ? (
              <span />
            ) : (
              <QuotaMeter
                percent={barPercent(line.left, quota.showsUsed)}
                fillClassName={
                  line.left <= 0
                    ? "bg-red-500"
                    : line.warn
                      ? "bg-amber-500"
                      : "bg-blue-500"
                }
                trackClassName="bg-black/10 dark:bg-white/10"
                pace={line.pace}
                display={display}
                tone={
                  line.left <= 0 ? "danger" : line.warn ? "warning" : "normal"
                }
                variant="tray"
                title={line.barTitle}
              />
            )}
            {hasWhen && (
              <span
                title={line.barTitle ?? line.when ?? undefined}
                className="justify-self-end whitespace-nowrap font-mono text-[12px] tabular-nums text-muted-foreground"
              >
                {line.whenCompact ? `↻${line.whenCompact}` : line.when}
              </span>
            )}
          </div>
        );
      })}
      {showResetCredits && (
        <span className="col-span-full text-[11px] text-muted-foreground">
          {texts.resetCredits.replace("{count}", String(quota.resetCredits))}
        </span>
      )}
      {quota.note && (
        <span className="col-span-full text-[11px] text-amber-500">
          {quota.note}
        </span>
      )}
    </div>
  );
}

/**
 * 单行文字，放不下就省略结尾。同一邮箱的几个账号只有 workspace 名称不同，带名称时反过来
 * 先省略前面的卡片名和邮箱；名称自己就放不下时，也给前面留一点宽度。
 */
function RowText({
  text,
  workspace,
  className,
}: {
  text: string;
  workspace?: string | null;
  className?: string;
}) {
  const split = workspace ? text.lastIndexOf(` · ${workspace}`) : -1;
  if (split < 0) {
    return <span className={cn("truncate", className)}>{text}</span>;
  }
  return (
    <span title={text} className={cn(className, "flex min-w-0")}>
      <span className="truncate">{text.slice(0, split)}</span>
      <span className="max-w-[calc(100%-1.5rem)] shrink-0 truncate whitespace-pre">
        {text.slice(split)}
      </span>
    </span>
  );
}

// ─── 主面板的应用行 ───────────────────────────────────────────────────────────

// 模式名用主界面的模式色（与 ModeTabs 的 MODE_TONE.text 同一组 token），一眼分出直连 / 路由 / 聚合。
const MODE_TEXT: Record<AppMode, string> = {
  direct: "text-direct-text",
  route: "text-route-text",
  stack: "text-stack-text",
};

function AppRow({
  app,
  texts,
  now,
  active,
  side,
  reserveResetCol,
  labelWidth,
  onHover,
  onLeave,
  onOpen,
}: {
  app: PanelApp;
  texts: PanelTexts;
  now: Date;
  active: boolean;
  side: "left" | "right";
  reserveResetCol: boolean;
  labelWidth: string;
  onHover: () => void;
  onLeave: () => void;
  onOpen: () => void;
}) {
  const Chevron = side === "left" ? ChevronLeft : ChevronRight;
  const balanceLine = singleInlineBalance(app.quota);
  const resetCredits =
    app.quota?.resetCredits != null && app.quota.resetCredits > 0
      ? app.quota.resetCredits
      : null;

  return (
    <button
      type="button"
      data-app-row={app.app}
      data-nav="app"
      onMouseEnter={onHover}
      onMouseLeave={onLeave}
      onClick={onOpen}
      className={cn(
        // 图标 | 名称 | 右侧（余额 + 箭头，纵向居中）；多档额度另起一行铺到箭头下方
        "grid w-full grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-3 rounded-[10px] px-2.5 py-2 text-left",
        FOCUS_RING,
        active ? "bg-blue-500/[0.16]" : ROW_HOVER,
      )}
    >
      <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-black/[0.05] dark:bg-white/[0.08]">
        <AppGlyph app={app.app} size={20} badgeClassName="bg-transparent" />
      </span>
      <span className="min-w-0">
        <span className="flex items-center gap-1.5">
          <span
            className={cn(
              "truncate text-[13.5px] font-semibold",
              active && "text-blue-500",
            )}
          >
            {app.name}
          </span>
          {app.attention && (
            <span className="shrink-0 rounded bg-amber-500/15 px-1 text-[10px] font-medium text-amber-600 dark:text-amber-400">
              {app.attention}
            </span>
          )}
          {resetCredits != null && (
            <ResetCreditsBadge count={resetCredits} texts={texts} />
          )}
        </span>
        <span
          className={cn(
            "text-xs text-muted-foreground",
            app.currentWorkspace ? "flex whitespace-pre" : "block truncate",
          )}
        >
          {app.addId ? (
            app.addText
          ) : (
            <>
              {app.currentWorkspace ? (
                <RowText
                  text={`${app.current} · ${app.currentWorkspace}`}
                  workspace={app.currentWorkspace}
                />
              ) : (
                app.current
              )}
              {app.current && app.mode && " · "}
              {app.mode && (
                <span className={cn("font-medium", MODE_TEXT[app.modeKind])}>
                  {app.mode}
                </span>
              )}
            </>
          )}
        </span>
      </span>
      <span className="flex shrink-0 items-center gap-1.5">
        {balanceLine && (
          <span
            title={balanceLine.text}
            className={cn(
              "whitespace-nowrap text-[12px] font-medium tabular-nums",
              balanceLine.warn
                ? "text-amber-600 dark:text-amber-400"
                : "text-green-600 dark:text-green-400",
            )}
          >
            {balanceLine.emphasis}
          </span>
        )}
        {app.addId ? (
          <Plus className="h-4 w-4 shrink-0 text-muted-foreground" />
        ) : (
          <Chevron className="h-4 w-4 shrink-0 text-muted-foreground" />
        )}
      </span>
      {app.quota && !balanceLine && (
        <span className="col-span-2 col-start-2 min-w-0">
          <QuotaBlock
            quota={app.quota}
            now={now}
            texts={texts}
            inlineResetCredits
            reserveResetCol={reserveResetCol}
            labelWidth={labelWidth}
          />
        </span>
      )}
    </button>
  );
}

// ─── 子面板 ───────────────────────────────────────────────────────────────────

function matches(row: PanelRow, query: string) {
  const haystack = [row.text, row.provider?.name, row.provider?.hint]
    .filter(Boolean)
    .join(" ")
    .toLowerCase();
  return haystack.includes(query);
}

function SubRow({
  row,
  texts,
  now,
  reserveResetCol,
  labelWidth,
  checkedText,
  onAction,
}: {
  row: PanelRow;
  texts: PanelTexts;
  now: Date;
  reserveResetCol: boolean;
  labelWidth: string;
  checkedText: string | null;
  onAction: (id: string) => void;
}) {
  if (row.kind === "separator") {
    return (
      <div className="mx-2 my-1 h-px bg-black/[0.08] dark:bg-white/[0.08]" />
    );
  }
  if (row.kind === "label") {
    return (
      <div className="px-3 py-1 text-[11px] text-muted-foreground">
        {row.text}
      </div>
    );
  }
  const provider = row.provider;
  // workspace 名称可能正好是卡片名里邮箱的一段（me@acme.com 的 acme），带上分隔符再比
  const hintInText = provider?.workspace
    ? ` · ${provider.hint}`
    : provider?.hint;
  const hint =
    provider?.hint && hintInText && !row.text.includes(hintInText)
      ? provider.hint
      : null;
  const inUse = row.checked && provider != null;
  const balanceLine = singleInlineBalance(provider?.quota ?? null);
  const resetCredits =
    provider?.quota?.resetCredits != null && provider.quota.resetCredits > 0
      ? provider.quota.resetCredits
      : null;
  const hasRightCol = inUse || balanceLine != null;
  const hasQuotaBlock = provider?.quota != null && !balanceLine;

  return (
    <button
      type="button"
      data-nav="sub"
      disabled={!row.enabled}
      onClick={() => onAction(row.id)}
      className={cn(
        // 图标 | 名称 | 右侧（余额 / 使用中，纵向居中）；多档额度另起一行铺到右边缘
        "grid w-full gap-x-2.5 rounded-lg px-2.5 py-1.5 text-left",
        hasRightCol
          ? "grid-cols-[auto_minmax(0,1fr)_auto]"
          : "grid-cols-[auto_minmax(0,1fr)]",
        "items-center",
        FOCUS_RING,
        row.enabled ? ROW_HOVER : "cursor-default opacity-55",
      )}
    >
      <span className="flex h-6 w-6 shrink-0 items-center justify-center">
        {row.checked ? (
          <Check className="h-4 w-4 text-blue-500" strokeWidth={2.5} />
        ) : provider ? (
          <ProviderIcon
            icon={provider.icon ?? undefined}
            name={provider.name}
            color={provider.iconColor ?? undefined}
            size={18}
          />
        ) : null}
      </span>
      <span className="min-w-0">
        <span className="flex items-center gap-1.5">
          <RowText
            text={row.text}
            workspace={provider?.workspace}
            className="text-[13px] font-medium"
          />
          {resetCredits != null && (
            <ResetCreditsBadge count={resetCredits} texts={texts} />
          )}
        </span>
        {hint && (
          <RowText
            text={hint}
            workspace={provider?.workspace}
            className="block text-[11px] text-muted-foreground"
          />
        )}
      </span>
      {hasRightCol && (
        <span className="flex shrink-0 items-center gap-1.5">
          {balanceLine && (
            <span
              title={balanceLine.text}
              className={cn(
                "whitespace-nowrap text-[11.5px] font-medium tabular-nums",
                balanceLine.warn
                  ? "text-amber-600 dark:text-amber-400"
                  : "text-green-600 dark:text-green-400",
              )}
            >
              {balanceLine.emphasis}
            </span>
          )}
          {inUse && (
            <span className="text-[11px] font-medium text-blue-500">
              {checkedText ?? texts.inUse}
            </span>
          )}
        </span>
      )}
      {hasQuotaBlock && provider?.quota && (
        <span className="min-w-0 [grid-column:2/-1]">
          <QuotaBlock
            quota={provider.quota}
            now={now}
            texts={texts}
            compact
            inlineResetCredits
            reserveResetCol={reserveResetCol}
            labelWidth={labelWidth}
          />
        </span>
      )}
    </button>
  );
}

function SubPanel({
  app,
  texts,
  now,
  query,
  onQuery,
  onAction,
  searchRef,
}: {
  app: PanelApp;
  texts: PanelTexts;
  now: Date;
  query: string;
  onQuery: (value: string) => void;
  onAction: (id: string) => void;
  searchRef: React.RefObject<HTMLInputElement>;
}) {
  const needle = query.trim().toLowerCase();
  // 额度说明已经写在主面板的应用行下面
  const rows = app.rows.filter((row) => !row.id.endsWith(":quota"));
  const shown = needle
    ? rows.filter((row) => row.kind === "provider" && matches(row, needle))
    : rows;
  const providerCount = rows.filter((row) => row.kind === "provider").length;
  const subHasReset = shown.some((row) =>
    quotaHasReset(row.provider?.quota, now),
  );
  const subLabelWidth = shortLabelWidth(
    shown.map((row) => row.provider?.quota),
  );

  return (
    <>
      <div className="shrink-0 px-4 pb-2 pt-3">
        <div className="truncate text-[14px] font-semibold">{app.name}</div>
        <div className="truncate text-xs text-muted-foreground">
          {app.header ?? texts.switchProvider}
        </div>
      </div>
      {providerCount > 4 && (
        <div className="shrink-0 px-3 pb-2">
          <label className="flex items-center gap-2 rounded-lg bg-black/[0.05] px-2.5 py-1.5 dark:bg-white/[0.08]">
            <Search className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
            <input
              ref={searchRef}
              value={query}
              onChange={(event) => onQuery(event.target.value)}
              placeholder={texts.searchPlaceholder}
              className="min-w-0 flex-1 bg-transparent text-[13px] outline-none placeholder:text-muted-foreground"
              autoCorrect="off"
              autoCapitalize="off"
            />
          </label>
        </div>
      )}
      <div className="tp-scroll min-h-0 flex-1 px-1.5 pb-1.5">
        {shown.length === 0 ? (
          <div className="px-3 py-4 text-center text-xs text-muted-foreground">
            {texts.noMatch}
          </div>
        ) : (
          shown.map((row, index) => (
            <SubRow
              key={`${row.id}-${index}`}
              row={row}
              now={now}
              texts={texts}
              reserveResetCol={subHasReset}
              labelWidth={subLabelWidth}
              checkedText={app.checkedText}
              onAction={onAction}
            />
          ))
        )}
      </div>
    </>
  );
}

function FooterButton({
  icon,
  text,
  title,
  onClick,
  className,
}: {
  icon: React.ReactNode;
  text: string;
  title?: string;
  onClick: () => void;
  className?: string;
}) {
  return (
    <button
      type="button"
      title={title}
      onClick={onClick}
      className={cn(
        "flex min-w-0 items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-[13px]",
        FOCUS_RING,
        ROW_HOVER,
        className,
      )}
    >
      <span className="flex h-5 w-5 shrink-0 items-center justify-center text-muted-foreground">
        {icon}
      </span>
      <span className="truncate">{text}</span>
    </button>
  );
}

// ─── 面板 ─────────────────────────────────────────────────────────────────────

export function TrayPanel() {
  const [nativePlacement, setPlacement] = useState<PanelPlacement | null>(null);
  const [glassUpdate, setGlassUpdate] = useState<Pick<
    PanelPlacement,
    "seq" | "glass"
  > | null>(null);
  const glass =
    glassUpdate && glassUpdate.seq === nativePlacement?.seq
      ? glassUpdate.glass
      : nativePlacement?.glass;
  const layout = nativePlacement?.layout;
  const [pixelRatio, setPixelRatio] = useState(window.devicePixelRatio || 1);
  // 将 CSS 像素换算为原生窗口逻辑像素，适配文本和 WebKit 缩放。
  const coordinateScale =
    nativePlacement &&
    (nativePlacement.platform === "windows" ||
      nativePlacement.platform === "linux")
      ? pixelRatio / nativePlacement.scaleFactor
      : 1;
  const placement = useMemo(
    () =>
      nativePlacement && {
        ...nativePlacement,
        boundsTop: nativePlacement.boundsTop / coordinateScale,
        boundsBottom: nativePlacement.boundsBottom / coordinateScale,
        mainWidth: nativePlacement.mainWidth / coordinateScale,
        subWidth: nativePlacement.subWidth / coordinateScale,
        gap: nativePlacement.gap / coordinateScale,
        radius: nativePlacement.radius / coordinateScale,
      },
    [nativePlacement, coordinateScale],
  );
  const [state, setState] = useState<TrayPanelState | null>(null);
  const [storedTab, setTab] = useState<Tab>(readTab);
  // 用量统计功能关着（设置 → 通用）：没有「用量」页，标签条也不用显示
  const adding = placement?.target === "addProvider";
  const usageTabOn = !adding && state?.usageEnabled !== false;
  const tab: Tab = usageTabOn ? storedTab : "config";
  const [openApp, setOpenApp] = useState<string | null>(null);
  /** 子面板是从另一个应用换过来的（不是刚展开）：内容做一次很短的淡入 */
  const [swapped, setSwapped] = useState(false);
  const [query, setQuery] = useState("");
  const [shownCount, setShownCount] = useState(0);
  const [panelVisible, setPanelVisible] = useState(true);
  const theme = usePanelTheme(shownCount);
  const queryClient = useQueryClient();

  const mainRef = useRef<HTMLDivElement>(null);
  const subRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const hoverTimer = useRef<number | undefined>(undefined);
  /** 最近几次鼠标位置，判断是不是正朝子面板移动 */
  const trail = useRef<Point[]>([]);
  /** 上次因为「正朝子面板移动」而暂缓切换时的鼠标位置 */
  const aimedAt = useRef<Point | null>(null);
  const hovered = useRef<string | null>(null);
  const lastState = useRef("");
  const layoutFrame = useRef<number | undefined>(undefined);
  const lastLayout = useRef("");
  const placementRef = useRef(placement);
  placementRef.current = placement;
  const openAppRef = useRef(openApp);
  openAppRef.current = openApp;
  /** 已经开始处理的最新一次弹出（`seq`） */
  const shownSeq = useRef(0);

  useEffect(() => {
    const update = () => setPixelRatio(window.devicePixelRatio || 1);
    // 跨屏时 DPR 可能晚于显示事件更新，固定画布也不一定触发 resize。
    // 每次 DPR 变化后重新订阅，才能继续检测下一次跨屏或 WebView 缩放。
    const media = window.matchMedia?.(`(resolution: ${pixelRatio}dppx)`);
    media?.addEventListener("change", update);
    window.addEventListener("resize", update);
    update();
    return () => {
      media?.removeEventListener("change", update);
      window.removeEventListener("resize", update);
    };
  }, [pixelRatio]);

  const load = useCallback(async () => {
    const seq = shownSeq.current;
    try {
      const next = await trayPanelApi.state();
      if (seq !== shownSeq.current) return;
      // 额度刷新会连着通知好几次，内容没变就不重新渲染
      const key = JSON.stringify(next);
      if (key === lastState.current) return;
      lastState.current = key;
      setState(next);
    } catch (error) {
      console.error("[TrayPanel] 读取托盘面板数据失败", error);
    }
  }, []);

  // 每次弹出：收起子面板、清空搜索，数据另取，热开不让排版等它——取数要读库，启动期的
  // 会话用量导入可能占着库好几秒，等它就是点了没反应。热开先按上次的内容排版显示，
  // 数据到了再更新；冷开最多等 `COLD_DATA_WAIT_MS`。
  // 设置（币种、趋势图样式）也重新读：面板窗口只隐藏不销毁，主窗口改了设置这边收不到。
  const begin = useCallback(
    async (next: PanelPlacement) => {
      // 窗口刚建好时挂载取回的方位可能晚于、也旧于后来的弹出事件：过期的不用，
      // 否则按旧 seq 回报的尺寸会被后端丢掉，Windows 上面板就不显示了。
      if (next.seq <= shownSeq.current) return;
      shownSeq.current = next.seq;
      setPanelVisible(true);
      try {
        const stored = window.localStorage.getItem(LANGUAGE_KEY);
        // 配置页文案来自后端，不加载 i18n，页面语言在这里跟主窗口存的语言对齐；
        // 还没存过语言（首次安装）时和后端托盘文案一样按系统区域选
        syncDocumentLanguage(
          isLanguage(stored)
            ? stored
            : languageFromLocale(navigator.language ?? ""),
        );
        if (!next.target && stored && readTab() === "usage") {
          void import("@/i18n").then(({ syncLanguageFromSettings }) =>
            syncLanguageFromSettings(stored),
          );
        }
      } catch {
        // 读不到沿用当前语言
      }
      setOpenApp(null);
      setQuery("");
      // 隐藏期间应用顺序或配置可能已变。定向入口不能按旧列表定位或提供添加操作。
      if (next.target) {
        lastState.current = "";
        setState(null);
      }
      const cold = !lastState.current;
      const loading = load();
      void queryClient.invalidateQueries({ queryKey: ["settings"] });
      // 反馈行（切换后的「重启生效」）收起即算看过（后端 `mark_feedback_seen`）：沿用上次
      // 内容时先去掉。缓存键跟着换，收起之后才记下的（还没看过）等数据回来照样显示。
      if (lastState.current) {
        const previous = JSON.parse(lastState.current) as TrayPanelState;
        if (previous.feedback) {
          const cleared = { ...previous, feedback: null };
          lastState.current = JSON.stringify(cleared);
          setState(cleared);
        }
      }
      if (cold) {
        await Promise.race([
          loading,
          new Promise((resolve) =>
            window.setTimeout(resolve, COLD_DATA_WAIT_MS),
          ),
        ]);
        // 等的时候又弹出了一次：按最新那次排版
        if (shownSeq.current !== next.seq) return;
      }
      lastLayout.current = "";
      setShownCount((count) => count + 1);
      setPixelRatio(window.devicePixelRatio || 1);
      // 从原生菜单直达配置，不覆盖普通弹出时记住的标签页。
      setTab(next.target ? "config" : readTab());
      setPlacement(next);
    },
    [load, queryClient],
  );

  useEffect(() => {
    let disposed = false;
    const offs: Array<() => void> = [];
    void (async () => {
      const offGlass = await listen<Pick<PanelPlacement, "seq" | "glass">>(
        GLASS_EVENT,
        ({ payload }) =>
          setGlassUpdate((current) =>
            current && current.seq > payload.seq ? current : payload,
          ),
      );
      const offShow = await listen<PanelPlacement>(SHOW_EVENT, (event) => {
        void begin(event.payload);
      });
      const offHide = await listen(HIDE_EVENT, () => {
        setPanelVisible(false);
      });
      const offChanged = await listen(CHANGED_EVENT, () => void load());
      offs.push(offGlass, offShow, offHide, offChanged);
      if (disposed) {
        offs.forEach((off) => off());
        return;
      }
      // 第一次弹出时窗口是新建的，事件可能早于这里开始监听
      const pending = await trayPanelApi.placement();
      if (pending && !disposed) void begin(pending);
    })();
    return () => {
      disposed = true;
      offs.forEach((off) => off());
    };
  }, [begin, load]);

  useLayoutEffect(() => {
    if (!glass || !layout) return;
    document.documentElement.dataset.glass = glass;
    document.documentElement.dataset.layout = layout;
  }, [glass, layout]);

  const problems = adding ? [] : (state?.problems ?? []);
  const apps =
    (adding ? state?.apps.filter((app) => app.addId) : state?.apps) ?? [];
  const focusedSeq = useRef(0);
  useLayoutEffect(() => {
    const target = placement?.target;
    if (!target || target === "addProvider" || tab !== "config") return;
    // 冷开时数据可能晚于方位到达。定位一次后，额度刷新不应抢回焦点。
    if (focusedSeq.current === placement.seq) return;
    const first = apps.filter((app) => !app.addId)[target.moreApps];
    if (!first) return;
    const row = mainRef.current?.querySelector<HTMLElement>(
      `[data-app-row="${first.app}"]`,
    );
    if (!row) return;
    focusedSeq.current = placement.seq;
    row.scrollIntoView?.({ block: "start" });
    row.focus({ preventScroll: true });
  }, [apps, placement, tab]);
  const openEntry =
    tab === "config"
      ? apps.find((app) => app.app === openApp && !app.addId)
      : undefined;
  const now = new Date();
  const mainLabelWidth = shortLabelWidth(apps.map((entry) => entry.quota));
  const mainHasReset = apps.some((app) => quotaHasReset(app.quota, now));
  usePanelClock(
    panelVisible &&
      tab === "config" &&
      (mainHasReset ||
        Boolean(
          openEntry?.rows.some((row) =>
            quotaHasReset(row.provider?.quota, now),
          ),
        )),
  );

  /**
   * 量出两块卡片的高度，算好它们在窗口里的位置，回报给后端摆窗口和玻璃。
   * 直接改 DOM 样式（不经 state），量和摆在同一帧里完成。
   */
  const relayout = useCallback(() => {
    const p = placementRef.current;
    const main = mainRef.current;
    if (!p || !main) return;
    const sub = subRef.current;
    const floating = p.layout === "floating";
    const windowsJoined = p.platform === "windows" && !floating;
    const fixedCanvas = floating || windowsJoined;

    const mainHeight = main.getBoundingClientRect().height;
    if (sub) {
      // 两栏以主面板的高度为准，供应商列表在子面板内部滚动。
      // 底部弹出时不能让子面板撑高主面板，否则应用行会移到鼠标下面，反复触发切换。
      sub.style.height = floating ? "" : `${mainHeight}px`;
    }
    const subHeight = sub ? sub.getBoundingClientRect().height : 0;

    const mainTop = p.edge === "top" ? 0 : -mainHeight;
    let subX = p.side === "left" ? 0 : p.mainWidth + p.gap;
    let subTop = mainTop;
    let top: number;
    let bottom: number;
    let mainX: number;
    let width: number;
    if (fixedCanvas) {
      // macOS 和 Windows 在这次弹出期间固定窗口范围，不让展开 / 切换子面板
      // 触发 WebView resize。Windows 的原生窗口区域只露出实际的卡片，其余区域可点击穿透。
      const canvas = floatingCanvas(p, CANVAS_MAX_HEIGHT / coordinateScale);
      top = canvas.top;
      bottom = canvas.bottom;
      mainX = p.side === "left" ? p.subWidth + p.gap : 0;
      width = p.mainWidth + p.gap + p.subWidth;
      if (sub && floating) {
        // 子面板顶边对齐展开的那一行
        const row = openApp
          ? main.querySelector<HTMLElement>(`[data-app-row="${openApp}"]`)
          : null;
        const rowOffset = row
          ? row.getBoundingClientRect().top - main.getBoundingClientRect().top
          : 0;
        subTop = clamp(mainTop + rowOffset - 6, top, bottom - subHeight);
      }
    } else {
      // 两栏（整窗一块背景）：窗口跟着卡片走，不留空
      top = mainTop;
      bottom = mainTop + mainHeight;
      mainX = sub && p.side === "left" ? p.subWidth + p.gap : 0;
      width = sub ? p.mainWidth + p.gap + p.subWidth : p.mainWidth;
    }
    if (floating) {
      top -= SHADOW_MARGIN;
      bottom += SHADOW_MARGIN;
      mainX += SHADOW_MARGIN;
      subX += SHADOW_MARGIN;
      width += SHADOW_MARGIN * 2;
    }

    main.style.left = `${mainX}px`;
    main.style.top = `${mainTop - top}px`;
    const cards: CardRect[] = [
      { x: mainX, y: mainTop - top, width: p.mainWidth, height: mainHeight },
    ];
    if (sub) {
      sub.style.left = `${subX}px`;
      sub.style.top = `${subTop - top}px`;
      cards.push({
        x: subX,
        y: subTop - top,
        width: p.subWidth,
        height: subHeight,
      });
    }

    const layout = {
      seq: p.seq,
      width: width * coordinateScale,
      height: Math.ceil((bottom - top) * coordinateScale),
      offsetX: mainX * coordinateScale,
      offsetY: top * coordinateScale,
      cards: cards.map((card) => ({
        x: card.x * coordinateScale,
        y: card.y * coordinateScale,
        width: card.width * coordinateScale,
        height: card.height * coordinateScale,
      })),
      dark: theme.explicit,
    };
    const key = JSON.stringify(layout);
    if (key === lastLayout.current) return;
    const firstLayout = lastLayout.current === "";
    lastLayout.current = key;
    if (layoutFrame.current !== undefined) {
      window.cancelAnimationFrame(layoutFrame.current);
    }
    layoutFrame.current = undefined;
    if (windowsJoined && !firstLayout) {
      // 先让新列表绘制到固定画布，再扩展原生可见区域，避免先露出未绘制的底色。
      layoutFrame.current = window.requestAnimationFrame(() => {
        layoutFrame.current = window.requestAnimationFrame(() => {
          layoutFrame.current = undefined;
          void trayPanelApi.layout(layout);
        });
      });
    } else {
      void trayPanelApi.layout(layout);
    }
  }, [openApp, theme.explicit, coordinateScale]);

  useEffect(
    () => () => {
      if (layoutFrame.current !== undefined) {
        window.cancelAnimationFrame(layoutFrame.current);
      }
    },
    [],
  );

  useLayoutEffect(() => {
    relayout();
  });

  useEffect(() => {
    const observer = new ResizeObserver(() => relayout());
    if (mainRef.current) observer.observe(mainRef.current);
    if (subRef.current) observer.observe(subRef.current);
    return () => observer.disconnect();
  }, [relayout, openEntry, placement]);

  const action = useCallback((id: string) => {
    void trayPanelApi.action(id);
  }, []);

  const openSub = useCallback((app: PanelApp | null) => {
    window.clearTimeout(hoverTimer.current);
    const next = app && !app.addId ? app.app : null;
    const previous = openAppRef.current;
    setSwapped(previous !== null && next !== null && previous !== next);
    setOpenApp(next);
    setQuery("");
  }, []);

  useEffect(() => {
    const onMove = (event: MouseEvent) => {
      const points = trail.current;
      points.push({ x: event.clientX, y: event.clientY });
      if (points.length > 3) points.shift();
    };
    window.addEventListener("mousemove", onMove);
    return () => window.removeEventListener("mousemove", onMove);
  }, []);

  /**
   * 子面板开着时换到另一个应用（`null`＝移到了主面板里别的项上，收起子面板）：
   * 鼠标正斜着朝子面板移动（途经别的行）就先不换，隔一会儿再看；鼠标停下了、
   * 偏离了，或本来就是竖着移，立即切换。
   */
  const switchTo = (app: PanelApp | null) => {
    if (hovered.current !== (app?.app ?? OTHER_ITEM)) return;
    const points = trail.current;
    const current = points[points.length - 1];
    const sub = subRef.current?.getBoundingClientRect();
    const side = placementRef.current?.side ?? "right";
    const stopped =
      aimedAt.current !== null &&
      current !== undefined &&
      aimedAt.current.x === current.x &&
      aimedAt.current.y === current.y;
    if (
      !stopped &&
      sub &&
      points.length >= 2 &&
      aimingAt(points[0], current, sub, side)
    ) {
      aimedAt.current = current;
      hoverTimer.current = window.setTimeout(
        () => switchTo(app),
        AIM_RECHECK_MS,
      );
      return;
    }
    aimedAt.current = null;
    openSub(app);
  };

  const hoverApp = (app: PanelApp) => {
    window.clearTimeout(hoverTimer.current);
    hovered.current = app.app;
    aimedAt.current = null;
    if (openApp === app.app) return;
    if (openApp) {
      switchTo(app);
      return;
    }
    hoverTimer.current = window.setTimeout(() => openSub(app), HOVER_OPEN_MS);
  };

  // 和原生菜单一样：移到主面板里别的项（标签、设置、底部按钮）上就收起子面板；
  // 移出整个面板不收，手滑出去再回来不用重新展开
  const hoverOtherItem = (event: React.MouseEvent) => {
    if (!openApp || hovered.current === OTHER_ITEM) return;
    if (!(event.target as HTMLElement).closest("[data-other-item]")) return;
    window.clearTimeout(hoverTimer.current);
    hovered.current = OTHER_ITEM;
    aimedAt.current = null;
    switchTo(null);
  };

  const leaveApp = () => {
    window.clearTimeout(hoverTimer.current);
    hovered.current = null;
  };

  const changeTab = (next: Tab) => {
    setTab(next);
    setOpenApp(null);
    try {
      window.localStorage.setItem(TAB_KEY, next);
    } catch {
      // 记不住也不影响使用
    }
  };

  // 键盘：Esc 逐级退出；← → 收起 / 展开子面板；↑ ↓ 在行之间移动
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      const inInput = target?.tagName === "INPUT";
      if (event.key === "Escape") {
        event.preventDefault();
        if (query) setQuery("");
        else if (openApp) openSub(null);
        else void trayPanelApi.hide();
        return;
      }
      if (inInput && event.key !== "ArrowDown") return;
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        const scope = target?.closest(".tp-card") ?? mainRef.current;
        const items = Array.from(
          scope?.querySelectorAll<HTMLElement>("[data-nav]:not([disabled])") ??
            [],
        );
        if (items.length === 0) return;
        event.preventDefault();
        const index = items.indexOf(target as HTMLElement);
        const step = event.key === "ArrowDown" ? 1 : -1;
        const next =
          index < 0
            ? step > 0
              ? 0
              : items.length - 1
            : (index + step + items.length) % items.length;
        items[next]?.focus();
        return;
      }
      const forward =
        placementRef.current?.side === "left" ? "ArrowLeft" : "ArrowRight";
      const back = forward === "ArrowLeft" ? "ArrowRight" : "ArrowLeft";
      if (event.key === forward && target?.dataset.appRow) {
        const app = apps.find((entry) => entry.app === target.dataset.appRow);
        if (app && !app.addId) {
          event.preventDefault();
          openSub(app);
          window.setTimeout(() => {
            const first =
              searchRef.current ??
              subRef.current?.querySelector<HTMLElement>(
                "[data-nav]:not([disabled])",
              );
            first?.focus();
          }, 0);
        }
      } else if (
        event.key === back &&
        openApp &&
        subRef.current?.contains(target)
      ) {
        event.preventDefault();
        const row = mainRef.current?.querySelector<HTMLElement>(
          `[data-app-row="${openApp}"]`,
        );
        openSub(null);
        row?.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [apps, openApp, openSub, query]);

  const radius = placement?.radius ?? 12;
  const joined = placement?.layout === "joined";
  const cornerStyle = (card: "main" | "sub"): CSSProperties => {
    if (!joined || !openEntry) return { borderRadius: radius };
    const mainOnLeft = placement?.side !== "left";
    const leftCard = mainOnLeft ? card === "main" : card === "sub";
    return {
      borderRadius: leftCard
        ? `${radius}px 0 0 ${radius}px`
        : `0 ${radius}px ${radius}px 0`,
    };
  };

  const mainMaxHeight = useMemo(() => {
    if (!placement) return MAIN_MAX_HEIGHT / coordinateScale;
    const room =
      placement.edge === "top" ? placement.boundsBottom : -placement.boundsTop;
    return Math.max(0, Math.min(MAIN_MAX_HEIGHT / coordinateScale, room));
  }, [placement, coordinateScale]);
  const subMaxHeight = useMemo(() => {
    if (!placement) return SUB_MAX_HEIGHT / coordinateScale;
    const room =
      placement.layout === "floating"
        ? floatingCanvas(placement).bottom - floatingCanvas(placement).top
        : placement.boundsBottom - placement.boundsTop;
    return Math.max(0, Math.min(SUB_MAX_HEIGHT / coordinateScale, room));
  }, [placement, coordinateScale]);

  if (!placement) return null;
  const { texts } = placement;

  return (
    <div
      className="relative h-full w-full"
      data-platform={placement.platform}
      onMouseDown={(event) => {
        // 点到两块卡片之外的透明处：先收起子面板，再点一次收起面板
        if (event.target !== event.currentTarget) return;
        if (openApp) openSub(null);
        else void trayPanelApi.hide();
      }}
    >
      <div
        ref={mainRef}
        className="tp-card"
        onMouseOver={hoverOtherItem}
        style={{
          width: placement.mainWidth,
          maxHeight: mainMaxHeight,
          ...cornerStyle("main"),
        }}
      >
        <div
          data-other-item
          className="flex shrink-0 items-center px-4 pb-2 pt-3"
        >
          {adding && (
            <button
              type="button"
              aria-label={texts.openPanel}
              className={cn("me-2 rounded-md p-1", FOCUS_RING, ROW_HOVER)}
              onClick={() =>
                setPlacement((p) => p && { ...p, target: undefined })
              }
            >
              <ChevronLeft className="h-4 w-4" />
            </button>
          )}
          <span className="text-[15px] font-semibold">
            {adding ? (state?.apps[0]?.addText ?? "CC Switch") : "CC Switch"}
          </span>
          <button
            type="button"
            title={texts.settings}
            aria-label={texts.settings}
            onClick={() => action("nav:settings:general")}
            className={cn(
              "ms-auto flex h-7 w-7 items-center justify-center rounded-md text-muted-foreground",
              FOCUS_RING,
              ROW_HOVER,
            )}
          >
            <Settings className="h-4 w-4" />
          </button>
        </div>

        <div
          data-other-item
          className={cn("shrink-0 px-3 pb-2", !usageTabOn && "hidden")}
        >
          <div
            role="tablist"
            className="flex rounded-lg bg-black/[0.06] p-0.5 dark:bg-white/[0.08]"
          >
            {(["config", "usage"] as const).map((value) => (
              <button
                key={value}
                type="button"
                role="tab"
                aria-selected={tab === value}
                onClick={() => changeTab(value)}
                className={cn(
                  "flex-1 rounded-md py-1 text-xs font-medium transition-colors",
                  FOCUS_RING,
                  tab === value
                    ? "bg-white text-foreground shadow-sm dark:bg-white/[0.16]"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                {value === "config" ? texts.configTab : texts.usageTab}
              </button>
            ))}
          </div>
        </div>

        <div
          key={placement.target ? placement.seq : "normal"}
          className="tp-scroll min-h-0 flex-1"
          onScroll={() => relayout()}
        >
          {tab === "config" ? (
            <div className="flex flex-col gap-0.5 px-1.5 pb-1.5">
              {/* 数据没到：列表区先转圈；头部、标签和底部的「打开主窗口 / 退出」照常可用 */}
              {!state && (
                <div className="flex justify-center py-6">
                  <Loader2 className="h-4 w-4 animate-spin text-muted-foreground" />
                </div>
              )}
              {adding && state && !apps.length && (
                <div className="p-4 text-center text-xs text-muted-foreground">
                  {texts.noMatch}
                </div>
              )}
              {!adding && state?.update && (
                <button
                  key={state.update.id}
                  type="button"
                  data-other-item
                  onClick={() => action(state.update!.id)}
                  className={cn(
                    "flex items-start gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs font-medium text-blue-500",
                    FOCUS_RING,
                    ROW_HOVER,
                  )}
                >
                  <Download className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  <span>{state.update.text}</span>
                </button>
              )}
              {problems.map((problem) => (
                <button
                  key={problem.id}
                  type="button"
                  data-other-item
                  onClick={() => action(problem.id)}
                  className={cn(
                    "flex items-start gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs text-amber-600 dark:text-amber-400",
                    FOCUS_RING,
                    ROW_HOVER,
                  )}
                >
                  <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  <span>{problem.text}</span>
                </button>
              ))}
              {!adding && state?.feedback && (
                <div className="px-2.5 py-1 text-[11.5px] text-muted-foreground">
                  {state.feedback}
                </div>
              )}
              {apps.map((app) => (
                <AppRow
                  key={app.app}
                  app={app}
                  now={now}
                  texts={texts}
                  active={openEntry?.app === app.app}
                  side={placement.side}
                  reserveResetCol={mainHasReset}
                  labelWidth={mainLabelWidth}
                  onHover={() => hoverApp(app)}
                  onLeave={leaveApp}
                  onOpen={() =>
                    app.addId
                      ? action(app.addId)
                      : openSub(openApp === app.app ? null : app)
                  }
                />
              ))}
            </div>
          ) : (
            <Suspense
              fallback={
                <div className="flex h-40 items-center justify-center text-muted-foreground">
                  <Loader2 className="h-4 w-4 animate-spin" />
                </div>
              }
            >
              <LazyUsageTab
                refreshKey={shownCount}
                visible={panelVisible && tab === "usage"}
              />
            </Suspense>
          )}
        </div>

        <div
          data-other-item
          className="shrink-0 border-t border-black/[0.08] px-1.5 py-1.5 dark:border-white/[0.08]"
        >
          {/* 开关要显示当前是否开着，数据到了再出 */}
          {state && (
            <button
              type="button"
              role="switch"
              aria-checked={state.lightweight}
              onClick={() => action("lightweight_mode")}
              className={cn(
                "flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-[13px]",
                FOCUS_RING,
                ROW_HOVER,
              )}
            >
              <span className="flex h-5 w-5 shrink-0 items-center justify-center text-muted-foreground">
                <Feather className="h-4 w-4" />
              </span>
              <span className="flex-1">{texts.lightweightMode}</span>
              <span
                className={cn(
                  "relative h-[18px] w-8 shrink-0 rounded-full transition-colors",
                  state.lightweight
                    ? "bg-blue-500"
                    : "bg-black/15 dark:bg-white/20",
                )}
              >
                <span
                  className={cn(
                    "absolute top-[2px] h-[14px] w-[14px] rounded-full bg-white shadow transition-[left]",
                    state.lightweight ? "left-[16px]" : "left-[2px]",
                  )}
                />
              </span>
            </button>
          )}
          <div className="flex">
            <FooterButton
              className="flex-1"
              icon={<ExternalLink className="h-4 w-4" />}
              text={texts.openMain}
              onClick={() => action("show_main")}
            />
            <FooterButton
              icon={<Power className="h-4 w-4" />}
              text={texts.quit}
              title={state?.quitHint ?? undefined}
              onClick={() => action("quit")}
            />
          </div>
        </div>
      </div>

      {openEntry && (
        <div
          ref={subRef}
          className="tp-card tp-sub"
          data-side={placement.side}
          data-swap={swapped || undefined}
          onMouseEnter={() => window.clearTimeout(hoverTimer.current)}
          style={{
            width: placement.subWidth,
            maxHeight: joined ? mainMaxHeight : subMaxHeight,
            ...cornerStyle("sub"),
          }}
        >
          <SubPanel
            key={openEntry.app}
            app={openEntry}
            now={now}
            texts={texts}
            query={query}
            onQuery={setQuery}
            onAction={action}
            searchRef={searchRef}
          />
        </div>
      )}
    </div>
  );
}
