import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import { appEnvApi } from "@/lib/api/appEnv";
import { isWindows } from "@/lib/platform";
import { extractErrorMessage } from "@/utils/errorUtils";

const APP_ENVS_KEY = ["appEnvs"] as const;

export const useAppEnvsQuery = () =>
  useQuery({
    queryKey: APP_ENVS_KEY,
    queryFn: () => appEnvApi.getAppEnvs(),
    enabled: isWindows(),
  });

/** 本机的 WSL 发行版；只列名字，不启动发行版 */
export const useWslDistrosQuery = () =>
  useQuery({
    queryKey: ["wslDistros"],
    queryFn: () => appEnvApi.listWslDistros(),
    enabled: isWindows(),
    staleTime: 60_000,
  });

/** 切换应用接着的运行环境。目录、指针、模式都换了，所有查询一起作废 */
export const useSwitchAppEnvMutation = () => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (appType: string) => appEnvApi.switchAppEnv(appType),
    onSettled: async () => {
      await queryClient.invalidateQueries();
    },
    onError: (error: Error) => {
      toast.error(
        t("appEnv.switchFailed", {
          detail: extractErrorMessage(error) || t("common.unknown"),
        }),
        { closeButton: true },
      );
    },
  });
};

export const useConnectAppWslMutation = () => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: ({ appType, distro }: { appType: string; distro: string }) =>
      appEnvApi.connectAppWsl(appType, distro),
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: APP_ENVS_KEY });
    },
    onError: (error: Error) => {
      toast.error(
        t("appEnv.connectFailed", {
          detail: extractErrorMessage(error) || t("common.unknown"),
        }),
        { closeButton: true },
      );
    },
  });
};

export const useDisconnectAppEnvMutation = () => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (appType: string) => appEnvApi.disconnectAppEnv(appType),
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: APP_ENVS_KEY });
    },
    onError: (error: Error) => {
      toast.error(
        t("appEnv.disconnectFailed", {
          detail: extractErrorMessage(error) || t("common.unknown"),
        }),
        { closeButton: true },
      );
    },
  });
};

export const useSetWslDetectDistroMutation = () => {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (distro: string | null) => appEnvApi.setWslDetectDistro(distro),
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: APP_ENVS_KEY });
    },
  });
};
