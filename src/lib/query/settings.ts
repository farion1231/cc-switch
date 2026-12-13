import { useQuery, type UseQueryResult } from "@tanstack/react-query";
import { settingsApi } from "@/lib/api/settings";
import { isWslUncPath } from "@/lib/authBinding";
import { isWindows } from "@/lib/platform";
import type { Settings } from "@/types";

export const useSettingsQuery = (): UseQueryResult<Settings> => {
  return useQuery({
    queryKey: ["settings"],
    queryFn: async () => settingsApi.get(),
  });
};

/** Windows 上 Antigravity 配置目录指向 WSL UNC 路径时，账号切号与额度走 WSL 当前登录，不走 Windows 凭据管理器。 */
export function useAgyRunsInWsl(enabled: boolean): boolean {
  const active = enabled && isWindows();
  const { data } = useQuery({
    queryKey: ["settings"],
    queryFn: async () => settingsApi.get(),
    enabled: active,
  });
  return active && isWslUncPath(data?.agyConfigDir);
}
