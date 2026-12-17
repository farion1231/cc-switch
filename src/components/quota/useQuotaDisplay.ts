import { useContext } from "react";
import {
  QueryClient,
  QueryClientContext,
  useQuery,
} from "@tanstack/react-query";
import { settingsApi } from "@/lib/api/settings";
import { useSettingsQuery } from "@/lib/query/queries";
import type { Settings } from "@/types";
import type { QuotaDisplay } from "./quotaRules";

const FALLBACK_QUERY_CLIENT = new QueryClient();

/** 设置里「额度显示」选的是剩余还是已用；设置还没读到时按剩余 */
export function useQuotaDisplay(): QuotaDisplay {
  const { data } = useSettingsQuery();
  return data?.quotaDisplay === "used" ? "used" : "left";
}

/** 设置里是否展示额度消耗节奏（宽裕/偏快/极快徽标、进度条时间基准线及悬停说明）；默认开启 */
export function useShowQuotaPace(): boolean {
  const queryClient = useContext(QueryClientContext);
  const { data } = useQuery<Settings>(
    {
      queryKey: ["settings"],
      queryFn: async () => settingsApi.get(),
      enabled: Boolean(queryClient),
    },
    queryClient ?? FALLBACK_QUERY_CLIENT,
  );
  return data?.showQuotaPace ?? true;
}
