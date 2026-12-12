import { useEffect, useState } from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { Plus, Trash2 } from "lucide-react";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { Form } from "@/components/ui/form";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ImeSafeInput } from "@/components/ui/ime-safe-input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import JsonEditor from "@/components/JsonEditor";
import { useDarkMode } from "@/hooks/useDarkMode";
import { useProvidersQuery } from "@/lib/query/queries";
import type { ProviderFormData } from "@/lib/schemas/provider";
import {
  VIBE_OFFICIAL_DEFAULT_MODEL,
  VIBE_OFFICIAL_PROVIDER_ID,
  emptyVibeProviderSettings,
  vibeProviderPresets,
  type VibeProviderPreset,
} from "@/config/vibeProviderPresets";
import { BasicFormFields } from "./BasicFormFields";
import ApiKeyInput from "./ApiKeyInput";
import { ProviderPresetSelector } from "./ProviderPresetSelector";
import {
  addVibeModelRow,
  buildVibeSettingsConfig,
  isReservedVibeKeyEnvVar,
  isVibeOfficialProviderId,
  isVibeSettingsReady,
  normalizeVibeProviderKey,
  removeVibeModelRow,
  updateVibeModelRow,
  vibeModelLabel,
  vibeModelOptions,
  vibeSettingsOf,
  VIBE_PROVIDER_KEY_PATTERN,
  withVibeDefaultModel,
  withVibeProvider,
} from "./helpers/vibeFormUtils";
import type { ProviderFormProps } from "./ProviderForm";
import type { VibeProviderSettings } from "@/config/vibeProviderPresets";

const settingsSchema = z
  .object({
    apiKey: z.string().optional(),
    provider: z
      .object({
        name: z.string(),
        api_key_env_var: z.string().optional(),
      })
      .passthrough()
      .optional(),
    models: z.array(z.record(z.string(), z.unknown())).optional(),
  })
  .passthrough();

/**
 * Mistral Vibe 的供应商表单。
 *
 * 和别的累加式应用一样只有「地址 + Key + 模型」这几格，但 Vibe 有两个自己的规矩：
 * - 这一行的 id 就是 `settingsConfig.provider.name`，所以标识框和配置里的名字是同一个值，
 *   添加之后不能再改（改了等于换一家，得重新添加）；
 * - 官方卡（后端给的 `mistral`）没有 `provider` 也没有 `models`：请求走 Vibe 自己的登录，
 *   这里只改默认模型别名（后端官方卡的校验只认这一个字段）。
 *
 * 认不出来的字段（各家自己的高级项）一直留在 `settings` 里，底部的 JSON 就是整份配置。
 */
