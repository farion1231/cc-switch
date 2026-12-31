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
import { useTranslation } from "react-i18next";
import { WindowControlsContext } from "@/components/shell/AppPageHeader";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { DRAG_REGION_ENABLED, DRAG_REGION_STYLE, isMac } from "@/lib/platform";
import { cn } from "@/lib/utils";
import { isTextEditableTarget } from "@/utils/domUtils";
import { extractErrorMessage } from "@/utils/errorUtils";
import { resolveDefaultYear } from "./annualReportModel";
import { resolveAnnualScreens } from "./screens";
import { PosterPanel } from "./screens/PosterPanel";
import { useAnnualReportData, useAnnualReportYears } from "./useAnnualReport";

/** 可用区不小于这个尺寸时用设计稿的字号和间距，否则用紧凑版 */
const REGULAR_WIDTH = 1160;
const REGULAR_HEIGHT = 700;

const FOCUS_RING =
  "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-app";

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
  const report = data && !data.isEmpty ? data : null;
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

  const yearPicker = years.length > 1 && (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          aria-label={t("usage.annualReport.shell.pickYear", {
            year: selectedYear,
          })}
          className={cn(
            "inline-flex h-7 items-center gap-1 rounded-control border border-border-strong pl-2.5 pr-1.5 text-[13px] font-medium tabular-nums text-fg-1 transition-colors hover:bg-subtle",
            FOCUS_RING,
          )}
        >
          {selectedYear}
          <ChevronDown aria-hidden="true" className="h-4 w-4 text-fg-3" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="max-h-72 overflow-y-auto">
        {years.map((year) => (
          <DropdownMenuItem
            key={year}
            onSelect={() => {
              setPickedYear(year);
              setScreenIndex(0);
            }}
            className="gap-2 tabular-nums"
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
  if (isLoading) {
    body = (
      <StatusView>
        <div role="status" className="flex items-center gap-3 text-fg-2">
          <Loader2
            aria-hidden="true"
            className="h-5 w-5 motion-safe:animate-spin"
          />
          {t("usage.annualReport.shell.loading")}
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
        <Button className="mt-2" onClick={() => void refetch()}>
          {t("usage.annualReport.shell.retry")}
        </Button>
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
    const isCover = screenIndex === 0;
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
                "flex h-12 w-12 items-center justify-center rounded-panel border border-border-strong text-fg-1 transition-colors hover:bg-subtle group-data-[density=compact]/report:h-10 group-data-[density=compact]/report:w-10",
                FOCUS_RING,
              )}
            >
              <ChevronLeft aria-hidden="true" className="h-5 w-5" />
            </button>
          )}
          <button
            type="button"
            onClick={() => (next ? goTo(screenIndex + 1) : setPosterOpen(true))}
            className={cn(
              "flex h-12 items-center gap-2 whitespace-nowrap rounded-panel pl-5 pr-4 text-[15px] font-semibold transition-colors group-data-[density=compact]/report:h-10 group-data-[density=compact]/report:pl-4 group-data-[density=compact]/report:pr-3 group-data-[density=compact]/report:text-[13px]",
              isCover || !next
                ? "bg-action text-fg-1 hover:bg-action-hover dark:text-inverse-fg"
                : "bg-inverse text-inverse-fg hover:bg-inverse-hover",
              FOCUS_RING,
            )}
          >
            {isCover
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
          aria-describedby={undefined}
          onKeyDown={handleKeyDown}
          onOpenAutoFocus={(event) => {
            // 数据可能还没到：先把焦点放在弹窗上，屏出来后再移到标题
            event.preventDefault();
            if (!contentRef.current?.contains(document.activeElement)) {
              contentRef.current?.focus();
            }
          }}
          className="group/report fixed inset-0 z-50 flex items-center justify-center bg-app text-fg-1 outline-none motion-safe:duration-200 motion-safe:data-[state=closed]:animate-out motion-safe:data-[state=open]:animate-in motion-safe:data-[state=closed]:fade-out-0 motion-safe:data-[state=open]:fade-in-0"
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
            <div className="absolute right-4 top-3 z-10 flex items-center gap-1">
              {windowControls}
            </div>
          )}

          <div
            className={cn(
              "flex h-full max-h-[900px] w-full max-w-[1440px] flex-col gap-5 px-12 pb-10 pt-9 group-data-[density=compact]/report:gap-2.5 group-data-[density=compact]/report:px-8 group-data-[density=compact]/report:pb-5 group-data-[density=compact]/report:pt-4",
              // 让开 macOS 红绿灯和自绘的窗口按钮
              isMac() && "group-data-[density=compact]/report:pt-8",
              windowControls &&
                "pt-11 group-data-[density=compact]/report:pt-11",
            )}
          >
            <header className="relative flex h-11 shrink-0 items-center justify-between gap-4 group-data-[density=compact]/report:h-8">
              <div className="flex min-w-0 items-center gap-3 text-[13px] text-fg-3 group-data-[density=compact]/report:text-[12px]">
                <span className="truncate">
                  {[
                    t("usage.annualReport.shell.title", { year: selectedYear }),
                    currentName,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </span>
                {screenIndex === 0 && !posterOpen && yearPicker}
              </div>
              <div className="flex shrink-0 items-center">
                {screens.length > 0 && (
                  <nav
                    aria-label={t("usage.annualReport.shell.chapters")}
                    className="flex"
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
                            "group/chapter flex h-11 w-11 items-center justify-center rounded-md group-data-[density=compact]/report:h-8 group-data-[density=compact]/report:w-9",
                            FOCUS_RING,
                          )}
                        >
                          <span
                            className={cn(
                              "flex h-7 w-[34px] items-center justify-center rounded-control text-[13px] tabular-nums group-data-[density=compact]/report:h-6 group-data-[density=compact]/report:w-[30px] group-data-[density=compact]/report:text-[12px]",
                              current
                                ? "bg-action font-bold text-fg-1 dark:text-inverse-fg"
                                : "font-medium text-fg-2 group-hover/chapter:bg-subtle",
                            )}
                          >
                            {number}
                          </span>
                        </button>
                      );
                    })}
                  </nav>
                )}
                <DialogPrimitive.Close
                  aria-label={t("usage.annualReport.shell.close")}
                  className={cn(
                    "-mr-2 ml-2 flex h-9 w-9 items-center justify-center rounded-control text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 group-data-[density=compact]/report:h-8 group-data-[density=compact]/report:w-8",
                    FOCUS_RING,
                  )}
                >
                  <X aria-hidden="true" className="h-[18px] w-[18px]" />
                </DialogPrimitive.Close>
              </div>
            </header>

            <main
              key={viewKey ?? "status"}
              className="relative min-h-0 flex-1 motion-safe:animate-in motion-safe:fade-in-0 motion-safe:duration-200"
            >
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
      className="flex h-full flex-col items-center justify-center gap-3 text-center text-[14px] leading-6 text-fg-2"
    >
      {title && (
        <h2 className="text-[28px] font-bold leading-tight text-fg-1">
          {title}
        </h2>
      )}
      {children}
    </div>
  );
}
