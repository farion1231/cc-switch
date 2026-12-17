import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { showSuccessWithDesktopRestart } from "@/lib/grokDesktopSync";
import { toast } from "@/lib/toast";
import { copyText } from "@/lib/clipboard";
import { providersApi, sessionsApi, settingsApi, type AppId } from "@/lib/api";
import { showDesktopRestartableToast } from "@/utils/desktopRestartToast";
import { PI_DEFAULT_MODEL_SYNC_FAILED_WARNING } from "@/lib/api/pi";
import type { DeleteSessionOptions } from "@/lib/api/sessions";
import type {
  ProviderEditorSave,
  ProviderMutationResult,
  SwitchResult,
} from "@/lib/api/providers";
import { parseLiveEditConflict } from "@/lib/errors/liveEditConflict";
import type { Provider, SessionMeta, Settings } from "@/types";
import {
  extractErrorMessage,
  translateKimiProviderMutationError,
  translatePiProviderMutationError,
} from "@/utils/errorUtils";
import { generateUUID } from "@/utils/uuid";
import { openclawKeys } from "@/hooks/useOpenClaw";
import { invalidateHermesProviderCaches } from "@/hooks/useHermes";
import { invalidateZcodeProviderCaches } from "@/hooks/useZcode";
import { proxyKeys } from "@/lib/query/proxy";
import { CLAUDE_DESKTOP_STATUS_QUERY_KEY } from "@/lib/query/queries";
import { providerUsageKeys } from "@/lib/query/usage";
import { sessionKeys } from "@/lib/query/sessions";
import { invalidatePiProviderCaches } from "@/lib/query/pi";
import {
  invalidateAgyLoginCaches,
  invalidateClaudeOfficialLoginCaches,
  invalidateGrokCliLoginCaches,
} from "@/lib/query/subscription";
import { GROKBUILD_OFFICIAL_PROVIDER_ID } from "@/utils/providerCapabilities";
import { appHas } from "@/config/appSpecs";
import { qoderEdition } from "@/config/qoder";
import { workbuddyEdition } from "@/config/workbuddy";

function extractClientConfigChanged(
  result: ProviderMutationResult | boolean | undefined,
): boolean {
  return Boolean(
    result && typeof result === "object" && result.clientConfigChanged,
  );
}

function extractWarnings(
  result: ProviderMutationResult | boolean | undefined,
): string[] | undefined {
  return result && typeof result === "object" ? result.warnings : undefined;
}

