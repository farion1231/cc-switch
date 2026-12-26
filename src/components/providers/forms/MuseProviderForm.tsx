import { useEffect, useMemo, useRef, useState } from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Form, FormLabel } from "@/components/ui/form";
import { Label } from "@/components/ui/label";
import JsonEditor from "@/components/JsonEditor";
import { useDarkMode } from "@/hooks/useDarkMode";
import type { ProviderFormData } from "@/lib/schemas/provider";
import { toast } from "@/lib/toast";
import type { EndpointCandidate, ProviderMeta } from "@/types";
import { BasicFormFields } from "./BasicFormFields";
import EndpointSpeedTest from "./EndpointSpeedTest";
import { ProviderPresetSelector } from "./ProviderPresetSelector";
import { museProviderPresets } from "@/config/museProviderPresets";
import {
  fetchModelsForConfig,
  showFetchModelsError,
  type FetchedModel,
} from "@/lib/api/model-fetch";
import { useApiKeyLink, useFormIssues, useSoftSaveConfirm } from "./hooks";
import { useDraftEditorProjection } from "./hooks/useDraftEditorProjection";
import { HelpTip } from "@/components/ui/help-tip";
import {
  NAME_FIELD,
  type FormIssue,
  nameIssues,
  urlIssues,
} from "./helpers/formIssues";
import {
  MUSE_CUSTOM_CONFIG,
  composeMuseConfig,
  museKeyOptional,
  parseMuseFields,
  syncMuseCatalog,
  type MuseFields,
  type MuseSettingsConfig,
} from "./helpers/museFormUtils";
import {
  ApiKeySection,
  EndpointField,
  FieldError,
  ModelInputWithFetch,
} from "./shared";
import type { ProviderFormProps } from "./ProviderForm";

const FIELD_IDS = {
  apiKey: "apiKey",
  baseUrl: "baseUrl",
  model: "muse-model",
  config: "muse-settings-config",
} as const;

const presetEntries = museProviderPresets.map((preset, index) => ({
  id: String(index),
  preset,
}));

const stringify = (config: MuseSettingsConfig) =>
  JSON.stringify(config, null, 2);

const parseConfig = (text: string): MuseSettingsConfig | null => {
  try {
    const value: unknown = JSON.parse(text);
    return value && typeof value === "object" && !Array.isArray(value)
      ? (value as MuseSettingsConfig)
      : null;
  } catch {
    return null;
  }
};

/**
 * Muse Code 供应商表单，布局和其他应用一致：预设、名称、API Key、请求地址、模型、配置。
 * 官方卡不写端点，用 Muse 自己的登录；其余写进 `settings.json` 的 `endpoint_transport`。
 */
