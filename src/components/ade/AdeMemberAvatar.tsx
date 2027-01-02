import type { AppId } from "@/lib/api";
import { APP_ICON_NAME } from "@/components/shell/AppGlyph";
import { ProviderIcon, getProviderInitials } from "@/components/ProviderIcon";
import { hasIcon, isUrlIcon } from "@/icons/extracted";
import { isCustomIcon } from "@/utils/customIcon";
import { cn } from "@/lib/utils";

const BADGE_PALETTE = [
  "bg-blue-500/15 text-blue-700 dark:text-blue-300",
  "bg-emerald-500/15 text-emerald-700 dark:text-emerald-300",
  "bg-amber-500/15 text-amber-700 dark:text-amber-300",
  "bg-violet-500/15 text-violet-700 dark:text-violet-300",
  "bg-rose-500/15 text-rose-700 dark:text-rose-300",
  "bg-cyan-500/15 text-cyan-700 dark:text-cyan-300",
];

function badgeToneForKey(key: string): string {
  let hash = 0;
  for (let i = 0; i < key.length; i += 1) {
    hash = (hash * 31 + key.charCodeAt(i)) | 0;
  }
  return BADGE_PALETTE[Math.abs(hash) % BADGE_PALETTE.length];
}

function isUsableProviderIcon(
  providerIcon: string | null | undefined,
  appIcon: string,
): providerIcon is string {
  if (!providerIcon) return false;
  if (providerIcon === appIcon) return false;
  return (
    isCustomIcon(providerIcon) ||
    isUrlIcon(providerIcon) ||
    hasIcon(providerIcon)
  );
}

interface AdeMemberAvatarProps {
  appId: string;
  providerId?: string | null;
  providerName?: string | null;
  providerIcon?: string | null;
  showProviderBadge?: boolean;
  /** Outer avatar diameter in px. */
  size?: number;
  className?: string;
}

/**
 * Renders a team member avatar using the app icon only.
 * When the same app is used with multiple providers in the current context,
 * overlays a compact bottom-right provider badge to distinguish them.
 */
export function AdeMemberAvatar({
  appId,
  providerId,
  providerName,
  providerIcon,
  showProviderBadge = false,
  size = 28,
  className,
}: AdeMemberAvatarProps) {
  const appIcon = APP_ICON_NAME[appId as AppId] ?? appId;
  const iconSize = Math.max(10, Math.round(size * 0.6));
  const badgeOuter = size >= 26 ? 14 : 11;
  const badgeIconSize = Math.max(8, badgeOuter - 4);
  const badgeKey = providerId || providerName || "provider";
  const hasDistinctIcon = isUsableProviderIcon(providerIcon, appIcon);
  const initial =
    getProviderInitials(providerName || providerId || "?").slice(0, 1) || "?";

  return (
    <span
      data-ade-avatar={appId}
      className={cn(
        "relative inline-flex shrink-0 items-center justify-center rounded-full border border-border bg-surface",
        className,
      )}
      style={{ width: size, height: size }}
    >
      <ProviderIcon icon={appIcon} name={appId} size={iconSize} showFallback />
      {showProviderBadge && (
        <span
          data-provider-badge={badgeKey}
          title={providerName ?? providerId ?? undefined}
          className={cn(
            "absolute -bottom-0.5 -right-0.5 inline-flex items-center justify-center overflow-hidden rounded-full border border-surface shadow-xs",
            hasDistinctIcon ? "bg-surface" : badgeToneForKey(badgeKey),
          )}
          style={{ width: badgeOuter, height: badgeOuter }}
        >
          {hasDistinctIcon ? (
            <ProviderIcon
              icon={providerIcon}
              name={providerName ?? ""}
              size={badgeIconSize}
              showFallback={false}
            />
          ) : (
            <span className="font-semibold leading-none text-[8px]">
              {initial}
            </span>
          )}
        </span>
      )}
    </span>
  );
}