export const useAddProviderMutation = (appId: AppId) => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: async (
      providerInput: Omit<Provider, "id"> & {
        providerKey?: string;
        addToLive?: boolean;
        ensureClaudeDesktopOfficialSeed?: boolean;
        ensureGrokBuildOfficialSeed?: boolean;
        editorSave?: ProviderEditorSave;
      },
    ) => {
      const {
        providerKey: _providerKey,
        addToLive,
        ensureClaudeDesktopOfficialSeed,
        ensureGrokBuildOfficialSeed,
        editorSave,
        ...rest
      } = providerInput;

      if (appId === "claude-desktop" && ensureClaudeDesktopOfficialSeed) {
        // ensure* returns true only when a new seed row was inserted;
        // false means the official provider already existed (a no-op).
        const inserted =
          await providersApi.ensureClaudeDesktopOfficialProvider();
        const providers = await providersApi.getAll(appId);
        const officialProvider = providers["claude-desktop-official"];
        if (!officialProvider) {
          throw new Error("Claude Desktop official provider was not created");
        }
        return {
          provider: officialProvider,
          alreadyExisted: !inserted,
          clientConfigChanged: false,
        };
      }

      if (appId === "grokbuild" && ensureGrokBuildOfficialSeed) {
        const inserted = await providersApi.ensureGrokBuildOfficialProvider();
        const providers = await providersApi.getAll(appId);
        const officialProvider = providers[GROKBUILD_OFFICIAL_PROVIDER_ID];
        if (!officialProvider) {
          throw new Error("Grok Build official provider was not created");
        }
        return {
          provider: officialProvider,
          alreadyExisted: !inserted,
          clientConfigChanged: false,
        };
      }

      let id: string;
      let liveTarget = addToLive;

      if (appId === "copilot") {
        // Copilot CLI：自带模型卡的 id 就是 providers.json 里的供应商名（表单填的）；官方卡
        // 没有 provider 节点，用随机 id，也从不写进 providers.json
        id = providerInput.providerKey || generateUUID();
        if (!providerInput.providerKey) liveTarget = false;
      } else if (appHas(appId, "additive")) {
        if (
          providerInput.category === "omo" ||
          providerInput.category === "omo-slim"
        ) {
          const prefix = providerInput.category === "omo" ? "omo" : "omo-slim";
          id = `${prefix}-${generateUUID()}`;
        } else {
          if (!providerInput.providerKey) {
            throw new Error(`Provider key is required for ${appId}`);
          }
          id = providerInput.providerKey;
        }
      } else {
        id = generateUUID();
      }

      const newProvider: Provider = {
        ...rest,
        id,
        createdAt: Date.now(),
      };
      delete (newProvider as any).providerKey;

      const mutation = await providersApi.add(
        newProvider,
        appId,
        liveTarget,
        editorSave,
      );
      return {
        provider: newProvider,
        alreadyExisted: false,
        clientConfigChanged: extractClientConfigChanged(mutation),
      };
    },
    onSuccess: async (result) => {
      await queryClient.invalidateQueries({ queryKey: ["providers", appId] });

      if (appId === "opencode") {
        await queryClient.invalidateQueries({
          queryKey: ["omo", "current-provider-id"],
        });
        await queryClient.invalidateQueries({
          queryKey: ["omo", "provider-count"],
        });
        await queryClient.invalidateQueries({
          queryKey: ["omo-slim", "current-provider-id"],
        });
        await queryClient.invalidateQueries({
          queryKey: ["omo-slim", "provider-count"],
        });
      }

      if (appId === "openclaw") {
        await queryClient.invalidateQueries({
          queryKey: openclawKeys.health,
        });
      }

      if (appId === "hermes") {
        await invalidateHermesProviderCaches(queryClient);
      }
      if (appId === "zcode") {
        await invalidateZcodeProviderCaches(queryClient);
      }
      try {
        await providersApi.updateTrayMenu();
      } catch (trayError) {
        console.error(
          "Failed to update tray menu after adding provider",
          trayError,
        );
      }

      // Official presets are seeded once per database, so "adding" an official
      // provider (Claude Desktop / Grok Build) that already exists is a no-op.
      // Don't claim it was added — otherwise the toast lies (same class of bug
      // as #6280 for Codex).
      if (result.alreadyExisted) {
        toast.info(
          t("notifications.officialProviderExists", {
            defaultValue: "该官方供应商已存在，无需重复添加",
          }),
          {
            closeButton: true,
          },
        );
      } else {
        const addedMessage = t("notifications.providerAdded", {
          defaultValue: "供应商已添加",
        });
        if (
          result.clientConfigChanged &&
          appHas(appId, "desktopApp") &&
          appHas(appId, "restartToApply")
        ) {
          showDesktopRestartableToast({
            app: appId,
            message: addedMessage,
            t,
            options: { closeButton: true },
            queryClient,
            requireRunning: false,
            appendRestartHint: true,
          });
        } else {
          showSuccessWithDesktopRestart(appId, addedMessage, t, {
            closeButton: true,
          });
        }
      }
    },
    onError: (error: Error) => {
      // 编辑冲突由对话框让用户选保留哪一边，不弹失败提示。
      if (parseLiveEditConflict(error)) return;
      const rawDetail = extractErrorMessage(error);
      const detail =
        (appHas(appId, "piFamily")
          ? translatePiProviderMutationError(rawDetail, t)
          : appId === "kimi"
            ? translateKimiProviderMutationError(rawDetail, t)
            : "") ||
        rawDetail ||
        t("common.unknown");
      toast.error(
        t("notifications.addFailed", {
          defaultValue: "添加供应商失败: {{error}}",
          error: detail,
        }),
      );
    },
    onSettled: async (_data, _error, variables) => {
      if (appHas(appId, "piFamily")) {
        await invalidatePiProviderCaches(queryClient, appId);
      } else if (appId === "agy") {
        await invalidateAgyLoginCaches(queryClient, { awaitQuota: false });
      } else if (
        appId === "claude" &&
        (variables.category === "official" ||
          variables.meta?.authBinding?.authProvider === "claude_official")
      ) {
        await invalidateClaudeOfficialLoginCaches(queryClient);
      } else if (
        appId === "grokbuild" &&
        (variables.category === "official" ||
          variables.ensureGrokBuildOfficialSeed)
      ) {
        await invalidateGrokCliLoginCaches(queryClient);
      }
    },
  });
};

