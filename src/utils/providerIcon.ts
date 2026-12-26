import type { AppId } from "@/lib/api/types";

/**
 * Grok Build providers created before the provider-icon rules were aligned
 * received the Grok app icon automatically. The icon picker records the
 * selected icon's default color (`currentColor` for Grok), so an empty color
 * identifies the old automatic value without hiding an explicit user choice.
 */
export function resolveProviderIcon(
  appId: AppId,
  icon?: string,
  iconColor?: string,
): string | undefined {
  const normalizedIcon = icon?.trim();
  if (!normalizedIcon) return undefined;

  if (
    appId === "grokbuild" &&
    normalizedIcon === "grok" &&
    !iconColor?.trim()
  ) {
    return undefined;
  }

  return normalizedIcon;
}

const catalogIcons: Record<string, string> = {
  amazon: "aws",
  ant: "bailing",
  github: "githubcopilot",
  "google-vertex": "googlecloud",
  moonshotai: "kimi",
  xiaomi: "xiaomimimo",
  zai: "zhipu",
};
export function dshCatalogIcon(id: string) {
  if (id === "radius" || id === "cerebras") return undefined;
  const [brand] = id.split("-");
  return catalogIcons[id] ?? catalogIcons[brand] ?? brand;
}