export function MuseProviderForm({
  providerId,
  initialData,
  onSubmit,
  onCancel,
  submitLabel,
  showButtons = true,
  onSubmittingChange,
  onEditorBaseChange,
}: ProviderFormProps) {
  const { t } = useTranslation();
  const isDarkMode = useDarkMode();
  const [config, setConfig] = useState<MuseSettingsConfig>(
    (initialData?.settingsConfig as MuseSettingsConfig | undefined) ??
      MUSE_CUSTOM_CONFIG,
  );
  /** 快捷字段叠加在它上面：加载、选预设或手改 JSON 得到的那份 */
  const base = useRef(config);
  const [fields, setFields] = useState<MuseFields>(() =>
    parseMuseFields(config),
  );
  const [jsonText, setJsonText] = useState(() => stringify(config));
  const [jsonValid, setJsonValid] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [presetId, setPresetId] = useState("custom");
  const [fetchedModels, setFetchedModels] = useState<FetchedModel[]>([]);
  const [isFetchingModels, setIsFetchingModels] = useState(false);
  const fetchGeneration = useRef(0);
  const [isEndpointModalOpen, setIsEndpointModalOpen] = useState(false);
  const [customEndpoints, setCustomEndpoints] = useState<string[]>([]);
  const [endpointAutoSelect, setEndpointAutoSelect] = useState(
    initialData?.meta?.endpointAutoSelect ?? true,
  );

  const preset =
    presetId === "custom" ? undefined : museProviderPresets[Number(presetId)];
  const category = initialData?.category ?? preset?.category ?? "custom";
  const isOfficial = category === "official";

  const speedTestEndpoints = useMemo<EndpointCandidate[]>(
    () => (preset?.endpointCandidates ?? []).map((url) => ({ url })),
    [preset],
  );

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
  const websiteUrl = form.watch("websiteUrl") ?? "";
  const { shouldShowApiKeyLink, websiteUrl: keyUrl } = useApiKeyLink({
    appId: "muse",
    category,
    selectedPresetId: presetId,
    presetEntries,
    formWebsiteUrl: websiteUrl,
    formBaseUrl: fields.baseUrl,
  });
  const { confirmSave, dialog: softConfirmDialog } = useSoftSaveConfirm();

  const issues: FormIssue[] = !jsonValid
    ? [
        {
          field: FIELD_IDS.config,
          message: t("providerForm.configJsonError"),
          live: true,
        },
      ]
    : [
        ...nameIssues(t, name),
        // 没有地址写不出端点，拦下；没填 Key 和其他应用一样只问一句
        ...(isOfficial ? [] : urlIssues(t, FIELD_IDS.baseUrl, fields.baseUrl)),
      ];
  const { errorFor, blockSave } = useFormIssues(issues, presetId);

  const resetModels = () => {
    fetchGeneration.current += 1;
    setFetchedModels([]);
    setIsFetchingModels(false);
  };

  /** 配置整个换掉：选预设、手改 JSON */
  const load = (next: MuseSettingsConfig) => {
    base.current = next;
    resetModels();
    setConfig(next);
    setFields(parseMuseFields(next));
    setJsonValid(true);
  };

  // 新增：预设投影到当前 settings.json 上显示，和编辑器同一套规则（后端算）
  const { projectDraft } = useDraftEditorProjection("muse", onEditorBaseChange);
  const fieldsRef = useRef(fields);
  fieldsRef.current = fields;
  const projectMuseDraft = (
    draft: MuseSettingsConfig,
    draftCategory: string | undefined,
  ) =>
    projectDraft({ ...draft }, draftCategory, (shown) => {
      const live = shown as MuseSettingsConfig;
      base.current = live;
      const next = composeMuseConfig(live, fieldsRef.current);
      setConfig(next);
      setJsonText(stringify(next));
    });
  useEffect(() => {
    if (!initialData) projectMuseDraft(base.current, undefined);
    // 只在打开时投影一次：之后的投影跟着预设切换走。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const updateFields = (patch: Partial<MuseFields>) => {
    const nextFields = { ...fields, ...patch };
    const models = syncMuseCatalog(
      base.current.model_catalog,
      nextFields.model,
    );
    const next = composeMuseConfig(
      models ? { ...base.current, model_catalog: models } : base.current,
      nextFields,
    );
    if ("baseUrl" in patch || "apiKey" in patch) resetModels();
    setFields(nextFields);
    setConfig(next);
    setJsonText(stringify(next));
    setJsonValid(true);
  };

  const choosePreset = (id: string) => {
    setPresetId(id);
    const selected =
      id === "custom" ? undefined : museProviderPresets[Number(id)];
    const next = selected?.settingsConfig ?? MUSE_CUSTOM_CONFIG;
    load(next);
    setJsonText(stringify(next));
    projectMuseDraft(next, selected?.category);
    setCustomEndpoints([]);
    form.reset({
      name: selected?.name ?? "",
      notes: "",
      websiteUrl: selected?.websiteUrl ?? "",
      icon: selected?.icon ?? "",
      iconColor: selected?.iconColor ?? "",
      settingsConfig: stringify(next),
    });
  };

  const fetchModels = () => {
    const baseUrl = fields.baseUrl.trim();
    const apiKey = fields.apiKey.trim();
    if (!baseUrl || !apiKey) {
      showFetchModelsError(null, t, {
        hasApiKey: Boolean(apiKey),
        hasBaseUrl: Boolean(baseUrl),
      });
      return;
    }
    const generation = ++fetchGeneration.current;
    setIsFetchingModels(true);
    fetchModelsForConfig(baseUrl, apiKey)
      .then((models) => {
        if (generation !== fetchGeneration.current) return;
        setFetchedModels(models);
        if (models.length === 0) toast.info(t("providerForm.fetchModelsEmpty"));
      })
      .catch((fetchError) => {
        if (generation !== fetchGeneration.current) return;
        showFetchModelsError(fetchError, t);
      })
      .finally(() => {
        if (generation === fetchGeneration.current) setIsFetchingModels(false);
      });
  };

  const buildMeta = (): ProviderMeta => {
    const meta: ProviderMeta = {
      ...initialData?.meta,
      endpointAutoSelect,
      ...(preset
        ? {
            isPartner: preset.isPartner,
            partnerPromotionKey: preset.partnerPromotionKey,
          }
        : {}),
    };
    // 编辑时端点由测速弹窗直接存库
    delete meta.custom_endpoints;
    if (!providerId && customEndpoints.length > 0) {
      meta.custom_endpoints = Object.fromEntries(
        customEndpoints.map((url) => [
          url,
          { url, addedAt: Date.now(), lastUsed: undefined },
        ]),
      );
    }
    return meta;
  };

  const save = async (identity: ProviderFormData) => {
    if (busy || blockSave()) return;
    const missingKey =
      !isOfficial && !museKeyOptional(config) && !fields.apiKey.trim();
    const confirmed = await confirmSave(
      missingKey ? [t("providerForm.validation.apiKeyRequired")] : [],
    );
    if (!confirmed) return;
    setBusy(true);
    onSubmittingChange?.(true);
    setError("");
    try {
      await onSubmit({
        ...identity,
        name: identity.name.trim(),
        meta: buildMeta(),
        presetId: preset ? presetId : undefined,
        presetCategory: isOfficial && fields.baseUrl ? "custom" : category,
        settingsConfig: JSON.stringify(config),
      });
    } catch (submitError) {
      setError(String(submitError));
    } finally {
      setBusy(false);
      onSubmittingChange?.(false);
    }
  };

  return (
    <Form {...form}>
      <form
        id="provider-form"
        className="space-y-6"
        onSubmit={form.handleSubmit(save)}
      >
        {!initialData && (
          <ProviderPresetSelector
            selectedPresetId={presetId}
            presetEntries={presetEntries}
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
          disabled={busy}
          className="min-w-0 space-y-6 border-0 p-0 disabled:opacity-50"
        >
          <BasicFormFields form={form} nameError={errorFor(NAME_FIELD)} />

          {!isOfficial && (
            <>
              <ApiKeySection
                id={FIELD_IDS.apiKey}
                value={fields.apiKey}
                onChange={(apiKey) => updateFields({ apiKey })}
                category={category}
                shouldShowLink={shouldShowApiKeyLink}
                websiteUrl={keyUrl}
                isPartner={preset?.isPartner}
                partnerPromotionKey={preset?.partnerPromotionKey}
                required={!museKeyOptional(config)}
              />

              <EndpointField
                id={FIELD_IDS.baseUrl}
                label={t("providerForm.apiEndpoint")}
                value={fields.baseUrl}
                onChange={(baseUrl) => updateFields({ baseUrl })}
                placeholder={t("providerForm.apiEndpointPlaceholder")}
                help={t("muse.baseUrlHint")}
                error={errorFor(FIELD_IDS.baseUrl)}
                onManageClick={() => setIsEndpointModalOpen(true)}
              />
            </>
          )}

          <div className="space-y-2">
            <FormLabel htmlFor={FIELD_IDS.model}>{t("muse.model")}</FormLabel>
            <ModelInputWithFetch
              id={FIELD_IDS.model}
              value={fields.model}
              onChange={(model) => updateFields({ model })}
              placeholder="muse-spark-1.3"
              fetchedModels={fetchedModels}
              isLoading={isFetchingModels}
              onFetch={isOfficial ? undefined : fetchModels}
            />
            <p className="text-caption text-fg-2">{t("muse.modelHint")}</p>
          </div>
        </fieldset>

        <div className="space-y-2">
          <div className="flex items-center gap-0.5">
            <Label htmlFor={FIELD_IDS.config}>{t("muse.configJson")}</Label>
            <HelpTip title={t("muse.configJson")}>
              {t("muse.configJsonHelp")}
            </HelpTip>
          </div>
          <p className="text-xs text-fg-2">{t("muse.keyFieldsHint")}</p>
          <JsonEditor
            id={FIELD_IDS.config}
            ariaLabel={t("muse.configJson")}
            value={jsonText}
            darkMode={isDarkMode}
            language="json"
            showValidation
            height={Math.max(1, jsonText.split("\n").length) * 20 + 20}
            onChange={(text) => {
              setJsonText(text);
              const parsed = parseConfig(text);
              if (parsed) load(parsed);
              else setJsonValid(false);
            }}
          />
          <FieldError
            field={FIELD_IDS.config}
            message={errorFor(FIELD_IDS.config)}
          />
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
            <Button type="submit" disabled={busy}>
              {submitLabel}
            </Button>
          </div>
        )}
      </form>

      {softConfirmDialog}
      {!isOfficial && isEndpointModalOpen && (
        <EndpointSpeedTest
          appId="muse"
          providerId={providerId}
          value={fields.baseUrl}
          onChange={(baseUrl) => updateFields({ baseUrl })}
          initialEndpoints={speedTestEndpoints}
          visible={isEndpointModalOpen}
          onClose={() => setIsEndpointModalOpen(false)}
          autoSelect={endpointAutoSelect}
          onAutoSelectChange={setEndpointAutoSelect}
          onCustomEndpointsChange={setCustomEndpoints}
        />
      )}
    </Form>
  );
}