export const useUpdateProviderMutation = (appId: AppId) => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: async ({
      provider,
      originalId,
      editorSave,
    }: {
      provider: Provider;
      originalId?: string;
      editorSave?: ProviderEditorSave;
    }) => {
      const mutation = await providersApi.update(
        provider,
        appId,
        originalId,
        editorSave,
      );
      return {
        provider,
        clientConfigChanged: extractClientConfigChanged(mutation),
        warnings: extractWarnings(mutation),
      };
    },
    onSuccess: async (result, variables) => {
      const { provider, clientConfigChanged, warnings } = result;
      await queryClient.invalidateQueries({ queryKey: ["providers", appId] });
      await queryClient.invalidateQueries({
        queryKey: providerUsageKeys.script(provider.id, appId),
      });
      if (variables.originalId && variables.originalId !== provider.id) {
        await queryClient.invalidateQueries({
          queryKey: providerUsageKeys.script(variables.originalId, appId),
        });
      }
      if (appId === "openclaw") {
        await queryClient.invalidateQueries({
          queryKey: openclawKeys.health,
        });
      }
      if (appId === "hermes") {
        await invalidateHermesProviderCaches(queryClient);
      }
      if (appId === "zcode") {
        await invalidateZcodeProviderCaches(queryClient);
      }
      const updateMessage = t("notifications.updateSuccess", {
        defaultValue: "供应商更新成功",
      });
      if (
        clientConfigChanged &&
        appHas(appId, "desktopApp") &&
        appHas(appId, "restartToApply")
      ) {
        showDesktopRestartableToast({
          app: appId,
          message: updateMessage,
          t,
          options: { closeButton: true },
          queryClient,
          requireRunning: false,
          appendRestartHint: true,
        });
      } else {
        showSuccessWithDesktopRestart(appId, updateMessage, t, {
          closeButton: true,
        });
      }
      // The provider is saved; only the opt-in Pi default-model write failed.
      if (
        warnings?.some((warning) =>
          warning.startsWith(PI_DEFAULT_MODEL_SYNC_FAILED_WARNING),
        )
      ) {
        toast.warning(t("pi.form.defaultModelSyncFailed"), {
          description: t("pi.form.defaultModelSyncFailedHint"),
          closeButton: true,
        });
      }
    },
    onError: (error: Error) => {
      if (parseLiveEditConflict(error)) return;
      const rawDetail = extractErrorMessage(error);
      const detail =
        (appHas(appId, "piFamily")
          ? translatePiProviderMutationError(rawDetail, t)
          : appId === "kimi"
            ? translateKimiProviderMutationError(rawDetail, t)
            : "") ||
        rawDetail ||
        t("common.unknown");
      toast.error(
        t("notifications.updateFailed", {
          defaultValue: "更新供应商失败: {{error}}",
          error: detail,
        }),
      );
    },
    onSettled: async (_data, _error, variables) => {
      if (appHas(appId, "piFamily")) {
        await invalidatePiProviderCaches(queryClient, appId);
      } else if (appId === "agy") {
        await invalidateAgyLoginCaches(queryClient, { awaitQuota: false });
      } else if (appId === "kimi" || appId === "qoder") {
        // 默认模型可能在 Kimi Code / Qoder 里改过：失败时也重读，页面上的「默认」才跟得上
        await queryClient.invalidateQueries({
          queryKey: ["providers", appId],
        });
      } else if (appId === "grokbuild") {
        // 保存当前绑号的 Grok 官方卡会把原 CLI 登录收进授权中心再写入绑定的号；
        // 写入失败前也可能已经收过：成功失败都重读
        await invalidateGrokCliLoginCaches(queryClient);
      } else if (
        appId === "claude" &&
        (variables.provider.category === "official" ||
          variables.provider.meta?.authBinding?.authProvider ===
            "claude_official")
      ) {
        await invalidateClaudeOfficialLoginCaches(queryClient);
      }
    },
  });
};

