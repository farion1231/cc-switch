import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  settingsApi,
  type CapturedSystemPrompt,
  type SystemPromptConfig,
  type SystemPromptRule,
} from "@/lib/api/settings";
import { toast } from "@/lib/toast";
import { EMPTY_CONFIG } from "./constants";

function useCaptures(enabled: boolean, paused: boolean) {
  const { t } = useTranslation();
  const [captures, setCaptures] = useState<CapturedSystemPrompt[]>([]);
  const [capturesBusy, setCapturesBusy] = useState(false);
  const revision = useRef<string>();
  const generation = useRef(0);
  const reading = useRef<Promise<void> | null>(null);
  const clearing = useRef(false);

  const load = useCallback(() => {
    if (document.hidden || clearing.current) return;
    if (reading.current) return reading.current;
    const current = generation.current;
    reading.current = settingsApi
      .getCapturedSystemPrompts(revision.current)
      .then((snapshot) => {
        if (!snapshot || current !== generation.current) return;
        revision.current = snapshot.revision;
        setCaptures(snapshot.entries);
      })
      .catch(() => {
        console.warn("Failed to refresh captured system prompts");
      })
      .finally(() => {
        reading.current = null;
      });
    return reading.current;
  }, []);

  useEffect(() => {
    if (paused) return;
    let timer: number | undefined;
    const pause = () => {
      generation.current++;
      window.clearInterval(timer);
    };
    const sync = async () => {
      pause();
      if (document.hidden) return;
      const current = generation.current;
      if (reading.current) await reading.current;
      if (current !== generation.current) return;
      void load();
      if (enabled) timer = window.setInterval(load, 2500);
    };
    void sync();
    document.addEventListener("visibilitychange", sync);
    return () => {
      pause();
      document.removeEventListener("visibilitychange", sync);
    };
  }, [enabled, paused, load]);

  const refreshCaptures = async () => {
    if (paused || clearing.current) return;
    setCapturesBusy(true);
    await load();
    if (!clearing.current) setCapturesBusy(false);
  };

  const clearCaptures = async () => {
    if (clearing.current) return;
    clearing.current = true;
    generation.current++;
    setCapturesBusy(true);
    try {
      await settingsApi.clearCapturedSystemPrompts();
      revision.current = undefined;
      setCaptures([]);
    } catch {
      toast.error(t("systemPrompt.clearFailed"));
    } finally {
      clearing.current = false;
      setCapturesBusy(false);
    }
  };

  return { captures, capturesBusy, refreshCaptures, clearCaptures };
}

export function useSystemPromptSettings(dialogOpen: boolean) {
  const { t } = useTranslation();
  const [config, setConfig] = useState<SystemPromptConfig>(EMPTY_CONFIG);
  const [status, setStatus] = useState<"loading" | "ready" | "failed">(
    "loading",
  );
  const [saving, setSaving] = useState(false);
  const committed = useRef(EMPTY_CONFIG);
  const pending = useRef<Promise<boolean> | null>(null);
  const captures = useCaptures(
    config.captureEnabled,
    dialogOpen || status !== "ready",
  );

  useEffect(() => {
    if (status !== "loading") return;
    let alive = true;
    settingsApi.getSystemPromptConfig().then(
      (loaded) => {
        if (!alive) return;
        committed.current = loaded;
        setConfig(loaded);
        setStatus("ready");
      },
      () => {
        if (alive) setStatus("failed");
      },
    );
    return () => {
      alive = false;
    };
  }, [status]);

  // Queue edits, not snapshots: a failed write must not leak into the next one.
  const persist = (
    edit: (current: SystemPromptConfig) => SystemPromptConfig,
  ) => {
    if (status !== "ready") return Promise.resolve(false);
    setSaving(true);
    const write = async () => {
      const next = edit(committed.current);
      try {
        if (!(await settingsApi.setSystemPromptConfig(next))) {
          toast.error(t("systemPrompt.saveFailed"));
          return false;
        }
        committed.current = next;
        setConfig(next);
        return true;
      } catch (error) {
        toast.error(
          `${t("systemPrompt.saveFailed")}: ${error instanceof Error ? error.message : String(error)}`,
        );
        return false;
      }
    };
    const task = (pending.current ?? Promise.resolve()).then(write);
    pending.current = task;
    return task.finally(() => {
      if (pending.current === task) {
        pending.current = null;
        setSaving(false);
      }
    });
  };

  const updateConfig = (updates: Partial<SystemPromptConfig>) => {
    void persist((current) => ({ ...current, ...updates }));
  };

  const saveRule = (rule: SystemPromptRule) =>
    persist((current) => ({
      ...current,
      rules: current.rules.some((item) => item.id === rule.id)
        ? current.rules.map((item) => (item.id === rule.id ? rule : item))
        : [...current.rules, rule],
    }));

  const toggleRule = (id: string, enabled: boolean) => {
    void persist((current) => ({
      ...current,
      rules: current.rules.map((item) =>
        item.id === id ? { ...item, enabled } : item,
      ),
    }));
  };

  const deleteRule = (id: string) => {
    void persist((current) => ({
      ...current,
      rules: current.rules.filter((item) => item.id !== id),
    }));
  };

  return {
    config,
    loading: status === "loading",
    loadFailed: status === "failed",
    retryLoad: () => {
      if (status === "failed") setStatus("loading");
    },
    saving,
    ...captures,
    updateConfig,
    saveRule,
    toggleRule,
    deleteRule,
  };
}
