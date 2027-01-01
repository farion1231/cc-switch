import { useState } from "react";
import { z } from "zod";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Form } from "@/components/ui/form";
import { Label } from "@/components/ui/label";
import JsonEditor from "@/components/JsonEditor";
import { useDarkMode } from "@/hooks/useDarkMode";
import { useProvidersQuery } from "@/lib/query/queries";
import type { ProviderFormData } from "@/lib/schemas/provider";
import type { OpenCodeModel, OpenCodeProviderOptions } from "@/types";
import { mcodeProviderPresets } from "@/config/mcodeProviderPresets";
import {
  DSH_ACCOUNT_PRESET_ID,
  dshAccountPreset,
  dshProviderPresets,
  dshCatalogPresets,
  dshCatalogDefaults,
  dshEffortEntry,
} from "@/config/dshProviderPresets";
import { mcodePresetModelSources } from "@/config/presetModelMetadata";
import { DshCatalogFields, type DshProfile } from "./DshCatalogFields";
import { BasicFormFields } from "./BasicFormFields";
import { useFormIssues, useModelIdIssues } from "./hooks";
import {
  NAME_FIELD,
  type FormIssue,
  apiKeyIssues,
  modelIssues,
  nameIssues,
  providerKeyIssues,
  urlIssues,
} from "./helpers/formIssues";
import { normalizeProviderKey } from "./helpers/providerKey";
import { ProviderProxyField } from "./ProviderProxyField";
import { withProviderProxy } from "@/lib/proxyUrl";
import { OPENCODE_FIELD_IDS, OpenCodeFormFields } from "./OpenCodeFormFields";
import { ProviderPresetSelector } from "./ProviderPresetSelector";
import { normalizeRequestHeaders } from "./helpers/requestHeaders";
import {
  yamlNodeFromText,
  yamlNodeToText,
  type YamlNodeError,
} from "./helpers/yamlNode";
import {
  NativeConfigEditor,
  OfficialAccountAddForm,
  useOfficialAccountAddStep,
  FieldError,
  ProviderKeyField,
} from "./shared";
import {
  mergeOpencodeExtraOptionRows,
  toOpencodeExtraOptions,
} from "./helpers/opencodeFormUtils";
import type { ProviderFormProps } from "./ProviderForm";

const API_FORMATS = [
  { value: "anthropic-messages", label: "Anthropic Messages" },
  { value: "openai-completions", label: "OpenAI Chat Completions" },
  { value: "openai-responses", label: "OpenAI Responses" },
];
const configSchema = z
  .object({
    api: z.string().optional(),
    options: z
      .object({
        baseURL: z.string().optional(),
        apiKey: z.string().optional(),
        headers: z.record(z.string(), z.string()).optional(),
      })
      .passthrough()
      .optional(),
    models: z
      .record(
        z.string(),
        z
          .object({
            name: z.string().optional(),
            limit: z
              .object({
                context: z.number().optional(),
                output: z.number().optional(),
              })
              .passthrough()
              .optional(),
            options: z.record(z.string(), z.unknown()).optional(),
          })
          .passthrough(),
      )
      .optional(),
  })
  .passthrough();
type McodeConfig = z.infer<typeof configSchema>;
const KEY_PATTERN = /^[a-z0-9]+(-[a-z0-9]+)*$/;
// MiniMax Code 的供应商在 config.yaml 的 `custom_provider.<标识>` 下；
// 编辑器按这个位置显示 YAML。DSH 的补丁结构另说，仍显示 JSON。
const MCODE_SECTION = "custom_provider";
const placeholderKey = (key: string) => key || "custom";

// Picker order can change after deselecting and reselecting a model.
function matchesCatalog(
  models: NonNullable<DshProfile["models"]>,
  catalog: ReturnType<typeof dshCatalogDefaults>,
) {
  if (!catalog || models.length !== catalog.models.length) return false;
  const hints = new Map(catalog.models.map((row) => [row[0], row[4]]));
  return models.every(({ id, reasoningEfforts, ...fields }) => {
    const levels = hints.get(id.trim());
    if (!levels || Object.values(fields).some((value) => value !== undefined))
      return false;
    if (reasoningEfforts === undefined) return true;
    if (reasoningEfforts === false) return !levels.length;
    return (
      levels.length > 0 &&
      Object.keys(reasoningEfforts).length === levels.length &&
      levels.every((level) => {
        const [key, value] = dshEffortEntry(level);
        return reasoningEfforts[key] === value;
      })
    );
  });
}

