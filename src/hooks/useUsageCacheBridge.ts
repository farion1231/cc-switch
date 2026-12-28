import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import type { AppId } from "@/lib/api/types";
import type { UsageResult } from "@/types";
import type { AgyAccountQuota, SubscriptionQuota } from "@/types/subscription";
import { usageKeys } from "@/lib/query/usage";
import { acceptScriptGeneration, resetScriptUsage } from "@/lib/query/queries";
import { subscriptionKeys } from "@/lib/query/subscription";
import { useTauriEvent } from "./useTauriEvent";

type UsageCacheUpdatedPayload =
  | { kind: "scripts_invalidated"; generation: number }
  | {
      kind: "script_invalidated";
      appType: AppId;
      providerId: string;
      generation: number;
      sequence: number;
    }
  | {
      kind: "script";
      generation: number;
      sequence: number;
      resetSequence?: number;
      appType: AppId;
      providerId: string;
      data: UsageResult;
    }
  | {
      kind: "subscription";
      appType: AppId;
      data: SubscriptionQuota;
    }
  | {
      kind: "agy_account";
      accountId: string;
      data: AgyAccountQuota;
    };

function setQuotaIfNewer<T extends SubscriptionQuota>(
  queryClient: QueryClient,
  queryKey: readonly unknown[],
  data: T,
) {
  const queriedAt = data.queriedAt;
  if (
    typeof queriedAt !== "number" ||
    !Number.isFinite(queriedAt) ||
    queriedAt <= 0
  ) {
    return;
  }
  const existing = queryClient.getQueryState<T>(queryKey);
  const existingAt = Math.max(
    existing?.data?.queriedAt ?? existing?.dataUpdatedAt ?? 0,
    existing?.errorUpdatedAt ?? 0,
  );
  if (queriedAt <= existingAt) {
    return;
  }
  queryClient.setQueryData<T>(queryKey, data, { updatedAt: queriedAt });
}

/**
 * 后端 `UsageCache` 写入后会 emit `usage-cache-updated`，本 hook 把 payload 同步到
 * React Query 缓存，让托盘触发的刷新（不经前端）也能立刻反映到主界面，避免
 * React Query 与 Rust 侧两份缓存各自为战。
 */
export function useUsageCacheBridge() {
  const queryClient = useQueryClient();

  useTauriEvent<UsageCacheUpdatedPayload>("usage-cache-updated", (payload) => {
    if (
      (payload.kind === "script" ||
        payload.kind === "script_invalidated" ||
        payload.kind === "scripts_invalidated") &&
      !acceptScriptGeneration(
        queryClient,
        payload.generation,
        payload.kind === "scripts_invalidated" ? undefined : payload,
      )
    )
      return;
    if (payload.kind === "script_invalidated") {
      resetScriptUsage(queryClient, payload.providerId, payload.appType);
    } else if (payload.kind === "script") {
      queryClient.setQueryData<UsageResult>(
        usageKeys.script(payload.providerId, payload.appType),
        payload.data,
      );
    } else if (payload.kind === "subscription") {
      const key = subscriptionKeys.quota(payload.appType);
      if (payload.appType === "agy" && payload.data.success) {
        setQuotaIfNewer(queryClient, key, payload.data);
      } else {
        queryClient.setQueryData<SubscriptionQuota>(key, payload.data);
      }
    } else if (payload.kind === "agy_account" && payload.data.success) {
      setQuotaIfNewer(
        queryClient,
        ["agy_oauth", "quota", payload.accountId],
        payload.data,
      );
    }
  });
}
