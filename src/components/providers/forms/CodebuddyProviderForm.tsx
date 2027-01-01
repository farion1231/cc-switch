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
import { useTypedModelId } from "@/hooks/useTypedModelId";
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
  CODEBUDDY_OFFICIAL_AUTH_PROVIDER,
  CODEBUDDY_OFFICIAL_ID_PREFIX,
  codebuddyProviderPresets,
  type CodebuddyModelConfig,
} from "@/config/codebuddyProviderPresets";
import { resolveManagedAccountId } from "@/lib/authBinding";
import { withProviderProxy } from "@/lib/proxyUrl";
import { generateUUID } from "@/utils/uuid";
import { codebuddyPresetModelSources } from "@/config/presetModelMetadata";
import { BasicFormFields, REQUIRED_LABEL } from "./BasicFormFields";
import { ProviderProxyField } from "./ProviderProxyField";
import { useFormIssues } from "./hooks";
import {
  NAME_FIELD,
  type FormIssue,
  isHttpUrlOrTemplate,
  nameIssues,
  urlIssues,
} from "./helpers/formIssues";
import {
  ApiKeySection,
  EndpointField,
  ModelDropdown,
  OfficialAccountAddForm,
  OfficialAccountManagedInfo,
  useOfficialAccountAddStep,
  FieldError,
  fieldErrorProps,
} from "./shared";
import {
  fillCodebuddyModel,
  metadataFilledAnything,
} from "./modelMetadataFill";
import { ProviderPresetSelector } from "./ProviderPresetSelector";
import type { ProviderFormProps } from "./ProviderForm";

const PRESET_ENTRIES = codebuddyProviderPresets.map((preset, index) => ({
  id: String(index),
  preset,
}));

const EMPTY_CONFIG: CodebuddyModelConfig = {
  vendor: "",
  url: "",
  apiKey: "",
  supportsToolCall: true,
};

