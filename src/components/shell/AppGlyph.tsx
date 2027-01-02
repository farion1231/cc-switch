import { Monitor, Terminal } from "lucide-react";
import type { AppId } from "@/lib/api";
import { ProviderIcon } from "@/components/ProviderIcon";
import { cn } from "@/lib/utils";

/** 应用名：品牌名不翻译，四种语言都写原文。 */
export const APP_DISPLAY_NAME: Record<AppId, string> = {
  claude: "Claude Code",
  "claude-desktop": "Claude Desktop",
  codex: "Codex",
  gemini: "Gemini CLI",
  grokbuild: "Grok Build",
  opencode: "OpenCode",
  openclaw: "OpenClaw",
  hermes: "Hermes",
  pi: "Pi",
  mcode: "MiniMax Code",
  kimi: "Kimi Code",
  dsh: "DeepSeek Harness",
  qoder: "Qoder CLI",
  agy: "Antigravity",
  omp: "Oh My Pi",
  copilot: "GitHub Copilot CLI",
  workbuddy: "WorkBuddy",
  codebuddy: "WorkBuddy Code",
  zcode: "ZCode",
  stepcode: "Step Code",
};

/** 只作导入源、没有开关位的来源名（不是 AppId）。 */
const EXTRA_SOURCE_DISPLAY_NAME: Record<string, string> = {
  vscode: "VS Code",
};

/** 应用或导入源的显示名；不认识的名字原样返回。 */
export function appOrSourceDisplayName(app: string): string {
  if (app in APP_DISPLAY_NAME) return APP_DISPLAY_NAME[app as AppId];
  return EXTRA_SOURCE_DISPLAY_NAME[app] ?? app;
}

const APP_ICON_NAME: Record<AppId, string> = {
  claude: "claude",
  "claude-desktop": "claude",
  codex: "openai",
  gemini: "gemini",
  grokbuild: "grok",
  opencode: "opencode",
  openclaw: "openclaw",
  hermes: "hermes",
  pi: "pi",
  mcode: "minimax",
  kimi: "kimi",
  dsh: "deepseek",
  qoder: "qoder",
  agy: "antigravity",
  omp: "omp",
  copilot: "githubcopilot",
  workbuddy: "workbuddy",
  codebuddy: "codebuddy",
  zcode: "zcode",
  stepcode: "stepfun",
};

export type AppGlyphBadge = "terminal" | "desktop";

const BADGE_ICON: Record<AppGlyphBadge, typeof Terminal> = {
  terminal: Terminal,
  desktop: Monitor,
};

// Claude Code 和 Claude Desktop 用同一个图标，靠右下角的小角标区分终端与桌面
const APP_BADGE_ICON: Partial<Record<AppId, AppGlyphBadge>> = {
  claude: "terminal",
  "claude-desktop": "desktop",
};

interface AppGlyphProps {
  app: AppId;
  /** 图标边长：侧栏 16，页头 20 */
  size?: number;
  /** 角标覆写（如应用页里同属 agy 的 CLI 与 Desktop 行） */
  badge?: AppGlyphBadge;
  /** 角标底色要和所在的行一致，否则看起来像缺了一块 */
  badgeClassName?: string;
  className?: string;
}

/** 应用图标 + 角标（装饰性，名称由旁边的文字或按钮的 aria-label 提供）。 */
export function AppGlyph({
  app,
  size = 16,
  badge,
  badgeClassName,
  className,
}: AppGlyphProps) {
  const resolvedBadge = badge ?? APP_BADGE_ICON[app];
  const BadgeIcon = resolvedBadge ? BADGE_ICON[resolvedBadge] : undefined;
  return (
    <span
      aria-hidden="true"
      data-app-glyph={app}
      data-app-glyph-badge={resolvedBadge}
      className={cn(
        "relative inline-flex shrink-0 items-center justify-center",
        className,
      )}
      style={{ width: size + 2, height: size + 2 }}
    >
      <ProviderIcon
        icon={APP_ICON_NAME[app]}
        name=""
        size={size}
        showFallback={false}
      />
      {BadgeIcon && (
        <span
          className={cn(
            "absolute -bottom-1 -right-1 flex h-[11px] w-[11px] items-center justify-center rounded-[3px] bg-sidebar text-fg-2",
            badgeClassName,
          )}
        >
          <BadgeIcon className="h-[9px] w-[9px]" strokeWidth={3} />
        </span>
      )}
    </span>
  );
}
