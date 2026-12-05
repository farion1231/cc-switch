import { RefreshCw } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  useIsFetching,
  useQueryClient,
  type Query,
  type QueryClient,
} from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import {
  DSH_ACCOUNT_STATUS_KEY,
  markDshForceRefresh,
} from "@/components/providers/DshAccount";
import {
  isAccountQuotaQueryKey,
  isRefreshableAccountQuota,
} from "@/components/quota/quotaRegistry";
import { refreshQuotaManually } from "@/lib/query/quotaPolicy";

/** 授权中心账号行的额度（各服务的查询键在额度登记表里），再加 DeepSeek 账号的余额。 */
function isAccountQuotaQuery({ queryKey }: Query): boolean {
  return (
    queryKey[0] === DSH_ACCOUNT_STATUS_KEY[0] ||
    isAccountQuotaQueryKey(queryKey)
  );
}

/**
 * 当前页面上（有组件在用）的账号额度。只手动查询时这些 query 是 disabled 的，
 * `queryClient.refetchQueries` 会把 disabled 的过滤掉，所以要直接对 query 调 `fetch()`。
 */
function isShownAccountQuotaQuery(
  query: Query,
  queryClient: QueryClient,
): boolean {
  if (query.getObserversCount() === 0) return false;
  return (
    query.queryKey[0] === DSH_ACCOUNT_STATUS_KEY[0] ||
    isRefreshableAccountQuota(query.queryKey, queryClient)
  );
}

/**
 * 授权中心页头的「全部刷新」：重查当前页面上所有账号行的额度（DeepSeek 是余额），
 * 跟每行自己的 ↻ 走同一份缓存，所以各行也会一起转圈。
 */
export function RefreshAllQuotaButton() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const fetching = useIsFetching({ predicate: isAccountQuotaQuery }) > 0;

  return (
    <Button
      type="button"
      variant="quiet"
      size="regular"
      disabled={fetching}
      onClick={() => {
        markDshForceRefresh();
        const queries = queryClient.getQueryCache().findAll({
          predicate: (query) => isShownAccountQuotaQuery(query, queryClient),
        });
        // 用户点的刷新：后端不用复用窗口里的结果。只有这次刷新的这些查询算手动
        void refreshQuotaManually(
          queries.map((query) => query.queryKey),
          () =>
            Promise.all(
              queries.map((query) => query.fetch().catch(() => undefined)),
            ),
        );
      }}
    >
      <RefreshCw
        className={cn("h-4 w-4", fetching && "motion-safe:animate-spin")}
        strokeWidth={2}
      />
      {t("authCenter.quota.refreshAll", { defaultValue: "全部刷新" })}
    </Button>
  );
}
