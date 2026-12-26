import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { settingsApi } from "@/lib/api";
import {
  claudeModelFetchApiFormat,
  fetchModelsForConfig,
  showFetchModelsError,
  type FetchedModel,
} from "@/lib/api/model-fetch";
import { useProvidersQuery, useSettingsQuery } from "@/lib/query";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { providerPresets } from "@/config/claudeProviderPresets";
import { isOAuthProviderType } from "@/config/constants";
import type { ClaudeApiKeyField, Provider } from "@/types";
import { ModelInputWithFetch } from "@/components/providers/forms/shared";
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

type ClassifierApiFormat = "anthropic" | "openai_chat" | "openai_responses";
type ClassifierProviderIssue = "oauth" | "credentials" | "apiFormat";

const CLASSIFIER_API_FORMATS: ClassifierApiFormat[] = [
  "anthropic",
  "openai_chat",
  "openai_responses",
];

const CLASSIFIER_PROVIDER_ISSUE_KEYS: Record<ClassifierProviderIssue, string> =
  {
    oauth: "settings.advanced.safeguards.providerUnsupportedOAuth",
    credentials: "settings.advanced.safeguards.providerUnsupportedCredentials",
    apiFormat: "settings.advanced.safeguards.providerUnsupportedApiFormat",
  };

const MANAGED_OAUTH_URL_MARKERS = [
  "githubcopilot.com",
  "chatgpt.com/backend-api/codex",
];

const STATIC_API_KEY_ENV_KEYS = [
  "ANTHROPIC_AUTH_TOKEN",
  "ANTHROPIC_API_KEY",
  "OPENROUTER_API_KEY",
  "OPENAI_API_KEY",
  "GEMINI_API_KEY",
  "AWS_BEARER_TOKEN_BEDROCK",
];

function normalizeClassifierApiFormat(
  value: unknown,
): ClassifierApiFormat | undefined {
  return typeof value === "string" &&
    (CLASSIFIER_API_FORMATS as string[]).includes(value)
    ? (value as ClassifierApiFormat)
    : undefined;
}

/** 和后端 `get_claude_api_format` 一样解析供应商自己的接口类型（含 Gemini Native）。 */
function providerRawApiFormat(provider?: Provider): string {
  if (!provider) return "anthropic";
  const metaFormat = provider.meta?.apiFormat;
  if (typeof metaFormat === "string") {
    return metaFormat === "gemini_native"
      ? "gemini_native"
      : (normalizeClassifierApiFormat(metaFormat) ?? "anthropic");
  }
  const legacyFormat = provider.settingsConfig?.api_format;
  if (typeof legacyFormat === "string") {
    return legacyFormat === "gemini_native"
      ? "gemini_native"
      : (normalizeClassifierApiFormat(legacyFormat) ?? "anthropic");
  }
  const openrouterCompat = provider.settingsConfig?.openrouter_compat_mode;
  if (
    openrouterCompat === true ||
    openrouterCompat === 1 ||
    openrouterCompat === "1" ||
    (typeof openrouterCompat === "string" &&
      openrouterCompat.trim().toLowerCase() === "true")
  ) {
    return "openai_chat";
  }
  return "anthropic";
}

function providerApiFormat(provider?: Provider): ClassifierApiFormat {
  return (
    normalizeClassifierApiFormat(providerRawApiFormat(provider)) ?? "anthropic"
  );
}

/** 按 `ClaudeAdapter::extract_key` 的顺序找静态 API Key，托管 OAuth 卡没有这个值。 */
function providerStaticApiKey(provider: Provider): string {
  const settings = provider.settingsConfig ?? {};
  const env = (settings.env ?? {}) as Record<string, unknown>;
  for (const key of STATIC_API_KEY_ENV_KEYS) {
    const value = env[key];
    if (typeof value === "string" && value.trim()) return value.trim();
  }
  for (const key of ["apiKey", "api_key"]) {
    const value = settings[key];
    if (typeof value === "string" && value.trim()) return value.trim();
  }
  return "";
}

