import { useCallback, useEffect, useRef, useState } from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { ChevronRight, Download, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Form, FormLabel } from "@/components/ui/form";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { HelpTip } from "@/components/ui/help-tip";
import JsonEditor from "@/components/JsonEditor";
import { useDarkMode } from "@/hooks/useDarkMode";
import { useLatestRef } from "@/hooks/useLatestRef";
import { useModelMetadataFill } from "@/hooks/useModelMetadataFill";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import {
  fetchModelsForConfig,
  showFetchModelsError,
  type FetchedModel,
} from "@/lib/api/model-fetch";
import { useProvidersQuery } from "@/lib/query/queries";
import type { ProviderFormData } from "@/lib/schemas/provider";
import {
  traeProviderPresets,
  type TraeModelConfig,
} from "@/config/traeProviderPresets";
import { traePresetModelSources } from "@/config/presetModelMetadata";
import { BasicFormFields, REQUIRED_LABEL } from "./BasicFormFields";
import { ApiKeySection, EndpointField, ModelDropdown } from "./shared";
import { fillTraeModel, metadataFilledAnything } from "./modelMetadataFill";
import { ProviderPresetSelector } from "./ProviderPresetSelector";
import type { ProviderFormProps } from "./ProviderForm";

const PRESET_ENTRIES = traeProviderPresets.map((preset, index) => ({
  id: String(index),
  preset,
}));

const EMPTY_CONFIG: TraeModelConfig = {
  vendor: "",
  url: "",
  apiKey: "",
  supportsToolCall: true,
};

const isValidUrl = (value: string) => {
  const trimmed = value.trim();
  if (trimmed.includes("${")) return true;
  try {
    const url = new URL(trimmed);
    return (
      (url.protocol === "http:" || url.protocol === "https:") && !!url.host
    );
  } catch {
    return false;
  }
};

const isModelConfig = (value: unknown): value is TraeModelConfig =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** `id` lives in the provider key; strip it from the editable JSON. */
const withoutId = (config: Record<string, unknown>): TraeModelConfig => {
  const { id: _id, ...rest } = config;
  return rest;
};

const toPositiveInt = (value: string): number | undefined => {
  const parsed = Number.parseInt(value, 10);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : undefined;
};

const CAPABILITIES = [
  ["supportsToolCall", "kimi.capabilities.tool_use"],
  ["supportsImages", "kimi.capabilities.image_in"],
  ["supportsReasoning", "kimi.capabilities.thinking"],
] as const;

export const traeModelsBase = (
  url: string,
): { baseUrl: string; isFullUrl: boolean } => {
  const trimmed = url.trim().replace(/\/+$/, "");
  const stripped = trimmed.replace(/\/chat\/completions$/, "");
  return stripped === trimmed
    ? { baseUrl: trimmed, isFullUrl: true }
    : { baseUrl: stripped, isFullUrl: false };
};

