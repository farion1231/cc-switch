import { useCallback, useEffect, useRef, useState } from "react";
import { settingsApi } from "@/lib/api";

export interface UseSettingsMetadataResult {
  isPortable: boolean;
  requiresRestart: boolean;
  isLoading: boolean;
  acknowledgeRestart: () => void;
  setRequiresRestart: (value: boolean) => void;
}

export interface UseSettingsMetadataOptions {
  enabled?: boolean;
}

let inflightIsPortable: Promise<boolean> | null = null;
function fetchIsPortable(): Promise<boolean> {
  inflightIsPortable ??= settingsApi.isPortable().finally(() => {
    inflightIsPortable = null;
  });
  return inflightIsPortable;
}

/**
 * useSettingsMetadata - 元数据管理
 * 负责：
 * - isPortable（便携模式）
 * - requiresRestart（需要重启标志）
 */
export function useSettingsMetadata(
  options?: UseSettingsMetadataOptions,
): UseSettingsMetadataResult {
  const enabled = options?.enabled ?? true;
  const [isPortable, setIsPortable] = useState(false);
  const [requiresRestart, setRequiresRestart] = useState(false);
  const [isLoading, setIsLoading] = useState(enabled);
  const hasLoadedRef = useRef(false);

  // 加载元数据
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
        const portable = await fetchIsPortable();

        if (!active) return;

        hasLoadedRef.current = true;
        setIsPortable(portable);
      } catch (error) {
        console.error("[useSettingsMetadata] Failed to load metadata", error);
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
  }, [enabled]);

  const acknowledgeRestart = useCallback(() => {
    setRequiresRestart(false);
  }, []);

  return {
    isPortable,
    requiresRestart,
    isLoading,
    acknowledgeRestart,
    setRequiresRestart,
  };
}
