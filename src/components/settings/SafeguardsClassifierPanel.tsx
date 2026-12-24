import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { settingsApi } from "@/lib/api";
import { useSettingsQuery } from "@/lib/query";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";

interface Draft {
  timeoutSecs: string;
  transcriptChars: string;
  prompt: string;
}

const EMPTY_DRAFT: Draft = {
  timeoutSecs: "",
  transcriptChars: "",
  prompt: "",
};

function draftFromSettings(settings: {
  safeguardsClassifier?: {
    timeoutSecs?: number;
    transcriptChars?: number;
    prompt?: string;
  };
}): Draft {
  const config = settings.safeguardsClassifier;
  if (!config) return EMPTY_DRAFT;
  return {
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
 * Claude Code auto mode 服务端安全检查（safeguards）的本地分类器调参。
 * 分类器模型和所用供应商在 Claude 供应商编辑页的「模型映射」中设置，
 * 分类器请求与该供应商的主请求共用地址、凭据和 API 格式。
 */
export function SafeguardsClassifierPanel() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { data: settings } = useSettingsQuery();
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

  const persist = async (next: Draft) => {
    setSaving(true);
    try {
      const current = await settingsApi.get();
      const timeoutSecs = Number.parseInt(next.timeoutSecs, 10);
      const transcriptChars = Number.parseInt(next.transcriptChars, 10);
      // 旧版全局 providerId/model 由后端启动时迁移到对应供应商；在迁移完成前保留它们，
      // 避免这里保存调参时把尚未迁移的配置清掉。
      const legacyProviderId =
        current.safeguardsClassifier?.providerId?.trim() ?? "";
      const legacyModel = current.safeguardsClassifier?.model?.trim() ?? "";
      const prompt = next.prompt.trim();
      const tunedConfig = {
        ...(legacyProviderId ? { providerId: legacyProviderId } : {}),
        ...(legacyModel ? { model: legacyModel } : {}),
        ...(Number.isFinite(timeoutSecs) && timeoutSecs > 0
          ? { timeoutSecs }
          : {}),
        ...(Number.isFinite(transcriptChars) && transcriptChars > 0
          ? { transcriptChars }
          : {}),
        ...(prompt ? { prompt } : {}),
      };
      await settingsApi.save({
        ...current,
        safeguardsClassifier:
          Object.keys(tunedConfig).length > 0 ? tunedConfig : undefined,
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

  const applyOnBlur = (patch: Partial<Draft>) => {
    const next = { ...draft, ...patch };
    setDraft(next);
    if (draftKey(next) !== lastSyncedRef.current) {
      void persist(next);
    }
  };

  return (
    <div className="space-y-4">
      <p className="text-xs leading-relaxed text-fg-2">
        {t("settings.advanced.safeguards.perProviderHint")}
      </p>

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
            disabled={saving}
            placeholder={t(
              "settings.advanced.safeguards.timeoutSecsPlaceholder",
            )}
            onChange={(event) =>
              setDraft({ ...draft, timeoutSecs: event.target.value })
            }
            onBlur={(event) => applyOnBlur({ timeoutSecs: event.target.value })}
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
            disabled={saving}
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
          disabled={saving}
          placeholder={t("settings.advanced.safeguards.promptPlaceholder")}
          onChange={(event) =>
            setDraft({ ...draft, prompt: event.target.value })
          }
          onBlur={(event) => applyOnBlur({ prompt: event.target.value })}
        />
      </div>

      <p className="text-xs leading-relaxed text-fg-2">
        {t("settings.advanced.safeguards.hint")}
      </p>
    </div>
  );
}
