import {
  hashKey,
  useQuery,
  type QueryClient,
  type QueryKey,
  type UseQueryOptions,
  type UseQueryResult,
} from "@tanstack/react-query";
import { useSettingsQuery } from "./queries";

/**
 * 官方账号额度的刷新策略在前端只有这一个入口：
 * - 官方账号额度的 hook 都经 {@link useQuotaQuery} 发请求，它按「只手动查询额度」决定要不要
 *   自己发；
 * - 供应商卡片的脚本额度经 {@link useBackendGatedQuotaQuery}：第三方余额 / 脚本不受这个开关
 *   约束，卡上存的是不是官方模板只有后端知道，拦不拦交给后端；
 * - 每次请求带上是谁发起的（{@link QuotaTrigger}），多久之内不重查、要不要绕过缓存由后端的
 *   统一刷新入口决定，前端不放复用窗口，也不定间隔：什么时候再问只按后端随模型下发的那个
 *   间隔排（`quotaView.ts` 的 `quotaSchedule`）。
 */

/** 一次额度查询是谁发起的（同后端 `QuotaTrigger`）。 */
export type QuotaTrigger = "auto" | "manual";

export interface QuotaPolicy {
  /**
   * 额度 hook 能不能自己发请求（挂载、定时、窗口聚焦、网络恢复）。设置还没读到时也先不发：
   * 开了「只手动查询」的人，启动那一下不能先漏出一次请求（读设置是本地调用，很快就有结果）。
   */
  autoAllowed: boolean;
  /** 授权中心「自动查询额度」关着（#8990）：只有点 ↻ /「全部刷新」才查 */
  manualOnly: boolean;
}

/**
 * 官方账号额度的自动查询策略。关掉自动查询后，react-query 的 refetch 不受 enabled 限制，
 * 手动刷新照常可用；缓存里已有的结果照常显示。
 */
export function useQuotaPolicy(): QuotaPolicy {
  const { data, isPending } = useSettingsQuery();
  const manualOnly = data?.officialQuotaManualOnly === true;
  return { autoAllowed: !isPending && !manualOnly, manualOnly };
}

/**
 * 正在手动刷新的查询（↻、「全部刷新」），按查询键记：只有这些键的请求算用户点的，同一时间
 * 别的查询自己发起的请求仍是 `auto`。值是进行中的次数——同一个键可以被几处同时刷新。
 */
const manualRefreshes = new Map<string, number>();

/**
 * 用户点的刷新：`run` 期间 `queryKeys` 这些查询发的请求带 `manual`，后端不用复用窗口里的
 * 结果、也不受「只手动查询额度」限制。直接对 query 调 `fetch()` / `refetch()` 的地方
 * （「全部刷新」）把它刷新的键都传进来；{@link useQuotaQuery} 返回的 `refetch` 已经包好了。
 * `run` 抛错、被取消都会清掉标记。
 */
export async function refreshQuotaManually<T>(
  queryKeys: readonly QueryKey[],
  run: () => Promise<T>,
): Promise<T> {
  const hashes = queryKeys.map((queryKey) => hashKey(queryKey));
  for (const hash of hashes) {
    manualRefreshes.set(hash, (manualRefreshes.get(hash) ?? 0) + 1);
  }
  try {
    return await run();
  } finally {
    for (const hash of hashes) {
      const left = (manualRefreshes.get(hash) ?? 1) - 1;
      if (left > 0) manualRefreshes.set(hash, left);
      else manualRefreshes.delete(hash);
    }
  }
}

function triggerFor(queryKey: QueryKey): QuotaTrigger {
  return manualRefreshes.has(hashKey(queryKey)) ? "manual" : "auto";
}

/**
 * 一条额度查询是什么：缓存键，和带着 `trigger` 的取数函数。查询 hook 和用户点的一次性
 * 查询（用量配置弹窗的「测试」）用同一份，键和命令不会各写各的。
 */
