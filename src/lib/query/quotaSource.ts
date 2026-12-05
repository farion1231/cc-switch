import { useEffect } from "react";
import {
  useQuery,
  useQueryClient,
  type QueryClient,
  type QueryKey,
} from "@tanstack/react-query";
import type { CardIdentity, ProviderCardInfo } from "@/lib/api/providers";
import type { AppId } from "@/lib/api/types";
import type { ManagedAuthStatus } from "@/lib/api/auth";
import { providersQueryOptions } from "./queries";

/**
 * 列表里没有这张卡时的身份（不在应用里出现：卡片都是从同一份列表画的）：照普通第三方卡，
 * 不写账号、不查额度。
 */
const UNKNOWN_IDENTITY: CardIdentity = {
  official: false,
  kind: "plain",
  account: null,
  subtitleFallback: null,
  usage: { configurable: true, defaultEnabled: false, templates: "script" },
};

const UNKNOWN_CARD: ProviderCardInfo = {
  identity: UNKNOWN_IDENTITY,
  quotaSource: null,
  quotaTestSource: null,
};

/**
 * 后端对这张卡的判断：身份（是不是官方卡、用哪个账号、按哪种卡画、用量配置入口和默认
 * 开关）和额度来源。和供应商列表是同一份缓存（`["providers", appId]`），列表在，它就在；
 * 增删改供应商、换绑账号、切换时随列表一起重取，重取期间继续用上一份。
 */
export function useProviderCardInfo(
  appId: AppId,
  providerId: string,
): ProviderCardInfo {
  const { data } = useQuery({
    ...providersQueryOptions(appId),
    // 只读这条缓存：列表由 `useProvidersQuery` 取，卡片自己不发请求（每张卡挂载都重取
    // 一遍没有意义）。停用的 observer 照样收到缓存的更新
    enabled: false,
    select: (list) => list.cards[providerId],
  });
  return data ?? UNKNOWN_CARD;
}

const isProviderListQuery = (queryKey: QueryKey) =>
  queryKey[0] === "providers" && queryKey.length === 2;

/** 所有应用的卡片身份和额度来源都重新解析（授权中心的账号、默认账号变了）。 */
export function invalidateProviderCards(queryClient: QueryClient) {
  return queryClient.invalidateQueries({
    predicate: (query) => isProviderListQuery(query.queryKey),
  });
}

/** 授权中心一个服务的账号状态里，会改变卡片身份的部分：有哪些号、默认是哪个。 */
function accountsSignature(queryKey: QueryKey, data: unknown): string | null {
  if (queryKey[0] === "managed-auth-status") {
    const status = data as ManagedAuthStatus | undefined;
    const ids = (status?.accounts ?? []).map((account) => account.id).sort();
    return JSON.stringify([status?.default_account_id ?? null, ids]);
  }
  return null;
}

/**
 * 后端只有在界面读过这个服务的状态之后才知道当前登着哪个号（agy 的登录在钥匙串里，后端
 * 解析身份时不碰钥匙串，用的是最近一次读到的）。这种服务第一次读到状态就要重新解析。
 */
const LEARNED_ON_FIRST_READ: readonly unknown[] = ["agy_oauth"];

/**
 * 授权中心的账号、默认账号变了：没绑号的卡跟的是默认账号，卡片的身份和额度来源要重新解析。
 * 这些状态各有各的刷新入口（登录、移除、设默认、轮询、回到窗口），这里统一盯它们的查询
 * 结果，变了就让供应商列表（连同每张卡的身份）失效。Copilot CLI 的登录由后端解析时读，
 * 不在这里盯：回到窗口时列表会重取，Copilot CLI 官方卡上的 ↻ 也会让它重新解析。
 */
export function useQuotaSourceSync() {
  const queryClient = useQueryClient();
  useEffect(() => {
    const cache = queryClient.getQueryCache();
    const seen = new Map<string, string>();
    for (const query of cache.getAll()) {
      const signature = accountsSignature(query.queryKey, query.state.data);
      if (signature !== null && query.state.data !== undefined) {
        seen.set(query.queryHash, signature);
      }
    }
    return cache.subscribe((event) => {
      if (event.type !== "updated" || event.action.type !== "success") return;
      const { query } = event;
      const signature = accountsSignature(query.queryKey, query.state.data);
      if (signature === null) return;
      const previous = seen.get(query.queryHash);
      seen.set(query.queryHash, signature);
      // 第一次读到一般不算变化：身份本来就是按当时磁盘上的账号解析的
      const changed =
        previous === undefined
          ? LEARNED_ON_FIRST_READ.includes(query.queryKey[1])
          : previous !== signature;
      if (changed) void invalidateProviderCards(queryClient);
    });
  }, [queryClient]);
}
