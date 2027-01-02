import {
  useCallback,
  useContext,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import * as DialogPrimitive from "@radix-ui/react-dialog";
import {
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Loader2,
  X,
} from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { WindowControlsContext } from "@/components/shell/AppPageHeader";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { DRAG_REGION_ENABLED, DRAG_REGION_STYLE, isMac } from "@/lib/platform";
import { useTauriEvent } from "@/hooks/useTauriEvent";
import { cn } from "@/lib/utils";
import { isTextEditableTarget } from "@/utils/domUtils";
import { extractErrorMessage } from "@/utils/errorUtils";
import { resolveDefaultYear } from "./annualReportModel";
import { hideAnnualReportShortcut } from "./annualReportShortcut";
import { resolveAnnualScreens } from "./screens";
import { PosterPanel } from "./screens/PosterPanel";
import {
  annualReportKeys,
  useAnnualReportData,
  useAnnualReportYears,
} from "./useAnnualReport";
import "./annualReport.css";

/** 可用区不小于这个尺寸时用设计稿的字号和间距，否则用紧凑版 */
const REGULAR_WIDTH = 1160;
const REGULAR_HEIGHT = 700;
/** 等后台数完命令和提交的上限：过了就先放行，免得扫描卡住时一直进不去 */
const SCAN_WAIT_MS = 60_000;

/** 字色块上放底色字：主按钮 */
const PRIMARY_BUTTON =
  "flex h-12 items-center gap-2.5 whitespace-nowrap bg-[var(--ar-ink)] px-5 text-[16px] font-bold text-[color:var(--ar-paper)] underline-offset-4 hover:underline group-data-[density=compact]/report:h-10 group-data-[density=compact]/report:gap-2 group-data-[density=compact]/report:pl-4 group-data-[density=compact]/report:pr-3.5 group-data-[density=compact]/report:text-[15px]";
/** 悬停时反色：描边按钮和关闭按钮 */
const INVERT_ON_HOVER =
  "hover:bg-[var(--ar-ink)] hover:text-[color:var(--ar-paper)]";

function subscribeResize(onChange: () => void) {
  window.addEventListener("resize", onChange);
  return () => window.removeEventListener("resize", onChange);
}

/** 报告铺满窗口，窗口大小就是可用区 */
function isRegularWindow() {
  return (
    window.innerWidth >= REGULAR_WIDTH && window.innerHeight >= REGULAR_HEIGHT
  );
}

interface AnnualReportModalProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function AnnualReportModal({
  open,
  onOpenChange,
}: AnnualReportModalProps) {
  const { t } = useTranslation();
  const headingId = useId();
  const contentRef = useRef<HTMLDivElement>(null);
  const windowControls = useContext(WindowControlsContext);
  const regular = useSyncExternalStore(subscribeResize, isRegularWindow);

  // 打开就算看过，升级弹窗以后不再放入口；从关于页打开的也算
  useEffect(() => {
    if (open) hideAnnualReportShortcut();
  }, [open]);

  const { years, isLoading: yearsLoading } = useAnnualReportYears(open);
  // 手动选过的年份；没选过（或选的那年不在列表里）就按默认规则走
  const [pickedYear, setPickedYear] = useState<number | null>(null);
  const selectedYear =
    pickedYear !== null && years.includes(pickedYear)
      ? pickedYear
      : resolveDefaultYear(years);
  const [screenIndex, setScreenIndex] = useState(0);
  const [posterOpen, setPosterOpen] = useState(false);

  // 等可选年份查到再取报告：1 月的默认年份要看上一年有没有记录，先取就取错年了
  const {
    data,
    error,
    isLoading: reportLoading,
    refetch,
  } = useAnnualReportData(selectedYear, open && !yearsLoading);
  const isLoading = yearsLoading || reportLoading;

  // 升级后马上打开报告时，后台可能还在数命令和提交。这时少了手艺屏和靠次数点亮的
  // 徽章，等级也偏低，所以先停在加载页；扫描一结束就重取。其余时候只标记过期，
  // 开着的报告不必每轮同步都重查整年。
  const queryClient = useQueryClient();
  const activityPending = data?.activityPending ?? false;
  useTauriEvent("agent-activity-scanned", () => {
    void queryClient.invalidateQueries({
      queryKey: annualReportKeys.all,
      refetchType: open && activityPending ? "active" : "none",
    });
  });
  const [scanWaitedOut, setScanWaitedOut] = useState(false);
  useEffect(() => {
    if (!open || !activityPending) {
      setScanWaitedOut(false);
      return;
    }
    const timer = setTimeout(() => setScanWaitedOut(true), SCAN_WAIT_MS);
    return () => clearTimeout(timer);
  }, [open, activityPending]);
  const hasUsage = !!data && !data.isEmpty;
  const waitingForScan = hasUsage && activityPending && !scanWaitedOut;
  const report = hasUsage && !waitingForScan ? data : null;
  const screens = useMemo(
    () => (report ? resolveAnnualScreens(report) : []),
    [report],
  );
  const screen = screens[screenIndex];
  const screenName = (id: string) =>
    t(`usage.annualReport.shell.screens.${id}`);

  useEffect(() => {
    if (!open) return;
    setScreenIndex(0);
    setPosterOpen(false);
  }, [open]);

  const goTo = useCallback(
    (index: number) => {
      if (index < 0 || index >= screens.length) return;
      setPosterOpen(false);
      setScreenIndex(index);
    },
    [screens.length],
  );

  // 换屏后焦点落到新一屏的标题。只在屏变了的时候移动：换年份时焦点留在年份按钮上
  const viewKey = !open || !screen ? null : `${screen.id}-${posterOpen}`;
  const focusedView = useRef<string | null>(null);
  useEffect(() => {
    if (!open) focusedView.current = null;
    if (!viewKey || viewKey === focusedView.current) return;
    focusedView.current = viewKey;
    document.getElementById(headingId)?.focus({ preventScroll: true });
  }, [headingId, open, viewKey]);

  const handleKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (
      event.defaultPrevented ||
      event.metaKey ||
      event.ctrlKey ||
      event.altKey ||
      isTextEditableTarget(event.target) ||
      // 年份菜单渲染在别处，但按键会沿组件树传到这里
      !contentRef.current?.contains(event.target as Node)
    ) {
      return;
    }
    if (event.key === "ArrowLeft") {
      event.preventDefault();
      if (posterOpen) setPosterOpen(false);
      else goTo(screenIndex - 1);
    } else if (event.key === "ArrowRight") {
      event.preventDefault();
      if (!posterOpen) goTo(screenIndex + 1);
    } else if (/^[1-9]$/.test(event.key)) {
      goTo(Number(event.key) - 1);
    }
  };

  const screenKey = posterOpen ? "poster" : (screen?.id ?? "status");

  const yearPicker = years.length > 1 && (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          aria-label={t("usage.annualReport.shell.pickYear", {
            year: selectedYear,
          })}
          className={cn(
            "inline-flex h-8 shrink-0 items-center gap-1 border-2 border-[var(--ar-ink)] pl-2.5 pr-1.5",
            INVERT_ON_HOVER,
          )}
        >
          {selectedYear}
          <ChevronDown aria-hidden="true" className="h-4 w-4" />
        </button>
      </DropdownMenuTrigger>
      {/* 菜单渲染在弹窗外面，配色变量要再给一份 */}
      <DropdownMenuContent
        align="start"
        data-screen={screenKey}
        className="annual-report max-h-72 overflow-y-auto rounded-none border-2 border-[var(--ar-ink)] bg-[var(--ar-paper)] text-[color:var(--ar-ink)] shadow-none"
      >
        {years.map((year) => (
          <DropdownMenuItem
            key={year}
            onSelect={() => {
              setPickedYear(year);
              setScreenIndex(0);
            }}
            className="gap-2 rounded-none font-mono focus:bg-[var(--ar-ink)] focus:text-[color:var(--ar-paper)]"
          >
            <Check
              aria-hidden="true"
              className={cn("h-4 w-4", year !== selectedYear && "invisible")}
            />
            {year}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );

  let body: ReactNode;
  if (isLoading || waitingForScan) {
    body = (
      <StatusView>
        <div role="status" className="flex items-center gap-3">
          <Loader2
            aria-hidden="true"
            className="h-5 w-5 motion-safe:animate-spin"
          />
          {t(
            waitingForScan
              ? "usage.annualReport.shell.loadingActivity"
              : "usage.annualReport.shell.loading",
          )}
        </div>
      </StatusView>
    );
  } else if (!data) {
    body = (
      <StatusView title={t("usage.annualReport.shell.errorTitle")} role="alert">
        <p className="selectable max-w-xl break-words">
          {extractErrorMessage(error) ||
            t("usage.annualReport.shell.errorUnknown")}
        </p>
        <button
          type="button"
          onClick={() => void refetch()}
          className={cn(PRIMARY_BUTTON, "mt-2")}
        >
          {t("usage.annualReport.shell.retry")}
        </button>
      </StatusView>
    );
  } else if (!report || !screen) {
    body = (
      <StatusView
        title={t("usage.annualReport.shell.emptyTitle", { year: selectedYear })}
      >
        <p className="max-w-xl">
          {t("usage.annualReport.shell.emptyDescription")}
        </p>
      </StatusView>
    );
  } else if (posterOpen) {
    body = (
      <PosterPanel
        report={report}
        headingId={headingId}
        onBack={() => setPosterOpen(false)}
      />
    );
  } else {
    const previous = screens[screenIndex - 1];
    const next = screens[screenIndex + 1];
    body = (
      <>
        <screen.Component report={report} headingId={headingId} />
        <div className="absolute bottom-0 right-0 flex gap-2">
          {previous && (
            <button
              type="button"
              aria-label={t("usage.annualReport.shell.previous", {
                name: screenName(previous.id),
              })}
              onClick={() => goTo(screenIndex - 1)}
              className={cn(
                "flex h-12 w-12 items-center justify-center border-2 border-[var(--ar-ink)] group-data-[density=compact]/report:h-10 group-data-[density=compact]/report:w-10",
                INVERT_ON_HOVER,
              )}
            >
              <ChevronLeft aria-hidden="true" className="h-5 w-5" />
            </button>
          )}
          <button
            type="button"
            onClick={() => (next ? goTo(screenIndex + 1) : setPosterOpen(true))}
            className={PRIMARY_BUTTON}
          >
            {screenIndex === 0
              ? t("usage.annualReport.shell.start")
              : next
                ? t("usage.annualReport.shell.next", {
                    name: screenName(next.id),
                  })
                : t("usage.annualReport.shell.makePoster")}
            <ChevronRight aria-hidden="true" className="h-5 w-5" />
          </button>
        </div>
      </>
    );
  }

  const currentName = posterOpen
    ? t("usage.annualReport.shell.poster")
    : screen && screenName(screen.id);

  return (
    <DialogPrimitive.Root open={open} onOpenChange={onOpenChange}>
      <DialogPrimitive.Portal>
        <DialogPrimitive.Content
          ref={contentRef}
          data-density={regular ? "regular" : "compact"}
          data-screen={screenKey}
          aria-describedby={undefined}
          onKeyDown={handleKeyDown}
          onOpenAutoFocus={(event) => {
            // 数据可能还没到：先把焦点放在弹窗上，屏出来后再移到标题
            event.preventDefault();
            if (!contentRef.current?.contains(document.activeElement)) {
              contentRef.current?.focus();
            }
          }}
          className="annual-report group/report fixed inset-0 z-50 flex items-center justify-center bg-[var(--ar-paper)] text-[color:var(--ar-ink)] outline-none transition-none motion-safe:duration-200 motion-safe:data-[state=closed]:animate-out motion-safe:data-[state=open]:animate-in motion-safe:data-[state=closed]:fade-out-0 motion-safe:data-[state=open]:fade-in-0"
        >
          <DialogPrimitive.Title className="sr-only">
            {t("usage.annualReport.shell.title", { year: selectedYear })}
          </DialogPrimitive.Title>

          {/* 报告盖住了页头：这一条照样能拖窗口，自绘的窗口按钮也再放一份 */}
          {(windowControls || DRAG_REGION_ENABLED) && (
            <div
              data-tauri-drag-region
              className="absolute inset-x-0 top-0 h-9 group-data-[density=compact]/report:h-7"
              style={DRAG_REGION_STYLE}
            />
          )}
          {windowControls && (
            <div className="annual-window-controls absolute right-4 top-3 z-10 flex items-center gap-1">
              {windowControls}
            </div>
          )}

          <div
            className={cn(
              "flex h-full max-h-[900px] w-full max-w-[1440px] flex-col gap-5 px-12 pb-10 pt-9 group-data-[density=compact]/report:gap-3.5 group-data-[density=compact]/report:px-7 group-data-[density=compact]/report:pb-[22px] group-data-[density=compact]/report:pt-[18px]",
              // 让开 macOS 红绿灯和自绘的窗口按钮
              isMac() && "group-data-[density=compact]/report:pt-8",
              windowControls &&
                "pt-11 group-data-[density=compact]/report:pt-11",
            )}
          >
            <header className="relative flex h-11 shrink-0 items-center justify-between gap-4 font-mono text-[13px] group-data-[density=compact]/report:h-9">
              <div className="flex min-w-0 items-center gap-3">
                <span className="truncate tracking-[0.04em]">
                  {[
                    t("usage.annualReport.shell.title", { year: selectedYear }),
                    currentName,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </span>
                {screenIndex === 0 && !posterOpen && yearPicker}
                {report && activityPending && (
                  <span
                    role="status"
                    title={t("usage.annualReport.shell.activityPending")}
                    className="flex min-w-0 items-center gap-1.5 opacity-70"
                  >
                    <Loader2
                      aria-hidden="true"
                      className="h-3.5 w-3.5 shrink-0 motion-safe:animate-spin"
                    />
                    <span className="truncate">
                      {t("usage.annualReport.shell.activityPending")}
                    </span>
                  </span>
                )}
              </div>
              <div className="flex shrink-0 items-center">
                {screens.length > 0 && (
                  <nav
                    aria-label={t("usage.annualReport.shell.chapters")}
                    className="flex gap-0.5"
                  >
                    {screens.map((item, index) => {
                      const current = index === screenIndex;
                      const number = String(index + 1).padStart(2, "0");
                      return (
                        <button
                          key={item.id}
                          type="button"
                          aria-label={`${number} ${screenName(item.id)}`}
                          aria-current={current ? "page" : undefined}
                          onClick={() => goTo(index)}
                          className={cn(
                            "flex h-11 w-11 items-center justify-center underline-offset-4 hover:underline group-data-[density=compact]/report:h-9 group-data-[density=compact]/report:w-[34px]",
                            current &&
                              "bg-[var(--ar-ink)] text-[color:var(--ar-paper)]",
                          )}
                        >
                          {number}
                        </button>
                      );
                    })}
                  </nav>
                )}
                <DialogPrimitive.Close
                  aria-label={t("usage.annualReport.shell.close")}
                  className={cn(
                    "ml-0.5 flex h-11 w-11 items-center justify-center group-data-[density=compact]/report:h-9 group-data-[density=compact]/report:w-[34px]",
                    INVERT_ON_HOVER,
                  )}
                >
                  <X aria-hidden="true" className="h-[18px] w-[18px]" />
                </DialogPrimitive.Close>
              </div>
            </header>

            {/* 换屏不淡入（底色也不过渡）：连着翻时每次都从透明重来，内容会一直看不见。
                这里也不能建层叠上下文，否则各屏的 mix-blend-mode 叠不到底色上 */}
            <main key={viewKey ?? "status"} className="relative min-h-0 flex-1">
              {body}
            </main>
          </div>
        </DialogPrimitive.Content>
      </DialogPrimitive.Portal>
    </DialogPrimitive.Root>
  );
}

/** 加载中、出错、没有数据时居中的一块 */
function StatusView({
  title,
  role,
  children,
}: {
  title?: string;
  role?: "alert";
  children: ReactNode;
}) {
  return (
    <div
      role={role}
      className="flex h-full flex-col items-center justify-center gap-3 text-center text-[15px] leading-6"
    >
      {title && (
        <h2 className="text-[40px] font-bold leading-[1.2] tracking-[-0.01em] group-data-[density=compact]/report:text-[32px]">
          {title}
        </h2>
      )}
      {children}
    </div>
  );
}