export interface QuotaQuerySpec<TData> {
  queryKey: QueryKey;
  /** 发请求；`trigger` 原样交给后端的额度命令 */
  queryFn: (trigger: QuotaTrigger) => Promise<TData>;
}

/**
 * 声明一条额度查询。它只是把键和取数函数放在一起，请求由 {@link useQuotaQuery} /
 * {@link useBackendGatedQuotaQuery}（自动）或 {@link fetchQuotaManually}（用户点的）发出。
 */
export const quotaQuerySpec = <TData>(
  spec: QuotaQuerySpec<TData>,
): QuotaQuerySpec<TData> => spec;

/**
 * 用户点的一次查询，不经挂载着的 hook（用量配置弹窗的「测试」）：按 `manual` 发请求，
 * 结果写进这条查询的缓存，卡片上读同一条缓存的额度区跟着更新。失败照常抛出。
 */
export function fetchQuotaManually<TData>(
  queryClient: QueryClient,
  spec: QuotaQuerySpec<TData>,
): Promise<TData> {
  return refreshQuotaManually([spec.queryKey], () =>
    queryClient.fetchQuery<TData, Error, TData, QueryKey>({
      queryKey: spec.queryKey,
      queryFn: () => spec.queryFn(triggerFor(spec.queryKey)),
      staleTime: 0,
      retry: false,
    }),
  );
}

export type QuotaQueryOptions<TData> = Omit<
  UseQueryOptions<TData, Error, TData, QueryKey>,
  "queryFn"
> & {
  /** 发请求；`trigger` 原样交给后端的额度命令 */
  queryFn: (trigger: QuotaTrigger) => Promise<TData>;
};

export type QuotaQueryResult<TData> = UseQueryResult<TData, Error> & {
  /**
   * 只手动查询、还没查过：界面放一句「点刷新查询额度」（首次手动加载期间也保留这行，
   * 让刷新图标继续转圈），不然这一格什么都没有
   */
  manualIdle: boolean;
};

/**
 * 官方账号额度的查询。开了「只手动查询额度」（或设置还没读到）时不自己发请求、不轮询、
 * 聚焦时也不重取，缓存里已有的结果照常显示；`refetch()` 是用户点的刷新，照常可用。
 */
export function useQuotaQuery<TData>(
  options: QuotaQueryOptions<TData>,
): QuotaQueryResult<TData> {
  const policy = useQuotaPolicy();
  const { queryFn, enabled, ...rest } = options;
  const query = useQuery<TData, Error, TData, QueryKey>({
    ...rest,
    queryFn: () => queryFn(triggerFor(rest.queryKey)),
    enabled: policy.autoAllowed ? enabled : false,
    ...(policy.autoAllowed
      ? {}
      : {
          refetchInterval: false,
          refetchIntervalInBackground: false,
          refetchOnWindowFocus: false,
        }),
  });
  const refetch: typeof query.refetch = (refetchOptions) =>
    refreshQuotaManually([rest.queryKey], () => query.refetch(refetchOptions));
  return {
    ...query,
    refetch,
    manualIdle: policy.manualOnly && query.data === undefined,
  };
}

/**
 * 拦不拦交给后端的额度查询：供应商卡片按用量配置查的脚本额度。第三方余额 / 套餐 / 自定义
 * 脚本不受「只手动查询额度」约束，所以前端照常自己发请求（挂载、定时），只带上是谁发起的；
 * 这张卡的查询打的是官方账号接口时，后端不替 `auto` 的请求取数。`refetch()` 是用户点的刷新。
 */
export function useBackendGatedQuotaQuery<TData>(
  options: QuotaQueryOptions<TData>,
): UseQueryResult<TData, Error> {
  const { queryFn, ...rest } = options;
  const query = useQuery<TData, Error, TData, QueryKey>({
    ...rest,
    queryFn: () => queryFn(triggerFor(rest.queryKey)),
  });
  const refetch: typeof query.refetch = (refetchOptions) =>
    refreshQuotaManually([rest.queryKey], () => query.refetch(refetchOptions));
  return { ...query, refetch };
}
