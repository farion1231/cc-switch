import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { settingsApi } from "@/lib/api";
import { useProvidersQuery, useSettingsQuery } from "@/lib/query";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { Switch } from "@/components/ui/switch";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";

interface Draft {
  enabled: boolean;
  providerId: string;
  model: string;
  timeoutSecs: string;
  transcriptChars: string;
  prompt: string;
}

const EMPTY_DRAFT: Draft = {
  enabled: false,
  providerId: "",
  model: "",
  timeoutSecs: "",
  transcriptChars: "",
  prompt: "",
};

function draftFromSettings(settings: {
  safeguardsClassifier?: {
    providerId: string;
    model: string;
    timeoutSecs?: number;
    transcriptChars?: number;
    prompt?: string;
  };
}): Draft {
  const config = settings.safeguardsClassifier;
  if (!config) return EMPTY_DRAFT;
  return {
    enabled: true,
    providerId: config.providerId ?? "",
    model: config.model ?? "",
    timeoutSecs: config.timeoutSecs ? String(config.timeoutSecs) : "",
    transcriptChars: config.transcriptChars
      ? String(config.transcriptChars)
      : "",
    prompt: config.prompt ?? "",
  };
}

function draftKey(draft: Draft): string {
  return JSON.stringify(draft);
}

/**
 * Claude Code auto mode 服务端安全检查（safeguards）的本地分类器设置：
 * 经本地代理走第三方模型时，由这里配置的 Claude 供应商和模型给每个待执行工具调用出判定。
 */
