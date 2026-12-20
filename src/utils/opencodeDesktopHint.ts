import type { QueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import type { AppId } from "@/lib/api";
import type { DesktopAppStatus } from "@/lib/api/settings";
import type { Provider } from "@/types";

export const OPENCODE_DESKTOP_STATUS_QUERY_KEY = [
  "opencode-desktop-status",
] as const;

export function isOpencodeProviderLiveInCache(
  queryClient: QueryClient,
  provider: Pick<Provider, "id" | "category" | "meta">,
): boolean {
  if (provider.category === "omo") {
    return (
      queryClient.getQueryData<string | null>([
        "omo",
        "current-provider-id",
      ]) === provider.id
    );
  }
  if (provider.category === "omo-slim") {
    return (
      queryClient.getQueryData<string | null>([
        "omo-slim",
        "current-provider-id",
      ]) === provider.id
    );
  }
  const liveIds = queryClient.getQueryData<string[]>([
    "opencodeLiveProviderIds",
  ]);
  if (Array.isArray(liveIds)) {
    return liveIds.includes(provider.id);
  }
  return provider.meta?.liveConfigManaged !== false;
}

export function isOpencodeProviderIdLiveInCache(
  queryClient: QueryClient,
  providerId: string,
): boolean {
  const liveIds = queryClient.getQueryData<string[]>([
    "opencodeLiveProviderIds",
  ]);
  if (Array.isArray(liveIds) && liveIds.includes(providerId)) {
    return true;
  }
  return (
    queryClient.getQueryData<string | null>(["omo", "current-provider-id"]) ===
      providerId ||
    queryClient.getQueryData<string | null>([
      "omo-slim",
      "current-provider-id",
    ]) === providerId
  );
}

export function opencodeDesktopRestartDescription(
  queryClient: QueryClient,
  appId: AppId,
  t: TFunction,
): string | undefined {
  if (appId !== "opencode") return undefined;
  const status = queryClient.getQueryData<DesktopAppStatus>(
    OPENCODE_DESKTOP_STATUS_QUERY_KEY,
  );
  if (!status?.installed) return undefined;
  return t("notifications.opencodeDesktopRestartHint", {
    defaultValue: "新开的 OpenCode CLI 立即生效；OpenCode Desktop 需重启后生效",
  });
}
