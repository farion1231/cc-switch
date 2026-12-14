import * as React from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { AlertTriangle, BookOpen, Check } from "lucide-react";
import { toast } from "@/lib/toast";
import { settingsApi } from "@/lib/api";
import type { AppId } from "@/lib/api/types";
import { Button } from "@/components/ui/button";
import { HelpTip } from "@/components/ui/help-tip";
import { HoverTip } from "@/components/ui/hover-tip";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { isKeyboardModality } from "@/lib/inputModality";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { AppGlyph, APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { SearchField } from "@/components/ui/search-field";
import { cn } from "@/lib/utils";

/**
 * MCP 与 Skills 共用的「应用矩阵」：行 = 服务器 / Skill，列 = 应用。
 * 中性勾选（不用绿色），写入失败显示 ⚠ 可重试；列头点开是批量弹层，批量后给撤销 toast。
 */

// ─── 批量作用范围（只在这里决定） ─────────────────────────────────────────
export type BulkScopeKind = "all" | "search" | "filter";

/**
 * 批量操作实际作用的行，以及弹层里怎么描述这个范围。
 * 列头批量只作用于当前搜索 / 筛选出的行（画板 McpBulk 的写法，有意改变旧版
 * 「搜索时也作用于全集」），弹层写明范围，执行后给撤销。
 */
export function resolveBulkScope<T>(
  allRows: readonly T[],
  visibleRows: readonly T[],
  narrowedBy: "search" | "filter" | null,
): { rows: readonly T[]; kind: BulkScopeKind } {
  if (!narrowedBy) {
    return { rows: allRows, kind: "all" };
  }
  return { rows: visibleRows, kind: narrowedBy };
}

// ─── 列高亮（悬停 / 键盘焦点落在某一列时，列头跟着亮） ─────────────────────
/**
 * 只有列头订阅当前列；单元格只拿稳定的 setter，悬停时整张表不会重渲染。
 */
const MatrixColumnSetterContext = React.createContext<
  (app: AppId, active: boolean) => void
>(() => {});
const MatrixActiveColumnContext = React.createContext<AppId | null>(null);

export function MatrixColumnHighlight({
  children,
}: {
  children: React.ReactNode;
}) {
  const [active, setActive] = React.useState<AppId | null>(null);
  const setColumn = React.useCallback((app: AppId, on: boolean) => {
    setActive((prev) => (on ? app : prev === app ? null : prev));
  }, []);
  return (
    <MatrixColumnSetterContext.Provider value={setColumn}>
      <MatrixActiveColumnContext.Provider value={active}>
        {children}
      </MatrixActiveColumnContext.Provider>
    </MatrixColumnSetterContext.Provider>
  );
}

/** 只认键盘焦点：鼠标点开批量弹层再关上时，焦点回到列头不该冒出名字 */
function isKeyboardFocus(element: Element) {
  try {
    return element.matches(":focus-visible");
  } catch {
    return true;
  }
}

function useColumnTracking(app: AppId | undefined) {
  const setColumn = React.useContext(MatrixColumnSetterContext);
  return React.useMemo(() => {
    if (!app) return {};
    return {
      onMouseEnter: () => setColumn(app, true),
      onMouseLeave: () => setColumn(app, false),
      onFocus: (event: React.FocusEvent<HTMLElement>) => {
        if (isKeyboardFocus(event.target)) setColumn(app, true);
      },
      onBlur: () => setColumn(app, false),
    };
  }, [app, setColumn]);
}

// ─── 单元格 ─────────────────────────────────────────────────────────────
export type MatrixCellState = "on" | "off" | "fail";

interface MatrixCellProps {
  state: MatrixCellState;
  /** 所在列：悬停 / 聚焦时高亮这一列的列头 */
  app?: AppId;
  /** 「serena · Codex：已启用」 */
  label: string;
  onClick: () => void;
  disabled?: boolean;
}

/**
 * 勾选框：开、关、写入失败三种状态是同一个 16px 圆角方框、同一个 28px 点击区，
 * 只换填充和里面的符号（关 = 淡描边空框，开 = 操作色实心 + 勾，失败 = 警告描边 + ⚠）。
 */
export function MatrixCell({
  state,
  app,
  label,
  onClick,
  disabled,
}: MatrixCellProps) {
  const tracking = useColumnTracking(app);
  return (
    <span className="flex w-9 shrink-0 justify-center" {...tracking}>
      <HoverTip content={label}>
        <button
          type="button"
          aria-pressed={state === "on"}
          aria-label={label}
          disabled={disabled}
          data-state={state}
          onClick={(event) => {
            event.stopPropagation();
            onClick();
          }}
          className="group/cell flex h-7 w-7 items-center justify-center rounded-control outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-45"
        >
          <span
            aria-hidden="true"
            className={cn(
              // 和 ui-checkbox 同一个外观：1.5px 描边、白底；开 = 主题色底 + 勾（勾从中心放大出来）
              "flex h-4 w-4 items-center justify-center rounded-[4px] border-[1.5px] transition-colors duration-150",
              state === "on" &&
                "border-action bg-action text-action-fg group-hover/cell:border-action-hover group-hover/cell:bg-action-hover",
              state === "off" &&
                "border-border-strong bg-surface group-hover/cell:border-fg-3",
              state === "fail" &&
                "border-warning bg-warning-soft text-warning-text",
            )}
          >
            {state === "fail" ? (
              <AlertTriangle className="h-3 w-3" strokeWidth={2.25} />
            ) : (
              <Check
                className={cn(
                  "h-3 w-3 transition-transform [transition-duration:120ms] ease-out motion-reduce:transition-none",
                  state === "on" ? "scale-100" : "scale-0",
                )}
                strokeWidth={3}
              />
            )}
          </span>
        </button>
      </HoverTip>
    </span>
  );
}

// ─── 列头 + 批量弹层 ─────────────────────────────────────────────────────
const OMP_DISCOVERY_DOCS_URL =
  "https://github.com/can1357/oh-my-pi/blob/main/docs/context-files.md#disabling-discovery-providers";

/**
 * Oh My Pi 列的说明：它还会从其他 Agent 的目录发现 MCP、技能等，实际加载的可能比这里勾的多。
 * MCP 和 Skills 两个矩阵都展开到 Oh My Pi 的列头上；别的列返回空对象，不覆盖已有的 `help`。
 */
export function ompDiscoveryColumnNote(
  app: AppId,
  t: TFunction,
): Pick<MatrixColumnHeaderProps, "help" | "docsLink"> {
  if (app !== "omp") return {};
  return {
    help: {
      title: t("appMatrix.ompDiscovery.title"),
      body: t("appMatrix.ompDiscovery.help"),
    },
    docsLink: {
      label: t("appMatrix.ompDiscovery.docsLink"),
      url: OMP_DISCOVERY_DOCS_URL,
    },
  };
}

interface MatrixColumnHeaderProps {
  app: AppId;
  /** 列头上的数字：全部行里启用了几个 */
  enabledCount: number;
  totalCount: number;
  /** 批量作用范围内的行数 / 已启用数 / 写入失败数 */
  scopeTotal: number;
  scopeEnabled: number;
  scopeFailed: number;
  scopeKind: BulkScopeKind;
  /** 「MCP」「Skill」 */
  noun: string;
  onEnableRest: () => void;
  onDisableAll: () => void;
  /** 弹层里额外的文字按钮（Skills：「只看在 Codex 启用的」） */
  extraAction?: { label: string; onClick: () => void };
  /** 标题旁的「?」（Pi：怎么算启用） */
  help?: { title: string; body: React.ReactNode };
  /** 弹层底部的外部文档链接（Oh My Pi：怎样关掉对其他 Agent 目录的发现） */
  docsLink?: { label: string; url: string };
  /** 列头的 title（Pi 说明按目录判断） */
  title?: string;
  disabled?: boolean;
}

export function MatrixColumnHeader({
  app,
  enabledCount,
  totalCount,
  scopeTotal,
  scopeEnabled,
  scopeFailed,
  scopeKind,
  noun,
  onEnableRest,
  onDisableAll,
  extraAction,
  help,
  docsLink,
  title,
  disabled,
}: MatrixColumnHeaderProps) {
  const { t } = useTranslation();
  const [open, setOpen] = React.useState(false);
  const [headerHovered, setHeaderHovered] = React.useState(false);
  const countId = React.useId();
  const name = APP_DISPLAY_NAME[app];
  const rest = scopeTotal - scopeEnabled;
  const allOn = scopeTotal > 0 && rest === 0;
  const noneOn = scopeEnabled === 0;

  const tracking = useColumnTracking(app);
  const activeColumn = React.useContext(MatrixActiveColumnContext);
  // 悬停 / 键盘聚焦在这一列时亮起；应用名只跟随列头悬停，弹层开着时隐藏。
  const highlighted = activeColumn === app || open;
  const showName = !open && headerHovered;

  const run = (action: () => void) => {
    setOpen(false);
    action();
  };

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <span
        className="relative flex w-9 shrink-0 justify-center"
        data-column={app}
        {...tracking}
      >
        <TooltipProvider delayDuration={0}>
          <Tooltip disableHoverableContent>
            <TooltipTrigger
              asChild
              onFocus={(event) => {
                if (!title || !isKeyboardModality()) event.preventDefault();
              }}
            >
              <PopoverTrigger asChild>
                <button
                  type="button"
                  disabled={disabled}
                  onMouseEnter={() => setHeaderHovered(true)}
                  onMouseLeave={() => setHeaderHovered(false)}
                  aria-label={t("appMatrix.columnAria", {
                    app: name,
                    on: enabledCount,
                    total: totalCount,
                    noun,
                  })}
                  data-highlighted={highlighted ? "" : undefined}
                  className={cn(
                    "flex h-10 w-[34px] flex-col items-center justify-center gap-0.5 rounded-control text-fg-2 outline-none transition-colors duration-150 focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-60",
                    highlighted && "bg-selected text-fg-1",
                  )}
                >
                  <AppGlyph
                    app={app}
                    size={16}
                    badgeClassName={highlighted ? "bg-selected" : "bg-subtle"}
                  />
                  <span
                    className={cn(
                      "text-badge tabular-nums",
                      highlighted ? "font-semibold" : "font-medium",
                    )}
                  >
                    {enabledCount}
                  </span>
                </button>
              </PopoverTrigger>
            </TooltipTrigger>
            {!open && (showName || title) && (
              <TooltipContent
                side={title ? "top" : "bottom"}
                sideOffset={2}
                aria-label={title ?? name}
                aria-hidden={title ? undefined : true}
                className="pointer-events-none flex flex-col rounded-control px-2 py-0.5 shadow-v7-sm"
              >
                {showName && (
                  // 名字已在列头的无障碍名称里，这里只给眼睛看
                  <span aria-hidden="true" data-testid="matrix-column-name">
                    {name}
                  </span>
                )}
                {title && <span>{title}</span>}
              </TooltipContent>
            )}
          </Tooltip>
        </TooltipProvider>
      </span>
      <PopoverContent
        align="end"
        sideOffset={4}
        collisionPadding={8}
        className="z-[110] flex w-[260px] flex-col gap-2.5 rounded-panel border border-border bg-surface px-3.5 pb-3.5 pt-3 text-fg-1 shadow-v7-md outline-none"
      >
        <div className="flex items-center gap-2">
          <AppGlyph app={app} size={16} badgeClassName="bg-surface" />
          <span className="text-body font-semibold">{name}</span>
          {help && <HelpTip title={help.title}>{help.body}</HelpTip>}
        </div>
        <div className="flex flex-col">
          <span id={countId} className="text-caption text-fg-2">
            {t("appMatrix.pop.count", {
              on: scopeEnabled,
              total: scopeTotal,
              noun,
            })}
          </span>
          {scopeFailed > 0 && (
            <span className="text-caption text-warning-text">
              {t("appMatrix.pop.failCount", { count: scopeFailed })}
            </span>
          )}
        </div>
        <div className="flex flex-wrap gap-2">
          <Button
            type="button"
            variant="neutral"
            size="compact"
            aria-disabled={allOn || scopeTotal === 0}
            aria-describedby={allOn ? countId : undefined}
            className="aria-disabled:cursor-not-allowed aria-disabled:opacity-45"
            onClick={() => {
              if (allOn || scopeTotal === 0) return;
              run(onEnableRest);
            }}
          >
            {allOn
              ? t("appMatrix.pop.enableAll")
              : t("appMatrix.pop.enableRest", { count: rest })}
          </Button>
          <Button
            type="button"
            variant="neutral"
            size="compact"
            aria-disabled={noneOn}
            aria-describedby={noneOn ? countId : undefined}
            className="aria-disabled:cursor-not-allowed aria-disabled:opacity-45"
            onClick={() => {
              if (noneOn) return;
              run(onDisableAll);
            }}
          >
            {t("appMatrix.pop.disableAll")}
          </Button>
        </div>
        {extraAction && (
          <button
            type="button"
            onClick={() => run(extraAction.onClick)}
            className="self-start text-body font-medium text-fg-1 underline underline-offset-[3px] hover:text-fg-2"
          >
            {extraAction.label}
          </button>
        )}
        {docsLink && (
          <button
            type="button"
            onClick={() =>
              void settingsApi.openExternal(docsLink.url).catch(() => undefined)
            }
            className="inline-flex items-start gap-1 self-start text-left text-caption text-fg-2 underline-offset-2 hover:text-fg-1 hover:underline"
          >
            <BookOpen className="mt-0.5 h-3 w-3 shrink-0" />
            {docsLink.label}
          </button>
        )}
        <span className="text-caption text-fg-3">
          {scopeKind === "search"
            ? t("appMatrix.pop.scopeSearch", { count: scopeTotal })
            : scopeKind === "filter"
              ? t("appMatrix.pop.scopeFilter", { count: scopeTotal })
              : t("appMatrix.pop.scopeAll", { count: scopeTotal })}
        </span>
      </PopoverContent>
    </Popover>
  );
}

