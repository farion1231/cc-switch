import { useCallback, useMemo, useRef } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import { useQueryClient } from "@tanstack/react-query";
import { providersApi, settingsApi } from "@/lib/api";
import { syncCurrentProvidersLiveSafe } from "@/utils/postChangeSync";
import {
  invalidatePiDirectoryCaches,
  useSettingsQuery,
  useSaveSettingsMutation,
} from "@/lib/query";
import { CLAUDE_DESKTOP_STATUS_QUERY_KEY } from "@/lib/query/queries";
import { pluginKeys } from "@/hooks/usePlugins";
import { qoderKeys } from "@/lib/api/qoder";
import { promptKeys } from "@/lib/query/prompts";
import type { Settings } from "@/types";
import {
  ALL_DIRECTORY_FIELDS,
  DIRECTORY_APPS,
  directoryFieldForApp,
  type DirectoryAppId,
  type DirectoryField,
  sanitizeDir,
  sanitizeDirectoryFields,
} from "@/config/directoryApps";
import { workbuddyEdition } from "@/config/workbuddy";
import {
  normalizeSettings,
  useSettingsForm,
  type SettingsFormState,
} from "./useSettingsForm";
import {
  useDirectorySettings,
  type ResolvedDirectories,
} from "./useDirectorySettings";
import { useSettingsMetadata } from "./useSettingsMetadata";

interface SaveResult {
  requiresRestart: boolean;
}

export interface UseSettingsResult {
  settings: SettingsFormState | null;
  isLoading: boolean;
  isSaving: boolean;
  isPortable: boolean;
  appConfigDir?: string;
  /** 已保存的 CC Switch 数据目录（没覆盖时为空），用来判断有没有改动没保存 */
  initialAppConfigDir?: string;
  resolvedDirs: ResolvedDirectories;
  requiresRestart: boolean;
  updateSettings: (updates: Partial<SettingsFormState>) => void;
  updateDirectory: (app: DirectoryAppId, value?: string) => void;
  updateAppConfigDir: (value?: string) => void;
  browseDirectory: (app: DirectoryAppId) => Promise<void>;
  browseAppConfigDir: () => Promise<void>;
  resetDirectory: (app: DirectoryAppId) => Promise<void>;
  resetAppConfigDir: () => Promise<void>;
  saveSettings: (
    overrides?: Partial<SettingsFormState>,
    options?: { silent?: boolean },
  ) => Promise<SaveResult | null>;
  autoSaveSettings: (
    updates: Partial<SettingsFormState>,
  ) => Promise<SaveResult | null>;
  resetSettings: () => void;
  acknowledgeRestart: () => void;
}

export type { SettingsFormState, ResolvedDirectories };

export interface UseSettingsOptions {
  loadDirectories?: boolean;
  loadMetadata?: boolean;
}

/**
 * useSettings - 组合层
 * 负责：
 * - 组合 useSettingsForm、useDirectorySettings、useSettingsMetadata
 * - 保存设置逻辑
 * - 重置设置逻辑
 */
