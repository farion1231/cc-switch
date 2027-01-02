import { useEffect } from "react";
import {
  useQueries,
  useQuery,
  useMutation,
  useQueryClient,
} from "@tanstack/react-query";
import { proxyApi } from "@/lib/api/proxy";
import { toast } from "@/lib/toast";
import { subscribeWindowFocus } from "@/lib/windowActivity";
import { useTranslation } from "react-i18next";
import type {
  AppMode,
  AppModeView,
  GlobalProxyConfig,
  AppProxyConfig,
  ProxyStack,
  ProxyStackWriteError,
  ProxyTakeoverStatus,
  StackRoleBindings,
} from "@/types/proxy";
import { extractErrorMessage } from "@/utils/errorUtils";
import { getAppLabel } from "@/config/appConfig";
import { appHas, ROUTE_MODE_APP_IDS } from "@/config/appSpecs";
import type { FeatureId } from "@/config/features";
import type { AppId } from "@/lib/api";
import { showDesktopRestartableToast } from "@/utils/desktopRestartToast";

export const proxyKeys = {
  status: ["proxyStatus"] as const,
  takeoverStatus: ["proxyTakeoverStatus"] as const,
  globalConfig: ["globalProxyConfig"] as const,
  clientHost: ["proxyClientHost"] as const,
  appConfig: (appType: string) => ["appProxyConfig", appType] as const,
};

// ========== 代理服务器状态 Hooks ==========

/**
 * 获取代理服务器状态
 */
export function useProxyStatusQuery() {
  return useQuery({
    queryKey: proxyKeys.status,
    queryFn: () => proxyApi.getProxyStatus(),
    // 仅在服务运行时轮询
    refetchInterval: (query) => (query.state.data?.running ? 2000 : false),
    // 保持之前的数据，避免闪烁
    placeholderData: (previousData) => previousData,
  });
}

/**
 * 获取各应用接管状态
 */
export function useProxyTakeoverStatus(poll = true) {
  return useQuery({
    queryKey: proxyKeys.takeoverStatus,
    queryFn: () => proxyApi.getProxyTakeoverStatus(),
    refetchInterval: poll ? 2000 : false,
    ...(poll
      ? {}
      : {
          placeholderData: (previousData: ProxyTakeoverStatus | undefined) =>
            previousData,
        }),
  });
}

/**
 * 应用的模式状态（直连 / 路由 / 聚合、路由目标、直连那家）。放在 ["providers", appId] 前缀下：
 * 进出模式、切换供应商时随供应商列表一起失效。
 */
export function useAppMode(appType: string, enabled = true) {
  return useQuery({
    queryKey: ["providers", appType, "mode"] as const,
    queryFn: () => proxyApi.getAppMode(appType),
    enabled,
    staleTime: 30_000,
    placeholderData: (previous: AppModeView | undefined) => previous,
  });
}

/** 应用现在的模式（直连 / 路由 / 聚合），还没读到的不在里面。和 {@link useAppMode} 同一份缓存。 */
export function useAppModes(): Partial<Record<AppId, AppMode>> {
  return useQueries({
    queries: ROUTE_MODE_APP_IDS.map((app) => ({
      queryKey: ["providers", app, "mode"],
      queryFn: () => proxyApi.getAppMode(app),
      staleTime: 30_000,
    })),
    combine: combineAppModes,
  });
}

function combineAppModes(
  results: { data?: AppModeView }[],
): Partial<Record<AppId, AppMode>> {
  return Object.fromEntries(
    results.flatMap((result, index) =>
      result.data ? [[ROUTE_MODE_APP_IDS[index], result.data.mode]] : [],
    ),
  );
}

/** 关掉这项功能时会退回直连的应用；和路由、聚合无关的功能没有。 */
export function appsLeavingMode(
  modes: Partial<Record<AppId, AppMode>>,
  feature: FeatureId,
): AppId[] {
  return ROUTE_MODE_APP_IDS.filter((app) => {
    const mode = modes[app] ?? "direct";
    return feature === "routing"
      ? mode !== "direct"
      : feature === "stack" && mode === "stack";
  });
}

/**
 * Stack 模型名单。放在 ["providers", appId] 前缀下：编辑、删除供应商时随列表一起失效。
 */
export function useProxyStack(appType: string, enabled: boolean) {
  const query = useQuery({
    queryKey: ["providers", appType, "stack"] as const,
    queryFn: () => proxyApi.getProxyStack(appType),
    enabled,
  });
  const { refetch } = query;
  // Codex 的「仍在用旧配置」随这份结果返回，用户在别的窗口重启 Codex 后要重查才会消失。
  // refetchOnWindowFocus 只在窗口由隐藏变可见时触发（见 windowActivity），切回一直可见的窗口得自己监听。
  useEffect(() => {
    if (!enabled || appType !== "codex") return;
    return subscribeWindowFocus(() => {
      void refetch({ cancelRefetch: false });
    });
  }, [appType, enabled, refetch]);
  return query;
}

