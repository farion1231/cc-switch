import { useQuery, type QueryClient } from "@tanstack/react-query";
import { vibeApi, type VibeLiveState } from "@/lib/api";
import { promptKeys } from "@/lib/query/prompts";
import { usageKeys } from "@/lib/query/usage";

/**
 * Vibe 的查询键。添加 / 编辑 / 删除 / 设为默认之后都要重读 `liveState`：卡片分在「已添加 /
 * 可添加」、默认那家标「默认」，靠的都是现读配置。
 */
export const vibeKeys = {
  all: ["vibe"] as const,
  officialAccount: ["vibe", "officialAccount"] as const,
  liveState: ["vibe", "liveState"] as const,
};

export function invalidateVibeProviderCaches(queryClient: QueryClient) {
  return queryClient.invalidateQueries({ queryKey: vibeKeys.liveState });
}

export function invalidateVibeDirectoryCaches(client: QueryClient) {
  return Promise.all([
    // Credential checks are opt-in. Discard observations of the previous home
    // without starting another app-server until the user asks for a new check.
    client.resetQueries({ queryKey: vibeKeys.officialAccount }),
    ...[
      ["providers", "vibe"],
      vibeKeys.liveState,
      usageKeys.all,
      ["skills", "installed"],
      ["skills", "unmanaged"],
      ["sessions"],
      promptKeys.location("vibe"),
      promptKeys.list("vibe"),
    ].map((queryKey) => client.invalidateQueries({ queryKey })),
  ]).then(() => undefined);
}

export function useVibeAccount() {
  return useQuery({
    queryKey: vibeKeys.officialAccount,
    queryFn: vibeApi.getOfficialAccount,
    enabled: false,
    retry: false,
  });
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
