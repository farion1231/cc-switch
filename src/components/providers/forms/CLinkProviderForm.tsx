import { useState } from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Form, FormLabel } from "@/components/ui/form";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import type { ProviderFormData } from "@/lib/schemas/provider";
import type { ProviderCategory } from "@/types";
import {
  CLINK_PROVIDERS,
  clinkProviderPresets,
  getCLinkProviderMeta,
  type CLinkProviderId,
} from "@/config/clinkProviderPresets";
import { BasicFormFields } from "./BasicFormFields";
import { ProviderPresetSelector } from "./ProviderPresetSelector";
import { ApiKeySection } from "./shared";
import type { ProviderFormProps } from "./ProviderForm";

const PRESETS = clinkProviderPresets.map((preset) => ({
  id: preset.id,
  preset,
}));

function readString(
  obj: Record<string, unknown> | undefined,
  key: string,
): string {
  const value = obj?.[key];
  return typeof value === "string" ? value : "";
}

export function CLinkProviderForm({
  providerId,
  submitLabel,
  onSubmit,
  onCancel,
  onSubmittingChange,
  initialData,
  showButtons = true,
}: ProviderFormProps) {
  const { t } = useTranslation();
  const isEditMode = Boolean(providerId);
  const initialCfg = initialData?.settingsConfig as
    | Record<string, unknown>
    | undefined;

  const initialProviderId = (readString(initialCfg, "provider") ||
    "local") as CLinkProviderId;

  const [selectedPresetId, setSelectedPresetId] = useState<string | null>(
    isEditMode ? null : "custom",
  );
  const [providerKind, setProviderKind] =
    useState<CLinkProviderId>(initialProviderId);
  const [apiKey, setApiKey] = useState(() => readString(initialCfg, "apiKey"));
  const [baseUrl, setBaseUrl] = useState(
    () => readString(initialCfg, "baseUrl") || "http://localhost:11434/v1",
  );
  const [model, setModel] = useState(() => readString(initialCfg, "model"));
  const [effort, setEffort] = useState(() => readString(initialCfg, "effort"));
  const [program, setProgram] = useState(() =>
    readString(initialCfg, "program"),
  );
  const [category, setCategory] = useState<ProviderCategory>(
    initialData?.category ?? "custom",
  );
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [isSubmitting, setIsSubmitting] = useState(false);

  const form = useForm<ProviderFormData>({
    defaultValues: {
      name: initialData?.name ?? "",
      websiteUrl: initialData?.websiteUrl ?? "",
      notes: initialData?.notes ?? "",
      settingsConfig: "{}",
      icon: initialData?.icon ?? "clink",
      iconColor: initialData?.iconColor ?? "",
    },
    mode: "onSubmit",
  });

  const providerMeta = getCLinkProviderMeta(providerKind);
  const isLocal = providerKind === "local";
  const isAccount = providerMeta?.group === "account";
  const isKeyProvider = providerMeta?.group === "key";

  const handlePresetChange = (value: string) => {
    setSelectedPresetId(value);
    setErrorMessage(null);
    if (value === "custom") {
      setProviderKind("local");
      setCategory("custom");
      return;
    }
    const preset = clinkProviderPresets.find((p) => p.id === value);
    if (!preset) return;
    setProviderKind(preset.settingsConfig.provider);
    setModel(preset.settingsConfig.model ?? "");
    if (preset.settingsConfig.baseUrl !== undefined) {
      setBaseUrl(preset.settingsConfig.baseUrl);
    }
    setCategory(preset.category);
    form.setValue("name", preset.name);
    form.setValue("websiteUrl", preset.websiteUrl);
    form.setValue("icon", preset.icon ?? "clink");
    if (preset.iconColor) {
      form.setValue("iconColor", preset.iconColor);
    }
  };

  const handleProviderKindChange = (next: string) => {
    const id = next as CLinkProviderId;
    setProviderKind(id);
    setErrorMessage(null);
    const meta = getCLinkProviderMeta(id);
    if (meta && !model && meta.defaultModel) {
      setModel(meta.defaultModel);
    }
    if (id === "local" && !baseUrl) {
      setBaseUrl("http://localhost:11434/v1");
    }
  };

  const handleFormSubmit = form.handleSubmit(async (data) => {
    setErrorMessage(null);
    const trimmedName = data.name.trim();
    if (!trimmedName) {
      setErrorMessage(
        t("providerForm.fillSupplierName", {
          defaultValue: "Please enter a provider name.",
        }),
      );
      return;
    }
    const trimmedUrl = baseUrl.trim();
    if (isLocal && !trimmedUrl) {
      setErrorMessage(
        t("clink.baseUrlRequired", {
          defaultValue: "Please enter an endpoint URL.",
        }),
      );
      return;
    }

    const settingsConfig: Record<string, unknown> = {
      provider: providerKind,
    };
    const trimmedModel = model.trim();
    if (trimmedModel) {
      settingsConfig.model = trimmedModel;
    }
    const trimmedKey = apiKey.trim();
    if (!isAccount) {
      if (trimmedKey) {
        settingsConfig.apiKey = trimmedKey;
      } else if (isLocal) {
        settingsConfig.apiKey = "";
      }
    }
    if (isLocal && trimmedUrl) {
      settingsConfig.baseUrl = trimmedUrl;
    }
    const trimmedEffort = effort.trim();
    if (trimmedEffort) {
      settingsConfig.effort = trimmedEffort;
    }
    const trimmedProgram = program.trim();
    if (isAccount && trimmedProgram) {
      settingsConfig.program = trimmedProgram;
    }

    setIsSubmitting(true);
    onSubmittingChange?.(true);
    try {
      await onSubmit({
        name: trimmedName,
        websiteUrl: data.websiteUrl?.trim() || undefined,
        notes: data.notes?.trim() || undefined,
        settingsConfig: JSON.stringify(settingsConfig, null, 2),
        icon: data.icon?.trim() || undefined,
        iconColor: data.iconColor?.trim() || undefined,
        presetCategory: category,
        meta: initialData?.meta,
      });
    } finally {
      setIsSubmitting(false);
      onSubmittingChange?.(false);
    }
  });

  const keyProviders = CLINK_PROVIDERS.filter((p) => p.group === "key");
  const computerProviders = CLINK_PROVIDERS.filter(
    (p) => p.group === "computer",
  );
  const accountProviders = CLINK_PROVIDERS.filter((p) => p.group === "account");

  return (
    <Form {...form}>
      <form
        id="provider-form"
        onSubmit={handleFormSubmit}
        className="space-y-5"
      >
        {!isEditMode && (
          <ProviderPresetSelector
            selectedPresetId={selectedPresetId}
            presetEntries={PRESETS}
            category={category}
            onPresetChange={handlePresetChange}
          />
        )}

        <BasicFormFields form={form} />

        <div className="space-y-4">
          <div className="space-y-2">
            <FormLabel>
              {t("clink.providerType", { defaultValue: "C-LINK AI Provider" })}
            </FormLabel>
            <Select
              value={providerKind}
              onValueChange={handleProviderKindChange}
            >
              <SelectTrigger id="clink-provider-type">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectGroup>
                  <SelectLabel>
                    {t("clink.groupCustom", {
                      defaultValue: "Custom / Local Endpoint",
                    })}
                  </SelectLabel>
                  {computerProviders.map((p) => (
                    <SelectItem key={p.id} value={p.id}>
                      {p.name}
                    </SelectItem>
                  ))}
                </SelectGroup>
                <SelectGroup>
                  <SelectLabel>
                    {t("clink.groupKey", { defaultValue: "API Key Providers" })}
                  </SelectLabel>
                  {keyProviders.map((p) => (
                    <SelectItem key={p.id} value={p.id}>
                      {p.name}
                    </SelectItem>
                  ))}
                </SelectGroup>
                <SelectGroup>
                  <SelectLabel>
                    {t("clink.groupAccount", {
                      defaultValue: "Account & Local CLI",
                    })}
                  </SelectLabel>
                  {accountProviders.map((p) => (
                    <SelectItem key={p.id} value={p.id}>
                      {p.name}
                    </SelectItem>
                  ))}
                </SelectGroup>
              </SelectContent>
            </Select>
          </div>

          {isLocal && (
            <div className="space-y-2">
              <FormLabel htmlFor="clink-base-url">
                {t("clink.baseUrl", {
                  defaultValue: "OpenAI-Compatible Base URL",
                })}
              </FormLabel>
              <Input
                id="clink-base-url"
                value={baseUrl}
                onChange={(e) => setBaseUrl(e.target.value)}
                placeholder="https://api.example.com/v1 or http://localhost:11434/v1"
                autoComplete="off"
              />
              <p className="text-caption text-fg-2">
                {t("clink.baseUrlHint", {
                  defaultValue:
                    "Supports any https:// OpenAI-compatible API endpoint or a local/LAN http:// server (Ollama, LM Studio, etc.).",
                })}
              </p>
            </div>
          )}

          {!isAccount && (
            <ApiKeySection
              id="clink-api-key"
              value={apiKey}
              onChange={setApiKey}
              category={category}
              label={
                isKeyProvider
                  ? undefined
                  : t("clink.apiKeyOptional", {
                      defaultValue: "API Key (Optional)",
                    })
              }
              placeholder={{
                official: providerMeta?.keyHint ?? "sk-...",
                thirdParty: providerMeta?.keyHint ?? "sk-...",
              }}
              shouldShowLink={Boolean(providerMeta?.keyPage)}
              websiteUrl={providerMeta?.keyPage ?? ""}
            />
          )}

          <div className="space-y-2">
            <FormLabel htmlFor="clink-model">
              {t("clink.model", { defaultValue: "Model" })}
            </FormLabel>
            <Input
              id="clink-model"
              value={model}
              onChange={(e) => setModel(e.target.value)}
              placeholder={
                providerMeta?.defaultModel ||
                t("clink.modelPlaceholder", {
                  defaultValue: "Leave blank to use C-LINK default model",
                })
              }
              autoComplete="off"
            />
          </div>

          {isAccount && (
            <>
              <div className="space-y-2">
                <FormLabel htmlFor="clink-effort">
                  {t("clink.effort", {
                    defaultValue: "Reasoning Effort (Optional)",
                  })}
                </FormLabel>
                <Input
                  id="clink-effort"
                  value={effort}
                  onChange={(e) => setEffort(e.target.value)}
                  placeholder="low / medium / high"
                  autoComplete="off"
                />
              </div>

              {providerMeta?.programName && (
                <div className="space-y-2">
                  <FormLabel htmlFor="clink-program">
                    {t("clink.programPath", {
                      defaultValue: "CLI Executable Path (Optional)",
                    })}
                  </FormLabel>
                  <Input
                    id="clink-program"
                    value={program}
                    onChange={(e) => setProgram(e.target.value)}
                    placeholder={t("clink.programPlaceholder", {
                      defaultValue: `Auto-detect ${providerMeta.programName} on PATH`,
                    })}
                    autoComplete="off"
                  />
                </div>
              )}
            </>
          )}

          {errorMessage && (
            <p className="text-body text-destructive">{errorMessage}</p>
          )}
        </div>

        {showButtons && (
          <div className="flex justify-end gap-2 pt-2">
            <Button
              type="button"
              variant="outline"
              onClick={onCancel}
              disabled={isSubmitting}
            >
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={isSubmitting}>
              {submitLabel}
            </Button>
          </div>
        )}
      </form>
    </Form>
  );
}