function isStackWriteError(error: unknown): error is ProxyStackWriteError {
  return (
    typeof error === "object" &&
    error !== null &&
    typeof (error as ProxyStackWriteError).partial === "boolean"
  );
}

/**
 * 把一家加入或移出 Stack 模型。Claude Code 运行中就会读到改过的 settings.json；Codex、
 * Claude Desktop、Antigravity 只在启动时读配置或模型目录，成功后提示重启。失败分两种：
 * 什么都没改（弹后端的错误），已部分写入（下次操作或重启 CC Switch 时补完）。两种都按
 * 后端的状态重新显示，不在前端假设名单不变。
 */
export function useSetProxyStackMember() {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: ({
      appType,
      providerId,
      enabled,
    }: {
      appType: string;
      providerId: string;
      enabled: boolean;
    }) => proxyApi.setProxyStackMember(appType, providerId, enabled),
    onSuccess: (notice, variables) => {
      const stackMessage = t(
        // 这两个客户端只在启动时读配置（Desktop 的模型列表写在配置里）
        variables.appType === "codex" || variables.appType === "claude-desktop"
          ? "provider.stackSaved"
          : "provider.stackSavedLive",
        { client: getAppLabel(variables.appType) },
      );
      const stackOptions = {
        description: variables.enabled
          ? t("provider.stackReselectHint")
          : undefined,
        closeButton: true,
      };
      if (
        appHas(variables.appType, "desktopApp") &&
        appHas(variables.appType, "restartToApply")
      ) {
        showDesktopRestartableToast({
          app: variables.appType as AppId,
          message: stackMessage,
          t,
          options: stackOptions,
          queryClient,
          requireRunning: false,
          appendRestartHint:
            variables.appType !== "codex" &&
            variables.appType !== "claude-desktop",
        });
      } else {
        toast.success(stackMessage, stackOptions);
      }
      if (notice) {
        toast.warning(t(`provider.${notice}`), { closeButton: true });
      }
    },
    onError: (error: unknown) => {
      if (isStackWriteError(error) && error.partial) {
        toast.warning(t("provider.stackPartial"), {
          description: error.message,
          closeButton: true,
        });
        return;
      }
      toast.error(
        t("provider.stackFailed", { error: extractErrorMessage(error) }),
      );
    },
    onSettled: (_data, _error, variables) => {
      queryClient.invalidateQueries({
        queryKey: ["providers", variables.appType],
      });
    },
  });
}

/**
 * 保存 Claude Code 聚合的四档模型绑定（一次提交；缺的档跟随当前默认供应商）。
 * Claude Code 运行中就会读到改过的 settings.json，立即生效。失败和增删 Stack 模型一样
 * 分两种：什么都没改（弹后端的错误），已部分写入（下次操作或重启 CC Switch 时补完）。
 */
export function useSetProxyStackRoleBindings() {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: ({
      appType,
      bindings,
    }: {
      appType: string;
      bindings: StackRoleBindings;
    }) => proxyApi.setProxyStackRoleBindings(appType, bindings),
    onSuccess: async (_data, variables) => {
      // 写入已确认的绑定：即使刷新失败，重开 Sheet 也不能从旧缓存起稿并覆盖它。
      queryClient.setQueryData<ProxyStack>(
        ["providers", variables.appType, "stack"],
        (stack) =>
          stack ? { ...stack, roleBindings: variables.bindings } : stack,
      );
      // 等刷新结束再关闭 Sheet；候选和失效状态仍以服务端视图为准。
      await queryClient.invalidateQueries({
        queryKey: ["providers", variables.appType],
      });
      // 契约重写会清掉 `/model` 保存的选择，和添加聚合成员时一样提示重新选
      toast.success(t("provider.roleBindingsSaved"), {
        description: t("provider.stackReselectHint"),
        closeButton: true,
      });
    },
    onError: (error: unknown) => {
      if (isStackWriteError(error) && error.partial) {
        toast.warning(t("provider.stackPartial"), {
          description: error.message,
          closeButton: true,
        });
        return;
      }
      toast.error(
        t("provider.roleBindingsFailed", {
          error: extractErrorMessage(error),
        }),
      );
    },
    onSettled: (_data, error, variables) => {
      if (error) {
        queryClient.invalidateQueries({
          queryKey: ["providers", variables.appType],
        });
      }
    },
  });
}

/**
 * Codex 聚合的模型被路由供应商自己的模型目录挡住（routeOwnsCatalog）时，改用 CC Switch
 * 生成的目录。客户端只在启动时读模型目录，成功后提示重启；还剩别的提示照样弹出。
 */
