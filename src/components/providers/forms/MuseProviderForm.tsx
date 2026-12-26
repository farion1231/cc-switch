import { useState } from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Form } from "@/components/ui/form";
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
import type { ProviderFormData } from "@/lib/schemas/provider";
import { BasicFormFields, REQUIRED_LABEL } from "./BasicFormFields";
import ApiKeyInput from "./ApiKeyInput";
import { useFormIssues } from "./hooks";
import {
  NAME_FIELD,
  type FormIssue,
  isHttpUrl,
  nameIssues,
} from "./helpers/formIssues";
import {
  MUSE_EMPTY_CONFIG,
  composeMuseConfig,
  parseMuseFields,
  type MuseAuthMode,
  type MuseFields,
  type MuseSettingsConfig,
} from "./helpers/museFormUtils";
import { FieldError, fieldErrorProps } from "./shared";
import type { ProviderFormProps } from "./ProviderForm";

const FIELD_IDS = {
  baseUrl: "muse-base-url",
  apiKey: "muse-api-key",
  config: "muse-settings-config",
} as const;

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

const stringify = (config: MuseSettingsConfig) =>
  JSON.stringify(config, null, 2);

/**
 * Muse Code 供应商表单。Muse 同一时间只有一个端点：地址留空是用 Muse 自己的登录
 * （`muse login` / `muse auth`），填了就写进 `settings.json` 的 `endpoint_transport`。
 */
export function MuseProviderForm({
  initialData,
  onSubmit,
  onCancel,
  submitLabel,
  showButtons = true,
  onSubmittingChange,
}: ProviderFormProps) {
  const { t } = useTranslation();
  const isDarkMode = useDarkMode();
  const [config, setConfig] = useState<MuseSettingsConfig>(
    (initialData?.settingsConfig as MuseSettingsConfig | undefined) ??
      MUSE_EMPTY_CONFIG,
  );
  const [fields, setFields] = useState<MuseFields>(() =>
    parseMuseFields(config),
  );
  const [jsonText, setJsonText] = useState(() => stringify(config));
  const [jsonValid, setJsonValid] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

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

  const usesEndpoint = Boolean(fields.baseUrl.trim());
  const needsApiKey =
    usesEndpoint && fields.authMode === "apiKey" && !fields.apiKey.trim();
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
        ...(usesEndpoint && !isHttpUrl(fields.baseUrl)
          ? [
              {
                field: FIELD_IDS.baseUrl,
                message: t("providerForm.validation.urlInvalid"),
                live: true,
              },
            ]
          : []),
        ...(needsApiKey
          ? [
              {
                field: FIELD_IDS.apiKey,
                message: t("providerForm.validation.apiKeyRequired"),
              },
            ]
          : []),
      ];
  const { errorFor, blockSave } = useFormIssues(issues, "muse");

  const updateFields = (patch: Partial<MuseFields>) => {
    const nextFields = { ...fields, ...patch };
    const next = composeMuseConfig(config, nextFields);
    setFields(nextFields);
    setConfig(next);
    setJsonText(stringify(next));
    setJsonValid(true);
  };

  const category = usesEndpoint ? "custom" : "official";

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
            await onSubmit({
              ...identity,
              name: identity.name.trim(),
              meta: initialData?.meta,
              presetCategory: category,
              settingsConfig: JSON.stringify(config),
            });
          } catch (submitError) {
            setError(String(submitError));
          } finally {
            setBusy(false);
            onSubmittingChange?.(false);
          }
        })}
      >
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

          <div className="space-y-2">
            <Label htmlFor={FIELD_IDS.baseUrl}>{t("muse.baseUrl")}</Label>
            <ImeSafeInput
              id={FIELD_IDS.baseUrl}
              value={fields.baseUrl}
              onValueChange={(baseUrl) => updateFields({ baseUrl })}
              placeholder="https://api.meta.ai/v1"
              {...fieldErrorProps(
                FIELD_IDS.baseUrl,
                errorFor(FIELD_IDS.baseUrl),
              )}
            />
            <p className="text-xs text-fg-2">{t("muse.baseUrlHint")}</p>
            <FieldError
              field={FIELD_IDS.baseUrl}
              message={errorFor(FIELD_IDS.baseUrl)}
            />
          </div>

          {usesEndpoint && (
            <>
              <div className="space-y-2">
                <Label htmlFor="muse-auth-mode">{t("muse.authMode")}</Label>
                <Select
                  value={fields.authMode}
                  onValueChange={(value) =>
                    updateFields({ authMode: value as MuseAuthMode })
                  }
                >
                  <SelectTrigger id="muse-auth-mode">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="apiKey">
                      {t("muse.authApiKey")}
                    </SelectItem>
                    <SelectItem value="stored">
                      {t("muse.authStored")}
                    </SelectItem>
                  </SelectContent>
                </Select>
                <p className="text-xs text-fg-2">
                  {fields.authMode === "apiKey"
                    ? t("muse.authApiKeyHint")
                    : t("muse.authStoredHint")}
                </p>
              </div>
              {fields.authMode === "apiKey" && (
                <ApiKeyInput
                  id={FIELD_IDS.apiKey}
                  value={fields.apiKey}
                  onChange={(apiKey) => updateFields({ apiKey })}
                  required
                  error={errorFor(FIELD_IDS.apiKey)}
                />
              )}
            </>
          )}

          <div className="space-y-2">
            <Label htmlFor="muse-model">{t("muse.model")}</Label>
            <ImeSafeInput
              id="muse-model"
              value={fields.model}
              onValueChange={(model) => updateFields({ model })}
              placeholder="muse-spark-1.3"
            />
            <p className="text-xs text-fg-2">{t("muse.modelHint")}</p>
          </div>
        </fieldset>

        <div className="space-y-2">
          <Label htmlFor={FIELD_IDS.config} className={REQUIRED_LABEL}>
            {t("muse.settingsJson")}
          </Label>
          <p className="text-xs text-fg-2">{t("muse.settingsJsonHint")}</p>
          <JsonEditor
            id={FIELD_IDS.config}
            ariaLabel={t("muse.settingsJson")}
            value={jsonText}
            darkMode={isDarkMode}
            language="json"
            showValidation
            height={Math.max(1, jsonText.split("\n").length) * 20 + 20}
            onChange={(text) => {
              setJsonText(text);
              const parsed = parseConfig(text);
              if (!parsed) {
                setJsonValid(false);
                return;
              }
              setConfig(parsed);
              setFields(parseMuseFields(parsed));
              setJsonValid(true);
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
    </Form>
  );
}