const isModelConfig = (value: unknown): value is CodebuddyModelConfig =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** `id` lives in the provider key; strip it from the editable JSON. */
const withoutId = (config: Record<string, unknown>): CodebuddyModelConfig => {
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

/**
 * Where `GET /models` lives for a CodeBuddy `url`, which is the full OpenAI Chat
 * Completions path: strip `/chat/completions`, or treat a non-standard path as a
 * full URL.
 */
export const codebuddyModelsBase = (
  url: string,
): { baseUrl: string; isFullUrl: boolean } => {
  const trimmed = url.trim().replace(/\/+$/, "");
  const stripped = trimmed.replace(/\/chat\/completions$/, "");
  return stripped === trimmed
    ? { baseUrl: trimmed, isFullUrl: true }
    : { baseUrl: stripped, isFullUrl: false };
};

export function CodebuddyProviderForm({
  providerId,
  initialData,
  onSubmit,
  onCancel,
  submitLabel,
  showButtons = true,
  onSubmittingChange,
  onAccountLoginChange,
  onManageAuthAccounts,
}: ProviderFormProps) {
  const { t } = useTranslation();
  const isDarkMode = useDarkMode();
  const [config, setConfig] = useState<CodebuddyModelConfig>(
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
      : codebuddyProviderPresets[Number(presetId)];
  const category = initialData?.category ?? preset?.category ?? "custom";
  // 「CodeBuddy 官方登录」卡：不填模型，只绑定授权中心里的一个账号
  const isOfficial = category === "official";
  const [officialAccountId, setOfficialAccountId] = useState<string | null>(
    () =>
      resolveManagedAccountId(
        initialData?.meta,
        CODEBUDDY_OFFICIAL_AUTH_PROVIDER,
      ),
  );
  const isEdit = Boolean(initialData);
  const isOfficialAccountAdd = !isEdit && isOfficial;
  const { showOfficialAccountAdd } = useOfficialAccountAddStep(
    isOfficialAccountAdd,
    onAccountLoginChange,
  );
  const [proxyUrl, setProxyUrl] = useState(initialData?.meta?.proxyUrl ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  // The key is the model `id` in models.json and the value of `/model`, so it
  // is fixed once the model exists.
  const [modelId, setModelId] = useState(providerId ?? "");
  const { data: existing } = useProvidersQuery("codebuddy");
  const trimmedId = modelId.trim();
  const keyTaken =
    !isEdit &&
    Object.prototype.hasOwnProperty.call(existing?.providers ?? {}, trimmedId);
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
  const modelIdIssues = (): FormIssue[] => {
    const field = "codebuddy-model-id";
    if (!trimmedId)
      return [{ field, message: t("providerForm.validation.modelIdRequired") }];
    if (keyTaken)
      return [{ field, message: t("codebuddy.modelIdDuplicate"), live: true }];
    return trimmedId === modelId
      ? []
      : [{ field, message: t("codebuddy.modelIdInvalid"), live: true }];
  };
  const issues: FormIssue[] = isOfficial
    ? nameIssues(t, name)
    : !jsonValid
      ? [
          {
            field: "codebuddy-settings-config",
            message: t("providerForm.configJsonError"),
            live: true,
          },
        ]
      : [
          ...nameIssues(t, name),
          ...urlIssues(t, "codebuddy-url", url, isHttpUrlOrTemplate),
          ...(isEdit ? [] : modelIdIssues()),
        ];
  const { errorFor, blockSave } = useFormIssues(issues, presetId);
  const modelIdError = errorFor("codebuddy-model-id");

  const configRef = useLatestRef(config);
  const modelIdRef = useLatestRef(trimmedId);
  const update = (next: CodebuddyModelConfig) => {
    configRef.current = next;
    setConfig(next);
    setJsonText(JSON.stringify(next, null, 2));
    setJsonValid(true);
  };
  const setField = (key: keyof CodebuddyModelConfig, value: unknown) => {
    const next = { ...configRef.current };
    if (value === undefined || value === "") delete next[key];
    else next[key] = value;
    update(next);
  };

  const choosePreset = (id: string) => {
    setPresetId(id);
    const selected =
      id === "custom" ? undefined : codebuddyProviderPresets[Number(id)];
    const next = selected?.settingsConfig ?? EMPTY_CONFIG;
    update({ ...next });
    setModelId(selected?.providerKey ?? "");
    setOfficialAccountId(null);
    setProxyUrl("");
    form.reset({
      // 官方登录卡在新增步走授权中心统一管理
      name:
        selected?.category === "official"
          ? ""
          : (selected?.settingsConfig.name ?? selected?.name ?? ""),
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
  const api = config.api ?? "";
  useEffect(() => {
    setFetchedModels((prev) => (prev.length === 0 ? prev : []));
    setIsFetchingModels(false);
    return () => {
      // 地址、Key、接口类型或预设变了，已获取的列表和在途请求的结果都不再适用。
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
    const { baseUrl, isFullUrl } = codebuddyModelsBase(endpoint);
    const generation = ++fetchGeneration.current;
    setFetchedModels([]);
    setIsFetchingModels(true);
    fetchModelsForConfig(baseUrl, key, isFullUrl, undefined, undefined, {
      proxyUrl: proxyUrl.trim() || undefined,
    })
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
        console.warn("[ModelFetch] Failed:", err);
        showFetchModelsError(err, t);
      })
      .finally(() => {
        if (generation === fetchGeneration.current) setIsFetchingModels(false);
      });
  }, [url, apiKey, proxyUrl, t]);

  const typedModelId = useTypedModelId();
  const fillModelMetadata = useModelMetadataFill({
    baseUrl: url,
    presets: codebuddyPresetModelSources,
    prefetch: fetchedModels.length > 0,
  });
  const fillModelMetadataFor = (id: string) =>
    // 补全可能晚到：确认模型 ID 仍是这个再补。
    fillModelMetadata(id, (metadata) => {
      if (modelIdRef.current !== id) return false;
      const current = configRef.current;
      const filled = fillCodebuddyModel(current, metadata);
      if (!metadataFilledAnything(current, filled)) return false;
      update(filled);
      return true;
    });
  const selectFetchedModel = (id: string) => {
    setModelId(id);
    modelIdRef.current = id;
    fillModelMetadataFor(id);
  };
  const [expanded, setExpanded] = useState(false);

  const presetSelector = !initialData && (
    <ProviderPresetSelector
      selectedPresetId={presetId}
      presetEntries={PRESET_ENTRIES}
      onPresetChange={choosePreset}
    />
  );

  if (isOfficialAccountAdd) {
    return (
      <OfficialAccountAddForm
        form={form}
        presetSelector={presetSelector}
        showPanel={showOfficialAccountAdd}
        authProvider={CODEBUDDY_OFFICIAL_AUTH_PROVIDER}
        onManageAuthAccounts={onManageAuthAccounts}
      />
    );
  }

  return (
    <Form {...form}>
      <form
        id="provider-form"
        className="space-y-6"
        onSubmit={form.handleSubmit(async (identity) => {
          if (busy || blockSave()) return;
          setBusy(true);
          onSubmittingChange?.(true);
          setError("");
          try {
            if (isOfficial) {
              const meta = { ...(initialData?.meta ?? {}) };
              delete meta.proxyUrl;
              if (officialAccountId) {
                meta.authBinding = {
                  source: "managed_account",
                  authProvider: CODEBUDDY_OFFICIAL_AUTH_PROVIDER,
                  accountId: officialAccountId,
                };
              } else {
                delete meta.authBinding;
              }
              await onSubmit({
                ...identity,
                name: identity.name.trim(),
                icon: identity.icon || "codebuddy",
                meta,
                providerKey: isEdit
                  ? providerId
                  : `${CODEBUDDY_OFFICIAL_ID_PREFIX}${generateUUID()}`,
                presetCategory: "official",
                settingsConfig: "{}",
              });
              return;
            }
            const settings: CodebuddyModelConfig = {
              ...config,
              name: identity.name.trim(),
            };
            // 已有条目的 `api` 字段不在表单里编辑，原样保留。
            for (const key of ["vendor", "apiKey"] as const) {
              if (typeof settings[key] === "string" && !settings[key]?.trim())
                delete settings[key];
            }
            settings.url = url.trim();
            await onSubmit({
              ...identity,
              name: identity.name.trim(),
              meta: withProviderProxy(initialData?.meta, proxyUrl),
              providerKey: isEdit ? providerId : trimmedId,
              presetCategory: category,
              settingsConfig: JSON.stringify(settings),
            });
          } catch (error) {
            setError(String(error));
          } finally {
            setBusy(false);
            onSubmittingChange?.(false);
          }
        })}
      >
        {presetSelector}
        {error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )}
        {isOfficial ? (
          <fieldset
            disabled={busy}
            className="min-w-0 space-y-6 border-0 p-0 disabled:opacity-50"
          >
            <BasicFormFields form={form} nameError={errorFor(NAME_FIELD)} />
            <OfficialAccountManagedInfo
              authProvider={CODEBUDDY_OFFICIAL_AUTH_PROVIDER}
              accountId={officialAccountId}
              onManageAuthAccounts={onManageAuthAccounts}
              onBind={
                initialData &&
                !resolveManagedAccountId(
                  initialData.meta,
                  CODEBUDDY_OFFICIAL_AUTH_PROVIDER,
                )?.trim()
                  ? setOfficialAccountId
                  : undefined
              }
            />
          </fieldset>
        ) : (
          <>
            <fieldset
              disabled={busy || !jsonValid}
              className="min-w-0 space-y-6 border-0 p-0 disabled:opacity-50"
            >
              <BasicFormFields form={form} nameError={errorFor(NAME_FIELD)} />
              <ApiKeySection
                id="codebuddy-api-key"
                value={apiKey}
                onChange={(value) => setField("apiKey", value)}
                category={category}
                shouldShowLink={Boolean(preset?.apiKeyUrl)}
                websiteUrl={preset?.apiKeyUrl ?? ""}
                isPartner={preset?.isPartner}
                partnerPromotionKey={preset?.partnerPromotionKey}
                placeholder={{
                  official: t("codebuddy.apiKeyPlaceholder"),
                  thirdParty: t("codebuddy.apiKeyPlaceholder"),
                }}
              />
              <EndpointField
                id="codebuddy-url"
                label={t("providerForm.apiEndpoint")}
                value={url}
                onChange={(value) => setField("url", value)}
                placeholder="https://api.example.com/v1/chat/completions"
                help={t("codebuddy.urlHint")}
                error={errorFor("codebuddy-url")}
              />
              <ProviderProxyField
                id="codebuddy-provider-proxy-url"
                value={proxyUrl}
                onChange={setProxyUrl}
                directOnly
              />
              <div className="space-y-2">
                <Label htmlFor="codebuddy-vendor">
                  {t("codebuddy.vendor")}
                </Label>
                <Input
                  id="codebuddy-vendor"
                  value={config.vendor ?? ""}
                  onChange={(event) => setField("vendor", event.target.value)}
                  placeholder="OpenAI"
                  autoComplete="off"
                />
              </div>
              {/* 一张卡片就是 models.json 里的一条模型，所以只有固定的一行。 */}
              <div className="space-y-3 border-l border-border pl-3">
                <div className="flex items-center justify-between">
                  <div className="flex items-center gap-1">
                    <FormLabel>{t("opencode.models")}</FormLabel>
                    <HelpTip title={t("opencode.models")}>
                      {t("codebuddy.modelsHint")}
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
                          id="codebuddy-model-id"
                          value={modelId}
                          onChange={(event) => setModelId(event.target.value)}
                          {...typedModelId((id) =>
                            fillModelMetadataFor(id.trim()),
                          )}
                          disabled={isEdit}
                          placeholder="deepseek-flash"
                          aria-label={t("opencode.modelId")}
                          aria-required
                          {...fieldErrorProps(
                            "codebuddy-model-id",
                            modelIdError,
                          )}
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
                      {/* models.json 的 name 同时是卡片名称，和上方「供应商名称」是同一个值。 */}
                      <Input
                        id="codebuddy-model-name"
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
                      {/* 一张卡片就是一个模型，不能删；留出和 Kimi 删除列同宽的位置让两列对齐。 */}
                      <span aria-hidden="true" className="h-9 w-9 shrink-0" />
                    </div>
                    <FieldError
                      field="codebuddy-model-id"
                      message={modelIdError}
                      className="ml-11"
                    />
                    {expanded && (
                      <div className="ml-9 grid gap-3 border-l-2 border-muted pl-4 sm:grid-cols-2">
                        <div className="flex min-h-9 flex-wrap items-center gap-x-8 gap-y-2 sm:col-span-2">
                          {CAPABILITIES.map(([key, label]) => (
                            <div
                              key={key}
                              className="flex items-center gap-2.5"
                            >
                              <Label
                                htmlFor={`codebuddy-${key}`}
                                className="cursor-pointer"
                              >
                                {t(label)}
                              </Label>
                              <Switch
                                id={`codebuddy-${key}`}
                                checked={config[key] === true}
                                onCheckedChange={(checked) =>
                                  setField(key, checked ? true : undefined)
                                }
                              />
                            </div>
                          ))}
                        </div>
                        {(["maxInputTokens", "maxOutputTokens"] as const).map(
                          (key) => (
                            <div key={key} className="space-y-2">
                              <Label htmlFor={`codebuddy-${key}`}>
                                {t(`codebuddy.${key}`)}
                              </Label>
                              <Input
                                id={`codebuddy-${key}`}
                                type="number"
                                min={1}
                                step={1}
                                value={
                                  config[key] === undefined
                                    ? ""
                                    : String(config[key])
                                }
                                onChange={(event) =>
                                  setField(
                                    key,
                                    toPositiveInt(event.target.value),
                                  )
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
              <div className="flex items-center gap-1">
                <Label htmlFor="codebuddy-settings-config">
                  {t("provider.configJson")}
                </Label>
                <HelpTip title={t("provider.configJson")}>
                  {t("codebuddy.jsonHint")}
                </HelpTip>
              </div>
              <JsonEditor
                id="codebuddy-settings-config"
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
              <FieldError
                field="codebuddy-settings-config"
                message={errorFor("codebuddy-settings-config")}
              />
            </div>
          </>
        )}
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
            <Button type="submit" disabled={busy}>
              {submitLabel}
            </Button>
          </div>
        )}
      </form>
    </Form>
  );
}
