import { useCallback, useId, useState } from "react";
import { isPlainObject } from "@/lib/requestOverrides";
import { useForm } from "react-hook-form";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  constrainDshCodexReasoningModels,
  dshCodexReasoningChoices,
  dshCodexReasoningModelsValid,
  mergeDshCodexModelEdits,
} from "./forms/helpers/dshCodexReasoning";
import type { PiThinkingLevel } from "@/config/piThinkingProfiles";
import { Button } from "@/components/ui/button";
import { Form } from "@/components/ui/form";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { fetchCodexOauthModels } from "@/lib/api/model-fetch";
import { providersApi } from "@/lib/api";
import type { ProviderFormData } from "@/lib/schemas/provider";
import type { OpenCodeModel } from "@/types";
import { extractErrorMessage } from "@/utils/errorUtils";
import { useUnsavedChangesTracker } from "@/lib/unsavedChanges";
import { BasicFormFields } from "./forms/BasicFormFields";
import { OpenCodeFormFields } from "./forms/OpenCodeFormFields";
import type { ProviderFormProps } from "./forms/ProviderForm";
import { CodexOAuthSection } from "./forms/CodexOAuthSection";

const noop = () => {};
type ModelConfig = {
  models: Record<string, OpenCodeModel>;
  reasoning?: PiThinkingLevel;
};

type DshCodexAccountProps = {
  initialData?: ProviderFormProps["initialData"];
  onManageAccounts: () => void;
  onApplied: () => void;
};

export function DshCodexAccount(props: DshCodexAccountProps) {
  const { t } = useTranslation();
  const session = useId();
  const existing = useQuery({
    queryKey: ["dsh-codex-editor-provider", session],
    queryFn: async () =>
      (await providersApi.getAll("dsh"))["openai-codex"] ?? null,
    enabled: !props.initialData,
    gcTime: 0,
    staleTime: Infinity,
  });

  const provider = existing.data;
  const initialData =
    props.initialData ??
    (provider
      ? {
          name: provider.name,
          notes: provider.notes,
          websiteUrl: provider.websiteUrl,
          settingsConfig: provider.settingsConfig,
          icon: provider.icon,
          iconColor: provider.iconColor,
        }
      : undefined);
  const canInitialize = props.initialData || provider !== undefined;
  return (
    <>
      {canInitialize && (
        <DshCodexAccountForm
          {...props}
          initialData={initialData}
          savingDisabled={
            !props.initialData && (existing.isError || existing.isFetching)
          }
        />
      )}
      {!props.initialData && existing.isError && (
        <div
          role="alert"
          className="flex flex-wrap items-center gap-2 text-danger-text"
        >
          <span>{t("dsh.codex.loadProvidersFailed")}</span>
          <Button
            type="button"
            variant="neutral"
            onClick={() => void existing.refetch()}
          >
            {t("common.retry")}
          </Button>
        </div>
      )}
      {!canInitialize && !existing.isError && (
        <p role="status">{t("common.loading")}</p>
      )}
    </>
  );
}

