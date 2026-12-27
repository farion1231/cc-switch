import { useContext } from "react";
import {
  QueryClient,
  QueryClientContext,
  useQuery,
} from "@tanstack/react-query";
import { settingsApi } from "@/lib/api/settings";
import type { Settings } from "@/types";

const FALLBACK_QUERY_CLIENT = new QueryClient();

/** 主界面（卡片、明细弹窗、授权中心）是否展示额度消耗节奏；`"all"` / `"main"` 或未设置时开启 */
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
  const mode = data?.quotaPaceDisplay ?? "all";
  return mode === "all" || mode === "main";
}
