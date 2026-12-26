import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { settingsApi } from "@/lib/api/settings";
import type {
  CapturedSystemPrompt,
  SystemPromptConfig,
  SystemPromptRule,
} from "@/lib/api/settings";
import { toast } from "@/lib/toast";
import { EMPTY_CONFIG } from "./constants";

/** 系统提示词开关、捕获列表与规则的持久化状态。 */
export function useSystemPromptSettings(dialogOpen: boolean) {
  const { t } = useTranslation();
  const [config, setConfig] = useState<SystemPromptConfig>(EMPTY_CONFIG);
  const [loading, setLoading] = useState(true);
  const [captures, setCaptures] = useState<CapturedSystemPrompt[]>([]);
  const [capturesBusy, setCapturesBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    settingsApi
      .getSystemPromptConfig()
      .then((loaded) => {
        if (alive) setConfig(loaded);
      })
      .catch((error) => {
        console.error("Failed to load system prompt config:", error);
        toast.error(t("systemPrompt.loadFailed"));
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [t]);

  const loadCaptures = useCallback(async () => {
    try {
      setCaptures(await settingsApi.getCapturedSystemPrompts());
    } catch (error) {
      console.error("Failed to load captured system prompts:", error);
    }
  }, []);

  useEffect(() => {
    if (dialogOpen || loading) return;
    void loadCaptures();
    if (!config.captureEnabled) return;
    const timer = window.setInterval(() => void loadCaptures(), 2500);
    return () => window.clearInterval(timer);
  }, [config.captureEnabled, dialogOpen, loading, loadCaptures]);

  const persist = async (
    next: SystemPromptConfig,
    previous: SystemPromptConfig,
  ): Promise<boolean> => {
    setConfig(next);
    try {
      await settingsApi.setSystemPromptConfig(next);
      return true;
    } catch (error) {
      console.error("Failed to save system prompt config:", error);
      toast.error(
        `${t("systemPrompt.saveFailed")}: ${
          error instanceof Error ? error.message : String(error)
        }`,
      );
      setConfig(previous);
      return false;
    }
  };

  const updateConfig = (updates: Partial<SystemPromptConfig>) => {
    void persist({ ...config, ...updates }, config);
  };

  const refreshCaptures = async () => {
    setCapturesBusy(true);
    try {
      await loadCaptures();
    } finally {
      setCapturesBusy(false);
    }
  };

  const clearCaptures = async () => {
    try {
      await settingsApi.clearCapturedSystemPrompts();
      setCaptures([]);
    } catch (error) {
      console.error("Failed to clear captured system prompts:", error);
      toast.error(t("systemPrompt.clearFailed"));
    }
  };

  const saveRule = async (rule: SystemPromptRule): Promise<boolean> => {
    const exists = config.rules.some((item) => item.id === rule.id);
    const rules = exists
      ? config.rules.map((item) => (item.id === rule.id ? rule : item))
      : [...config.rules, rule];
    return persist({ ...config, rules }, config);
  };

  const toggleRule = (id: string, enabled: boolean) => {
    const rules = config.rules.map((item) =>
      item.id === id ? { ...item, enabled } : item,
    );
    void persist({ ...config, rules }, config);
  };

  const deleteRule = (id: string) => {
    const rules = config.rules.filter((item) => item.id !== id);
    void persist({ ...config, rules }, config);
  };

  return {
    config,
    loading,
    captures,
    capturesBusy,
    updateConfig,
    refreshCaptures,
    clearCaptures,
    saveRule,
    toggleRule,
    deleteRule,
  };
}
