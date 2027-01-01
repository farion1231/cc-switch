import React from "react";
import type { AppId } from "@/lib/api/types";
import type { Settings, VisibleApps } from "@/types";
import { APP_IDS } from "./appSpecs";
import {
  ClaudeIcon,
  CodexIcon,
  GeminiIcon,
  OpenClawIcon,
} from "@/components/BrandIcons";
import { ProviderIcon } from "@/components/ProviderIcon";

export interface AppConfig {
  label: string;
  icon: React.ReactNode;
  activeClass: string;
  badgeClass: string;
}

export const DEFAULT_VISIBLE_APPS = Object.fromEntries(
  APP_IDS.map((app) => [app, true]),
) as VisibleApps;

type AppScopeSettings = Pick<Settings, "visibleApps" | "managedApps">;

/** 这个应用是否启用（归 CC Switch 管）。没有名单时全部启用，和后端 `scope::app_enabled` 一致。 */
export function isAppManaged(
  settings: AppScopeSettings | null | undefined,
  app: AppId,
): boolean {
  return settings?.managedApps?.includes(app) ?? true;
}

/**
 * 界面上显示哪些应用：启用着、也没从侧栏隐藏的。侧栏、MCP / Skills 的应用列、提示词和会话的
 * 下拉、用量筛选、授权中心都用它，不要各自拿 `visibleApps` 合并默认值（会把停用的应用显示出来）。
 * 要写回 `visibleApps` 时别用这里的结果：停用的应用在这里是 false，写回去就成了「隐藏」。
 */
export function resolveVisibleApps(
  settings: AppScopeSettings | null | undefined,
): VisibleApps {
  const visible = { ...DEFAULT_VISIBLE_APPS, ...settings?.visibleApps };
  for (const app of APP_IDS) {
    if (!isAppManaged(settings, app)) visible[app] = false;
  }
  return visible;
}

/**
 * 提示词、会话这类页面打开时选哪个应用：`preferred` 里第一个在 `candidates` 中且启用着的
 * （从侧栏隐藏的也算，Claude Desktop 借用 Claude Code 的内容靠这一条）；都不行就取侧栏里
 * 第一个显示着的候选应用。一个可用的都没有时返回 null。
 */
export function resolveFeatureApp<T extends AppId>(
  settings: (AppScopeSettings & Pick<Settings, "appOrder">) | null | undefined,
  preferred: readonly AppId[],
  candidates: readonly T[],
): T | null {
  const isCandidate = (app: AppId): app is T =>
    (candidates as readonly AppId[]).includes(app);
  for (const app of preferred) {
    if (isCandidate(app) && isAppManaged(settings, app)) return app;
  }
  const visible = resolveVisibleApps(settings);
  for (const app of orderAppIds(settings?.appOrder)) {
    if (isCandidate(app) && visible[app]) return app;
  }
  return null;
}

/**
 * 应用页和侧栏的应用顺序：先按用户拖出来的顺序（`settings.appOrder`，不认识的 ID 忽略），
 * 没在里面的应用（比如新版本加的）插回默认顺序里它前一个应用的后面。
 */
export function orderAppIds(
  saved: readonly string[] | undefined,
  defaults: readonly AppId[] = APP_IDS,
): AppId[] {
  if (!saved?.length) return [...defaults];
  const known = new Set<string>(APP_IDS);
  const ordered: AppId[] = [];
  for (const id of saved) {
    if (known.has(id) && !ordered.includes(id as AppId)) {
      ordered.push(id as AppId);
    }
  }
  defaults.forEach((app, index) => {
    if (ordered.includes(app)) return;
    const previous = defaults
      .slice(0, index)
      .reverse()
      .find((id) => ordered.includes(id));
    ordered.splice(previous ? ordered.indexOf(previous) + 1 : 0, 0, app);
  });
  return ordered;
}

export function usesGeminiStyleForm(appId: string): boolean {
  return appId === "gemini" || appId === "agy";
}