export const useDeleteProviderMutation = (appId: AppId) => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: async (providerId: string) => {
      const mutation = await providersApi.delete(providerId, appId);
      return extractClientConfigChanged(mutation);
    },
    onSuccess: async (clientConfigChanged) => {
      await queryClient.invalidateQueries({ queryKey: ["providers", appId] });

      if (appId === "opencode") {
        await queryClient.invalidateQueries({
          queryKey: ["omo", "current-provider-id"],
        });
        await queryClient.invalidateQueries({
          queryKey: ["omo", "provider-count"],
        });
        await queryClient.invalidateQueries({
          queryKey: ["omo-slim", "current-provider-id"],
        });
        await queryClient.invalidateQueries({
          queryKey: ["omo-slim", "provider-count"],
        });
      }

      if (appId === "openclaw") {
        await queryClient.invalidateQueries({
          queryKey: openclawKeys.health,
        });
      }

      if (appId === "hermes") {
        await invalidateHermesProviderCaches(queryClient);
      }
      if (appId === "zcode") {
        await invalidateZcodeProviderCaches(queryClient);
      }
      try {
        await providersApi.updateTrayMenu();
      } catch (trayError) {
        console.error(
          "Failed to update tray menu after deleting provider",
          trayError,
        );
      }

      const deleteMessage = t("notifications.deleteSuccess", {
        defaultValue: "供应商已删除",
      });
      if (
        clientConfigChanged &&
        appHas(appId, "desktopApp") &&
        appHas(appId, "restartToApply")
      ) {
        showDesktopRestartableToast({
          app: appId,
          message: deleteMessage,
          t,
          options: { closeButton: true },
          queryClient,
          requireRunning: false,
          appendRestartHint: true,
        });
      } else {
        toast.success(deleteMessage, {
          closeButton: true,
        });
      }
    },
    onError: (error: Error) => {
      const rawDetail = extractErrorMessage(error);
      const detail =
        (appHas(appId, "piFamily")
          ? translatePiProviderMutationError(rawDetail, t)
          : appId === "kimi"
            ? translateKimiProviderMutationError(rawDetail, t)
            : "") ||
        rawDetail ||
        t("common.unknown");
      toast.error(
        t("notifications.deleteFailed", {
          defaultValue: "删除供应商失败: {{error}}",
          error: detail,
        }),
      );
    },
    onSettled: async () => {
      if (appHas(appId, "piFamily")) {
        await invalidatePiProviderCaches(queryClient, appId);
      } else if (appId === "kimi" || appId === "qoder") {
        // 默认模型可能在 Kimi Code / Qoder 里改过：失败时也重读，页面上的「默认」才跟得上
        await queryClient.invalidateQueries({
          queryKey: ["providers", appId],
        });
      }
    },
  });
};

export const useSwitchProviderMutation = (appId: AppId) => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: async (providerId: string): Promise<SwitchResult> => {
      return await providersApi.switch(providerId, appId);
    },
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: ["providers", appId] });
      if (appId === "claude") {
        // 切到绑了账号的官方卡时，后端可能把原来的默认登录收成了新账号：授权中心和套餐缓存要重读
        await invalidateClaudeOfficialLoginCaches(queryClient);
      }
      if (appId === "claude-desktop") {
        await queryClient.invalidateQueries({ queryKey: proxyKeys.status });
        await queryClient.invalidateQueries({
          queryKey: CLAUDE_DESKTOP_STATUS_QUERY_KEY,
        });
      }

      // OpenCode/OpenClaw: also invalidate live provider IDs cache to update button state
      if (appId === "opencode") {
        await queryClient.invalidateQueries({
          queryKey: ["opencodeLiveProviderIds"],
        });
        await queryClient.invalidateQueries({
          queryKey: ["opencode", "runtime-models"],
        });
        await queryClient.invalidateQueries({
          queryKey: ["omo", "current-provider-id"],
        });
        await queryClient.invalidateQueries({
          queryKey: ["omo-slim", "current-provider-id"],
        });
      }
      if (appId === "openclaw") {
        await queryClient.invalidateQueries({
          queryKey: openclawKeys.liveProviderIds,
        });
        await queryClient.invalidateQueries({
          queryKey: openclawKeys.defaultModel,
        });
        await queryClient.invalidateQueries({
          queryKey: openclawKeys.health,
        });
      }
      if (appId === "hermes") {
        await invalidateHermesProviderCaches(queryClient);
      }
      if (appId === "zcode") {
        await invalidateZcodeProviderCaches(queryClient);
      }
      try {
        await providersApi.updateTrayMenu();
      } catch (trayError) {
        console.error(
          "Failed to update tray menu after switching provider",
          trayError,
        );
      }
    },
    onError: (error: Error) => {
      const detail = extractErrorMessage(error) || t("common.unknown");

      toast.error(
        t("notifications.switchFailedTitle", { defaultValue: "切换失败" }),
        {
          description: t("notifications.switchFailed", {
            defaultValue: "切换失败：{{error}}",
            error: detail,
          }),
          duration: 6000,
          action: {
            label: t("common.copy", { defaultValue: "复制" }),
            onClick: () => {
              void copyText(detail).catch(() => undefined);
            },
          },
        },
      );
    },
    onSettled: async () => {
      if (appHas(appId, "piFamily")) {
        await invalidatePiProviderCaches(queryClient, appId);
      }
      if (appId === "agy") {
        // 切卡可能切换 Antigravity 网关或绑定账号；只等快速的登录状态，额度后台异步刷新，不阻塞切卡
        await invalidateAgyLoginCaches(queryClient, { awaitQuota: false });
      }
      if (appId === "grokbuild") {
        // 切到绑号的 Grok 官方卡时，后端可能把原 CLI 登录收成了新账号；
        // 切换失败前也可能已经收过，所以成功失败都重读授权中心和 CLI 额度
        await invalidateGrokCliLoginCaches(queryClient);
      }
    },
  });
};