// ─── 搜索框 ─────────────────────────────────────────────────────────────
interface MatrixSearchProps {
  value: string;
  onValueChange: (value: string) => void;
  placeholder: string;
  ariaLabel: string;
  /** 有内容时读屏报「找到 N 个」 */
  status?: string;
  className?: string;
  onEnter?: () => void;
  inputId?: string;
}

export function MatrixSearch({
  value,
  onValueChange,
  placeholder,
  ariaLabel,
  status,
  className,
  onEnter,
  inputId,
}: MatrixSearchProps) {
  const { t } = useTranslation();
  return (
    <>
      <SearchField
        id={inputId}
        value={value}
        onValueChange={onValueChange}
        clearLabel={t("appMatrix.clearSearch")}
        placeholder={placeholder}
        aria-label={ariaLabel}
        autoComplete="off"
        containerClassName={className}
        onKeyDown={(event) => {
          if (event.key === "Enter" && onEnter) {
            event.preventDefault();
            onEnter();
          }
        }}
      />
      <span role="status" className="sr-only">
        {status}
      </span>
    </>
  );
}

// ─── 小徽标 ─────────────────────────────────────────────────────────────
export function NeutralBadge({
  children,
  mono,
  className,
}: {
  children: React.ReactNode;
  mono?: boolean;
  className?: string;
}) {
  return (
    <span
      className={cn(
        "inline-flex h-[18px] shrink-0 items-center whitespace-nowrap rounded-full border border-border-strong px-1.5 text-badge font-medium text-fg-2",
        mono && "font-mono",
        className,
      )}
    >
      {children}
    </span>
  );
}