interface Draft {
  enabled: boolean;
  providerId: string;
  model: string;
  apiFormat: ClassifierApiFormat;
  timeoutSecs: string;
  transcriptChars: string;
  prompt: string;
}

const EMPTY_DRAFT: Draft = {
  enabled: false,
  providerId: "",
  model: "",
  apiFormat: "anthropic",
  timeoutSecs: "",
  transcriptChars: "",
  prompt: "",
};

function draftFromSettings(
  settings: {
    safeguardsClassifier?: {
      providerId: string;
      model: string;
      apiFormat?: "anthropic" | "openai_chat" | "openai_responses";
      timeoutSecs?: number;
      transcriptChars?: number;
      prompt?: string;
    };
  },
  providers: Provider[],
): Draft {
  const config = settings.safeguardsClassifier;
  if (!config) return EMPTY_DRAFT;
  const provider = providers.find((item) => item.id === config.providerId);
  return {
    enabled: true,
    providerId: config.providerId ?? "",
    model: config.model ?? "",
    apiFormat:
      normalizeClassifierApiFormat(config.apiFormat) ??
      providerApiFormat(provider),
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

function providerFetchConfig(provider: Provider) {
  const env = (provider.settingsConfig?.env ?? {}) as Record<string, unknown>;
  const stringField = (value: unknown) =>
    typeof value === "string" ? value.trim() : "";
  const baseUrl =
    stringField(env.ANTHROPIC_BASE_URL) ||
    stringField(provider.settingsConfig?.base_url) ||
    stringField(provider.settingsConfig?.baseURL) ||
    stringField(provider.settingsConfig?.apiEndpoint);
  const apiKey = providerStaticApiKey(provider);
  const apiKeyField: ClaudeApiKeyField =
    provider.meta?.apiKeyField === "ANTHROPIC_API_KEY" ||
    env.ANTHROPIC_API_KEY !== undefined
      ? "ANTHROPIC_API_KEY"
      : "ANTHROPIC_AUTH_TOKEN";
  const matchedPreset = providerPresets.find((preset) => {
    const presetEnv = (
      preset.settingsConfig as { env?: Record<string, string> }
    )?.env;
    return presetEnv?.ANTHROPIC_BASE_URL === baseUrl;
  });
  return {
    baseUrl,
    apiKey,
    apiKeyField,
    isFullUrl: provider.meta?.isFullUrl ?? false,
    modelsUrl: matchedPreset?.modelsUrl,
    customUserAgent: provider.meta?.customUserAgent ?? "",
    requestHeaders: provider.meta?.localProxyRequestOverrides?.headers,
  };
}

/** 和后端 `proxy::safeguards::classify` 的准入条件保持一致。 */
function classifierProviderIssue(
  provider: Provider,
): ClassifierProviderIssue | null {
  const config = providerFetchConfig(provider);
  const normalizedBaseUrl = config.baseUrl.toLowerCase();
  if (
    isOAuthProviderType(provider.meta?.providerType) ||
    MANAGED_OAUTH_URL_MARKERS.some((marker) =>
      normalizedBaseUrl.includes(marker),
    )
  ) {
    return "oauth";
  }
  if (providerRawApiFormat(provider) === "gemini_native") {
    return "apiFormat";
  }
  if (!config.baseUrl || !config.apiKey) {
    return "credentials";
  }
  return null;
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
  const [fetchedModels, setFetchedModels] = useState<FetchedModel[]>([]);
  const [isFetchingModels, setIsFetchingModels] = useState(false);
  const [saving, setSaving] = useState(false);
  const lastSyncedRef = useRef<string>("");
  const modelFetchRequestRef = useRef(0);
  const draftRef = useRef<Draft>(EMPTY_DRAFT);
  const persistQueueRef = useRef<Promise<void>>(Promise.resolve());
  const pendingSavesRef = useRef(0);

  const providers = providersData ? Object.values(providersData.providers) : [];
  const providersRef = useRef<Provider[]>(providers);
  providersRef.current = providers;
  const providerIssues = new Map(
    providers.map((provider) => [
      provider.id,
      classifierProviderIssue(provider),
    ]),
  );

  const applyDraft = useCallback((next: Draft) => {
    draftRef.current = next;
    setDraft(next);
  }, []);

  const patchDraft = (patch: Partial<Draft>) => {
    const next = { ...draftRef.current, ...patch };
    applyDraft(next);
    return next;
  };

  useEffect(() => {
    if (!settings) return;
    const providerList = providersData
      ? Object.values(providersData.providers)
      : [];
    const next = draftFromSettings(settings, providerList);
    const key = draftKey(next);
    if (key !== lastSyncedRef.current) {
      lastSyncedRef.current = key;
      applyDraft(next);
    }
  }, [settings, providersData, applyDraft]);

  const fetchProviderModels = useCallback(
    async (provider: Provider, apiFormat: ClassifierApiFormat) => {
      const config = providerFetchConfig(provider);
      const requestId = ++modelFetchRequestRef.current;
      if (!config.baseUrl || !config.apiKey) {
        setFetchedModels([]);
        setIsFetchingModels(false);
        showFetchModelsError(null, t, {
          hasApiKey: !!config.apiKey,
          hasBaseUrl: !!config.baseUrl,
        });
        return;
      }
      setIsFetchingModels(true);
      setFetchedModels([]);
      try {
        const models = await fetchModelsForConfig(
          config.baseUrl,
          config.apiKey,
          config.isFullUrl,
          config.modelsUrl,
          config.customUserAgent,
          {
            apiFormat: claudeModelFetchApiFormat(apiFormat, config.apiKeyField),
            requestHeaders: config.requestHeaders,
          },
        );
        if (modelFetchRequestRef.current !== requestId) return;
        setFetchedModels(models);
        if (models.length === 0) {
          toast.info(t("providerForm.fetchModelsEmpty"));
        }
      } catch (error) {
        if (modelFetchRequestRef.current !== requestId) return;
        setFetchedModels([]);
        showFetchModelsError(error, t);
      } finally {
        if (modelFetchRequestRef.current === requestId) {
          setIsFetchingModels(false);
        }
      }
    },
    [t],
  );

  const persist = (next: Draft) => {
    pendingSavesRef.current += 1;
    setSaving(true);
    const run = async () => {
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
                apiFormat: next.apiFormat,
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
        try {
          const reloaded = await settingsApi.get();
          applyDraft(draftFromSettings(reloaded, providersRef.current));
        } catch (reloadError) {
          console.error(
            "[SafeguardsClassifierPanel] Failed to reload settings",
            reloadError,
          );
        }
      } finally {
        try {
          await queryClient.invalidateQueries({ queryKey: ["settings"] });
        } finally {
          pendingSavesRef.current -= 1;
          if (pendingSavesRef.current === 0) setSaving(false);
        }
      }
    };
    // 串行执行读-改-写，避免 onBlur / 开关并发保存时后一次用旧快照覆盖前一次。
    const queued = persistQueueRef.current.then(run, run);
    persistQueueRef.current = queued;
    return queued;
  };

  const canPersist = (next: Draft) =>
    !next.enabled ||
    (next.providerId.trim() !== "" && next.model.trim() !== "");

  const apply = (patch: Partial<Draft>, saveNow = false) => {
    const next = patchDraft(patch);
    if (saveNow && canPersist(next)) void persist(next);
  };

  const applyOnBlur = (patch: Partial<Draft>) => {
    const next = patchDraft(patch);
    if (canPersist(next) && draftKey(next) !== lastSyncedRef.current) {
      void persist(next);
    }
  };

  const handleProviderChange = (providerId: string) => {
    const provider = providers.find((item) => item.id === providerId);
    if (!provider || classifierProviderIssue(provider)) return;
    const apiFormat = providerApiFormat(provider);
    patchDraft({ providerId, model: "", apiFormat });
    setFetchedModels([]);
    void fetchProviderModels(provider, apiFormat);
  };

  const handleApiFormatChange = (value: string) => {
    const apiFormat =
      normalizeClassifierApiFormat(value) ?? draftRef.current.apiFormat;
    const next = patchDraft({ apiFormat });
    const provider = providers.find((item) => item.id === next.providerId);
    const providerIssue = provider ? classifierProviderIssue(provider) : null;
    if (provider && !providerIssue) {
      void fetchProviderModels(provider, apiFormat);
    }
    if (canPersist(next) && !providerIssue) void persist(next);
  };

  const selectedProvider = providers.find(
    (item) => item.id === draft.providerId,
  );
  const selectedProviderIssue = selectedProvider
    ? (providerIssues.get(selectedProvider.id) ?? null)
    : null;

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
              value={draft.providerId || ""}
              disabled={!draft.enabled || saving}
              onValueChange={handleProviderChange}
            >
              <SelectTrigger id="safeguards-classifier-provider">
                <SelectValue
                  placeholder={t(
                    "settings.advanced.safeguards.providerPlaceholder",
                  )}
                />
              </SelectTrigger>
              <SelectContent>
                {providers.map((provider) => {
                  const issue = providerIssues.get(provider.id) ?? null;
                  return (
                    <SelectItem
                      key={provider.id}
                      value={provider.id}
                      disabled={issue !== null}
                    >
                      {issue
                        ? `${provider.name} · ${t(CLASSIFIER_PROVIDER_ISSUE_KEYS[issue])}`
                        : provider.name}
                    </SelectItem>
                  );
                })}
              </SelectContent>
            </Select>
            {selectedProviderIssue && (
              <p role="alert" className="text-xs text-danger-text">
                {t(CLASSIFIER_PROVIDER_ISSUE_KEYS[selectedProviderIssue])}
              </p>
            )}
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="safeguards-classifier-api-format">
              {t("settings.advanced.safeguards.apiFormat")}
            </Label>
            <Select
              value={draft.apiFormat}
              disabled={!draft.enabled || saving}
              onValueChange={handleApiFormatChange}
            >
              <SelectTrigger id="safeguards-classifier-api-format">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="anthropic">
                  {t("providerForm.apiFormatAnthropic")}
                </SelectItem>
                <SelectItem value="openai_chat">
                  {t("providerForm.apiFormatOpenAIChat")}
                </SelectItem>
                <SelectItem value="openai_responses">
                  {t("providerForm.apiFormatOpenAIResponses")}
                </SelectItem>
              </SelectContent>
            </Select>
          </div>
        </div>

        <div className="space-y-1.5">
          <Label htmlFor="safeguards-classifier-model">
            {t("settings.advanced.safeguards.model")}
          </Label>
          <ModelInputWithFetch
            id="safeguards-classifier-model"
            value={draft.model}
            disabled={!draft.enabled || saving}
            placeholder={t("settings.advanced.safeguards.modelPlaceholder")}
            fetchedModels={fetchedModels}
            isLoading={isFetchingModels}
            onFetch={
              selectedProvider && !selectedProviderIssue
                ? () =>
                    void fetchProviderModels(selectedProvider, draft.apiFormat)
                : undefined
            }
            onChange={(value) => patchDraft({ model: value })}
            onCommit={(value) => {
              const next = patchDraft({ model: value });
              if (
                canPersist(next) &&
                draftKey(next) !== lastSyncedRef.current
              ) {
                void persist(next);
              }
            }}
          />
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
                patchDraft({ timeoutSecs: event.target.value })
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
                patchDraft({ transcriptChars: event.target.value })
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
            onChange={(event) => patchDraft({ prompt: event.target.value })}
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
