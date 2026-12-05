import { useQuery, type UseQueryResult } from "@tanstack/react-query";
import { providersApi, type ProviderCardInfo } from "@/lib/api/providers";
import { sessionsApi } from "@/lib/api/sessions";
import type { AppId } from "@/lib/api/types";
import type { Provider, SessionMeta } from "@/types";
export { useSettingsQuery } from "./settings";

const sortProviders = (
  providers: Record<string, Provider>,
): Record<string, Provider> => {
  const sortedEntries = Object.values(providers)
    .sort((a, b) => {
      const indexA = a.sortIndex ?? Number.MAX_SAFE_INTEGER;
      const indexB = b.sortIndex ?? Number.MAX_SAFE_INTEGER;
      if (indexA !== indexB) {
        return indexA - indexB;
      }

      const timeA = a.createdAt ?? 0;
      const timeB = b.createdAt ?? 0;
      if (timeA === timeB) {
        return a.name.localeCompare(b.name, "zh-CN");
      }
      return timeA - timeB;
    })
    .map((provider) => [provider.id, provider] as const);

  return Object.fromEntries(sortedEntries);
};

export const CLAUDE_DESKTOP_STATUS_QUERY_KEY = ["claudeDesktopStatus"] as const;

export interface ProvidersQueryData {
  providers: Record<string, Provider>;
  currentProviderId: string;
  /**
   * 后端对每张卡的判断（身份、额度来源），和 `providers` 出自同一次读取：卡片渲染时两者
   * 总是同时可用，不会出现新卡配旧身份的一帧。
   */
  cards: Record<string, ProviderCardInfo>;
}

export interface UseProvidersQueryOptions {
  isProxyRunning?: boolean; // 代理服务是否运行中
}

/**
 * 供应商列表的查询键与读取函数。App 启动后用它把其他应用的列表预取进缓存，
 * 第一次切过去时直接有数据，不用先画骨架。
 */
export const providersQueryOptions = (appId: AppId) => ({
  queryKey: ["providers", appId] as const,
  // 列表很小：没人订阅时也一直留在缓存里，过了默认的 5 分钟再切过去也不画骨架
  gcTime: Infinity,
  // 不设 staleTime：Pi、Kimi、Copilot CLI 等应用的列表现读客户端自己的文件，终端里改完
  // 切回窗口要立刻重读。只想复用缓存的地方（如授权中心）在自己的订阅上加 staleTime。
  queryFn: async (): Promise<ProvidersQueryData> => {
    const providers: Record<string, Provider> = {};
    const cards: Record<string, ProviderCardInfo> = {};
    let currentProviderId = "";

    try {
      const entries = await providersApi.getCards(appId);
      for (const [id, { provider, ...card }] of Object.entries(entries)) {
        providers[id] = provider;
        cards[id] = card;
      }
    } catch (error) {
      console.error("获取供应商列表失败:", error);
    }

    try {
      currentProviderId = await providersApi.getCurrent(appId);
    } catch (error) {
      console.error("获取当前供应商失败:", error);
    }

    return {
      providers: sortProviders(providers),
      currentProviderId,
      cards,
    };
  },
});

export const useProvidersQuery = (
  appId: AppId,
  options?: UseProvidersQueryOptions,
): UseQueryResult<ProvidersQueryData> => {
  const { isProxyRunning = false } = options || {};

  // 不设 keepPreviousData：键只随应用变化，占位数据就是上一个应用的列表，
  // 切应用时会先闪一下别家的卡片
  return useQuery({
    ...providersQueryOptions(appId),
    // 当代理服务运行时，每 10 秒刷新一次供应商列表
    // 这样可以自动反映后端熔断器自动禁用代理目标的变更
    refetchInterval: isProxyRunning ? 10000 : false,
  });
};

export const useSessionsQuery = () => {
  return useQuery<SessionMeta[]>({
    queryKey: ["sessions"],
    queryFn: async () => sessionsApi.list(),
    staleTime: 30 * 1000,
  });
};

// 会话消息查询已迁到 ./sessions（阅读页数据层），这里保留转发给旧调用方
