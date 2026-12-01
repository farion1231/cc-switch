import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import { homeDir } from "@tauri-apps/api/path";
import { settingsApi } from "@/lib/api";
import {
  DIRECTORY_APP,
  DIRECTORY_APPS,
  type DirectoryAppId,
  sanitizeDir,
} from "@/config/directoryApps";
import type { SettingsFormState } from "./useSettingsForm";

type DirectoryKey = "appConfig" | DirectoryAppId;

export type ResolvedDirectories = Record<DirectoryKey, string>;

const emptyDirectories = (): ResolvedDirectories => ({
  appConfig: "",
  ...(Object.fromEntries(DIRECTORY_APPS.map(({ app }) => [app, ""])) as Record<
    DirectoryAppId,
    string
  >),
});

/** Join a relative path under `home` without issuing a Tauri path IPC. */
function joinHomePath(home: string, relativePath: string): string {
  const useBackslash = home.includes("\\");
  const sep = useBackslash ? "\\" : "/";
  const trimmedHome = home.replace(/[\\/]+$/, "");
  const normalizedRel = relativePath
    .replace(/^[\\/]+/, "")
    .replace(/[\\/]+/g, sep);
  return `${trimmedHome}${sep}${normalizedRel}`;
}

let inflightHomeDir: Promise<string> | null = null;
function getHomeDir(): Promise<string> {
  inflightHomeDir ??= homeDir().finally(() => {
    inflightHomeDir = null;
  });
  return inflightHomeDir;
}

interface DirectoryLoadSnapshot {
  overrideRaw: string | null | undefined;
  remoteDirs: string[];
  defaultAppConfig: string | undefined;
  defaultDirs: (string | undefined)[];
}

let inflightInitialLoad: Promise<DirectoryLoadSnapshot> | null = null;
function loadInitialDirectorySnapshot(): Promise<DirectoryLoadSnapshot> {
  inflightInitialLoad ??= (async () => {
    const [overrideRaw, remoteDirs, home] = await Promise.all([
      settingsApi.getAppConfigDirOverride(),
      Promise.all(
        DIRECTORY_APPS.map(({ app }) => settingsApi.getConfigDir(app)),
      ),
      getHomeDir().catch((error) => {
        console.error(
          "[useDirectorySettings] Failed to resolve home directory",
          error,
        );
        return undefined;
      }),
    ]);

    const defaultAppConfig =
      home !== undefined ? joinHomePath(home, ".cc-switch") : undefined;
    const defaultDirs = DIRECTORY_APPS.map(({ defaultFolder }) =>
      home !== undefined ? joinHomePath(home, defaultFolder) : undefined,
    );

    return {
      overrideRaw,
      remoteDirs,
      defaultAppConfig,
      defaultDirs,
    };
  })().finally(() => {
    inflightInitialLoad = null;
  });
  return inflightInitialLoad;
}

const computeDefaultAppConfigDir = async (): Promise<string | undefined> => {
  try {
    const home = await getHomeDir();
    return joinHomePath(home, ".cc-switch");
  } catch (error) {
    console.error(
      "[useDirectorySettings] Failed to resolve default app config dir",
      error,
    );
    return undefined;
  }
};

const computeDefaultConfigDir = async (
  app: DirectoryAppId,
): Promise<string | undefined> => {
  try {
    const home = await getHomeDir();
    return joinHomePath(home, DIRECTORY_APP[app].defaultFolder);
  } catch (error) {
    console.error(
      "[useDirectorySettings] Failed to resolve default config dir",
      error,
    );
    return undefined;
  }
};

export interface UseDirectorySettingsProps {
  settings: SettingsFormState | null;
  onUpdateSettings: (updates: Partial<SettingsFormState>) => void;
  enabled?: boolean;
}

export interface UseDirectorySettingsResult {
  appConfigDir?: string;
  resolvedDirs: ResolvedDirectories;
  isLoading: boolean;
  initialAppConfigDir?: string;
  /** 保存成功后把已保存的数据目录换成刚存的值 */
  commitAppConfigDir: (value: string | undefined) => void;
  updateDirectory: (app: DirectoryAppId, value?: string) => void;
  updateAppConfigDir: (value?: string) => void;
  browseDirectory: (app: DirectoryAppId) => Promise<void>;
  browseAppConfigDir: () => Promise<void>;
  resetDirectory: (app: DirectoryAppId) => Promise<void>;
  resetAppConfigDir: () => Promise<void>;
  resetAllDirectories: (overrides?: ResolvedAppDirectoryOverrides) => void;
}

export type ResolvedAppDirectoryOverrides = Partial<
  Record<DirectoryAppId, string | undefined>