export function useSettings(options?: UseSettingsOptions): UseSettingsResult {
  const { t, i18n } = useTranslation();
  const { data } = useSettingsQuery();
  const saveMutation = useSaveSettingsMutation();
  const queryClient = useQueryClient();
  const loadDirectories = options?.loadDirectories ?? true;
  const loadMetadata = options?.loadMetadata ?? true;

  // 1️⃣ 表单状态管理
  const {
    settings,
    isLoading: isFormLoading,
    initialLanguage,
    readPersistedLanguage,
    updateSettings,
    resetSettings: resetForm,
    syncLanguage,
  } = useSettingsForm();
  const normalizedServerSettings = useMemo(
    () => (data ? normalizeSettings(data, readPersistedLanguage) : null),
    [data, readPersistedLanguage],
  );

  // 2️⃣ 目录管理
  const {
    appConfigDir,
    resolvedDirs,
    isLoading: isDirectoryLoading,
    initialAppConfigDir,
    commitAppConfigDir,
    updateDirectory,
    updateAppConfigDir,
    browseDirectory,
    browseAppConfigDir,
    resetDirectory,
    resetAppConfigDir,
    resetAllDirectories,
  } = useDirectorySettings({
    settings,
    onUpdateSettings: updateSettings,
    enabled: loadDirectories,
  });

  // 3️⃣ 元数据管理
  const {
    isPortable,
    requiresRestart,
    isLoading: isMetadataLoading,
    acknowledgeRestart,
    setRequiresRestart,
  } = useSettingsMetadata({ enabled: loadMetadata });

  // 队列从最近确认持久化的快照累加更新，副作用也基于最新持久化状态比较。
  // 表单状态可能包含乐观更新，不能让未确认的值进入后续全量保存。
  const settingsRef = useRef(settings);
  const dataRef = useRef(data);
  const lastSettingsPropRef = useRef(settings);
  const lastDataPropRef = useRef(data);
  const latestAutoSaveRef = useRef<Settings | null>(null);
  const lastPersistedRef = useRef<Settings | null>(normalizedServerSettings);
  const inFlightAutoSavesRef = useRef(0);
  const autoSaveQueueRef = useRef<Promise<void>>(Promise.resolve());

  settingsRef.current = settings;
  dataRef.current = data;
  if (settings !== lastSettingsPropRef.current) {
    lastSettingsPropRef.current = settings;
    if (inFlightAutoSavesRef.current === 0) {
      latestAutoSaveRef.current = null;
    }
  }
  if (data !== lastDataPropRef.current) {
    lastDataPropRef.current = data;
    if (inFlightAutoSavesRef.current === 0) {
      latestAutoSaveRef.current = null;
      lastPersistedRef.current = normalizedServerSettings;
    }
  }

  // 重置设置
  const resetSettings = useCallback(() => {
    latestAutoSaveRef.current = null;
    lastPersistedRef.current = normalizedServerSettings;
    resetForm(data ?? null);
    syncLanguage(initialLanguage);
    resetAllDirectories(
      Object.fromEntries(
        DIRECTORY_APPS.map(({ app }) => [
          app,
          sanitizeDir(data?.[directoryFieldForApp(app, data, i18n?.language)]),
        ]),
      ),
    );
    setRequiresRestart(false);
  }, [
    data,
    i18n?.language,
    initialLanguage,
    normalizedServerSettings,
    resetForm,
    syncLanguage,
    resetAllDirectories,
    setRequiresRestart,
  ]);

  // 同步 Claude 插件集成配置到 ~/.claude/config.json
  // 返回 true 表示已执行过 syncCurrentProvidersLiveSafe，调用方可跳过重复同步
  // prevEnabled 必须由调用方在 saveMutation 之前从实时缓存（queryClient.getQueryData）捕获，
  // 避免 useCallback closure 中 data 因未 re-render 而滞后导致的快速连切 race。
  const syncClaudePluginIfChanged = useCallback(
    async (
      enabled: boolean | undefined,
      prevEnabled: boolean | undefined,
    ): Promise<boolean> => {
      if (enabled === undefined || enabled === prevEnabled) return false;
      try {
        if (enabled) {
          const currentId = await providersApi.getCurrent("claude");
          let isOfficial = false;
          if (currentId) {
            const allProviders = await providersApi.getAll("claude");
            isOfficial = allProviders[currentId]?.category === "official";
          }
          await settingsApi.applyClaudePluginConfig({ official: isOfficial });
        } else {
          await settingsApi.applyClaudePluginConfig({ official: true });
        }

        const syncResult = await syncCurrentProvidersLiveSafe();
        if (!syncResult.ok) {
          console.warn(
            "[useSettings] Failed to sync providers after toggling Claude plugin",
            syncResult.error,
          );
          toast.error(
            t("notifications.syncClaudePluginFailed", {
              defaultValue: "同步 Claude 插件失败",
            }),
          );
        }
        return true;
      } catch (error) {
        console.warn(
          "[useSettings] Failed to sync Claude plugin config",
          error,
        );
        toast.error(
          t("notifications.syncClaudePluginFailed", {
            defaultValue: "同步 Claude 插件失败",
          }),
        );
        return false;
      }
    },
    [t],
  );

  const invalidateWorkBuddyEditionCaches = useCallback(
    async (previous: Settings | undefined, next: Settings) => {
      if (
        workbuddyEdition(next, i18n.language) ===
        workbuddyEdition(previous, i18n.language)
      ) {
        return;
      }
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["providers", "workbuddy"] }),
        queryClient.invalidateQueries({
          queryKey: ["workbuddy", "modelOwners"],
        }),
        queryClient.invalidateQueries({
          queryKey: ["config-status", "workbuddy"],
        }),
        queryClient.invalidateQueries({
          queryKey: ["managed-auth-status", "workbuddy_account"],
        }),
        queryClient.invalidateQueries({ queryKey: ["workbuddy-account-live"] }),
        queryClient.invalidateQueries({
          queryKey: ["workbuddy-account-quota"],
        }),
        queryClient.invalidateQueries({ queryKey: promptKeys.all }),
        queryClient.invalidateQueries({ queryKey: ["skills", "installed"] }),
      ]);
    },
    [i18n.language, queryClient],
  );

  // 即时保存设置（用于 General 标签页的实时更新）
  // 保存基础配置 + 独立的系统 API 调用（开机自启）
  const autoSaveSettings = useCallback(
    (updates: Partial<SettingsFormState>): Promise<SaveResult | null> => {
      inFlightAutoSavesRef.current += 1;
      const run = async (): Promise<SaveResult | null> => {
        try {
          const baseSettings =
            latestAutoSaveRef.current ??
            lastPersistedRef.current ??
            settingsRef.current;
          const mergedSettings = baseSettings
            ? { ...baseSettings, ...updates }
            : null;
          if (!mergedSettings) return null;

          const currentData = dataRef.current;
          const persistedSource = lastPersistedRef.current ?? currentData;
          // 目录草稿只由显式「保存」写入，自动保存沿用已确认的值
          for (const field of ALL_DIRECTORY_FIELDS) {
            if (!(field in updates)) {
              mergedSettings[field] = persistedSource?.[field];
            }
          }

          try {
            const {
              webdavSync: _ignoredWebdavSync,
              s3Sync: _ignoredS3Sync,
              ...restSettings
            } = mergedSettings;

            const payload: Settings = {
              ...restSettings,
              ...sanitizeDirectoryFields(mergedSettings),
              language: mergedSettings.language,
            };

            // 在 mutate 之前优先取本次会话最近一次自动保存成功的快照，
            // 否则从实时缓存捕获上一次持久化的设置，避免 closure 里的 data 因未 re-render 而滞后
            const prevSettings =
              lastPersistedRef.current ??
              queryClient.getQueryData<Settings>(["settings"]) ??
              currentData;
            const prevPluginEnabled =
              prevSettings?.enableClaudePluginIntegration;

            // 保存到配置文件
            await saveMutation.mutateAsync(payload);
            latestAutoSaveRef.current = mergedSettings;
            lastPersistedRef.current = payload;
            await invalidateWorkBuddyEditionCaches(prevSettings, payload);

            // 如果开机自启状态改变，调用系统 API
            if (
              payload.launchOnStartup !== undefined &&
              payload.launchOnStartup !== prevSettings?.launchOnStartup
            ) {
              try {
                await settingsApi.setAutoLaunch(payload.launchOnStartup);
              } catch (error) {
                console.error("Failed to update auto-launch:", error);
                toast.error(
                  t("settings.autoLaunchFailed", {
                    defaultValue: "设置开机自启失败",
                  }),
                );
                const prevLaunchOnStartup =
                  prevSettings?.launchOnStartup ?? false;
                const latestPersisted =
                  lastPersistedRef.current ??
                  queryClient.getQueryData<Settings>(["settings"]) ??
                  payload;
                // 只在开启失败时回滚：关闭失败多为启动项已不存在
                //（macOS/Windows 上 auto-launch 会直接报错），此时应保留
                // 已保存的关闭状态，否则开关会被回滚成开启且再也关不掉。
                // 若并发保存已再次修改了 launchOnStartup，则不再覆盖更新的值
                if (
                  payload.launchOnStartup === true &&
                  latestPersisted.launchOnStartup === payload.launchOnStartup
                ) {
                  const revertedPayload: Settings = {
                    ...latestPersisted,
                    launchOnStartup: prevLaunchOnStartup,
                  };
                  const revertedAutoSave = {
                    ...(latestAutoSaveRef.current ?? latestPersisted),
                    launchOnStartup: prevLaunchOnStartup,
                  };
                  try {
                    await saveMutation.mutateAsync(revertedPayload);
                    latestAutoSaveRef.current = revertedAutoSave;
                    lastPersistedRef.current = revertedPayload;
                    updateSettings({ launchOnStartup: prevLaunchOnStartup });
                  } catch (revertError) {
                    latestAutoSaveRef.current = revertedAutoSave;
                    updateSettings({ launchOnStartup: prevLaunchOnStartup });
                    console.error(
                      "Failed to revert launchOnStartup:",
                      revertError,
                    );
                    throw revertError;
                  }
                }
              }
            }

            // Claude Code 初次安装确认：开=写入 hasCompletedOnboarding=true；关=删除该字段
            // 仅在本次更新包含 skipClaudeOnboarding 时触发，避免其它自动保存误触发
            const nextSkipClaudeOnboarding = updates.skipClaudeOnboarding;
            if (
              nextSkipClaudeOnboarding !== undefined &&
              nextSkipClaudeOnboarding !==
                (prevSettings?.skipClaudeOnboarding ?? false)
            ) {
              try {
                if (nextSkipClaudeOnboarding) {
                  await settingsApi.applyClaudeOnboardingSkip();
                } else {
                  await settingsApi.clearClaudeOnboardingSkip();
                }
              } catch (error) {
                console.warn(
                  "[useSettings] Failed to sync Claude onboarding skip",
                  error,
                );
                toast.error(
                  nextSkipClaudeOnboarding
                    ? t("notifications.skipClaudeOnboardingFailed", {
                        defaultValue: "跳过 Claude Code 初次安装确认失败",
                      })
                    : t("notifications.clearClaudeOnboardingSkipFailed", {
                        defaultValue: "恢复 Claude Code 初次安装确认失败",
                      }),
                );
              }
            }

            await syncClaudePluginIfChanged(
              payload.enableClaudePluginIntegration,
              prevPluginEnabled,
            );

            // 持久化语言偏好
            try {
              if (typeof window !== "undefined" && updates.language) {
                window.localStorage.setItem("language", updates.language);
              }
            } catch (error) {
              console.warn(
                "[useSettings] Failed to persist language preference",
                error,
              );
            }

            // 更新托盘菜单
            try {
              await providersApi.updateTrayMenu();
            } catch (error) {
              console.warn("[useSettings] Failed to refresh tray menu", error);
            }

            return { requiresRestart: false };
          } catch (error) {
            console.error("[useSettings] Failed to auto-save settings", error);
            toast.error(
              t("notifications.settingsSaveFailed", {
                defaultValue: "保存设置失败: {{error}}",
                error: (error as Error)?.message ?? String(error),
              }),
            );
            throw error;
          }
        } finally {
          inFlightAutoSavesRef.current -= 1;
        }
      };

      const task = autoSaveQueueRef.current.then(run, run);
      autoSaveQueueRef.current = task.then(
        () => undefined,
        () => undefined,
      );
      return task;
    },
    [
      invalidateWorkBuddyEditionCaches,
      queryClient,
      saveMutation,
      syncClaudePluginIfChanged,
      t,
      updateSettings,
    ],
  );

  // 完整保存设置（用于 Advanced 标签页的手动保存）
  // 包含所有系统 API 调用和完整的验证流程
  const saveSettings = useCallback(
    async (
      overrides?: Partial<SettingsFormState>,
      options?: { silent?: boolean },
    ): Promise<SaveResult | null> => {
      const mergedSettings = settings ? { ...settings, ...overrides } : null;
      if (!mergedSettings) return null;
      try {
        const sanitizedAppDir = sanitizeDir(appConfigDir);
        const appDirChanged = sanitizedAppDir !== initialAppConfigDir;
        const {
          webdavSync: _ignoredWebdavSync,
          s3Sync: _ignoredS3Sync,
          ...restSettings
        } = mergedSettings;

        const payload: Settings = {
          ...restSettings,
          ...sanitizeDirectoryFields(mergedSettings),
          language: mergedSettings.language,
        };

        // 在 mutate 之前从实时缓存捕获上一次持久化的设置，
        // 避免 closure 里的 data 因 React 尚未 re-render 而滞后
        const prevSettings =
          queryClient.getQueryData<Settings>(["settings"]) ?? data;
        const prevPluginEnabled = prevSettings?.enableClaudePluginIntegration;

        await saveMutation.mutateAsync(payload);
        latestAutoSaveRef.current = null;
        lastPersistedRef.current = payload;
        await invalidateWorkBuddyEditionCaches(prevSettings, payload);

        // An unresolved override is not a request to clear the stored root.
        if (appDirChanged) {
          await settingsApi.setAppConfigDirOverride(sanitizedAppDir ?? null);
          commitAppConfigDir(sanitizedAppDir);
        }

        // 只在开机自启状态真正改变时调用系统 API
        if (
          payload.launchOnStartup !== undefined &&
          payload.launchOnStartup !== prevSettings?.launchOnStartup
        ) {
          try {
            await settingsApi.setAutoLaunch(payload.launchOnStartup);
          } catch (error) {
            console.error("Failed to update auto-launch:", error);
            toast.error(
              t("settings.autoLaunchFailed", {
                defaultValue: "设置开机自启失败",
              }),
            );
            const prevLaunchOnStartup = prevSettings?.launchOnStartup ?? false;
            const latestPersisted =
              lastPersistedRef.current ??
              queryClient.getQueryData<Settings>(["settings"]) ??
              payload;
            // 只在开启失败时回滚，理由同 autoSaveSettings：关闭失败时
            // 保留已保存的关闭状态，避免开关被回滚成开启且再也关不掉。
            // 若并发保存已再次修改了 launchOnStartup，则不再覆盖更新的值
            if (
              payload.launchOnStartup === true &&
              latestPersisted.launchOnStartup === payload.launchOnStartup
            ) {
              const revertedPayload: Settings = {
                ...latestPersisted,
                launchOnStartup: prevLaunchOnStartup,
              };
              try {
                await saveMutation.mutateAsync(revertedPayload);
                lastPersistedRef.current = revertedPayload;
                updateSettings({ launchOnStartup: prevLaunchOnStartup });
              } catch (revertError) {
                updateSettings({ launchOnStartup: prevLaunchOnStartup });
                console.error("Failed to revert launchOnStartup:", revertError);
                throw revertError;
              }
            }
          }
        }

        // Claude Code 初次安装确认：开=写入 hasCompletedOnboarding=true；关=删除该字段
        const prevSkipClaudeOnboarding = data?.skipClaudeOnboarding ?? false;
        const nextSkipClaudeOnboarding = payload.skipClaudeOnboarding ?? false;
        if (nextSkipClaudeOnboarding !== prevSkipClaudeOnboarding) {
          try {
            if (nextSkipClaudeOnboarding) {
              await settingsApi.applyClaudeOnboardingSkip();
            } else {
              await settingsApi.clearClaudeOnboardingSkip();
            }
          } catch (error) {
            console.warn(
              "[useSettings] Failed to sync Claude onboarding skip",
              error,
            );
            toast.error(
              nextSkipClaudeOnboarding
                ? t("notifications.skipClaudeOnboardingFailed", {
                    defaultValue: "跳过 Claude Code 初次安装确认失败",
                  })
                : t("notifications.clearClaudeOnboardingSkipFailed", {
                    defaultValue: "恢复 Claude Code 初次安装确认失败",
                  }),
            );
          }
        }

        const pluginSynced = await syncClaudePluginIfChanged(
          payload.enableClaudePluginIntegration,
          prevPluginEnabled,
        );

        try {
          if (typeof window !== "undefined" && payload.language) {
            window.localStorage.setItem("language", payload.language);
          }
        } catch (error) {
          console.warn(
            "[useSettings] Failed to persist language preference",
            error,
          );
        }

        try {
          await providersApi.updateTrayMenu();
        } catch (error) {
          console.warn("[useSettings] Failed to refresh tray menu", error);
        }

        // 任一 app 的目录覆盖发生变化后，立即把当前状态投影到新的 live 目录。
        // 如果插件同步已经执行过 syncCurrentProvidersLiveSafe，则跳过避免重复
        const previousDirs = sanitizeDirectoryFields(data);
        const dirChanged = (field: DirectoryField) =>
          payload[field] !== previousDirs[field];
        if (
          !pluginSynced &&
          DIRECTORY_APPS.some(
            ({ field, syncsLive }) => syncsLive && dirChanged(field),
          )
        ) {
          const syncResult = await syncCurrentProvidersLiveSafe();
          if (!syncResult.ok) {
            console.warn(
              "[useSettings] Failed to sync current providers after directory change",
              syncResult.error,
            );
          }
        }
        if (dirChanged("piConfigDir")) {
          await invalidatePiDirectoryCaches(queryClient);
        }
        if (dirChanged("ompConfigDir")) {
          await invalidatePiDirectoryCaches(queryClient, "omp");
        }
        if (dirChanged("dshConfigDir")) {
          await Promise.all([
            queryClient.invalidateQueries({ queryKey: ["providers", "dsh"] }),
            queryClient.invalidateQueries({
              queryKey: ["skills", "installed"],
            }),
            queryClient.invalidateQueries({ queryKey: ["sessions"] }),
            // DSH_ACCOUNT_STATUS_KEY：登录凭据也在 DSH 主目录里，不刷新会显示旧目录的账号
            queryClient.invalidateQueries({
              queryKey: ["dsh-account-status"],
            }),
          ]);
        }
        const invalidations: Promise<void>[] = [];
        const invalidate = (queryKey: readonly unknown[]) => {
          invalidations.push(queryClient.invalidateQueries({ queryKey }));
        };
        let invalidateSkillsAndSessions = false;
        if (dirChanged("claudeDesktopConfigDir")) {
          invalidate(["providers", "claude-desktop"]);
          invalidate(CLAUDE_DESKTOP_STATUS_QUERY_KEY);
        }
        if (dirChanged("mcodeConfigDir")) {
          invalidate(["providers", "mcode"]);
          invalidate(pluginKeys.installed("mcode"));
          invalidateSkillsAndSessions = true;
        }
        if (dirChanged("kimiConfigDir")) {
          invalidate(["providers", "kimi"]);
          invalidateSkillsAndSessions = true;
        }
        if (dirChanged("agyConfigDir")) {
          invalidate(["providers", "agy"]);
          invalidate(pluginKeys.installed("agy"));
          invalidate(["agy-desktop-status"]);
          invalidateSkillsAndSessions = true;
        }
        if (dirChanged("grokConfigDir")) {
          invalidate(["grokbuild-desktop-status"]);
        }
        if (dirChanged("copilotConfigDir")) {
          invalidate(["providers", "copilot"]);
          invalidate(["copilot", "cli-signed-in-account"]);
          invalidateSkillsAndSessions = true;
        }
        if (
          dirChanged("workbuddyConfigDir") ||
          dirChanged("workbuddyAiConfigDir")
        ) {
          invalidate(["providers", "workbuddy"]);
          invalidate(["workbuddy", "modelOwners"]);
          invalidate(["config-status", "workbuddy"]);
          invalidate(["managed-auth-status", "workbuddy_account"]);
          invalidate(["workbuddy-account-live"]);
          invalidate(["workbuddy-account-quota"]);
          invalidate(promptKeys.all);
          invalidateSkillsAndSessions = true;
        }
        if (dirChanged("codebuddyConfigDir")) {
          invalidate(["providers", "codebuddy"]);
          invalidateSkillsAndSessions = true;
        }
        if (dirChanged("qoderConfigDir") || dirChanged("qoderCnConfigDir")) {
          invalidate(["providers", "qoder"]);
          invalidate(qoderKeys.all);
          invalidateSkillsAndSessions = true;
        }
        if (dirChanged("stepcodeConfigDir")) {
          invalidations.push(
            invalidatePiDirectoryCaches(queryClient, "stepcode"),
          );
          invalidate(["managed-auth-status", "stepcode_oauth"]);
          invalidate(["stepcodeAccountLive"]);
          invalidate(["config-status", "stepcode"]);
          invalidate(promptKeys.all);
        }
        if (invalidateSkillsAndSessions) {
          invalidate(["skills", "installed"]);
          invalidate(["sessions"]);
        }
        if (invalidations.length > 0) {
          await Promise.all(invalidations);
        }

        setRequiresRestart(appDirChanged);

        if (!options?.silent) {
          toast.success(
            t("notifications.settingsSaved", {
              defaultValue: "设置已保存",
            }),
            { closeButton: true },
          );
        }

        return { requiresRestart: appDirChanged };
      } catch (error) {
        console.error("[useSettings] Failed to save settings", error);
        toast.error(
          t("notifications.settingsSaveFailed", {
            defaultValue: "保存设置失败: {{error}}",
            error: (error as Error)?.message ?? String(error),
          }),
        );
        throw error;
      }
    },
    [
      appConfigDir,
      commitAppConfigDir,
      data,
      initialAppConfigDir,
      invalidateWorkBuddyEditionCaches,
      queryClient,
      saveMutation,
      settings,
      setRequiresRestart,
      syncClaudePluginIfChanged,
      t,
      updateSettings,
    ],
  );

  const isLoading = useMemo(
    () => isFormLoading || isDirectoryLoading || isMetadataLoading,
    [isFormLoading, isDirectoryLoading, isMetadataLoading],
  );

  return {
    settings,
    isLoading,
    isSaving: saveMutation.isPending,
    isPortable,
    appConfigDir,
    initialAppConfigDir,
    resolvedDirs,
    requiresRestart,
    updateSettings,
    updateDirectory,
    updateAppConfigDir,
    browseDirectory,
    browseAppConfigDir,
    resetDirectory,
    resetAppConfigDir,
    saveSettings,
    autoSaveSettings,
    resetSettings,
    acknowledgeRestart,
  };
}