export function SafeguardsClassifierPanel() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { data: settings } = useSettingsQuery();
  const { data: providersData } = useProvidersQuery("claude");
  const [draft, setDraft] = useState<Draft>(EMPTY_DRAFT);
  const [saving, setSaving] = useState(false);
  const lastSyncedRef = useRef<string>("");

  useEffect(() => {
    if (!settings) return;
    const next = draftFromSettings(settings);
    const key = draftKey(next);
    if (key !== lastSyncedRef.current) {
      lastSyncedRef.current = key;
      setDraft(next);
    }
  }, [settings]);

  const providers = providersData ? Object.values(providersData.providers) : [];

  const persist = async (next: Draft) => {
    setSaving(true);
    try {
      const current = await settingsApi.get();
      const timeoutSecs = Number.parseInt(next.timeoutSecs, 10);
      const transcriptChars = Number.parseInt(next.transcriptChars, 10);
      await settingsApi.save({
        ...current,
        safeguardsClassifier: next.enabled
          ? {
              providerId: next.providerId.trim(),
              model: next.model.trim(),
              ...(Number.isFinite(timeoutSecs) && timeoutSecs > 0
                ? { timeoutSecs }
                : {}),
              ...(Number.isFinite(transcriptChars) && transcriptChars > 0
                ? { transcriptChars }
                : {}),
              ...(next.prompt.trim() ? { prompt: next.prompt } : {}),
            }
          : undefined,
      });
      lastSyncedRef.current = draftKey(next);
    } catch (error) {
      console.error("[SafeguardsClassifierPanel] Failed to save", error);
      toast.error(
        t("settings.advanced.safeguards.saveFailed", {
          error: extractErrorMessage(error),
        }),
      );
      setDraft(draftFromSettings(await settingsApi.get()));
    } finally {
      await queryClient.invalidateQueries({ queryKey: ["settings"] });
      setSaving(false);
    }
  };

  const canPersist = (next: Draft) =>
    !next.enabled ||
    (next.providerId.trim() !== "" && next.model.trim() !== "");

  const apply = (patch: Partial<Draft>, saveNow = false) => {
    const next = { ...draft, ...patch };
    setDraft(next);
    if (saveNow && canPersist(next)) void persist(next);
  };

  const applyOnBlur = (patch: Partial<Draft>) => {
    const next = { ...draft, ...patch };
    setDraft(next);
    if (canPersist(next) && draftKey(next) !== lastSyncedRef.current) {
      void persist(next);
    }
  };

  return (
    <div className="space-y-4">
      <div className="flex items-start justify-between gap-4">
        <div className="space-y-0.5">
          <Label htmlFor="safeguards-classifier-enabled">
            {t("settings.advanced.safeguards.enabled")}
          </Label>
          <p className="text-xs text-fg-2">
            {t("settings.advanced.safeguards.enabledDescription")}
          </p>
        </div>
        <Switch
          id="safeguards-classifier-enabled"
          checked={draft.enabled}
          disabled={saving}
          onCheckedChange={(checked) => apply({ enabled: checked }, true)}
        />
      </div>

      <div className={`space-y-3 pl-4 ${draft.enabled ? "" : "opacity-60"}`}>
        <div className="grid gap-3 sm:grid-cols-2">
          <div className="space-y-1.5">
            <Label htmlFor="safeguards-classifier-provider">
              {t("settings.advanced.safeguards.provider")}
            </Label>
            <Select
              value={draft.providerId || undefined}
              disabled={!draft.enabled || saving}
              onValueChange={(value) => apply({ providerId: value }, true)}
            >
              <SelectTrigger id="safeguards-classifier-provider">
                <SelectValue
                  placeholder={t(
                    "settings.advanced.safeguards.providerPlaceholder",
                  )}
                />
              </SelectTrigger>
              <SelectContent>
                {providers.map((provider) => (
                  <SelectItem key={provider.id} value={provider.id}>
                    {provider.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="safeguards-classifier-model">
              {t("settings.advanced.safeguards.model")}
            </Label>
            <Input
              id="safeguards-classifier-model"
              value={draft.model}
              disabled={!draft.enabled || saving}
              placeholder={t("settings.advanced.safeguards.modelPlaceholder")}
              onChange={(event) =>
                setDraft({ ...draft, model: event.target.value })
              }
              onBlur={(event) => applyOnBlur({ model: event.target.value })}
            />
          </div>
        </div>

        <div className="grid gap-3 sm:grid-cols-2">
          <div className="space-y-1.5">
            <Label htmlFor="safeguards-classifier-timeout">
              {t("settings.advanced.safeguards.timeoutSecs")}
            </Label>
            <Input
              id="safeguards-classifier-timeout"
              type="number"
              min={3}
              max={120}
              value={draft.timeoutSecs}
              disabled={!draft.enabled || saving}
              placeholder={t(
                "settings.advanced.safeguards.timeoutSecsPlaceholder",
              )}
              onChange={(event) =>
                setDraft({ ...draft, timeoutSecs: event.target.value })
              }
              onBlur={(event) =>
                applyOnBlur({ timeoutSecs: event.target.value })
              }
            />
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="safeguards-classifier-transcript">
              {t("settings.advanced.safeguards.transcriptChars")}
            </Label>
            <Input
              id="safeguards-classifier-transcript"
              type="number"
              min={1000}
              value={draft.transcriptChars}
              disabled={!draft.enabled || saving}
              placeholder={t(
                "settings.advanced.safeguards.transcriptCharsPlaceholder",
              )}
              onChange={(event) =>
                setDraft({ ...draft, transcriptChars: event.target.value })
              }
              onBlur={(event) =>
                applyOnBlur({ transcriptChars: event.target.value })
              }
            />
          </div>
        </div>

        <div className="space-y-1.5">
          <Label htmlFor="safeguards-classifier-prompt">
            {t("settings.advanced.safeguards.prompt")}
          </Label>
          <Textarea
            id="safeguards-classifier-prompt"
            rows={4}
            value={draft.prompt}
            disabled={!draft.enabled || saving}
            placeholder={t("settings.advanced.safeguards.promptPlaceholder")}
            onChange={(event) =>
              setDraft({ ...draft, prompt: event.target.value })
            }
            onBlur={(event) => applyOnBlur({ prompt: event.target.value })}
          />
        </div>

        <p className="text-xs text-fg-2">
          {t("settings.advanced.safeguards.hint")}
        </p>
      </div>
    </div>
  );
}
