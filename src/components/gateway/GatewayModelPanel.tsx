import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Plus, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useGatewayCatalogMutations } from "@/lib/query/gateway";
import type {
  GatewayModel,
  GatewayOffering,
  GatewayProvider,
  UpstreamProtocol,
} from "@/types/gateway";

interface Props {
  models: GatewayModel[];
  offerings: GatewayOffering[];
  providers: GatewayProvider[];
  loading: boolean;
  onError: (reason: unknown) => void;
}

const PROTOCOLS: UpstreamProtocol[] = [
  "anthropic_messages",
  "open_ai_chat",
  "open_ai_responses",
  "gemini_native",
];

/** 模型与模型映射：模型是客户端看到的统一 ID，映射是某供应商的上游 ID 和协议覆盖。 */
export function GatewayModelPanel({
  models,
  offerings,
  providers,
  loading,
  onError,
}: Props) {
  const { t } = useTranslation();
  const mutations = useGatewayCatalogMutations();
  const [addingModel, setAddingModel] = useState(false);
  const [clientId, setClientId] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [addingOffering, setAddingOffering] = useState(false);
  const [providerId, setProviderId] = useState(providers[0]?.id ?? "");
  const [modelId, setModelId] = useState(models[0]?.id ?? "");
  const [upstreamModel, setUpstreamModel] = useState("");
  const [protocol, setProtocol] = useState<UpstreamProtocol | "">("");

  const providerName = (id: string) =>
    providers.find((provider) => provider.id === id)?.name ?? id;
  const modelName = (id: string) =>
    models.find((model) => model.id === id)?.displayName ?? id;

  const createModel = async () => {
    try {
      const now = Math.floor(Date.now() / 1000);
      await mutations.upsertModel.mutateAsync({
        id: crypto.randomUUID(),
        clientId: clientId.trim(),
        displayName: displayName.trim() || clientId.trim(),
        family: null,
        contextWindow: null,
        maxOutputTokens: null,
        inputModalities: ["text"],
        reasoningLevels: [],
        defaultReasoningLevel: null,
        aliases: [],
        enabled: true,
        createdAt: now,
        updatedAt: now,
      });
      setAddingModel(false);
      setClientId("");
      setDisplayName("");
    } catch (error) {
      onError(error);
    }
  };

  const createOffering = async () => {
    try {
      const now = Math.floor(Date.now() / 1000);
      await mutations.upsertOffering.mutateAsync({
        id: crypto.randomUUID(),
        providerId,
        modelId,
        upstreamModel: upstreamModel.trim(),
        protocolOverride: protocol || null,
        enabled: true,
        contextWindowOverride: null,
        inputModalitiesOverride: null,
        reasoningLevelsOverride: null,
        createdAt: now,
        updatedAt: now,
      });
      setAddingOffering(false);
      setUpstreamModel("");
      setProtocol("");
    } catch (error) {
      onError(error);
    }
  };

  if (loading) {
    return <div className="text-body text-fg-2">{t("common.loading")}</div>;
  }

  return (
    <div className="space-y-5">
      <section className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="text-title">
            {t("gateway.modelsTitle", { defaultValue: "模型目录" })}
          </h2>
          <Button
            size="compact"
            variant="neutral"
            onClick={() => setAddingModel((value) => !value)}
          >
            <Plus className="h-3.5 w-3.5" />
            {t("gateway.addModel", { defaultValue: "新增模型" })}
          </Button>
        </div>
        {addingModel && (
          <div className="flex flex-wrap items-end gap-3 rounded-card border border-border bg-surface p-4">
            <label className="min-w-40 flex-1 space-y-1 text-caption text-fg-2">
              <span>
                {t("gateway.clientModelId", { defaultValue: "客户端模型 ID" })}
              </span>
              <input
                className="h-control w-full rounded-control border border-border-strong bg-app px-2 text-body text-fg-1"
                value={clientId}
                onChange={(event) => setClientId(event.target.value)}
                placeholder="claude-sonnet-4-6"
              />
            </label>
            <label className="min-w-40 flex-1 space-y-1 text-caption text-fg-2">
              <span>
                {t("gateway.displayName", { defaultValue: "显示名" })}
              </span>
              <input
                className="h-control w-full rounded-control border border-border-strong bg-app px-2 text-body text-fg-1"
                value={displayName}
                onChange={(event) => setDisplayName(event.target.value)}
              />
            </label>
            <Button
              size="compact"
              variant="solid"
              disabled={!clientId.trim()}
              onClick={() => void createModel()}
            >
              {t("common.save")}
            </Button>
          </div>
        )}
        {models.length === 0 ? (
          <div className="rounded-card border border-dashed border-border px-4 py-8 text-center text-body text-fg-2">
            {t("gateway.emptyModels", { defaultValue: "还没有模型。" })}
          </div>
        ) : (
          <div className="overflow-hidden rounded-card border border-border">
            {models.map((model) => (
              <div
                key={model.id}
                className="flex flex-wrap items-center gap-3 border-b border-border bg-surface px-4 py-3 last:border-b-0"
              >
                <div className="min-w-48 flex-1">
                  <div className="text-body font-medium text-fg-1">
                    {model.displayName}
                  </div>
                  <div className="text-caption text-fg-3">
                    {model.clientId}
                    {model.contextWindow
                      ? ` · ${model.contextWindow.toLocaleString()} tokens`
                      : ""}
                  </div>
                </div>
                <Button
                  size="icon-compact"
                  variant="quiet"
                  aria-label={t("common.delete")}
                  onClick={() =>
                    void mutations.removeModel
                      .mutateAsync(model.id)
                      .catch(onError)
                  }
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </Button>
              </div>
            ))}
          </div>
        )}
      </section>

      <section className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="text-title">
              {t("gateway.offeringsTitle", { defaultValue: "模型映射" })}
            </h2>
            <p className="text-caption text-fg-3">
              {t("gateway.offeringsHint", {
                defaultValue:
                  "同一个模型可以由多个供应商提供；这里指定每家实际请求的上游模型 ID。",
              })}
            </p>
          </div>
          <Button
            size="compact"
            variant="neutral"
            disabled={models.length === 0 || providers.length === 0}
            onClick={() => setAddingOffering((value) => !value)}
          >
            <Plus className="h-3.5 w-3.5" />
            {t("gateway.addOffering", { defaultValue: "新增映射" })}
          </Button>
        </div>
        {addingOffering && (
          <div className="grid gap-3 rounded-card border border-border bg-surface p-4 md:grid-cols-4">
            <label className="space-y-1 text-caption text-fg-2">
              <span>{t("gateway.provider", { defaultValue: "供应商" })}</span>
              <select
                className="h-control w-full rounded-control border border-border-strong bg-app px-2 text-body text-fg-1"
                value={providerId}
                onChange={(event) => setProviderId(event.target.value)}
              >
                {providers.map((provider) => (
                  <option key={provider.id} value={provider.id}>
                    {provider.name}
                  </option>
                ))}
              </select>
            </label>
            <label className="space-y-1 text-caption text-fg-2">
              <span>{t("gateway.model", { defaultValue: "模型" })}</span>
              <select
                className="h-control w-full rounded-control border border-border-strong bg-app px-2 text-body text-fg-1"
                value={modelId}
                onChange={(event) => setModelId(event.target.value)}
              >
                {models.map((model) => (
                  <option key={model.id} value={model.id}>
                    {model.displayName}
                  </option>
                ))}
              </select>
            </label>
            <label className="space-y-1 text-caption text-fg-2">
              <span>
                {t("gateway.upstreamModel", { defaultValue: "上游模型 ID" })}
              </span>
              <input
                className="h-control w-full rounded-control border border-border-strong bg-app px-2 text-body text-fg-1"
                value={upstreamModel}
                onChange={(event) => setUpstreamModel(event.target.value)}
              />
            </label>
            <label className="space-y-1 text-caption text-fg-2">
              <span>
                {t("gateway.protocolOverride", { defaultValue: "协议覆盖" })}
              </span>
              <select
                className="h-control w-full rounded-control border border-border-strong bg-app px-2 text-body text-fg-1"
                value={protocol}
                onChange={(event) =>
                  setProtocol(event.target.value as UpstreamProtocol | "")
                }
              >
                <option value="">
                  {t("gateway.followProvider", { defaultValue: "跟随供应商" })}
                </option>
                {PROTOCOLS.map((value) => (
                  <option key={value} value={value}>
                    {value}
                  </option>
                ))}
              </select>
            </label>
            <div className="flex justify-end md:col-span-4">
              <Button
                size="compact"
                variant="solid"
                disabled={!upstreamModel.trim()}
                onClick={() => void createOffering()}
              >
                {t("common.save")}
              </Button>
            </div>
          </div>
        )}
        {offerings.length === 0 ? (
          <div className="rounded-card border border-dashed border-border px-4 py-8 text-center text-body text-fg-2">
            {t("gateway.emptyOfferings", { defaultValue: "还没有模型映射。" })}
          </div>
        ) : (
          <div className="overflow-hidden rounded-card border border-border">
            {offerings.map((offering) => (
              <div
                key={offering.id}
                className="flex flex-wrap items-center gap-3 border-b border-border bg-surface px-4 py-3 last:border-b-0"
              >
                <div className="min-w-48 flex-1">
                  <div className="text-body font-medium text-fg-1">
                    {modelName(offering.modelId)}
                  </div>
                  <div className="text-caption text-fg-3">
                    {providerName(offering.providerId)} →{" "}
                    {offering.upstreamModel}
                    {offering.protocolOverride
                      ? ` · ${offering.protocolOverride}`
                      : ""}
                  </div>
                </div>
                <Button
                  size="icon-compact"
                  variant="quiet"
                  aria-label={t("common.delete")}
                  onClick={() =>
                    void mutations.removeOffering
                      .mutateAsync(offering.id)
                      .catch(onError)
                  }
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </Button>
              </div>
            ))}
          </div>
        )}
      </section>
    </div>
  );
}