export function VibeProviderForm({
  appId,
  providerId,
  initialData,
  onSubmit,
  onCancel,
  submitLabel,
  showButtons = true,
  onManageAuthAccounts,
  onSubmittingChange,
  onSubmitReadyChange,
}: ProviderFormProps) {
  const { t } = useTranslation();
  const isDarkMode = useDarkMode();
  const isEdit = Boolean(initialData);
  const [presetId, setPresetId] = useState("custom");
  const preset: VibeProviderPreset | undefined =
    presetId === "custom" ? undefined : vibeProviderPresets[Number(presetId)];
  const [settings, setSettings] = useState<VibeProviderSettings>(() =>
    vibeSettingsOf(initialData?.settingsConfig ?? emptyVibeProviderSettings()),
  );
  const [jsonText, setJsonText] = useState(() =>
    JSON.stringify(
      initialData?.settingsConfig ?? emptyVibeProviderSettings(),
      null,
      2,
    ),
  );
  const [jsonValid, setJsonValid] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  // 官方卡：预设选的官方，或者库里这一行就是后端那张官方卡（id `mistral`）
  const official = isEdit
    ? initialData?.category === "official" ||
      isVibeOfficialProviderId(providerId)
    : preset?.category === "official";
  const category = initialData?.category ?? preset?.category ?? "custom";
  const providerKey = official
    ? VIBE_OFFICIAL_PROVIDER_ID
    : (settings.provider?.name ?? "");

  const { data: existing } = useProvidersQuery(appId);
  const keyTaken =
    !isEdit &&
    Object.prototype.hasOwnProperty.call(
      existing?.providers ?? {},
      providerKey,
    );
  const keyChanged = isEdit && !official && providerKey !== providerId;
  const keyInvalid =
    keyChanged ||
    (!official &&
      providerKey !== "" &&
      !VIBE_PROVIDER_KEY_PATTERN.test(providerKey));
  const jsonError = !jsonValid
    ? t("jsonEditor.invalidJson")
    : keyChanged
      ? t("vibe.form.restoreProviderName", { name: providerId })
      : null;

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
  const ready = Boolean(
    jsonValid &&
      name.trim() &&
      isVibeSettingsReady(settings, { official }) &&
      !keyTaken &&
      !keyInvalid,
  );

  useEffect(() => {
    onSubmitReadyChange?.(ready);
  }, [ready, onSubmitReadyChange]);

  /** 结构化控件改的都是 `settings`，JSON 跟着重画 */
  const update = (next: VibeProviderSettings) => {
    setSettings(next);
    setJsonText(JSON.stringify(next, null, 2));
    setJsonValid(true);
  };

  const choosePreset = (id: string) => {
    setPresetId(id);
    const selected =
      id === "custom" ? undefined : vibeProviderPresets[Number(id)];
    const next = vibeSettingsOf(
      selected?.settingsConfig ?? emptyVibeProviderSettings(),
    );
    update(next);
    form.reset({
      name: selected?.name ?? "",
      notes: "",
      websiteUrl: selected?.websiteUrl ?? "",
      icon: selected?.icon ?? "",
      iconColor: selected?.iconColor ?? "",
      settingsConfig: JSON.stringify(next),
    });
  };

  const models = settings.models ?? [];
  const defaultModelOptions = vibeModelOptions(settings);
  const defaultModel = settings.defaultModel;
  const apiBase = settings.provider?.api_base ?? "";
  const apiKeyEnvVar = settings.provider?.api_key_env_var ?? "";
  const reservedEnvVar = isReservedVibeKeyEnvVar(apiKeyEnvVar);

  const presetSelector = !isEdit && (
    <ProviderPresetSelector
      selectedPresetId={presetId}
      presetEntries={vibeProviderPresets.map((preset, index) => ({
        id: String(index),
        preset,
      }))}
      presetCategoryLabels={{
        custom: t("providerPreset.custom"),
        aggregator: t("providerForm.categoryAggregation"),
      }}
      onPresetChange={choosePreset}
      category={category}
    />
  );

  const identifierField = (
    <div className="space-y-2">
      <Label htmlFor="vibe-provider-key">
        {t("opencode.providerKey")}
        <span aria-hidden="true" className="text-destructive ml-1">
          *
        </span>
      </Label>
      <ImeSafeInput
        id="vibe-provider-key"
        value={keyChanged ? (providerId ?? "") : providerKey}
        onValueChange={(next) =>
          update(
            withVibeProvider(settings, {
              name: normalizeVibeProviderKey(next),
            }),
          )
        }
        normalize={normalizeVibeProviderKey}
        disabled={isEdit || official}
        placeholder={t("opencode.providerKeyPlaceholder")}
        autoComplete="off"
        className={keyTaken || keyInvalid ? "border-destructive" : ""}
      />
      <p
        className={
          keyTaken || keyInvalid
            ? "text-xs text-destructive"
            : "text-xs text-fg-2"
        }
      >
        {official
          ? t("vibe.form.officialKeyHint")
          : keyTaken
            ? t("opencode.providerKeyDuplicate")
            : keyInvalid && !keyChanged
              ? t("opencode.providerKeyInvalid")
              : t("vibe.form.providerKeyHint")}
      </p>
    </div>
  );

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
            const id = official
              ? VIBE_OFFICIAL_PROVIDER_ID
              : providerKey.trim();
            await onSubmit({
              ...identity,
              name: identity.name.trim(),
              meta: initialData?.meta,
              providerKey: id,
              presetCategory: category,
              settingsConfig: JSON.stringify(
                buildVibeSettingsConfig({
                  settings,
                  providerKey: id,
                  official,
                }),
              ),
            });
          } catch (submitError) {
            setError(String(submitError));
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
          <BasicFormFields form={form} beforeNameSlot={identifierField} />

          {official ? (
            <div className="space-y-2">
              <p className="text-xs text-fg-2">{t("vibe.form.officialHint")}</p>
              {onManageAuthAccounts && (
                <Button
                  type="button"
                  variant="neutral"
                  onClick={() => onManageAuthAccounts("vibe_account")}
                >
                  {t("vibe.support.manageAuth")}
                </Button>
              )}
            </div>
          ) : (
            <div className="grid grid-cols-2 gap-4">
              <div className="space-y-2">
                <Label htmlFor="vibe-api-base">
                  {t("providerForm.apiEndpoint")}
                  <span aria-hidden="true" className="text-destructive ml-1">
                    *
                  </span>
                </Label>
                <Input
                  id="vibe-api-base"
                  value={apiBase}
                  placeholder={t("providerForm.apiEndpointPlaceholder")}
                  onChange={(event) =>
                    update(
                      withVibeProvider(settings, {
                        api_base: event.target.value,
                      }),
                    )
                  }
                />
                <p className="text-xs text-fg-2">
                  {t("providerForm.apiHintOAI")}
                </p>
              </div>
              <div className="space-y-2">
                <Label htmlFor="vibe-api-key-env">
                  {t("vibe.form.apiKeyEnvVar")}
                </Label>
                <Input
                  id="vibe-api-key-env"
                  value={apiKeyEnvVar}
                  placeholder="VIBE_RELAY_API_KEY"
                  aria-invalid={reservedEnvVar}
                  className={reservedEnvVar ? "border-destructive" : ""}
                  onChange={(event) =>
                    update(
                      withVibeProvider(settings, {
                        api_key_env_var: event.target.value.trim(),
                      }),
                    )
                  }
                />
                <p
                  className={
                    reservedEnvVar
                      ? "text-xs text-destructive"
                      : "text-xs text-fg-2"
                  }
                >
                  {reservedEnvVar
                    ? t("vibe.form.apiKeyEnvVarReserved")
                    : t("vibe.form.apiKeyEnvVarHint")}
                </p>
              </div>
            </div>
          )}

          {!official && (
            <ApiKeyInput
              id="vibe-api-key"
              label="API Key"
              value={settings.apiKey ?? ""}
              onChange={(apiKey) => update({ ...settings, apiKey })}
              hint={t("vibe.form.apiKeyHint")}
            />
          )}

          {official ? (
            <div className="max-w-sm space-y-2">
              <Label htmlFor="vibe-default-model">
                {t("vibe.form.defaultModel")}
              </Label>
              <Input
                id="vibe-default-model"
                value={defaultModel}
                placeholder={VIBE_OFFICIAL_DEFAULT_MODEL}
                onChange={(event) =>
                  update(withVibeDefaultModel(settings, event.target.value))
                }
              />
              <p className="text-xs text-fg-2">
                {t("vibe.form.officialDefaultModelHint")}
              </p>
            </div>
          ) : (
            <div className="space-y-3">
              <div className="flex items-center justify-between gap-2">
                <Label>{t("opencode.models")}</Label>
                <Button
                  type="button"
                  variant="neutral"
                  size="compact"
                  onClick={() => update(addVibeModelRow(settings))}
                >
                  <Plus className="h-4 w-4" />
                  {t("opencode.addModel")}
                </Button>
              </div>
              <p className="text-xs text-fg-2">{t("vibe.form.modelsHint")}</p>
              {models.length === 0 ? (
                <p className="rounded-panel border border-dashed border-border px-4 py-3 text-caption text-fg-3">
                  {t("opencode.noModels")}
                </p>
              ) : (
                <div className="space-y-2">
                  {models.map((model, index) => (
                    <div
                      key={index}
                      className="grid grid-cols-[1fr_1fr_auto] items-end gap-2"
                    >
                      <div className="space-y-1">
                        <Label htmlFor={`vibe-model-name-${index}`}>
                          {t("opencode.modelId")}
                        </Label>
                        <Input
                          id={`vibe-model-name-${index}`}
                          value={model.name}
                          onChange={(event) =>
                            update(
                              updateVibeModelRow(settings, index, {
                                name: event.target.value,
                              }),
                            )
                          }
                        />
                      </div>
                      <div className="space-y-1">
                        <Label htmlFor={`vibe-model-alias-${index}`}>
                          {t("vibe.form.modelAlias")}
                        </Label>
                        <Input
                          id={`vibe-model-alias-${index}`}
                          value={model.alias}
                          onChange={(event) =>
                            update(
                              updateVibeModelRow(settings, index, {
                                alias: event.target.value,
                              }),
                            )
                          }
                        />
                      </div>
                      <Button
                        type="button"
                        variant="quiet"
                        size="icon-compact"
                        aria-label={t("vibe.form.removeModel", {
                          model: vibeModelLabel(model) || String(index + 1),
                        })}
                        onClick={() =>
                          update(removeVibeModelRow(settings, index))
                        }
                      >
                        <Trash2 className="h-4 w-4" />
                      </Button>
                    </div>
                  ))}
                </div>
              )}
              {models.length > 0 && (
                <div className="max-w-sm space-y-2">
                  <Label htmlFor="vibe-default-model">
                    {t("vibe.form.defaultModel")}
                  </Label>
                  <Select
                    value={defaultModel}
                    onValueChange={(next) =>
                      update(withVibeDefaultModel(settings, next))
                    }
                  >
                    <SelectTrigger id="vibe-default-model">
                      <SelectValue
                        placeholder={t("vibe.form.defaultModelEmpty")}
                      />
                    </SelectTrigger>
                    <SelectContent>
                      {defaultModelOptions.map((option) => (
                        <SelectItem key={option.id} value={option.id}>
                          {option.name
                            ? `${option.id} · ${option.name}`
                            : option.id}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                  <p className="text-xs text-fg-2">
                    {t("vibe.form.defaultModelHint")}
                  </p>
                </div>
              )}
            </div>
          )}
        </fieldset>

        <div className="space-y-2">
          <Label htmlFor="vibe-settings-config">
            {t("provider.configJson")}
          </Label>
          <JsonEditor
            id="vibe-settings-config"
            ariaLabel={t("provider.configJson")}
            value={jsonText}
            darkMode={isDarkMode}
            language="json"
            showValidation
            height={Math.max(1, jsonText.split("\n").length) * 20 + 20}
            onChange={(text) => {
              setJsonText(text);
              try {
                const parsed = settingsSchema.parse(JSON.parse(text));
                setSettings(vibeSettingsOf(parsed));
                setJsonValid(true);
              } catch {
                setJsonValid(false);
              }
            }}
          />
          {jsonError ? (
            <p role="alert" className="text-xs text-danger-text">
              {jsonError}
            </p>
          ) : (
            <p className="text-xs text-fg-2">{t("vibe.form.configJsonHint")}</p>
          )}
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