function DshCodexAccountForm({
  initialData,
  savingDisabled,
  onManageAccounts,
  onApplied,
}: DshCodexAccountProps & { savingDisabled: boolean }) {
  const { t } = useTranslation();
  const [modelsEdited, setModelsEdited] = useState(false);
  const unsavedChangesHandlers = useUnsavedChangesTracker(true, modelsEdited);
  const client = useQueryClient();
  const status = useQuery({
    queryKey: ["dsh-codex-account"],
    queryFn: () => invoke<string | null>("dsh_codex_account"),
  });
  const form = useForm<ProviderFormData>({
    defaultValues: {
      name: initialData?.name ?? "OpenAI Codex",
      notes: initialData?.notes ?? "",
      websiteUrl:
        initialData?.websiteUrl || "https://openai.com/chatgpt/pricing",
      icon: initialData?.icon || "openai",
      iconColor: initialData?.iconColor ?? "",
      settingsConfig: "{}",
    },
  });
  const [config, setConfig] = useState<ModelConfig>(() => ({
    ...(initialData?.settingsConfig?.reasoning
      ? { reasoning: initialData.settingsConfig.reasoning as PiThinkingLevel }
      : {}),
    models: Object.fromEntries(
      Object.entries(
        (initialData?.settingsConfig?.models ?? {}) as ModelConfig["models"],
      ).map(([id, model]) => {
        const { options, ...rest } = model;
        return [
          id,
          options == null ||
          (isPlainObject(options) && Object.keys(options).length === 0)
            ? rest
            : model,
        ];
      }),
    ),
  }));
  const [selected, setSelected] = useState<string | null | undefined>();
  const accountId = selected === undefined ? status.data : selected;
  const capabilities = useQuery({
    queryKey: ["dsh-codex-model-capabilities", accountId],
    queryFn: () => fetchCodexOauthModels(accountId),
    enabled: Boolean(accountId),
    staleTime: 60_000,
  });
  const fetchModels = useCallback(async () => {
    if (!accountId) throw new Error(t("dsh.codex.selectAccount"));
    const result = await capabilities.refetch();
    if (result.error) throw result.error;
    return result.data ?? [];
  }, [accountId, capabilities.refetch, t]);
  const catalog = capabilities.data ?? [];
  const preparedModels = constrainDshCodexReasoningModels(
    config.models,
    catalog,
  );
  const incompatibleModels = Object.keys(preparedModels).filter(
    (id) => preparedModels[id].options !== undefined,
  );
  const modelsValid = dshCodexReasoningModelsValid(preparedModels);
  const reasoningChoices = dshCodexReasoningChoices(config.models, catalog);
  const reasoningValid =
    !config.reasoning || reasoningChoices.includes(config.reasoning);
  const reasoningId = useId();
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const name = form.watch("name");
  const ready = Boolean(
    accountId &&
      name.trim() &&
      !status.error &&
      !savingDisabled &&
      reasoningValid &&
      modelsValid &&
      incompatibleModels.length === 0 &&
      !capabilities.isFetching,
  );
  const apply = async () => {
    if (!ready || busy) return;
    setBusy(true);
    setError("");
    try {
      const identity = form.getValues();
      await invoke("dsh_codex_bind", {
        accountId,
        provider: {
          ...identity,
          id: "openai-codex",
          name: identity.name.trim(),
          category: "official",
          settingsConfig: {
            ...config,
            models: preparedModels,
            name: identity.name.trim(),
          },
        },
      });
      await Promise.all(
        [
          ["providers", "dsh"],
          ["dsh-codex-account"],
          ["dsh-codex-editor-provider"],
          ["dsh_codex_oauth", "quota", accountId],
          ["subscription", "quota", "dsh"],
          ["managed-auth-status", "codex_oauth"],
        ].map((queryKey) => client.invalidateQueries({ queryKey })),
      );
      onApplied();
    } catch (e) {
      setError(extractErrorMessage(e));
    } finally {
      setBusy(false);
      setConfirm(false);
    }
  };
  return (
    <Form {...form}>
      <form
        id="provider-form"
        {...unsavedChangesHandlers}
        className="space-y-6"
        onSubmit={(event) => {
          event.preventDefault();
          if (ready && !busy) setConfirm(true);
        }}
      >
        <fieldset disabled={busy} className="min-w-0 space-y-6 border-0 p-0">
          <BasicFormFields form={form} />
          <p className="text-body text-fg-2">{t("dsh.codex.help")}</p>
          <CodexOAuthSection
            className="w-full max-w-lg"
            mode="select"
            selectedAccountId={accountId}
            onAccountSelect={setSelected}
            allowUnboundSelection={false}
            onManageAccounts={onManageAccounts}
          />
          <div className="space-y-2" aria-busy={capabilities.isFetching}>
            <Label htmlFor={reasoningId}>{t("dsh.codex.reasoningLabel")}</Label>
            <Select
              value={config.reasoning ?? "inherit"}
              disabled={capabilities.isFetching}
              onValueChange={(value) => {
                setModelsEdited(true);
                setConfig((current) => {
                  const next = { ...current };
                  if (value === "inherit") delete next.reasoning;
                  else next.reasoning = value as PiThinkingLevel;
                  return next;
                });
              }}
            >
              <SelectTrigger
                id={reasoningId}
                className="w-full max-w-xs"
                aria-describedby={`${reasoningId}-hint`}
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="inherit">
                  {t("dsh.codex.reasoningInherit")}
                </SelectItem>
                {config.reasoning && !reasoningValid && (
                  <SelectItem value={config.reasoning} disabled>
                    {t(`pi.form.thinkingLevels.${config.reasoning}`)}
                  </SelectItem>
                )}
                {reasoningChoices.map((level) => (
                  <SelectItem key={level} value={level}>
                    {t(`pi.form.thinkingLevels.${level}`)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <p
              id={`${reasoningId}-hint`}
              className="max-w-prose text-sm leading-relaxed text-fg-2"
            >
              {t("dsh.codex.reasoningHint")}
            </p>
            {capabilities.isFetching && (
              <p role="status" className="text-sm text-fg-2">
                {t("common.loading")}
              </p>
            )}
            {capabilities.isError && (
              <p role="status" className="text-sm text-fg-2">
                {t("dsh.codex.reasoningCapabilitiesUnavailable")}
              </p>
            )}
            {(!reasoningValid || !modelsValid) && (
              <p role="alert" className="text-sm text-danger-text">
                {t(
                  modelsValid
                    ? "dsh.codex.reasoningUnavailable"
                    : "dsh.codex.reasoningMappingInvalid",
                )}
              </p>
            )}
          </div>
          {modelsValid &&
            Object.entries(preparedModels).some(
              ([id, model]) => model !== config.models[id],
            ) && (
              <p className="max-w-prose text-sm leading-relaxed text-fg-2">
                {t("dsh.codex.reasoningMappingPreview")}
              </p>
            )}
          {incompatibleModels.map((id) => (
            <div
              key={id}
              role="alert"
              className="flex flex-wrap items-center gap-2"
            >
              <span className="break-all text-danger-text">
                {t("dsh.codex.unsupportedOptions", { model: id })}
              </span>
              <Button
                type="button"
                variant="neutral"
                onClick={() => {
                  setModelsEdited(true);
                  setConfig((current) => {
                    const model = { ...current.models[id] };
                    delete model.options;
                    return {
                      ...current,
                      models: { ...current.models, [id]: model },
                    };
                  });
                }}
              >
                {t("dsh.codex.removeOptions")}
              </Button>
            </div>
          ))}
          <OpenCodeFormFields
            modelsOnly
            allowBuiltinDefaults
            modelDialect="dsh"
            npm=""
            onNpmChange={noop}
            apiKey=""
            onApiKeyChange={noop}
            shouldShowApiKeyLink={false}
            websiteUrl=""
            baseUrl=""
            onBaseUrlChange={noop}
            headers={{}}
            onHeadersChange={noop}
            extraOptions={{}}
            onExtraOptionsChange={noop}
            fetchModels={fetchModels}
            models={preparedModels}
            onModelsChange={(models) => {
              setModelsEdited(true);
              setConfig((current) => ({
                ...current,
                models: mergeDshCodexModelEdits(
                  current.models,
                  preparedModels,
                  models,
                  catalog,
                ),
              }));
            }}
          />
        </fieldset>
        {status.error && (
          <p role="alert">{extractErrorMessage(status.error)}</p>
        )}
        {error && (
          <p role="alert" className="text-danger-text">
            {error}
          </p>
        )}
        <Button type="submit" disabled={!ready || busy || status.isPending}>
          {t("common.save")}
        </Button>
        <ConfirmDialog
          isOpen={confirm}
          onCancel={() => setConfirm(false)}
          pending={busy}
          variant="info"
          onConfirm={apply}
          title={t("common.save")}
          message={
            status.data && status.data !== accountId
              ? t("dsh.codex.confirmSwitch")
              : t("dsh.codex.confirm")
          }
        />
      </form>
    </Form>
  );
}