export function McodeProviderForm({
  appId,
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
  const presets =
    appId === "dsh"
      ? [...dshProviderPresets, ...dshCatalogPresets]
      : mcodeProviderPresets;
  const presetEntries = [
    // DeepSeek 账号和 Kimi 一样放在「账号登录」组：选中后去授权中心登录，不新建供应商
    ...(appId === "dsh"
      ? [{ id: DSH_ACCOUNT_PRESET_ID, preset: dshAccountPreset }]
      : []),
    ...presets.map((preset, index) => ({
      id: String(index),
      preset,
      detail:
        preset.settingsConfig.kind === "dsh-catalog"
          ? t("providerPreset.group.dshCatalog") + " · " + preset.providerKey
          : undefined,
    })),
  ];
  const isDarkMode = useDarkMode();
  const [config, setConfig] = useState<McodeConfig>(
    initialData?.settingsConfig ?? {
      kind: "custom",
      enabled: true,
      api: "anthropic-messages",
      options: {},
      models: {},
    },
  );
  const isNative = appId === "mcode";
  const renderText = (next: McodeConfig, key: string) =>
    isNative
      ? yamlNodeToText(MCODE_SECTION, placeholderKey(key), next)
      : JSON.stringify(next, null, 2);
  const [jsonText, setJsonText] = useState(() =>
    renderText(config, providerId ?? ""),
  );
  const [jsonValid, setJsonValid] = useState(true);
  const [nativeError, setNativeError] = useState<
    YamlNodeError | { kind: "schema" } | null
  >(null);
  const [presetId, setPresetId] = useState("custom");
  const isAccountLogin = !initialData && presetId === DSH_ACCOUNT_PRESET_ID;
  const { showOfficialAccountAdd: showAccountLogin } =
    useOfficialAccountAddStep(isAccountLogin, onAccountLoginChange);
  const preset =
    presetId === "custom" || isAccountLogin
      ? undefined
      : presets[Number(presetId)];
  const category = initialData?.category ?? preset?.category ?? "custom";
  const [extraOptions, setExtraOptions] = useState(
    toOpencodeExtraOptions(config.options ?? {}),
  );
  const [proxyUrl, setProxyUrl] = useState(initialData?.meta?.proxyUrl ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  // The key becomes `custom_provider.<key>` and MCode's default-model
  // references embed it, so it is fixed once the provider exists.
  const isEdit = Boolean(initialData);
  const [providerKey, setProviderKey] = useState(providerId ?? "");
  const { data: existing } = useProvidersQuery(appId);
  const keyTaken =
    !isEdit &&
    Object.prototype.hasOwnProperty.call(
      existing?.providers ?? {},
      providerKey,
    );
  const catalog =
    appId === "dsh" &&
    config.kind === "dsh-catalog" &&
    (initialData?.settingsConfig?.kind === "dsh-catalog" ||
      preset?.settingsConfig.kind === "dsh-catalog");
  const profile = (catalog ? (config.profile ?? {}) : {}) as DshProfile;
  const defaults = catalog ? dshCatalogDefaults(providerKey) : undefined;
  const form = useForm<ProviderFormData>({
    defaultValues: {
      name: initialData?.name ?? "",
      notes: initialData?.notes ?? "",
      websiteUrl: initialData?.websiteUrl ?? defaults?.websiteUrl ?? "",
      icon: initialData?.icon ?? "",
      iconColor: initialData?.iconColor ?? "",
      settingsConfig: jsonText,
    },
  });
  const name = form.watch("name");
  const [editedModels, setEditedModels] = useState<DshProfile["models"]>();
  const models =
    editedModels ??
    (profile.models?.length
      ? profile.models
      : (defaults?.models.map(([id]) => ({ id })) ?? []));
  // Keep explicitly saved lists even when they match the built-in catalog.
  const inherited =
    !models.length ||
    (!profile.models?.length &&
      (!editedModels || matchesCatalog(editedModels, defaults)));
  const seen = new Set<string>();
  const catalogIssues: FormIssue[] = profile.baseURL?.trim()
    ? urlIssues(t, "dsh-base-url", profile.baseURL.trim(), (value) => {
        if (!/^https?:\/\//i.test(value) || /[\s\\]/.test(value)) return false;
        try {
          const url = new URL(value);
          return !url.username && !url.password && !url.hash;
        } catch {
          return false;
        }
      })
    : [];
  models.forEach((model, index) => {
    const id = model.id.trim();
    const field = "dsh-model-" + index;
    if (!id || seen.has(id))
      catalogIssues.push({
        field,
        message: t(
          id
            ? "dsh.catalog.duplicate"
            : "providerForm.validation.modelIdRequired",
        ),
      });
    seen.add(id);
  });
  const apiKeyRequired = !(appId === "dsh" && config.apiKeyEnv);
  const { modelIdIssues, onModelIdIssue } = useModelIdIssues();
  const issues: FormIssue[] = !jsonValid
    ? [
        {
          field: "mcode-settings-config",
          message: isNative ? "" : t("providerForm.configJsonError"),
          live: true,
        },
      ]
    : [
        ...(isEdit
          ? []
          : providerKeyIssues(t, "mcode-provider-key", {
              value: providerKey,
              valid: KEY_PATTERN.test(providerKey),
              duplicate: keyTaken,
            })),
        ...nameIssues(t, name),
        ...(catalog
          ? catalogIssues
          : [
              ...apiKeyIssues(
                t,
                OPENCODE_FIELD_IDS.apiKey,
                !apiKeyRequired || Boolean(config.options?.apiKey?.trim()),
              ),
              ...urlIssues(
                t,
                OPENCODE_FIELD_IDS.baseUrl,
                config.options?.baseURL ?? "",
              ),
              ...(Object.keys(config.models ?? {}).length
                ? []
                : modelIssues(t, OPENCODE_FIELD_IDS.addModel, [])),
              ...modelIdIssues,
            ]),
      ];
  const { errorFor, blockSave } = useFormIssues(issues, presetId);
  const update = (next: McodeConfig, key = providerKey) => {
    setConfig(next);
    setJsonText(renderText(next, key));
    setJsonValid(true);
    setNativeError(null);
  };
  const updateOptions = (next: Partial<OpenCodeProviderOptions>) =>
    update({ ...config, options: { ...config.options, ...next } });
  const choosePreset = (id: string) => {
    setPresetId(id);
    setError("");
    setEditedModels(undefined);
    setProxyUrl("");
    if (id === DSH_ACCOUNT_PRESET_ID) return;
    const selected = id === "custom" ? undefined : presets[Number(id)];
    const next = selected?.settingsConfig ?? {
      kind: "custom",
      enabled: true,
      api: "anthropic-messages",
      options: {},
      models: {},
    };
    update(next, selected?.providerKey ?? "");
    setExtraOptions(toOpencodeExtraOptions(next.options));
    setProviderKey(selected?.providerKey ?? "");
    form.reset({
      name: selected?.name ?? "",
      notes: "",
      websiteUrl: selected?.websiteUrl ?? "",
      icon: selected?.icon ?? "",
      iconColor: selected?.iconColor ?? "",
      settingsConfig: JSON.stringify(next),
    });
  };
  const presetSelector = !initialData && (
    <ProviderPresetSelector
      selectedPresetId={presetId}
      presetEntries={presetEntries}
      onPresetChange={choosePreset}
    />
  );
  if (isAccountLogin) {
    return (
      <OfficialAccountAddForm
        form={form}
        presetSelector={presetSelector}
        showPanel={showAccountLogin}
        authProvider="dsh_account"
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
            const headers = normalizeRequestHeaders(
              config.options?.headers ?? {},
            );
            const options = { ...config.options };
            if (Object.keys(headers).length) options.headers = headers;
            else delete options.headers;
            const native = { ...profile };
            if (native.baseURL?.trim()) native.baseURL = native.baseURL.trim();
            else delete native.baseURL;
            if (catalog && editedModels) {
              if (!inherited)
                native.models = editedModels.map((m) => ({
                  ...m,
                  id: m.id.trim(),
                }));
              else delete native.models;
            }
            await onSubmit({
              ...identity,
              name: identity.name.trim(),
              meta:
                category === "official"
                  ? initialData?.meta
                  : withProviderProxy(initialData?.meta, proxyUrl),
              providerKey: isEdit ? providerId : providerKey,
              presetCategory: category,
              settingsConfig: JSON.stringify(
                catalog
                  ? {
                      kind: "dsh-catalog",
                      name: identity.name.trim(),
                      profile: native,
                      options: { apiKey: options.apiKey },
                    }
                  : {
                      ...config,
                      name: identity.name.trim(),
                      kind: "custom",
                      options,
                    },
              ),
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
        <fieldset
          disabled={busy || !jsonValid}
          className="min-w-0 space-y-6 border-0 p-0 disabled:opacity-50"
        >
          <BasicFormFields
            form={form}
            nameError={errorFor(NAME_FIELD)}
            beforeNameSlot={
              <ProviderKeyField
                id="mcode-provider-key"
                value={providerKey}
                locked={isEdit || catalog}
                normalize={normalizeProviderKey}
                onChange={(next) => {
                  setProviderKey(next);
                  // 编辑器里的 custom_provider.<标识> 跟着改
                  if (isNative) update(config, next);
                }}
                hint={
                  catalog
                    ? t("dsh.catalog.hint")
                    : isEdit
                      ? t("opencode.providerKeyLockedHint")
                      : t("opencode.providerKeyHint")
                }
                error={errorFor("mcode-provider-key")}
              />
            }
          />
          {catalog ? (
            <DshCatalogFields
              key={providerKey}
              providerKey={providerKey}
              profile={profile}
              proxyUrl={category === "official" ? undefined : proxyUrl}
              inherited={inherited}
              onBaseURLChange={(baseURL) =>
                update({ ...config, profile: { ...profile, baseURL } })
              }
              apiKey={config.options?.apiKey ?? ""}
              onApiKeyChange={(apiKey) => updateOptions({ apiKey })}
              models={models}
              onModelsChange={setEditedModels}
              errorFor={errorFor}
            />
          ) : (
            <OpenCodeFormFields
              modelDialect={appId === "dsh" ? "dsh" : "opencode"}
              apiFormats={API_FORMATS}
              presetModelSources={mcodePresetModelSources}
              npm={config.api ?? "anthropic-messages"}
              onNpmChange={(api) => update({ ...config, api })}
              apiKey={config.options?.apiKey ?? ""}
              onApiKeyChange={(apiKey) => updateOptions({ apiKey })}
              category={category}
              shouldShowApiKeyLink={Boolean(preset?.apiKeyUrl)}
              websiteUrl={preset?.apiKeyUrl ?? ""}
              isPartner={preset?.isPartner}
              partnerPromotionKey={preset?.partnerPromotionKey}
              baseUrl={config.options?.baseURL ?? ""}
              onBaseUrlChange={(baseURL) => updateOptions({ baseURL })}
              headers={config.options?.headers ?? {}}
              onHeadersChange={(headers) => updateOptions({ headers })}
              models={(config.models ?? {}) as Record<string, OpenCodeModel>}
              onModelsChange={(models) => update({ ...config, models })}
              extraOptions={extraOptions}
              onExtraOptionsChange={(draft) => {
                setExtraOptions(draft);
                const options: OpenCodeProviderOptions = {
                  ...(config.options ?? {}),
                };
                mergeOpencodeExtraOptionRows(options, draft);
                update({ ...config, options });
              }}
              required={{ apiKey: apiKeyRequired, baseUrl: true, models: true }}
              errorFor={errorFor}
              onModelIdIssue={onModelIdIssue}
              proxyUrl={proxyUrl}
            />
          )}
          {category !== "official" && (
            <ProviderProxyField
              key={presetId}
              id="mcode-provider-proxy-url"
              value={proxyUrl}
              onChange={setProxyUrl}
              directOnly
            />
          )}
        </fieldset>
        {catalog ? null : isNative ? (
          <NativeConfigEditor
            appId="mcode"
            file="config.yaml"
            id="mcode-settings-config"
            value={jsonText}
            onChange={(text) => {
              setJsonText(text);
              const parsed = yamlNodeFromText(
                text,
                MCODE_SECTION,
                placeholderKey(providerKey),
              );
              const result = parsed.ok
                ? configSchema.safeParse(parsed.value)
                : undefined;
              if (!result?.success) {
                setJsonValid(false);
                setNativeError(parsed.ok ? { kind: "schema" } : parsed.error);
                return;
              }
              setConfig(result.data);
              setExtraOptions(
                toOpencodeExtraOptions(result.data.options ?? {}),
              );
              setJsonValid(true);
              setNativeError(null);
            }}
            error={
              !nativeError
                ? null
                : nativeError.kind === "syntax"
                  ? t("providerForm.nativeConfig.invalid", {
                      format: "YAML",
                      error: nativeError.detail,
                    })
                  : nativeError.kind === "scope"
                    ? t("providerForm.nativeConfig.scope", {
                        section: `${MCODE_SECTION}.${placeholderKey(providerKey)}`,
                      })
                    : t("providerForm.nativeConfig.schema")
            }
          />
        ) : (
          <div className="space-y-2">
            <Label htmlFor="mcode-settings-config">
              {t("provider.configJson")}
            </Label>
            <JsonEditor
              id="mcode-settings-config"
              ariaLabel={t("provider.configJson")}
              value={jsonText}
              darkMode={isDarkMode}
              language="json"
              showValidation
              height={Math.max(1, jsonText.split("\n").length) * 20 + 20}
              onChange={(text) => {
                setJsonText(text);
                try {
                  const next = configSchema.parse(JSON.parse(text));
                  setConfig(next);
                  setExtraOptions(toOpencodeExtraOptions(next.options ?? {}));
                  setJsonValid(true);
                } catch {
                  setJsonValid(false);
                }
              }}
            />
            <FieldError
              field="mcode-settings-config"
              message={errorFor("mcode-settings-config")}
            />
          </div>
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