export const useDeleteSessionMutation = () => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: async (input: DeleteSessionOptions) => {
      await sessionsApi.delete(input);
      return input;
    },
    onSuccess: async (input) => {
      const deleted = queryClient
        .getQueryData<SessionMeta[]>(["sessions"])
        ?.find(
          (session) =>
            session.providerId === input.providerId &&
            session.sessionId === input.sessionId &&
            session.sourcePath === input.sourcePath,
        );
      const deletedTitle = deleted?.title?.trim() || deleted?.summary?.trim();
      queryClient.setQueryData<SessionMeta[]>(["sessions"], (current) =>
        (current ?? []).filter(
          (session) =>
            !(
              session.providerId === input.providerId &&
              session.sessionId === input.sessionId &&
              session.sourcePath === input.sourcePath
            ),
        ),
      );
      queryClient.removeQueries({
        queryKey: sessionKeys.messages(input.providerId, input.sourcePath),
      });
      queryClient.removeQueries({
        queryKey: sessionKeys.transcript(input.providerId, input.sourcePath),
      });

      await queryClient.invalidateQueries({ queryKey: ["sessions"] });

      toast.success(
        deletedTitle
          ? t("sessionManager.sessionDeletedNamed", { title: deletedTitle })
          : t("sessionManager.sessionDeleted", {
              defaultValue: "会话已删除",
            }),
      );
    },
    onError: (error: Error) => {
      const detail = extractErrorMessage(error) || t("common.unknown");
      toast.error(
        t("sessionManager.deleteFailed", {
          defaultValue: "删除会话失败: {{error}}",
          error: detail,
        }),
      );
    },
  });
};

export const useSaveSettingsMutation = () => {
  const queryClient = useQueryClient();
  const { i18n } = useTranslation();

  return useMutation({
    mutationFn: async (settings: Settings) => {
      // 保存前的版本要在保存前从缓存里取：没选版本时改界面语言也会换版本
      const previous = queryClient.getQueryData<Settings>(["settings"]);
      await settingsApi.save(settings);
      return {
        qoderEditionChanged:
          qoderEdition(previous, i18n.language) !==
          qoderEdition(settings, i18n.language),
        workbuddyEditionChanged:
          workbuddyEdition(previous, i18n.language) !==
          workbuddyEdition(settings, i18n.language),
      };
    },
    onSuccess: async ({ qoderEditionChanged, workbuddyEditionChanged }) => {
      await queryClient.invalidateQueries({ queryKey: ["settings"] });
      await queryClient.invalidateQueries({
        queryKey: ["opencode", "runtime-models"],
      });
      // 供应商列表的键不带版本：换了版本不重读，就还显示上一个版本的「已添加 / 默认」
      if (qoderEditionChanged) {
        await queryClient.invalidateQueries({
          queryKey: ["providers", "qoder"],
        });
      }
      if (workbuddyEditionChanged) {
        await queryClient.invalidateQueries({
          queryKey: ["providers", "workbuddy"],
        });
      }
    },
  });
};
