import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { ChevronDown, ChevronUp } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { DirectoryAppId } from "@/config/directoryApps";
import { APP_DISPLAY_NAME, AppGlyph } from "@/components/shell/AppGlyph";
import { HoverTip } from "@/components/ui/hover-tip";
import { cn } from "@/lib/utils";

interface AppConfigSideNavProps {
  activeApp: DirectoryAppId;
  dirtyApps: ReadonlySet<DirectoryAppId>;
  orderedApps: readonly DirectoryAppId[];
  installedApps: readonly DirectoryAppId[];
  notInstalledApps: readonly DirectoryAppId[];
  hasInstalledGrouping: boolean;
  onSelect: (app: DirectoryAppId) => void;
}

/**
 * 设置 → 应用配置右侧浮动图标快速跳转胶囊（仅图标 + 圆角矩形卡片）。
 * - 顺序与「应用」页及设置正文卡片完全一致（已安装优先 + 用户自定义排序）；
 * - 高度超出视口时在顶部/底部显示渐隐遮罩与步进箭头按钮提示可继续滚动。
 */
export function AppConfigSideNav({
  activeApp,
  dirtyApps,
  orderedApps,
  installedApps,
  notInstalledApps,
  hasInstalledGrouping,
  onSelect,
}: AppConfigSideNavProps) {
  const { t } = useTranslation();
  const navScrollRef = useRef<HTMLElement>(null);
  const [overflow, setOverflow] = useState({ up: false, down: false });

  const updateOverflow = useCallback(() => {
    const nav = navScrollRef.current;
    if (!nav) return;
    const up = nav.scrollTop > 1;
    const down = nav.scrollTop + nav.clientHeight < nav.scrollHeight - 1;
    setOverflow((prev) =>
      prev.up === up && prev.down === down ? prev : { up, down },
    );
  }, []);

  useEffect(() => {
    const nav = navScrollRef.current;
    if (!nav) return;

    updateOverflow();
    nav.addEventListener("scroll", updateOverflow, { passive: true });

    let observer: ResizeObserver | undefined;
    if (typeof ResizeObserver !== "undefined") {
      observer = new ResizeObserver(updateOverflow);
      observer.observe(nav);
    }

    return () => {
      nav.removeEventListener("scroll", updateOverflow);
      observer?.disconnect();
    };
  }, [orderedApps.length, updateOverflow]);

  const ensureButtonVisible = useCallback(
    (nav: HTMLElement, btn: HTMLButtonElement) => {
      const btnRect = btn.getBoundingClientRect();
      if (btnRect.width === 0 && btnRect.height === 0) return;

      const navRect = nav.getBoundingClientRect();
      // 存在上下溢出遮罩时留出 22px 边距，避免当前项落在渐隐区底下
      const hasOverflow = nav.scrollHeight > nav.clientHeight + 1;
      const margin = hasOverflow ? 22 : 4;
      const maxScroll = Math.max(0, nav.scrollHeight - nav.clientHeight);
      let nextTop = nav.scrollTop;

      if (btnRect.top < navRect.top + margin) {
        nextTop -= navRect.top + margin - btnRect.top;
      } else if (btnRect.bottom > navRect.bottom - margin) {
        nextTop += btnRect.bottom - (navRect.bottom - margin);
      } else {
        return;
      }

      nav.scrollTop = Math.max(0, Math.min(nextTop, maxScroll));
      updateOverflow();
    },
    [updateOverflow],
  );

  // 高亮项跟随滚动时保持在浮动栏可视区内；直接操作 navScrollRef 避免带动外层容器。
  useEffect(() => {
    const nav = navScrollRef.current;
    if (!nav) return;
    const btn = nav.querySelector<HTMLButtonElement>(
      `button[data-app-nav="${activeApp}"]`,
    );
    if (!btn) return;
    ensureButtonVisible(nav, btn);
  }, [activeApp, ensureButtonVisible]);

  const handleKeyDown = (
    event: KeyboardEvent<HTMLButtonElement>,
    index: number,
  ) => {
    if (orderedApps.length === 0) return;
    let nextIndex: number | null = null;
    if (event.key === "ArrowDown" || event.key === "ArrowRight") {
      nextIndex = (index + 1) % orderedApps.length;
    } else if (event.key === "ArrowUp" || event.key === "ArrowLeft") {
      nextIndex = (index - 1 + orderedApps.length) % orderedApps.length;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = orderedApps.length - 1;
    }

    if (nextIndex === null) return;
    event.preventDefault();
    const nav = navScrollRef.current;
    if (!nav) return;
    const nextApp = orderedApps[nextIndex];
    const nextButton = nav.querySelector<HTMLButtonElement>(
      `button[data-app-nav="${nextApp}"]`,
    );
    if (!nextButton) return;
    nextButton.focus();
    ensureButtonVisible(nav, nextButton);
  };

  const stepScroll = (direction: -1 | 1) => {
    const nav = navScrollRef.current;
    if (!nav) return;
    const delta = direction * 112;
    const prefersReducedMotion =
      window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches ?? false;
    if (typeof nav.scrollBy === "function") {
      nav.scrollBy({
        top: delta,
        behavior: prefersReducedMotion ? "auto" : "smooth",
      });
    } else {
      const maxScroll = Math.max(0, nav.scrollHeight - nav.clientHeight);
      nav.scrollTop = Math.max(0, Math.min(nav.scrollTop + delta, maxScroll));
      updateOverflow();
    }
  };

  const renderAppButton = (
    app: DirectoryAppId,
    index: number,
    muted: boolean,
  ) => {
    const isActive = activeApp === app;
    const isDirty = dirtyApps.has(app);
    const name = APP_DISPLAY_NAME[app];
    const tip = isDirty
      ? `${name} · ${t("settings.appConfig.unsavedChanges")}`
      : name;

    return (
      <HoverTip key={app} content={tip} side="left" disableHoverableContent>
        <button
          type="button"
          data-app-nav={app}
          aria-label={name}
          aria-current={isActive ? "location" : undefined}
          onClick={() => onSelect(app)}
          onKeyDown={(event) => handleKeyDown(event, index)}
          className={cn(
            "group relative flex h-7 w-7 shrink-0 items-center justify-center rounded-control transition-[background-color,color,opacity]",
            isActive
              ? "bg-selected text-fg-1"
              : "text-fg-2 hover:bg-subtle hover:text-fg-1",
            muted && !isActive && "opacity-60 hover:opacity-100",
          )}
        >
          <AppGlyph
            app={app}
            size={16}
            badgeClassName={
              isActive ? "bg-selected" : "bg-surface group-hover:bg-subtle"
            }
          />
          {isDirty && (
            <span
              role="img"
              aria-label={t("settings.appConfig.unsavedChanges")}
              className={cn(
                "absolute end-0.5 top-0.5 h-2 w-2 rounded-full border-[1.5px] bg-action",
                isActive ? "border-selected" : "border-surface",
              )}
            />
          )}
        </button>
      </HoverTip>
    );
  };

  const showDivider =
    hasInstalledGrouping &&
    installedApps.length + notInstalledApps.length === orderedApps.length &&
    installedApps.length > 0 &&
    notInstalledApps.length > 0;

  return (
    <aside className="pointer-events-none absolute inset-y-3 end-3.5 z-10 flex items-center">
      <div className="pointer-events-auto relative flex max-h-full flex-col overflow-hidden rounded-panel border border-border bg-surface shadow-v7-md">
        {overflow.up && (
          <button
            type="button"
            tabIndex={-1}
            aria-label={t("settings.appConfig.scrollUp")}
            onClick={() => stepScroll(-1)}
            className="app-config-dock-edge-top absolute inset-x-0 top-0 z-10 flex h-5 items-start justify-center pt-0.5 text-fg-3 transition-colors hover:text-fg-1"
          >
            <ChevronUp className="h-3.5 w-3.5" strokeWidth={2} />
          </button>
        )}
        <nav
          ref={navScrollRef}
          aria-label={t("settings.appConfig.quickJump")}
          className="no-scrollbar flex min-h-0 flex-1 flex-col overflow-y-auto p-1"
        >
          {showDivider ? (
            <>
              {installedApps.map((app, index) =>
                renderAppButton(app, index, false),
              )}
              <div
                role="separator"
                aria-orientation="horizontal"
                className="mx-1.5 my-1 h-px shrink-0 bg-border"
              />
              {notInstalledApps.map((app, index) =>
                renderAppButton(app, installedApps.length + index, true),
              )}
            </>
          ) : (
            orderedApps.map((app, index) => renderAppButton(app, index, false))
          )}
        </nav>
        {overflow.down && (
          <button
            type="button"
            tabIndex={-1}
            aria-label={t("settings.appConfig.scrollDown")}
            onClick={() => stepScroll(1)}
            className="app-config-dock-edge-bottom absolute inset-x-0 bottom-0 z-10 flex h-5 items-end justify-center pb-0.5 text-fg-3 transition-colors hover:text-fg-1"
          >
            <ChevronDown className="h-3.5 w-3.5" strokeWidth={2} />
          </button>
        )}
      </div>
    </aside>
  );
}
