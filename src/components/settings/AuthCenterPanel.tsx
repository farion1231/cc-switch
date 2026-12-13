import { useEffect, useMemo, useRef, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { CopilotAuthSection } from "@/components/providers/forms/CopilotAuthSection";
import { CodexOAuthSection } from "@/components/providers/forms/CodexOAuthSection";
import { XaiOAuthSection } from "@/components/providers/forms/XaiOAuthSection";
import { AgyOAuthSection } from "@/components/providers/forms/AgyOAuthSection";
import { ClaudeOfficialSection } from "@/components/providers/forms/ClaudeOfficialSection";
import { CodebuddyAccountSection } from "@/components/providers/forms/CodebuddyAccountSection";
import { KimiAccountLogin } from "@/components/providers/KimiAccountLogin";
import { DshAccountLogin } from "@/components/providers/DshAccount";
import { WorkBuddyAccountSection } from "@/components/settings/auth/WorkBuddyAccountSection";
import { QoderAuthSection } from "@/components/providers/QoderAuthSection";
import { canSwitchAgyAccount } from "@/lib/authBinding";
import { useAuthOpenBrowser, writeAuthOpenBrowser } from "@/lib/authLoginLink";
import type { AuthCenterTarget } from "@/lib/api";
import { ToggleCard } from "@/components/settings/auth/ToggleCard";
import { AutoQuotaToggle } from "@/components/settings/auth/AutoQuotaToggle";
import { Notice } from "@/components/ui/notice";
import type { AppId } from "@/lib/api/types";
import { DEFAULT_VISIBLE_APPS, orderAppIds } from "@/config/appConfig";
import { useSettingsQuery } from "@/lib/query";
import {
  hasAnyWslTargetConfigured,
  hasWslTargetConfigured,
  isWslPrimaryConfigured,
} from "@/lib/api/appTargets";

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

interface AuthCard {
  target: AuthCenterTarget;
  /**
   * 用到这个账号的应用。卡片排在其中侧栏最靠前的那个的位置；全部隐藏了才隐藏卡片
   * （Copilot、ChatGPT、xAI 也能在 Claude Code 等应用里当供应商用，只看一个应用会把还在用的卡藏掉）。
   */
  apps: readonly AppId[];
  render: (helpSide: HelpSide) => ReactNode;
  available?: () => boolean;
}

interface AuthCardWslHints {
  claudeWsl: boolean;
  codexWsl: boolean;
  agyWsl: boolean;
  agyWslPrimary: boolean;
  t: (key: string, options?: Record<string, unknown>) => string;
}

/** 没拖过侧栏顺序时按这张表的顺序排；排在同一位置的卡片之间也按它排 */
function buildAuthCards(wsl: AuthCardWslHints): readonly AuthCard[] {
  const { claudeWsl, codexWsl, agyWsl, agyWslPrimary, t } = wsl;
  return [
    {
      target: "claude_official",
      apps: ["claude"],
      render: (helpSide) => (
        <ClaudeOfficialSection
          helpSide={helpSide}
          wslSubtitle={
            claudeWsl
              ? t("authCenter.wsl.windowsOnlySubtitle", {
                  defaultValue: "仅作用于 Windows 本机登录，不会同步到 WSL。",
                })
              : undefined
          }
        />
      ),
    },
    {
      target: "github_copilot",
      apps: ["copilot", "claude", "claude-desktop", "codex"],
      render: (helpSide) => <CopilotAuthSection helpSide={helpSide} />,
    },
    {
      target: "codex_oauth",
      apps: ["codex", "claude", "claude-desktop"],
      render: (helpSide) => (
        <CodexOAuthSection
          showAccountQuota
          helpSide={helpSide}
          wslSubtitle={
            codexWsl
              ? t("authCenter.wsl.codexSubtitle", {
                  defaultValue:
                    "托管绑定仅用于 Windows 本机与本地路由（WSL 共用路由时可用；WSL 直连使用各自环境内的登录）。",
                })
              : undefined
          }
        />
      ),
    },
    {
      target: "xai_oauth",
      apps: ["grokbuild", "claude", "claude-desktop", "codex"],
      render: (helpSide) => (
        <XaiOAuthSection mode="manage" helpSide={helpSide} />
      ),
    },
    {
      target: "kimi_oauth",
      apps: ["kimi"],
      render: (helpSide) => <KimiAccountLogin helpSide={helpSide} />,
    },
    {
      target: "dsh_account",
      apps: ["dsh"],
      render: (helpSide) => <DshAccountLogin helpSide={helpSide} />,
    },
    {
      target: "agy_oauth",
      apps: ["agy"],
      render: (helpSide) => (
        <AgyOAuthSection
          helpSide={helpSide}
          wslActive={agyWsl}
          wslSubtitle={
            agyWsl
              ? t(
                  agyWslPrimary
                    ? "authCenter.wsl.agyWslPrimaryNotice"
                    : "authCenter.wsl.windowsOnlySubtitle",
                  {
                    defaultValue: agyWslPrimary
                      ? "当前 Antigravity 目标仅在 WSL 中启用：此处管理的是 Windows 凭据管理器登录，不会用于 WSL。"
                      : "仅作用于 Windows 本机登录，不会同步到 WSL。",
                  },
                )
              : undefined
          }
        />
      ),
      available: canSwitchAgyAccount,
    },
    {
      target: "workbuddy_account",
      apps: ["workbuddy"],
      render: (helpSide) => <WorkBuddyAccountSection helpSide={helpSide} />,
    },
    {
      target: "codebuddy_oauth",
      apps: ["codebuddy"],
      render: (helpSide) => <CodebuddyAccountSection helpSide={helpSide} />,
    },
    {
      target: "qoder_oauth",
      apps: ["qoder"],
      render: () => <QoderAuthSection />,
    },
  ];
}

/**
 * 跟侧栏走：按「应用」页拖出来的顺序排，对应的应用全部隐藏的卡片不显示。
 * 要定位的那张（供应商表单里点「管理账号」进来）总是显示，免得跳过去扑空。
 */
function useOrderedAuthCards(
  pinned: AuthCenterTarget | null | undefined,
  settings: ReturnType<typeof useSettingsQuery>["data"],
  wsl: AuthCardWslHints,
): AuthCard[] {
  const appOrder = settings?.appOrder;
  const visibleApps = settings?.visibleApps;
  return useMemo(() => {
    const visible = { ...DEFAULT_VISIBLE_APPS, ...visibleApps };
    const rank = new Map(orderAppIds(appOrder).map((app, i) => [app, i]));
    const position = (apps: readonly AppId[]) =>
      Math.min(...apps.map((app) => rank.get(app) ?? Infinity));
    return buildAuthCards(wsl)
      .flatMap((card) => {
        if (card.available && !card.available()) return [];
        const shownApps = card.apps.filter((app) => visible[app]);
        if (shownApps.length === 0 && card.target !== pinned) return [];
        return [
          {
            card,
            position: position(shownApps.length ? shownApps : card.apps),
          },
        ];
      })
      .sort((a, b) => a.position - b.position)
      .map(({ card }) => card);
  }, [appOrder, visibleApps, pinned, wsl]);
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
  const { data: settings } = useSettingsQuery();
  const anyWsl = hasAnyWslTargetConfigured(settings);
  const claudeWsl = hasWslTargetConfigured(settings, "claude");
  const codexWsl = hasWslTargetConfigured(settings, "codex");
  const agyWsl = hasWslTargetConfigured(settings, "agy");
  const agyWslPrimary = isWslPrimaryConfigured(settings, "agy");
  const wslHints = useMemo<AuthCardWslHints>(
    () => ({ claudeWsl, codexWsl, agyWsl, agyWslPrimary, t }),
    [claudeWsl, codexWsl, agyWsl, agyWslPrimary, t],
  );
  const rootRef = useRef<HTMLDivElement | null>(null);
  const sectionRefs = useRef(new Map<AuthCenterTarget, HTMLDivElement>());
  const cards = useOrderedAuthCards(authScrollTarget, settings, wslHints);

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
      {anyWsl && (
        <Notice
          title={t("authCenter.wsl.noticeTitle", {
            defaultValue: "授权中心的官方登录仅作用于 Windows 本机",
          })}
        >
          {t("authCenter.wsl.noticeBody", {
            defaultValue:
              "已启用 WSL 多环境同步时，托管账号不会复制到 WSL，WSL 继续使用各自环境内的登录；若使用本地路由模式，GitHub Copilot / ChatGPT / xAI 预设与 Claude Code / Codex 路由可由 WSL 经 Windows 共用路由访问。",
          })}
        </Notice>
      )}
      <div data-tour="auth-toggles" className="flex flex-col gap-3">
        <OpenBrowserToggle />
        <AutoQuotaToggle />
      </div>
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
            {card.render(helpSide)}
          </div>
        );
      })}
    </div>
  );
}
