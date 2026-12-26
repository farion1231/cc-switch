import { useQuery, type UseQueryResult } from "@tanstack/react-query";
import { settingsApi } from "@/lib/api/settings";
import type { Settings } from "@/types";
import { isMac } from "@/lib/platform";

export const useSettingsQuery = (): UseQueryResult<Settings> => {
  return useQuery({
    queryKey: ["settings"],
    queryFn: async () => settingsApi.get(),
  });
};

/** 安装包里有没有嵌入桌面小组件扩展；只在 macOS 上查，运行期间不会变。 */
export const useMacosWidgetAvailableQuery = (): UseQueryResult<boolean> => {
  return useQuery({
    queryKey: ["macosWidgetAvailable"],
    queryFn: async () => settingsApi.isMacosWidgetAvailable(),
    enabled: isMac(),
    staleTime: Infinity,
  });
};
