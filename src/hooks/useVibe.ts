import { useQuery, type QueryClient } from "@tanstack/react-query";
import { vibeApi, type VibeLiveState } from "@/lib/api";

/**
 * Vibe 的查询键。添加 / 编辑 / 删除 / 设为默认之后都要重读 `liveState`：卡片分在「已添加 /
 * 可添加」、默认那家标「默认」，靠的都是现读配置。
 */
export const vibeKeys = {
  all: ["vibe"] as const,
  liveState: ["vibe", "liveState"] as const,
};

export function invalidateVibeProviderCaches(queryClient: QueryClient) {
  return queryClient.invalidateQueries({ queryKey: vibeKeys.liveState });
}

// ============================================================
// Query hooks
// ============================================================

export function useVibeLiveState(enabled: boolean) {
  return useQuery<VibeLiveState>({
    queryKey: vibeKeys.liveState,
    queryFn: () => vibeApi.getLiveState(),
    enabled,
  });
}
