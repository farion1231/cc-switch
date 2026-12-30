import { orderAppIds, resolveVisibleApps } from "@/config/appConfig";
import type { AuthCenterTarget } from "@/lib/api";
import type { AppId } from "@/lib/api/types";
import { canSwitchAgyAccount } from "@/lib/authBinding";
import type { Settings, VisibleApps } from "@/types";

export interface AuthSectionMeta {
  target: AuthCenterTarget;
  name: string;
  iconName: string;
  /**
   * Apps that can use this account section. By default a section is eligible
   * while any of its linked apps is visible, and sits at the earliest linked
   * app's sidebar rank unless the user sets a custom authSectionOrder.
   */
  apps: readonly AppId[];
  available?: () => boolean;
}

export const AUTH_SECTION_META: readonly AuthSectionMeta[] = [
  {
    target: "claude_official",
    name: "Claude",
    iconName: "claude",
    apps: ["claude"],
  },
  {
    target: "github_copilot",
    name: "GitHub Copilot",
    iconName: "githubcopilot",
    apps: ["copilot", "claude", "claude-desktop", "codex"],
  },
  {
    target: "codex_oauth",
    name: "ChatGPT",
    iconName: "openai",
    apps: ["codex", "claude", "claude-desktop"],
  },
  {
    target: "xai_oauth",
    name: "xAI",
    iconName: "xai",
    apps: ["grokbuild", "claude", "claude-desktop", "codex"],
  },
  {
    target: "grokbuild_desktop_account",
    name: "Grok Build Desktop",
    iconName: "grok",
    apps: ["grokbuild"],
  },
  {
    target: "opencode_oauth",
    name: "OpenCode",
    iconName: "opencode",
    apps: ["opencode"],
  },
  {
    target: "kimi_oauth",
    name: "Kimi Code",
    iconName: "kimi",
    apps: ["kimi"],
  },
  {
    target: "dsh_account",
    name: "DeepSeek Harness",
    iconName: "deepseek",
    apps: ["dsh"],
  },
  {
    target: "agy_oauth",
    name: "Antigravity",
    iconName: "antigravity",
    apps: ["agy"],
    available: canSwitchAgyAccount,
  },
  {
    target: "workbuddy_account",
    name: "WorkBuddy",
    iconName: "workbuddy",
    apps: ["workbuddy"],
  },
  {
    target: "codebuddy_oauth",
    name: "CodeBuddy",
    iconName: "codebuddy",
    apps: ["codebuddy"],
  },
  {
    target: "qoder_oauth",
    name: "Qoder",
    iconName: "qoder",
    apps: ["qoder"],
  },
  {
    target: "stepcode_oauth",
    name: "Step Code",
    iconName: "stepfun",
    apps: ["stepcode"],
  },
];

const KNOWN_AUTH_TARGETS = new Set<string>(
  AUTH_SECTION_META.map((section) => section.target),
);

export interface ResolveAuthSectionsOptions {
  visibleApps?: VisibleApps;
  /** 启用名单；停用的应用不算，哪怕没从侧栏隐藏 */
  managedApps?: Settings["managedApps"];
  appOrder?: readonly string[];
  authSectionOrder?: readonly string[];
  hiddenAuthSections?: readonly string[];
  pinned?: AuthCenterTarget | null;
}

export interface ResolvedAuthSections {
  /** All platform-available sections eligible under visibleApps, in resolved display order. */
  orderedEligible: AuthSectionMeta[];
  /** Sections rendered on the Auth Center page after applying hiddenAuthSections and pinned. */
  visibleSections: AuthSectionMeta[];
}

export function resolveAuthSections({
  visibleApps,
  managedApps,
  appOrder,
  authSectionOrder,
  hiddenAuthSections,
  pinned,
}: ResolveAuthSectionsOptions): ResolvedAuthSections {
  const visible = resolveVisibleApps({ visibleApps, managedApps });
  const appRank = new Map(orderAppIds(appOrder).map((app, i) => [app, i]));
  const appPosition = (apps: readonly AppId[]) =>
    Math.min(...apps.map((app) => appRank.get(app) ?? Infinity));

  const defaultOrdered = AUTH_SECTION_META.flatMap((section) => {
    if (section.available && !section.available()) return [];
    const shownApps = section.apps.filter((app) => visible[app]);
    if (shownApps.length === 0 && section.target !== pinned) return [];
    return [
      {
        section,
        position: appPosition(shownApps.length ? shownApps : section.apps),
      },
    ];
  })
    .sort((a, b) => a.position - b.position)
    .map(({ section }) => section);

  let orderedEligible: AuthSectionMeta[];
  if (authSectionOrder && authSectionOrder.length > 0) {
    const customRank = new Map<string, number>();
    for (const id of authSectionOrder) {
      if (KNOWN_AUTH_TARGETS.has(id) && !customRank.has(id)) {
        customRank.set(id, customRank.size);
      }
    }
    orderedEligible = defaultOrdered
      .map((section, defaultIndex) => ({
        section,
        customIndex: customRank.get(section.target) ?? Infinity,
        defaultIndex,
      }))
      .sort((a, b) =>
        a.customIndex !== b.customIndex
          ? a.customIndex - b.customIndex
          : a.defaultIndex - b.defaultIndex,
      )
      .map(({ section }) => section);
  } else {
    orderedEligible = defaultOrdered;
  }

  const hiddenSet = new Set(hiddenAuthSections ?? []);
  const visibleSections = orderedEligible.filter(
    (section) => !hiddenSet.has(section.target) || section.target === pinned,
  );

  return { orderedEligible, visibleSections };
}

export function toggleAuthSectionHidden(
  currentHidden: readonly string[] | undefined,
  target: AuthCenterTarget,
  visible: boolean,
): string[] | undefined {
  const next = new Set(
    (currentHidden ?? []).filter((id) => KNOWN_AUTH_TARGETS.has(id)),
  );
  if (visible) {
    next.delete(target);
  } else {
    next.add(target);
  }
  return next.size > 0 ? Array.from(next) : undefined;
}

export function reorderAuthSections(
  visibleOrder: readonly AuthCenterTarget[],
  activeTarget: AuthCenterTarget,
  overTarget: AuthCenterTarget,
  previousSavedOrder?: readonly string[],
): string[] | null {
  const oldIndex = visibleOrder.indexOf(activeTarget);
  const newIndex = visibleOrder.indexOf(overTarget);
  if (oldIndex === -1 || newIndex === -1 || oldIndex === newIndex) {
    return null;
  }

  const reordered = [...visibleOrder];
  const [moved] = reordered.splice(oldIndex, 1);
  reordered.splice(newIndex, 0, moved);

  const inReordered = new Set<string>(reordered);
  const savedSeen = new Set<string>();
  const merged: string[] = [];
  let cursor = 0;

  for (const id of previousSavedOrder ?? []) {
    if (!KNOWN_AUTH_TARGETS.has(id) || savedSeen.has(id)) {
      continue;
    }
    savedSeen.add(id);
    if (inReordered.has(id)) {
      if (cursor < reordered.length) {
        merged.push(reordered[cursor++]);
      }
    } else {
      merged.push(id);
    }
  }

  while (cursor < reordered.length) {
    merged.push(reordered[cursor++]);
  }

  return merged;
}