export function TraeProviderForm({
  providerId,
  initialData,
  onSubmit,
  onCancel,
  submitLabel,
  showButtons = true,
  onSubmittingChange,
  onSubmitReadyChange,
}: ProviderFormProps) {
  const { t } = useTranslation();
  const isDarkMode = useDarkMode();
  const [config, setConfig] = useState<TraeModelConfig>(
    initialData?.settingsConfig
      ? withoutId(initialData.settingsConfig)
      : EMPTY_CONFIG,
  );
  const [jsonText, setJsonText] = useState(JSON.stringify(config, null, 2));
  const [jsonValid, setJsonValid] = useState(true);
  const [presetId, setPresetId] = useState("custom");
  const preset =
    presetId === "custom"
      ? undefined
      : traeProviderPresets[Number(presetId)];
  const category = initialData?.category ?? preset?.category ?? "custom";
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const isEdit = Boolean(initialData);
  const [modelId, setModelId] = useState(providerId ?? "");
  const { data: existing } = useProvidersQuery("trae");
  const trimmedId = modelId.trim();
  const keyTaken =
    !isEdit &&
    Object.prototype.hasOwnProperty.call(existing?.providers ?? {}, trimmedId);
  const keyInvalid = !isEdit && modelId !== "" && trimmedId !== modelId;
  const form = useForm<ProviderFormData>({
    defaultValues: {
      name: initialData?.name ?? "",
      notes: initialData?.notes ?? "",
      websiteUrl: initialData?.websiteUrl ?? "",
      icon: initialData?.icon ?? "",
      iconColor: initialData?.iconColor ?? "",
      settingsConfig: jsonText,
    },
  });
  const name = form.watch("name");
  const url = config.url ?? "";
  const urlInvalid = url.trim() !== "" && !isValidUrl(url);
  const ready = Boolean(
    jsonValid &&
      name.trim() &&
      (isEdit || (trimmedId && !keyInvalid && !keyTaken)) &&
      url.trim() &&
      !urlInvalid,
  );

  useEffect(() => {
    onSubmitReadyChange?.(ready);
  }, [ready, onSubmitReadyChange]);

  const configRef = useLatestRef(config);
  const modelIdRef = useLatestRef(trimmedId);
  const update = (next: TraeModelConfig) => {
    configRef.current = next;
    setConfig(next);
    setJsonText(JSON.stringify(next, null, 2));
    setJsonValid(true);
  };
  const setField = (key: keyof TraeModelConfig, value: unknown) => {
    const next = { ...configRef.current };
    if (value === undefined || value === "") delete next[key];
    else next[key] = value;
    update(next);
  };

  const choosePreset = (id: string) => {
    setPresetId(id);
    const selected =
      id === "custom" ? undefined : traeProviderPresets[Number(id)];
    const next = selected?.settingsConfig ?? EMPTY_CONFIG;
    update({ ...next });
    setModelId(selected?.providerKey ?? "");
    form.reset({
      name: selected?.settingsConfig.name ?? selected?.name ?? "",
      notes: "",
      websiteUrl: selected?.websiteUrl ?? "",
      icon: selected?.icon ?? "",
      iconColor: selected?.iconColor ?? "",
      settingsConfig: JSON.stringify(next),
    });
  };

  const [fetchedModels, setFetchedModels] = useState<FetchedModel[]>([]);
  const [isFetchingModels, setIsFetchingModels] = useState(false);
  const fetchGeneration = useRef(0);
  const apiKey = config.apiKey ?? "";
  const api = (config as { api?: string }).api ?? "";
  useEffect(() => {
    setFetchedModels((prev) => (prev.length === 0 ? prev : []));
    setIsFetchingModels(false);
    return () => {
      fetchGeneration.current += 1;
    };
  }, [url, apiKey, api, presetId]);
  const handleFetchModels = useCallback(() => {
    const endpoint = url.trim();
    const key = apiKey.trim();
    if (!endpoint || !key) {
      showFetchModelsError(null, t, {
        hasApiKey: Boolean(key),
        hasBaseUrl: Boolean(endpoint),
      });
      return;
    }
    const { baseUrl, isFullUrl } = traeModelsBase(endpoint);
    const generation = ++fetchGeneration.current;
    setFetchedModels([]);
    setIsFetchingModels(true);
    fetchModelsForConfig(baseUrl, key, isFullUrl)
      .then((models) => {
        if (generation !== fetchGeneration.current) return;
        setFetchedModels(models);
        if (models.length === 0) {
          toast.info(t("providerForm.fetchModelsEmpty"));
        } else {
          toast.success(
            t("providerForm.fetchModelsSuccess", { count: models.length }),
          );
        }
      })
      .catch((err) => {
        if (generation !== fetchGeneration.current) return;
        console.warn("[TraeModelFetch] Failed:", err);
        showFetchModelsError(err, t);
      })
      .finally(() => {
        if (generation === fetchGeneration.current)
          setIsFetchingModels(false);
      });
  }, [url, apiKey, t]);

  const fillModelMetadata = useModelMetadataFill({
    baseUrl: url,
    presets: traePresetModelSources,
    prefetch: fetchedModels.length > 0,
  });
  const selectFetchedModel = (id: string) => {
    setModelId(id);
    modelIdRef.current = id;
    fillModelMetadata(id, (metadata) => {
      if (modelIdRef.current !== id) return false;
      const current = configRef.current;
      const filled = fillTraeModel(current, metadata);
      if (!metadataFilledAnything(current, filled)) return false;
      update(filled);
      return true;
    });
  };
  const [expanded, setExpanded] = useState(false);

  return (
    <Form {...form}>
      <form
        id="provider-form"
        className="space-y-6"
        onSubmit={form.handleSubmit(async (identity) => {
          if (!ready || busy) return;
          setBusy(true);
          onSubmittingChange?.(true);
          setError("");
          try {
            const settings: TraeModelConfig = {
              ...config,
              name: identity.name.trim(),
            };
            for (const key of ["vendor", "apiKey"] as const) {
              if (typeof settings[key] === "string" && !settings[key]?.trim())
                delete settings[key];
            }
            settings.url = url.trim();
            await onSubmit({
              ...identity,
              name: identity.name.trim(),
              meta: initialData?.meta,
              providerKey: isEdit ? providerId : trimmedId,
              presetCategory: category,
              settingsConfig: JSON.stringify(settings),
            });
          } catch (e) {
            setError(String(e));
          } finally {
            setBusy(false);
            onSubmittingChange?.(false);
          }
        })}
      >
        {!initialData && (
          <ProviderPresetSelector
            selectedPresetId={presetId}
            presetEntries={PRESET_ENTRIES}
            presetCategoryLabels={{
              custom: t("providerPreset.custom"),
              official: t("providerForm.categoryOfficial"),
              cn_official: t("providerForm.categoryCnOfficial"),
              aggregator: t("providerForm.categoryAggregation"),
              third_party: t("providerForm.categoryThirdParty"),
            }}
            onPresetChange={choosePreset}
            category={category}
          />
        )}
        {error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )}
        <fieldset
          disabled={busy || !jsonValid}
          className="min-w-0 space-y-6 border-0 p-0 disabled:opacity-50"
        >
          <BasicFormFields form={form} />
          <ApiKeySection
            id="trae-api-key"
            value={apiKey}
            onChange={(value) => setField("apiKey", value)}
            category={category}
            shouldShowLink={Boolean(preset?.apiKeyUrl)}
            websiteUrl={preset?.apiKeyUrl ?? ""}
            isPartner={preset?.isPartner}
            partnerPromotionKey={preset?.partnerPromotionKey}
            placeholder={{
              official: t("trae.apiKeyPlaceholder"),
              thirdParty: t("trae.apiKeyPlaceholder"),
            }}
          />
          <div className="space-y-2">
            <EndpointField
              id="trae-url"
              label={t("providerForm.apiEndpoint")}
              value={url}
              onChange={(value) => setField("url", value)}
              placeholder="https://api.example.com/v1/chat/completions"
              hint={urlInvalid ? undefined : t("trae.urlHint")}
            />
            {urlInvalid && (
              <p className="text-xs text-destructive">
                {t("trae.urlInvalid")}
              </p>
            )}
          </div>
          <div className="space-y-2">
            <Label htmlFor="trae-vendor">{t("trae.vendor")}</Label>
            <Input
              id="trae-vendor"
              value={config.vendor ?? ""}
              onChange={(event) => setField("vendor", event.target.value)}
              placeholder="OpenAI"
              autoComplete="off"
            />
          </div>
          <div className="space-y-3 border-l border-border pl-3">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-1">
                <FormLabel>{t("opencode.models")}</FormLabel>
                <HelpTip title={t("opencode.models")}>
                  {t("trae.modelsHint")}
                </HelpTip>
              </div>
              {!isEdit && (
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={handleFetchModels}
                  disabled={isFetchingModels}
                  className="h-7 gap-1"
                >
                  {isFetchingModels ? (
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  ) : (
                    <Download className="h-3.5 w-3.5" />
                  )}
                  {t("providerForm.fetchModels")}
                </Button>
              )}
            </div>
            <div className="space-y-2">
              <div className="mb-1 flex items-center gap-2 px-1 text-xs text-fg-2">
                <span className="w-9" />
                <span className={cn("flex-1", REQUIRED_LABEL)}>
                  {t("opencode.modelId")}
                </span>
                <span className="flex-1">{t("opencode.modelName")}</span>
                <span className="w-9" />
              </div>
              <div className="space-y-2">
                <div className="flex items-center gap-2">
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    onClick={() => setExpanded((open) => !open)}
                    aria-label={t("opencode.toggleModelDetails")}
                    aria-expanded={expanded}
                    className="h-9 w-9 shrink-0"
                  >
                    <ChevronRight
                      className={cn(
                        "h-4 w-4 transition-transform motion-reduce:transition-none",
                        expanded && "rotate-90",
                      )}
                    />
                  </Button>
                  <div className="flex min-w-0 flex-1 gap-1">
                    <Input
                      id="trae-model-id"
                      value={modelId}
                      onChange={(event) => setModelId(event.target.value)}
                      disabled={isEdit}
                      placeholder="deepseek-chat"
                      aria-label={t("opencode.modelId")}
                      aria-invalid={keyTaken || keyInvalid}
                      autoComplete="off"
                      className="min-w-0 flex-1"
                    />
                    {!isEdit && fetchedModels.length > 0 && (
                      <ModelDropdown
                        models={fetchedModels}
                        onSelect={selectFetchedModel}
                      />
                    )}
                  </div>
                  <Input
                    id="trae-model-name"
                    value={name}
                    onChange={(event) =>
                      form.setValue("name", event.target.value, {
                        shouldDirty: true,
                      })
                    }
                    placeholder={t("opencode.modelName")}
                    aria-label={t("opencode.modelName")}
                    autoComplete="off"
                    className="min-w-0 flex-1"
                  />
                  <span aria-hidden="true" className="h-9 w-9 shrink-0" />
                </div>
                {(keyTaken || keyInvalid) && (
                  <p className="ml-11 text-xs text-destructive">
                    {keyTaken
                      ? t("trae.modelIdDuplicate")
                      : t("trae.modelIdInvalid")}
                  </p>
                )}
                {expanded && (
                  <div className="ml-9 grid gap-3 border-l-2 border-muted pl-4 sm:grid-cols-2">
                    <div className="flex min-h-9 flex-wrap items-center gap-x-8 gap-y-2 sm:col-span-2">
                      {CAPABILITIES.map(([key, label]) => (
                        <div key={key} className="flex items-center gap-2.5">
                          <Label
                            htmlFor={`trae-${key}`}
                            className="cursor-pointer"
                          >
                            {t(label)}
                          </Label>
                          <Switch
                            id={`trae-${key}`}
                            checked={config[key as keyof TraeModelConfig] === true}
                            onCheckedChange={(checked) =>
                              setField(
                                key as keyof TraeModelConfig,
                                checked ? true : undefined,
                              )
                            }
                          />
                        </div>
                      ))}
                    </div>
                    {(["maxInputTokens", "maxOutputTokens"] as const).map(
                      (key) => (
                        <div key={key} className="space-y-2">
                          <Label htmlFor={`trae-${key}`}>{t(`trae.${key}`)}</Label>
                          <Input
                            id={`trae-${key}`}
                            type="number"
                            min={1}
                            step={1}
                            value={
                              config[key] === undefined
                                ? ""
                                : String(config[key])
                            }
                            onChange={(event) =>
                              setField(key, toPositiveInt(event.target.value))
                            }
                            autoComplete="off"
                          />
                        </div>
                      ),
                    )}
                  </div>
                )}
              </div>
            </div>
          </div>
        </fieldset>
        <div className="space-y-2">
          <Label htmlFor="trae-settings-config">
            {t("provider.configJson")}
          </Label>
          <JsonEditor
            id="trae-settings-config"
            ariaLabel={t("provider.configJson")}
            value={jsonText}
            darkMode={isDarkMode}
            language="json"
            showValidation
            height={Math.max(1, jsonText.split("\n").length) * 20 + 20}
            onChange={(text) => {
              setJsonText(text);
              try {
                const parsed: unknown = JSON.parse(text);
                if (!isModelConfig(parsed))
                  throw new Error("not an object");
                setConfig(withoutId(parsed));
                setJsonValid(true);
              } catch {
                setJsonValid(false);
              }
            }}
          />
          <p className="text-xs text-fg-2">{t("trae.jsonHint")}</p>
        </div>
        {showButtons && (
          <div className="flex justify-end gap-2">
            <Button
              type="button"
              variant="outline"
              onClick={onCancel}
              disabled={busy}
            >
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={busy || !ready}>
              {submitLabel}
            </Button>
          </div>
        )}
      </form>
    </Form>
  );
}