// ─── 可撤销的批量 toast ───────────────────────────────────────────────────
export function showUndoToast(
  text: string,
  undoLabel: string,
  onUndo?: () => void,
  severity: "success" | "warning" | "error" = "success",
) {
  if (!onUndo) {
    toast[severity](text, { closeButton: true });
    return;
  }
  toast[severity](text, {
    closeButton: true,
    duration: 8000,
    action: { label: undoLabel, onClick: onUndo },
  });
}

// ─── 应用列局部横向滚动（MCP / Skills 共用） ────────────────────────────────
export const MATRIX_APP_COLUMN_WIDTH = 36;

export function useAppMatrixScroll({
  active,
  appCount,
  scrollVarName = "--matrix-apps-scroll-x",
}: {
  active: boolean;
  appCount: number;
  scrollVarName?: string;
}) {
  const matrixRef = React.useRef<HTMLDivElement>(null);
  const appsViewportRef = React.useRef<HTMLDivElement>(null);
  const appsHScrollRef = React.useRef<HTMLDivElement>(null);
  const rowAppsViewportsRef = React.useRef(new Map<string, HTMLDivElement>());
  const headerDragCleanupRef = React.useRef<(() => void) | null>(null);
  const appsScrollLeftRef = React.useRef(0);
  const [hasAppsOverflow, setHasAppsOverflow] = React.useState(false);
  const appsTotalWidth = appCount * MATRIX_APP_COLUMN_WIDTH;

  const syncAppsScrollLeft = React.useCallback(
    (nextScrollLeft: number, source?: HTMLElement | null) => {
      const clamped = Math.max(0, nextScrollLeft);
      // 同步写入各行也会触发原生 scroll，位置没变时不再遍历整张表。
      if (source && Math.abs(clamped - appsScrollLeftRef.current) <= 0.5)
        return;
      appsScrollLeftRef.current = clamped;
      matrixRef.current?.style.setProperty(scrollVarName, `${clamped}px`);
      const hScroll = appsHScrollRef.current;
      if (
        hScroll &&
        hScroll !== source &&
        Math.abs(hScroll.scrollLeft - clamped) > 0.5
      ) {
        hScroll.scrollLeft = clamped;
      }
      for (const rowViewport of rowAppsViewportsRef.current.values()) {
        if (
          rowViewport !== source &&
          Math.abs(rowViewport.scrollLeft - clamped) > 0.5
        ) {
          rowViewport.scrollLeft = clamped;
        }
      }
    },
    [scrollVarName],
  );

  const setRowAppsViewport = React.useCallback(
    (id: string, el: HTMLDivElement | null) => {
      if (el) {
        rowAppsViewportsRef.current.set(id, el);
        if (Math.abs(el.scrollLeft - appsScrollLeftRef.current) > 0.5) {
          el.scrollLeft = appsScrollLeftRef.current;
        }
      } else {
        rowAppsViewportsRef.current.delete(id);
      }
    },
    [],
  );

  React.useEffect(() => () => headerDragCleanupRef.current?.(), []);

  React.useEffect(() => {
    if (!active) {
      setHasAppsOverflow(false);
      syncAppsScrollLeft(0);
      return;
    }

    const viewport = appsViewportRef.current;
    if (!viewport) return;

    const updateOverflow = () => {
      const maxScroll = Math.max(0, appsTotalWidth - viewport.clientWidth);
      const overflowing = viewport.clientWidth > 0 && maxScroll > 1;
      setHasAppsOverflow(overflowing);

      const clamped = Math.min(appsScrollLeftRef.current, maxScroll);
      if (clamped !== appsScrollLeftRef.current) {
        syncAppsScrollLeft(clamped);
      } else if (!overflowing && appsScrollLeftRef.current !== 0) {
        syncAppsScrollLeft(0);
      }
    };

    updateOverflow();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(updateOverflow);
    observer.observe(viewport);
    return () => observer.disconnect();
  }, [active, appsTotalWidth, syncAppsScrollLeft]);

  React.useEffect(() => {
    if (hasAppsOverflow) {
      syncAppsScrollLeft(appsScrollLeftRef.current);
    }
  }, [hasAppsOverflow, syncAppsScrollLeft]);

  const handleMatrixWheel = React.useCallback(
    (event: React.WheelEvent<HTMLDivElement>) => {
      if (
        event.target instanceof Element &&
        event.target.closest('[data-matrix-scroll-native="true"]')
      ) {
        return;
      }
      const scroller = appsHScrollRef.current;
      if (!scroller || scroller.scrollWidth <= scroller.clientWidth) return;
      const delta =
        Math.abs(event.deltaX) > Math.abs(event.deltaY)
          ? event.deltaX
          : event.shiftKey && event.deltaY !== 0
            ? event.deltaY
            : 0;
      if (!delta) return;
      const next = Math.max(
        0,
        Math.min(
          scroller.scrollLeft + delta,
          scroller.scrollWidth - scroller.clientWidth,
        ),
      );
      if (next !== scroller.scrollLeft) {
        syncAppsScrollLeft(next);
      }
    },
    [syncAppsScrollLeft],
  );

  const handleHeaderAppsMouseDown = React.useCallback(
    (event: React.MouseEvent<HTMLDivElement>) => {
      if (event.button !== 1 || !hasAppsOverflow) return;
      const viewport = appsViewportRef.current;
      if (!viewport) return;
      event.preventDefault();
      headerDragCleanupRef.current?.();

      const startX = event.clientX;
      const startScrollLeft = appsScrollLeftRef.current;
      const maxScroll = Math.max(0, appsTotalWidth - viewport.clientWidth);

      const handleMouseMove = (moveEvent: MouseEvent) => {
        const next = Math.max(
          0,
          Math.min(startScrollLeft + (moveEvent.clientX - startX), maxScroll),
        );
        syncAppsScrollLeft(next);
      };

      const cleanup = () => {
        window.removeEventListener("mousemove", handleMouseMove);
        window.removeEventListener("mouseup", cleanup);
        window.removeEventListener("blur", cleanup);
        headerDragCleanupRef.current = null;
      };

      headerDragCleanupRef.current = cleanup;
      window.addEventListener("mousemove", handleMouseMove);
      window.addEventListener("mouseup", cleanup);
      window.addEventListener("blur", cleanup);
    },
    [appsTotalWidth, hasAppsOverflow, syncAppsScrollLeft],
  );

  const handleHeaderAppsFocusCapture = React.useCallback(
    (event: React.FocusEvent<HTMLDivElement>) => {
      // 弹层通过 Portal 渲染，菜单按钮的焦点事件也会沿 React 树传到表头。
      if (!hasAppsOverflow || !event.currentTarget.contains(event.target))
        return;
      const scroller = appsHScrollRef.current;
      if (!scroller) return;
      const viewportRect = event.currentTarget.getBoundingClientRect();
      const targetRect = event.target.getBoundingClientRect();
      if (viewportRect.width === 0 || targetRect.width === 0) return;

      let nextScrollLeft = scroller.scrollLeft;
      if (targetRect.left < viewportRect.left) {
        nextScrollLeft -= viewportRect.left - targetRect.left;
      } else if (targetRect.right > viewportRect.right) {
        nextScrollLeft += targetRect.right - viewportRect.right;
      } else {
        return;
      }

      const maxScroll = Math.max(
        0,
        scroller.scrollWidth - scroller.clientWidth,
      );
      const clamped = Math.max(0, Math.min(nextScrollLeft, maxScroll));
      syncAppsScrollLeft(clamped);
    },
    [hasAppsOverflow, syncAppsScrollLeft],
  );

  const appsViewportStyle = React.useMemo<React.CSSProperties>(
    () => ({ flex: `0 1 ${appsTotalWidth}px` }),
    [appsTotalWidth],
  );
  const headerAppsTrackStyle = React.useMemo<React.CSSProperties | undefined>(
    () =>
      hasAppsOverflow
        ? {
            transform: `translate3d(calc(var(${scrollVarName}, 0px) * -1), 0, 0)`,
          }
        : undefined,
    [hasAppsOverflow, scrollVarName],
  );

  return {
    matrixRef,
    appsViewportRef,
    appsHScrollRef,
    hasAppsOverflow,
    appsTotalWidth,
    appsViewportStyle,
    headerAppsTrackStyle,
    syncAppsScrollLeft,
    setRowAppsViewport,
    handleMatrixWheel,
    handleHeaderAppsMouseDown,
    handleHeaderAppsFocusCapture,
  };
}

export function MatrixAppsScrollbar({
  scrollRef,
  testId,
  leftStyle,
  appsViewportStyle,
  appsTotalWidth,
  rightClassName,
  onScroll,
}: {
  scrollRef: React.RefObject<HTMLDivElement>;
  testId: string;
  leftStyle: React.CSSProperties;
  appsViewportStyle: React.CSSProperties;
  appsTotalWidth: number;
  rightClassName: string;
  onScroll: (scrollLeft: number, source: HTMLElement) => void;
}) {
  return (
    <div className="flex shrink-0 items-center bg-surface py-0.5 pe-2">
      <div aria-hidden="true" style={leftStyle} className="min-w-0" />
      <div
        ref={scrollRef}
        data-testid={testId}
        data-matrix-scroll-native="true"
        onScroll={(event) =>
          onScroll(event.currentTarget.scrollLeft, event.currentTarget)
        }
        style={appsViewportStyle}
        className="min-w-0 overflow-x-auto overflow-y-hidden"
      >
        <div
          aria-hidden="true"
          className="h-px"
          style={{ width: appsTotalWidth }}
        />
      </div>
      <div aria-hidden="true" className={cn("shrink-0", rightClassName)} />
    </div>
  );
}
