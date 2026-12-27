import type { Settings } from "@/types";
import type { SettingsSection, View } from "@/lib/navigation";

/**
 * 可以整项关掉的功能，和后端 `scope::Feature` 的清单一字不差（经
 * tests/config/backendConstants.json 比对）。
 * 关掉的功能入口从界面消失，后端也不再为它读写任何应用的文件；库里的数据原样留着。
 * 授权中心例外：官方卡要用里面的账号，关掉只隐藏侧栏入口，页面仍能从供应商表单打开。
 * 路由和聚合关掉时，正在用的应用先退回直连；聚合离不开路由，路由关着它就关着。
 * 存在设备级 settings.json 的 `disabledFeatures`（黑名单：没有这个字段＝全部开着）。
 */
export const FEATURE_IDS = [
  "mcp",
  "skills",
  "prompts",
  "plugins",
  "sessions",
  "auth",
  "usage",
  "routing",
  "stack",
] as const;

export type FeatureId = (typeof FEATURE_IDS)[number];

/** 供应商页顶部的连接模式；其余的功能是侧栏里的页面 */
export const MODE_FEATURE_IDS = [
  "routing",
  "stack",
] as const satisfies readonly FeatureId[];

export function isModeFeature(feature: FeatureId): boolean {
  return (MODE_FEATURE_IDS as readonly FeatureId[]).includes(feature);
}

const FEATURE_LABEL_KEY: Record<Exclude<FeatureId, "mcp">, string> = {
  skills: "nav.skills",
  prompts: "nav.prompts",
  plugins: "nav.plugins",
  sessions: "nav.sessions",
  auth: "nav.auth",
  usage: "nav.usage",
  routing: "mode.names.route",
  stack: "mode.names.stack",
};

/** 功能的名字，和侧栏、供应商页上的叫法一致（MCP 是专名，不翻译）。 */
export function featureLabel(
  t: (key: string) => string,
  feature: FeatureId,
): string {
  return feature === "mcp" ? "MCP" : t(FEATURE_LABEL_KEY[feature]);
}

type FeatureSettings = Pick<Settings, "disabledFeatures">;

/** 这项功能自己的开关，不看依赖的功能。 */
export function isFeatureSwitchedOn(
  settings: FeatureSettings | null | undefined,
  feature: FeatureId,
): boolean {
  return !(settings?.disabledFeatures?.includes(feature) ?? false);
}

/** 这项功能是否开着，和后端 `Feature::enabled` 一致：聚合还要路由也开着。 */
export function isFeatureEnabled(
  settings: FeatureSettings | null | undefined,
  feature: FeatureId,
): boolean {
  return (
    isFeatureSwitchedOn(settings, feature) &&
    (feature !== "stack" || isFeatureSwitchedOn(settings, "routing"))
  );
}

/** 打开或关掉一项功能之后的名单（乐观更新用，和后端一样按固定顺序、空了就去掉字段）。 */
export function disabledFeaturesAfter(
  settings: FeatureSettings | null | undefined,
  feature: FeatureId,
  enabled: boolean,
): string[] | undefined {
  const current = settings?.disabledFeatures ?? [];
  const known = FEATURE_IDS.filter((id) =>
    id === feature ? !enabled : current.includes(id),
  );
  const unknown = current.filter(
    (id) => !(FEATURE_IDS as readonly string[]).includes(id),
  );
  const next = [...known, ...unknown];
  return next.length > 0 ? next : undefined;
}

/** 这个页面属于哪项功能；供应商页、应用页、设置不属于任何一项，关不掉（路由和聚合只是供应商页的一部分）。 */
export function featureOfView(view: View): FeatureId | null {
  switch (view) {
    case "mcp":
      return "mcp";
    case "skills":
    case "skillsDiscovery":
      return "skills";
    case "prompts":
      return "prompts";
    case "plugins":
      return "plugins";
    case "sessions":
      return "sessions";
    case "auth":
      return "auth";
    case "usage":
      return "usage";
    default:
      return null;
  }
}

/** 这个页面要不要给入口：它的功能开着，或者它不属于任何功能。 */
export function isViewListed(
  settings: FeatureSettings | null | undefined,
  view: View,
): boolean {
  const feature = featureOfView(view);
  return feature === null || isFeatureEnabled(settings, feature);
}

/** 这个页面现在能不能进。授权中心关掉后只是没有入口，「前往授权中心」这类跳转仍要能到。 */
export function isViewAvailable(
  settings: FeatureSettings | null | undefined,
  view: View,
): boolean {
  return view === "auth" || isViewListed(settings, view);
}

/** 设置里的这一节要不要显示：路由关着时没有「本地路由」。 */
export function isSettingsSectionListed(
  settings: FeatureSettings | null | undefined,
  section: SettingsSection,
): boolean {
  return section !== "routing" || isFeatureEnabled(settings, "routing");
}