export function useAdoptCodexStackCatalog() {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: () => proxyApi.adoptCodexStackCatalog(),
    onSuccess: (notice) => {
      showDesktopRestartableToast({
        app: "codex",
        message: t("provider.adoptCatalogDone"),
        t,
        options: { closeButton: true },
        queryClient,
        requireRunning: false,
      });
      if (notice) {
        toast.warning(t(`provider.${notice}`), { closeButton: true });
      }
    },
    onError: (error: unknown) => {
      toast.error(
        t("provider.adoptCatalogFailed", {
          error: extractErrorMessage(error),
        }),
      );
    },
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: ["providers", "codex"] });
    },
  });
}

/**
 * 重启 Codex 的托管守护进程，让它重读模型目录。结束后重新查 Stack 名单：重启成功时
 * 「还在用旧模型列表」的提示随之消失。
 */
export function useRestartCodexAppServerDaemon() {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: () => proxyApi.restartCodexAppServerDaemon(),
    onSuccess: (outcome) => {
      if (outcome === "notRunning") {
        toast.info(t("proxy.stackMode.codexStale.notRunning"), {
          closeButton: true,
        });
        return;
      }
      toast.success(t("proxy.stackMode.codexStale.restarted"), {
        closeButton: true,
      });
    },
    onError: (error: unknown) => {
      toast.error(
        t("proxy.stackMode.codexStale.failed", {
          error: extractErrorMessage(error),
        }),
      );
    },
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: ["providers", "codex"] });
    },
  });
}

/**
 * 关掉看不到进程时出的「Codex 可能还在用旧的」提示：后端记下现在这份，之后再变才提示。
 */
export function useAcknowledgeCodexStaleClients() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: () => proxyApi.acknowledgeCodexStaleClients(),
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: ["providers", "codex"] });
    },
  });
}

// ========== 代理服务器控制 Hooks ==========

// ========== v3+ 全局/应用级配置 Hooks ==========

/**
 * 获取全局代理配置
 */
export function useGlobalProxyConfig() {
  return useQuery({
    queryKey: proxyKeys.globalConfig,
    queryFn: () => proxyApi.getGlobalProxyConfig(),
  });
}

/**
 * 更新全局代理配置
 */
export function useUpdateGlobalProxyConfig() {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: (config: GlobalProxyConfig) =>
      proxyApi.updateGlobalProxyConfig(config),
    onSuccess: () => {
      toast.success(t("proxy.settings.toast.saved"), { closeButton: true });
      queryClient.invalidateQueries({ queryKey: proxyKeys.globalConfig });
      queryClient.invalidateQueries({ queryKey: proxyKeys.status });
    },
    onError: (error: Error) => {
      toast.error(
        t("proxy.settings.toast.saveFailed", { error: error.message }),
      );
    },
  });
}

/**
 * 获取客户端地址
 */
export function useProxyClientHost() {
  return useQuery({
    queryKey: proxyKeys.clientHost,
    queryFn: () => proxyApi.getProxyClientHost(),
  });
}

/**
 * 保存客户端地址（后端会重写接上路由的客户端）
 */
export function useSetProxyClientHost() {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: (host: string) => proxyApi.setProxyClientHost(host),
    onSuccess: () => {
      toast.success(t("proxy.settings.toast.saved"), { closeButton: true });
    },
    onError: (error: Error) => {
      toast.error(
        t("proxy.settings.toast.saveFailed", { error: error.message }),
      );
    },
    // 重写失败时地址也已经存下了，两种情况都刷新
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: proxyKeys.clientHost });
    },
  });
}

/**
 * 获取指定应用的代理配置
 */
export function useAppProxyConfig(appType: string) {
  return useQuery({
    queryKey: proxyKeys.appConfig(appType),
    queryFn: () => proxyApi.getProxyConfigForApp(appType),
    enabled: !!appType,
  });
}

/**
 * 更新指定应用的代理配置
 */
export function useUpdateAppProxyConfig() {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: (config: AppProxyConfig) =>
      proxyApi.updateProxyConfigForApp(config),
    onSuccess: (_, variables) => {
      toast.success(t("proxy.settings.toast.saved"), { closeButton: true });
      queryClient.invalidateQueries({
        queryKey: proxyKeys.appConfig(variables.appType),
      });
      queryClient.invalidateQueries({
        queryKey: ["autoFailoverEnabled", variables.appType],
      });
      queryClient.invalidateQueries({ queryKey: ["circuitBreakerConfig"] });
      queryClient.invalidateQueries({ queryKey: proxyKeys.status });
    },
    onError: (error: Error) => {
      toast.error(
        t("proxy.settings.toast.saveFailed", { error: error.message }),
      );
    },
  });
}