export const APP_ICON_MAP: Record<AppId, AppConfig> = {
  claude: {
    label: "Claude",
    icon: <ClaudeIcon size={14} />,
    activeClass:
      "bg-orange-500/10 ring-1 ring-orange-500/20 hover:bg-orange-500/20 text-orange-600 dark:text-orange-400",
    badgeClass:
      "bg-orange-500/10 text-orange-700 dark:text-orange-300 hover:bg-orange-500/20 border-0 gap-1.5",
  },
  "claude-desktop": {
    label: "Claude Desktop",
    icon: <ClaudeIcon size={14} />,
    activeClass:
      "bg-amber-500/10 ring-1 ring-amber-500/20 hover:bg-amber-500/20 text-amber-700 dark:text-amber-300",
    badgeClass:
      "bg-amber-500/10 text-amber-700 dark:text-amber-300 hover:bg-amber-500/20 border-0 gap-1.5",
  },
  codex: {
    label: "Codex",
    icon: <CodexIcon size={14} />,
    activeClass:
      "bg-green-500/10 ring-1 ring-green-500/20 hover:bg-green-500/20 text-green-600 dark:text-green-400",
    badgeClass:
      "bg-green-500/10 text-green-700 dark:text-green-300 hover:bg-green-500/20 border-0 gap-1.5",
  },
  gemini: {
    label: "Gemini",
    icon: <GeminiIcon size={14} />,
    activeClass:
      "bg-blue-500/10 ring-1 ring-blue-500/20 hover:bg-blue-500/20 text-blue-600 dark:text-blue-400",
    badgeClass:
      "bg-blue-500/10 text-blue-700 dark:text-blue-300 hover:bg-blue-500/20 border-0 gap-1.5",
  },
  grokbuild: {
    label: "Grok Build",
    icon: (
      <ProviderIcon
        icon="grok"
        name="Grok Build"
        size={14}
        showFallback={false}
      />
    ),
    activeClass:
      "bg-cyan-500/10 ring-1 ring-cyan-500/20 hover:bg-cyan-500/20 text-cyan-700 dark:text-cyan-300",
    badgeClass:
      "bg-cyan-500/10 text-cyan-700 dark:text-cyan-300 hover:bg-cyan-500/20 border-0 gap-1.5",
  },
  opencode: {
    label: "OpenCode",
    icon: (
      <ProviderIcon
        icon="opencode"
        name="OpenCode"
        size={14}
        showFallback={false}
      />
    ),
    activeClass:
      "bg-indigo-500/10 ring-1 ring-indigo-500/20 hover:bg-indigo-500/20 text-indigo-600 dark:text-indigo-400",
    badgeClass:
      "bg-indigo-500/10 text-indigo-700 dark:text-indigo-300 hover:bg-indigo-500/20 border-0 gap-1.5",
  },
  openclaw: {
    label: "OpenClaw",
    icon: <OpenClawIcon size={14} />,
    activeClass:
      "bg-rose-500/10 ring-1 ring-rose-500/20 hover:bg-rose-500/20 text-rose-600 dark:text-rose-400",
    badgeClass:
      "bg-rose-500/10 text-rose-700 dark:text-rose-300 hover:bg-rose-500/20 border-0 gap-1.5",
  },
  hermes: {
    label: "Hermes",
    icon: (
      <ProviderIcon
        icon="hermes"
        name="Hermes"
        size={14}
        showFallback={false}
      />
    ),
    activeClass:
      "bg-violet-500/10 ring-1 ring-violet-500/20 hover:bg-violet-500/20 text-violet-600 dark:text-violet-400",
    badgeClass:
      "bg-violet-500/10 text-violet-700 dark:text-violet-300 hover:bg-violet-500/20 border-0 gap-1.5",
  },
  dsh: {
    label: "DeepSeek Harness",
    icon: <ProviderIcon icon="deepseek" name="DeepSeek Harness" size={14} />,
    activeClass: "bg-blue-500/10 text-blue-600 dark:text-blue-400",
    badgeClass:
      "bg-blue-500/10 text-blue-700 dark:text-blue-300 border-0 gap-1.5",
  },
  kimi: {
    label: "Kimi Code",
    icon: <ProviderIcon icon="kimi" name="Kimi Code" size={14} />,
    activeClass: "bg-blue-500/10 text-blue-600 dark:text-blue-400",
    badgeClass:
      "bg-blue-500/10 text-blue-700 dark:text-blue-300 border-0 gap-1.5",
  },
  mcode: {
    label: "MiniMax Code",
    icon: <ProviderIcon icon="minimax" name="MiniMax Code" size={14} />,
    activeClass: "bg-orange-500/10 text-orange-600 dark:text-orange-400",
    badgeClass:
      "bg-orange-500/10 text-orange-700 dark:text-orange-300 border-0 gap-1.5",
  },
  pi: {
    label: "Pi",
    icon: <ProviderIcon icon="pi" name="Pi" size={14} showFallback={false} />,
    activeClass:
      "bg-fuchsia-500/10 ring-1 ring-fuchsia-500/20 hover:bg-fuchsia-500/20 text-fuchsia-600 dark:text-fuchsia-400",
    badgeClass:
      "bg-fuchsia-500/10 text-fuchsia-700 dark:text-fuchsia-300 hover:bg-fuchsia-500/20 border-0 gap-1.5",
  },
  workbuddy: {
    label: "WorkBuddy",
    icon: <ProviderIcon icon="workbuddy" name="WorkBuddy" size={14} />,
    activeClass:
      "bg-teal-500/10 ring-1 ring-teal-500/20 hover:bg-teal-500/20 text-teal-600 dark:text-teal-400",
    badgeClass:
      "bg-teal-500/10 text-teal-700 dark:text-teal-300 hover:bg-teal-500/20 border-0 gap-1.5",
  },
  codebuddy: {
    label: "WorkBuddy Code",
    icon: (
      <ProviderIcon
        icon="codebuddy"
        name="WorkBuddy Code"
        size={14}
        showFallback={false}
      />
    ),
    activeClass:
      "bg-blue-500/10 ring-1 ring-blue-500/20 hover:bg-blue-500/20 text-blue-600 dark:text-blue-400",
    badgeClass:
      "bg-blue-500/10 text-blue-700 dark:text-blue-300 hover:bg-blue-500/20 border-0 gap-1.5",
  },
  zcode: {
    label: "ZCode",
    icon: <ProviderIcon icon="zcode" name="ZCode" size={14} />,
    activeClass:
      "bg-violet-500/10 ring-1 ring-violet-500/20 hover:bg-violet-500/20 text-violet-600 dark:text-violet-400",
    badgeClass:
      "bg-violet-500/10 text-violet-700 dark:text-violet-300 hover:bg-violet-500/20 border-0 gap-1.5",
  },
  qoder: {
    label: "Qoder CLI",
    icon: <ProviderIcon icon="qoder" name="Qoder CLI" size={14} />,
    activeClass:
      "bg-green-500/10 ring-1 ring-green-500/20 hover:bg-green-500/20 text-green-600 dark:text-green-400",
    badgeClass:
      "bg-green-500/10 text-green-700 dark:text-green-300 hover:bg-green-500/20 border-0 gap-1.5",
  },
  agy: {
    label: "Antigravity",
    icon: (
      <ProviderIcon
        icon="antigravity"
        name="Antigravity"
        size={14}
        showFallback={false}
      />
    ),
    activeClass:
      "bg-sky-500/10 ring-1 ring-sky-500/20 hover:bg-sky-500/20 text-sky-700 dark:text-sky-300",
    badgeClass:
      "bg-sky-500/10 text-sky-700 dark:text-sky-300 hover:bg-sky-500/20 border-0 gap-1.5",
  },
  omp: {
    label: "Oh My Pi",
    icon: (
      <ProviderIcon icon="omp" name="Oh My Pi" size={14} showFallback={false} />
    ),
    activeClass:
      "bg-cyan-500/10 ring-1 ring-cyan-500/20 hover:bg-cyan-500/20 text-cyan-600 dark:text-cyan-400",
    badgeClass:
      "bg-cyan-500/10 text-cyan-700 dark:text-cyan-300 hover:bg-cyan-500/20 border-0 gap-1.5",
  },
  copilot: {
    label: "Copilot CLI",
    icon: (
      <ProviderIcon
        icon="githubcopilot"
        name="GitHub Copilot CLI"
        size={14}
        showFallback={false}
      />
    ),
    activeClass:
      "bg-slate-500/10 ring-1 ring-slate-500/20 hover:bg-slate-500/20 text-slate-700 dark:text-slate-300",
    badgeClass:
      "bg-slate-500/10 text-slate-700 dark:text-slate-300 hover:bg-slate-500/20 border-0 gap-1.5",
  },
  stepcode: {
    label: "Step Code",
    icon: (
      <ProviderIcon
        icon="stepfun"
        name="Step Code"
        size={14}
        showFallback={false}
      />
    ),
    activeClass:
      "bg-blue-500/10 ring-1 ring-blue-500/20 hover:bg-blue-500/20 text-blue-600 dark:text-blue-400",
    badgeClass:
      "bg-blue-500/10 text-blue-700 dark:text-blue-300 hover:bg-blue-500/20 border-0 gap-1.5",
  },
  commandcode: {
    label: "Command Code",
    icon: (
      <ProviderIcon
        icon="commandcode"
        name="Command Code"
        size={14}
        showFallback={false}
      />
    ),
    activeClass:
      "bg-teal-500/10 ring-1 ring-teal-500/20 hover:bg-teal-500/20 text-teal-600 dark:text-teal-400",
    badgeClass:
      "bg-teal-500/10 text-teal-700 dark:text-teal-300 hover:bg-teal-500/20 border-0 gap-1.5",
  },
};

export function getAppLabel(appId: string): string {
  return APP_ICON_MAP[appId as AppId]?.label ?? appId;
}
