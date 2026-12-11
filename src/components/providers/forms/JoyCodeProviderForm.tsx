import { useEffect, useState } from "react";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { Form } from "@/components/ui/form";
import { Input, fieldClass } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import type { ProviderFormData } from "@/lib/schemas/provider";
import { extractErrorMessage } from "@/utils/errorUtils";
import ApiKeyInput from "./ApiKeyInput";
import { BasicFormFields } from "./BasicFormFields";
import type { ProviderFormProps } from "./ProviderForm";

const configSchema = z.object({
  protocol: z.enum(["responses", "openai_chat", "anthropic"]),
  requestUrl: z.string(),
  apiKey: z.string(),
  models: z.array(z.string()),
});
const emptyConfig: z.infer<typeof configSchema> = {
  protocol: "responses",
  requestUrl: "",
  apiKey: "",
  models: [],
};
const protocols = {
  responses: ["OpenAI Responses", "v1/responses"],
  openai_chat: ["OpenAI Chat Completions", "v1/chat/completions"],
  anthropic: ["Anthropic Messages", "v1/messages"],
} as const;

export function JoyCodeProviderForm({
  initialData,
  onSubmit,
  onSubmitReadyChange,
  onSubmittingChange,
  showButtons = true,
  submitLabel,
  onCancel,
}: ProviderFormProps) {
  const { t } = useTranslation();
  const [initial] = useState(() =>
    configSchema.safeParse(initialData?.settingsConfig ?? emptyConfig),
  );
  const [config, setConfig] = useState(initial.data ?? emptyConfig);
  const [modelsText, setModelsText] = useState(config.models.join("\n"));
  const [error, setError] = useState("");
  const form = useForm<ProviderFormData>({
    defaultValues: {
      name: initialData?.name ?? "",
      notes: initialData?.notes,
      websiteUrl: initialData?.websiteUrl,
      icon: initialData?.icon,
      iconColor: initialData?.iconColor,
    },
  });
  const models = modelsText
    .split(/\r?\n/)
    .map((m) => m.trim())
    .filter(Boolean);
  const ready = Boolean(
    initial.success &&
      form.watch("name")?.trim() &&
      config.apiKey.trim() &&
      config.requestUrl.trim() &&
      models.length,
  );
  const busy = form.formState.isSubmitting;
  useEffect(() => {
    onSubmitReadyChange?.(ready);
  }, [ready, onSubmitReadyChange]);
  return (
    <Form {...form}>
      <form
        id="provider-form"
        className="space-y-5"
        onSubmit={form.handleSubmit(async (identity) => {
          if (!ready || busy) return;
          onSubmittingChange?.(true);
          setError("");
          try {
            await onSubmit({
              ...identity,
              name: identity.name.trim(),
              meta: initialData?.meta,
              presetCategory: initialData?.category ?? "custom",
              settingsConfig: JSON.stringify({
                ...config,
                models,
                requestUrl: config.requestUrl.trim(),
                apiKey: config.apiKey.trim(),
              }),
            });
          } catch (cause) {
            setError(extractErrorMessage(cause));
          } finally {
            onSubmittingChange?.(false);
          }
        })}
      >
        <BasicFormFields form={form} />
        <div className="space-y-2">
          <Label htmlFor="joycode-protocol">{t("joycode.protocol")}</Label>
          <select
            className={fieldClass}
            id="joycode-protocol"
            value={config.protocol}
            onChange={(e) =>
              setConfig({
                ...config,
                protocol: configSchema.shape.protocol.parse(e.target.value),
              })
            }
          >
            {Object.entries(protocols).map(([value, [label]]) => (
              <option key={value} value={value}>
                {label}
              </option>
            ))}
          </select>
        </div>
        <div className="space-y-2">
          <Label htmlFor="joycode-url">{t("joycode.requestUrl")}</Label>
          <Input
            id="joycode-url"
            type="url"
            required
            value={config.requestUrl}
            placeholder={`https://api.example.com/${protocols[config.protocol][1]}`}
            onChange={(e) =>
              setConfig({ ...config, requestUrl: e.target.value })
            }
          />
        </div>
        <ApiKeyInput
          required
          value={config.apiKey}
          onChange={(apiKey) => setConfig({ ...config, apiKey })}
        />
        <div className="space-y-2">
          <Label htmlFor="joycode-models">{t("joycode.models")}</Label>
          <Textarea
            id="joycode-models"
            required
            value={modelsText}
            onChange={(e) => setModelsText(e.target.value)}
          />
        </div>
        {(!initial.success || error) && (
          <p role="alert" className="text-sm text-destructive">
            {error || t("joycode.invalidConfig")}
          </p>
        )}
        {showButtons && (
          <div className="flex justify-end gap-2">
            <Button type="button" variant="outline" onClick={onCancel}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={!ready || busy}>
              {submitLabel}
            </Button>
          </div>
        )}
      </form>
    </Form>
  );
}
