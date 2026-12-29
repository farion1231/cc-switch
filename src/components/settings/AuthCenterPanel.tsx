import { useEffect, useMemo, useRef, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { CopilotAuthSection } from "@/components/providers/forms/CopilotAuthSection";
import { CodexOAuthSection } from "@/components/providers/forms/CodexOAuthSection";
import { XaiOAuthSection } from "@/components/providers/forms/XaiOAuthSection";
import { GrokBuildDesktopAccountSection } from "@/components/settings/auth/GrokBuildDesktopAccountSection";
import { AgyOAuthSection } from "@/components/providers/forms/AgyOAuthSection";
import { ClaudeOfficialSection } from "@/components/providers/forms/ClaudeOfficialSection";
import { CodebuddyAccountSection } from "@/components/providers/forms/CodebuddyAccountSection";
import { StepcodeAccountSection } from "@/components/providers/forms/StepcodeAccountSection";
import { KimiAccountLogin } from "@/components/providers/KimiAccountLogin";
import { DshAccountLogin } from "@/components/providers/DshAccount";
import { WorkBuddyAccountSection } from "@/components/settings/auth/WorkBuddyAccountSection";
import { QoderAuthSection } from "@/components/providers/QoderAuthSection";
import { useAuthOpenBrowser, writeAuthOpenBrowser } from "@/lib/authLoginLink";
import type { AuthCenterTarget } from "@/lib/api";
import { ToggleCard } from "@/components/settings/auth/ToggleCard";
import { AutoQuotaToggle } from "@/components/settings/auth/AutoQuotaToggle";
import { resolveAuthSections } from "@/components/settings/auth/authSectionOrder";
import { useVisibleApps } from "@/hooks/useVisibleApps";
import { useSettingsQuery } from "@/lib/query";

interface AuthCenterPanelProps {
  authScrollTarget?: AuthCenterTarget | null;
  /**
   * 页头没有「?」说明时（供应商表单里打开的全屏「授权中心」）在最上面写一行说明；
   * 侧栏「授权中心」页的页头已经有了，就不再显示。
   */
  showIntro?: boolean;
}

/**
 * 「登录时自动打开浏览器」：所有服务的登录共用。关掉后只复制登录链接，用户自己选浏览器打开
 * （用独立浏览器环境管多个账号时，不让登录混进系统默认浏览器）。
 */
function OpenBrowserToggle() {
  const { t } = useTranslation();
  const openBrowser = useAuthOpenBrowser();
  return (
    <ToggleCard
      title={t("authCenter.openBrowser.title", {
        defaultValue: "登录时自动打开浏览器",
      })}
      description={t("authCenter.openBrowser.description", {
        defaultValue:
          "关掉后只复制登录链接，由你自己选浏览器打开，适合用独立的浏览器环境管理多个账号。",
      })}
      checked={openBrowser}
      onCheckedChange={writeAuthOpenBrowser}
    />
  );
}

/** 定位到某一组时，卡片上沿离正文顶部留的距离 */
const SECTION_SCROLL_MARGIN = 16;

/** 最近的纵向可滚动祖先（FullScreenPanel 的正文） */
function findScrollContainer(element: HTMLElement): HTMLElement | null {
  for (
    let node = element.parentElement;
    node && node !== document.body;
    node = node.parentElement
  ) {
    const { overflowY } = window.getComputedStyle(node);
    if (overflowY === "auto" || overflowY === "scroll") return node;
  }
  return null;
}

type HelpSide = "top" | "bottom";

const AUTH_CARD_RENDERERS: Record<
  AuthCenterTarget,
  (helpSide: HelpSide) => ReactNode
> = {
  claude_official: (helpSide) => <ClaudeOfficialSection helpSide={helpSide} />,
  github_copilot: (helpSide) => <CopilotAuthSection helpSide={helpSide} />,
  codex_oauth: (helpSide) => (
    <CodexOAuthSection showAccountQuota helpSide={helpSide} />
  ),
  xai_oauth: (helpSide) => (
    <XaiOAuthSection mode="manage" helpSide={helpSide} />
  ),
  grokbuild_desktop_account: (helpSide) => (
    <GrokBuildDesktopAccountSection helpSide={helpSide} />
  ),
  kimi_oauth: (helpSide) => <KimiAccountLogin helpSide={helpSide} />,
  dsh_account: (helpSide) => <DshAccountLogin helpSide={helpSide} />,
  agy_oauth: (helpSide) => <AgyOAuthSection helpSide={helpSide} />,
  workbuddy_account: (helpSide) => (
    <WorkBuddyAccountSection helpSide={helpSide} />
  ),
  codebuddy_oauth: (helpSide) => (
    <CodebuddyAccountSection helpSide={helpSide} />
  ),
  stepcode_oauth: (helpSide) => <StepcodeAccountSection helpSide={helpSide} />,
  qoder_oauth: (helpSide) => <QoderAuthSection helpSide={helpSide} />,
};

function useOrderedAuthCards(pinned: AuthCenterTarget | null | undefined) {
  const { i18n } = useTranslation();
  const { data: settings } = useSettingsQuery();
  const { visibleApps } = useVisibleApps(settings, i18n?.language);
  const appOrder = settings?.appOrder;
  const authSectionOrder = settings?.authSectionOrder;
  const hiddenAuthSections = settings?.hiddenAuthSections;
  const managedApps = settings?.managedApps;
  return useMemo(
    () =>
      resolveAuthSections({
        visibleApps,
        managedApps,
        appOrder,
        authSectionOrder,
        hiddenAuthSections,
        pinned,
      }),
    [
      appOrder,
      visibleApps,
      managedApps,
      authSectionOrder,
      hiddenAuthSections,
      pinned,
    ],
  );
}

/**
 * 授权中心：Claude 官方账号、GitHub Copilot、ChatGPT、xAI、Kimi Code、DeepSeek Harness、WorkBuddy、CodeBuddy、Qoder，一组一张卡片；
 * macOS、Windows 上另有 Antigravity 一组（切 agy 的官方登录：macOS 钥匙串、Windows 凭据管理器）。
 * WorkBuddy 收录桌面端登录的快照再切换（macOS 已确认路径，Windows / Linux 按推断路径）。
 * 卡片的顺序和显示跟侧栏的应用设置走（见 `useOrderedAuthCards`）。
 * 侧栏的「授权中心」页和供应商表单里「管理账号」打开的全屏页共用。
 */
export function AuthCenterPanel({
  authScrollTarget,
  showIntro = true,
}: AuthCenterPanelProps) {
  const { t } = useTranslation();
  const rootRef = useRef<HTMLDivElement | null>(null);
  const sectionRefs = useRef(new Map<AuthCenterTarget, HTMLDivElement>());
  const { orderedEligible, visibleSections: cards } =
    useOrderedAuthCards(authScrollTarget);

  useEffect(() => {
    if (!authScrollTarget) return;
    const root = rootRef.current;
    if (!root) return;

    const target = sectionRefs.current.get(authScrollTarget);
    const container = findScrollContainer(root);
    if (!target || !container) return;

    // 不用 scrollIntoView：面板滑入时目标还在右侧视口外，它会连带滚动外壳里
    // overflow-hidden 的 #content-area，把整块内容区横向/纵向带偏。只滚面板自己的正文。
    // 上面几组的账号是异步加载的，加载完会把目标挤下去：内容尺寸变化时重新对齐，
    // 直到用户自己滚动或操作。
    // 对齐期间关掉正文的滚动锚定：否则上方分组变高时浏览器（Chromium / WebView2）
    // 会自己改 scrollTop，被下面当成用户拖了滚动条而提前停止跟随。
    const previousOverflowAnchor = container.style.overflowAnchor;
    container.style.overflowAnchor = "none";
    const inputListeners = new AbortController();
    let resizeObserver: ResizeObserver | undefined;
    let frame = 0;
    let expectedTop: number | null = null;
    const stopPinning = () => {
      cancelAnimationFrame(frame);
      resizeObserver?.disconnect();
      inputListeners.abort();
      container.style.overflowAnchor = previousOverflowAnchor;
    };
    const alignTarget = () => {
      // 位置已被外部改变（比如拖滚动条）：让出控制
      if (expectedTop !== null && container.scrollTop !== expectedTop) {
        stopPinning();
        return;
      }
      const viewportTop =
        container.getBoundingClientRect().top + container.clientTop;
      const delta =
        target.getBoundingClientRect().top -
        viewportTop -
        SECTION_SCROLL_MARGIN;
      container.scrollTop = Math.max(
        0,
        Math.min(
          container.scrollTop + delta,
          container.scrollHeight - container.clientHeight,
        ),
      );
      expectedTop = container.scrollTop;
    };

    const inputOptions = {
      capture: true,
      passive: true,
      signal: inputListeners.signal,
    };
    for (const event of ["wheel", "touchstart", "pointerdown"]) {
      container.addEventListener(event, stopPinning, inputOptions);
    }
    window.addEventListener("keydown", stopPinning, inputOptions);

    frame = requestAnimationFrame(() => {
      alignTarget();
      if (
        inputListeners.signal.aborted ||
        typeof ResizeObserver === "undefined"
      )
        return;
      resizeObserver = new ResizeObserver(() => {
        cancelAnimationFrame(frame);
        frame = requestAnimationFrame(alignTarget);
      });
      resizeObserver.observe(root);
    });

    return stopPinning;
  }, [authScrollTarget]);

  return (
    <div ref={rootRef} className="flex flex-col gap-3">
      {showIntro && (
        <p className="m-0 max-w-[700px] text-caption text-fg-2">
          {t("settings.authCenter.description")}
        </p>
      )}
      <div data-tour="auth-toggles" className="flex flex-col gap-3">
        <OpenBrowserToggle />
        <AutoQuotaToggle />
      </div>
      {cards.length === 0 && orderedEligible.length > 0 && (
        <div className="rounded-panel border border-border bg-surface px-4 py-6 text-center text-body text-fg-2">
          {t("authCenter.sections.allHidden", {
            defaultValue:
              "All services are hidden. Use Customize to show them again.",
          })}
        </div>
      )}
      {cards.map((card, index) => {
        // 多张卡片时，最后一张贴近底部，说明卡向上弹；只有一张时贴近顶部，照常向下弹
        const helpSide: HelpSide =
          cards.length > 1 && index === cards.length - 1 ? "top" : "bottom";
        return (
          <div
            key={card.target}
            ref={(element) => {
              if (element) sectionRefs.current.set(card.target, element);
              else sectionRefs.current.delete(card.target);
            }}
          >
            {AUTH_CARD_RENDERERS[card.target](helpSide)}
          </div>
        );
      })}
    </div>
  );
}
