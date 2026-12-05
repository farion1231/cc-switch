import { useCallback, useMemo, useRef, useSyncExternalStore } from "react";
import { useQueryClient, type QueryKey } from "@tanstack/react-query";

/** 缓存里的额度展示模型（`QuotaPresentation`）里读套餐要看的几项 */
interface PlanCarrier {
  status?: string;
  failure?: unknown;
  planName?: string | null;
}

/** 这次没查成功（套餐沿用上次的）：画的不是额度行、又带着失败 */
const isFailed = (data: PlanCarrier) =>
  data.failure != null && data.status !== "lines";

/**
 * 额度查询顺带带回的套餐：只读缓存、不发请求，额度查到才有。一次刷新失败时沿用上次
 * 查到的，免得额度还显示着上次的值、套餐却没了。`entries` 是「名字 → 查询键」。
 */
export function useQuotaPlansByKey(
  entries: [string, QueryKey][],
): Record<string, string> {
  const queryClient = useQueryClient();
  const subscribe = useCallback(
    (onChange: () => void) => queryClient.getQueryCache().subscribe(onChange),
    [queryClient],
  );
  // 快照是字符串，缓存里别的查询变了也不会白白重渲染；
  // false＝无缓存或已被重置（清空旧值），null＝这次没查成功（沿用上次的）。
  const snapshot = useSyncExternalStore(subscribe, () =>
    JSON.stringify(
      entries.map(([name, key]): [string, string | null | false] => {
        const data = queryClient.getQueryData(key);
        // 展示模型的缓存里 null 是「还没查过」
        if (data === undefined || data === null) {
          return [name, false];
        }
        if (isFailed(data as PlanCarrier)) {
          return [name, null];
        }
        return [name, (data as PlanCarrier).planName?.trim() || ""];
      }),
    ),
  );
  const lastRef = useRef<Record<string, string>>({});

  return useMemo(() => {
    const seen = JSON.parse(snapshot) as [string, string | null | false][];
    const plans: Record<string, string> = {};
    for (const [name, plan] of seen) {
      const shown = plan === null ? lastRef.current[name] : plan || "";
      if (shown) plans[name] = shown;
    }
    lastRef.current = plans;
    return plans;
    // 名字已经在快照里，entries 换了数组引用不用重算
  }, [snapshot]);
}

/** 供应商卡片副标题的套餐：读卡片额度那个查询的缓存；`queryKey` 为 null 时不显示 */
export function useQuotaPlan(queryKey: QueryKey | null): string | null {
  // 名字带上查询键：换了账号时不沿用上一个号的套餐
  const name = JSON.stringify(queryKey);
  const plans = useQuotaPlansByKey(queryKey ? [[name, queryKey]] : []);
  return plans[name] ?? null;
}