>;

/**
 * useDirectorySettings - 目录管理
 * 负责：
 * - appConfigDir 状态
 * - resolvedDirs 状态
 * - 目录选择（browse）
 * - 目录重置
 * - 默认值计算
 */
export function useDirectorySettings({
  settings,
  onUpdateSettings,
  enabled = true,
}: UseDirectorySettingsProps): UseDirectorySettingsResult {
  const { t } = useTranslation();

  const [appConfigDir, setAppConfigDir] = useState<string | undefined>(
    undefined,
  );
  const [resolvedDirs, setResolvedDirs] =
    useState<ResolvedDirectories>(emptyDirectories);
  const [isLoading, setIsLoading] = useState(enabled);
  const hasLoadedRef = useRef(false);

  const defaultsRef = useRef<ResolvedDirectories>(emptyDirectories());
  // 已保存的数据目录（保存按钮和「需要重启」都和它比）。ref 给回调用，state 让比较它的
  // 组件在保存后重渲染：保存成功要把它更新成刚存的值，否则保存按钮一直在、改回去存不了
  const initialAppConfigDirRef = useRef<string | undefined>(undefined);
  const [initialAppConfigDir, setInitialAppConfigDir] = useState<
    string | undefined
  >(undefined);
  const commitAppConfigDir = useCallback((value: string | undefined) => {
    initialAppConfigDirRef.current = value;
    setInitialAppConfigDir(value);
  }, []);

  // 加载目录信息
  useEffect(() => {
    if (!enabled) {
      setIsLoading(false);
      return;
    }
    if (hasLoadedRef.current) return;

    let active = true;
    setIsLoading(true);

    const load = async () => {
      try {
        const { overrideRaw, remoteDirs, defaultAppConfig, defaultDirs } =
          await loadInitialDirectorySnapshot();

        if (!active) return;

        hasLoadedRef.current = true;
        const normalizedOverride = sanitizeDir(overrideRaw ?? undefined);

        const defaults = emptyDirectories();
        const resolved = emptyDirectories();
        defaults.appConfig = defaultAppConfig ?? "";
        resolved.appConfig = normalizedOverride ?? defaults.appConfig;
        DIRECTORY_APPS.forEach(({ app }, i) => {
          defaults[app] = defaultDirs[i] ?? "";
          resolved[app] = remoteDirs[i] || defaults[app];
        });
        defaultsRef.current = defaults;

        setAppConfigDir(normalizedOverride);
        commitAppConfigDir(normalizedOverride);

        setResolvedDirs(resolved);
      } catch (error) {
        console.error(
          "[useDirectorySettings] Failed to load directory info",
          error,
        );
      } finally {
        if (active) {
          setIsLoading(false);
        }
      }
    };

    void load();
    return () => {
      active = false;
    };
  }, [commitAppConfigDir, enabled]);

  const previousSettingsRef = useRef(settings);
  const localDirectoryUpdatesRef = useRef<ResolvedAppDirectoryOverrides>({});
  const directoryRevisionsRef = useRef<Partial<Record<DirectoryAppId, number>>>(
    {},
  );
  useEffect(() => {
    const previousSettings = previousSettingsRef.current;
    previousSettingsRef.current = settings;
    if (!previousSettings || !settings) return;

    // Refetch can discard a draft. Resolve cleared overrides through the backend,
    // whose defaults may depend on the platform or environment variables.
    for (const { app: key, field } of DIRECTORY_APPS) {
      const value = sanitizeDir(settings[field] as string | undefined);
      if (
        value === sanitizeDir(previousSettings[field] as string | undefined)
      ) {
        continue;
      }
      if (
        key in localDirectoryUpdatesRef.current &&
        localDirectoryUpdatesRef.current[key] === value
      ) {
        delete localDirectoryUpdatesRef.current[key];
        continue;
      }
      delete localDirectoryUpdatesRef.current[key];
      const revision = (directoryRevisionsRef.current[key] ?? 0) + 1;
      directoryRevisionsRef.current[key] = revision;
      setResolvedDirs((prev) => ({
        ...prev,
        [key]: value ?? defaultsRef.current[key],
      }));
      if (value !== undefined) continue;

      void settingsApi.getConfigDir(key).then(
        (resolved) => {
          setResolvedDirs((prev) =>
            directoryRevisionsRef.current[key] === revision
              ? { ...prev, [key]: resolved }
              : prev,
          );
        },
        (error) => {
          console.error(
            "[useDirectorySettings] Failed to resolve config dir",
            error,
          );
        },
      );
    }
  }, [settings]);

  useEffect(
    () => () => {
      for (const { app: key } of DIRECTORY_APPS) {
        directoryRevisionsRef.current[key] =
          (directoryRevisionsRef.current[key] ?? 0) + 1;
      }
    },
    [],
  );

  const updateDirectoryState = useCallback(
    (key: DirectoryKey, value?: string) => {
      const sanitized = sanitizeDir(value);
      if (key === "appConfig") {
        setAppConfigDir(sanitized);
      } else {
        const field = DIRECTORY_APP[key].field;
        // Local edits already update the display below. Do not resolve a local
        // reset against the old persisted override, or let an older read win.
        directoryRevisionsRef.current[key] =
          (directoryRevisionsRef.current[key] ?? 0) + 1;
        localDirectoryUpdatesRef.current[key] = sanitized;
        onUpdateSettings({ [field]: sanitized });
      }

      setResolvedDirs((prev) => {
        const next = sanitized ?? defaultsRef.current[key];
        // Same-ref early-return: unchanged value shouldn't cascade renders
        // through the settings tree.
        if (prev[key] === next) return prev;
        return { ...prev, [key]: next };
      });
    },
    [onUpdateSettings],
  );

  const updateAppConfigDir = useCallback(
    (value?: string) => {
      updateDirectoryState("appConfig", value);
    },
    [updateDirectoryState],
  );

  const updateDirectory = useCallback(
    (app: DirectoryAppId, value?: string) => {
      updateDirectoryState(app, value);
    },
    [updateDirectoryState],
  );

  const browseDirectory = useCallback(
    async (app: DirectoryAppId) => {
      const currentValue =
        (settings?.[DIRECTORY_APP[app].field] as string | undefined) ??
        resolvedDirs[app];

      try {
        const picked = await settingsApi.selectConfigDirectory(currentValue);
        const sanitized = sanitizeDir(picked ?? undefined);
        if (!sanitized) return;
        updateDirectoryState(app, sanitized);
      } catch (error) {
        console.error("[useDirectorySettings] Failed to pick directory", error);
        toast.error(
          t("settings.selectFileFailed", {
            defaultValue: "选择目录失败",
          }),
        );
      }
    },
    [settings, resolvedDirs, t, updateDirectoryState],
  );

  const browseAppConfigDir = useCallback(async () => {
    const currentValue = appConfigDir ?? resolvedDirs.appConfig;
    try {
      const picked = await settingsApi.selectConfigDirectory(currentValue);
      const sanitized = sanitizeDir(picked ?? undefined);
      if (!sanitized) return;
      updateDirectoryState("appConfig", sanitized);
    } catch (error) {
      console.error(
        "[useDirectorySettings] Failed to pick app config directory",
        error,
      );
      toast.error(
        t("settings.selectFileFailed", {
          defaultValue: "选择目录失败",
        }),
      );
    }
  }, [appConfigDir, resolvedDirs.appConfig, t, updateDirectoryState]);

  const resetDirectory = useCallback(
    async (app: DirectoryAppId) => {
      if (!defaultsRef.current[app]) {
        const fallback = await computeDefaultConfigDir(app);
        if (fallback) {
          defaultsRef.current = {
            ...defaultsRef.current,
            [app]: fallback,
          };
        }
      }
      updateDirectoryState(app, undefined);
    },
    [updateDirectoryState],
  );

  const resetAppConfigDir = useCallback(async () => {
    if (!defaultsRef.current.appConfig) {
      const fallback = await computeDefaultAppConfigDir();
      if (fallback) {
        defaultsRef.current = {
          ...defaultsRef.current,
          appConfig: fallback,
        };
      }
    }
    updateDirectoryState("appConfig", undefined);
  }, [updateDirectoryState]);

  const resetAllDirectories = useCallback(
    (overrides?: ResolvedAppDirectoryOverrides) => {
      for (const { app: key } of DIRECTORY_APPS) {
        directoryRevisionsRef.current[key] =
          (directoryRevisionsRef.current[key] ?? 0) + 1;
      }
      setAppConfigDir(initialAppConfigDirRef.current);
      const next = emptyDirectories();
      next.appConfig =
        initialAppConfigDirRef.current ?? defaultsRef.current.appConfig;
      for (const { app } of DIRECTORY_APPS) {
        next[app] = overrides?.[app] ?? defaultsRef.current[app];
      }
      setResolvedDirs(next);
    },
    [],
  );

  return {
    appConfigDir,
    resolvedDirs,
    isLoading,
    initialAppConfigDir,
    commitAppConfigDir,
    updateDirectory,
    updateAppConfigDir,
    browseDirectory,
    browseAppConfigDir,
    resetDirectory,
    resetAppConfigDir,
    resetAllDirectories,
  };
}
