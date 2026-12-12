import {
  useMutation,
  useMutationState,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { desktopAppApi, type DesktopAppStatus, type AppId } from "@/lib/api";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { isLinux, isMac, isWindows } from "@/lib/platform";

export const DESKTOP_APPS = ["codex", "claude-desktop", "opencode"] as const;

export type DesktopApp = (typeof DESKTOP_APPS)[number];

export function isDesktopApp(app: AppId): app is DesktopApp {
  return (DESKTOP_APPS as readonly string[]).includes(app);
}

export const desktopAppKeys = {
  status: (app: AppId) => ["desktop-app-status", app] as const,
  action: (app: AppId) => ["desktop-app-action", app] as const,
};

const RUNNING_STATUS_STALE_MS = 10_000;
const RUNNING_STATUS_VERIFY_DELAY_MS = 2_500;
const ACTION_ERROR_KEYS = {
  refresh: "appPage.desktopApp.checkFailed",
  launch: "appPage.desktopApp.startFailed",
  restart: "appPage.desktopApp.restartFailed",
} as const;

type DesktopAppAction = keyof typeof ACTION_ERROR_KEYS;

// 菜单会在选中后卸载。按 app 共享操作状态，打开菜单本身不订阅或触发状态查询。
export function useDesktopAppAction(app: AppId) {
  const supported = isDesktopApp(app) && (isWindows() || isMac() || isLinux());
  const queryClient = useQueryClient();
  const { t } = useTranslation();
  const name = APP_DISPLAY_NAME[app];
  const queryKey = desktopAppKeys.status(app);
  const mutationKey = desktopAppKeys.action(app);
  const [pendingAction] = useMutationState({
    filters: { mutationKey, status: "pending", exact: true },
    select: (mutation) =>
      mutation.state.variables as DesktopAppAction | undefined,
  });

  const { mutate } = useMutation({
    mutationKey,
    networkMode: "always",
    // IPC 本身不能中止，取消对应查询以丢弃操作前发出的迟到响应。
    onMutate: () => queryClient.cancelQueries({ queryKey, exact: true }),
    mutationFn: async (action: DesktopAppAction) => {
      if (action === "refresh") return desktopAppApi.getStatus(app, true);
      if (action === "launch") return desktopAppApi.launch(app);
      return desktopAppApi.restart(app);
    },
    onSuccess: (status, action) => {
      if (status) {
        queryClient.setQueryData(queryKey, status);
        if (status.installed) {
          toast.success(t("appPage.desktopApp.detected", { name }));
        } else {
          toast.info(t("appPage.desktopApp.notInstalled", { name }));
        }
        return;
      }

      // 新进程可能尚不可见，先禁用启动，稍后只核实一次；切走后仅标记过期。
      queryClient.setQueryData<DesktopAppStatus>(
        queryKey,
        (current) => current && { ...current, running: true },
      );
      // 相同数据可能复用引用，比较查询快照才能识别同值重检或新一轮重启。
      const optimisticState = queryClient.getQueryState(queryKey);
      setTimeout(() => {
        if (
          queryClient.getQueryState(queryKey) !== optimisticState ||
          queryClient.isMutating({ mutationKey, exact: true })
        ) {
          return;
        }
        void queryClient.invalidateQueries({ queryKey, exact: true });
      }, RUNNING_STATUS_VERIFY_DELAY_MS);

      const message =
        action === "launch"
          ? "appPage.desktopApp.started"
          : "appPage.desktopApp.restarted";
      toast.success(t(message, { name }));
    },
    onError: (error, action) => {
      const detail = extractErrorMessage(error) || t("common.unknown");
      toast.error(t(ACTION_ERROR_KEYS[action], { name, error: detail }));
      // 启动/重启失败时后端已清理该目标，只需按普通路径重读。
      if (action !== "refresh") {
        return queryClient.invalidateQueries({ queryKey, exact: true });
      }
    },
  });

  const run = (action: DesktopAppAction) => {
    // 在 React 下一次渲染前也拦住连续点击。
    if (!supported || queryClient.isMutating({ mutationKey, exact: true }))
      return;
    mutate(action);
  };

  return { supported, pendingAction, run };
}

export function useDesktopAppStatus(app: AppId) {
  const { supported, pendingAction, run } = useDesktopAppAction(app);
  const statusQuery = useQuery<DesktopAppStatus>({
    queryKey: desktopAppKeys.status(app),
    queryFn: () => desktopAppApi.getStatus(app),
    enabled: supported && !pendingAction,
    // 未安装结果保留到显式重新检测；已安装时仅合并短时间内的进程查询。
    gcTime: supported ? Infinity : undefined,
    staleTime: ({ state }) =>
      state.data?.installed === false ? "static" : RUNNING_STATUS_STALE_MS,
    networkMode: "always",
    refetchOnReconnect: false,
    retry: false,
  });

  const status = statusQuery.data;
  const installed = status?.installed === true;
  const running = status?.running === true;

  return {
    supported,
    checking: statusQuery.isFetching || pendingAction === "refresh",
    checkError: statusQuery.error,
    installed,
    running,
    launch: () => run("launch"),
    restart: () => run("restart"),
    launching: pendingAction === "launch",
    restarting: pendingAction === "restart",
  };
}
