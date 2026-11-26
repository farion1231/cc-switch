import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Plus, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  useGatewayCatalogMutations,
  useGatewayProviderMutations,
} from "@/lib/query/gateway";
import type {
  GatewayModel,
  GatewayOffering,
  GatewayProvider,
  UpstreamProtocol,
} from "@/types/gateway";

interface Props {
  providers: GatewayProvider[];
  models: GatewayModel[];
  offerings: GatewayOffering[];
  loading: boolean;
  onError: (reason: unknown) => void;
}

const PROTOCOLS: UpstreamProtocol[] = [
  "anthropic_messages",
  "open_ai_chat",
  "open_ai_responses",
  "gemini_native",
];

export function GatewayProviderPanel({
  providers,
  models,
  offerings,
  loading,
  onError,
}: Props) {
  const { t } = useTranslation();
  const mutations = useGatewayProviderMutations();
  const catalogMutations = useGatewayCatalogMutations();
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState("");
  const [protocol, setProtocol] =
    useState<UpstreamProtocol>("anthropic_messages");
  const [baseUrl, setBaseUrl] = useState("");

  const create = async () => {
    try {
      const now = Math.floor(Date.now() / 1000);
      await mutations.upsert.mutateAsync({
        id: crypto.randomUUID(),
        name: name.trim(),
        protocol,
        baseUrl: baseUrl.trim(),
        headers: {},
        proxyUrl: null,
        extraBody: {},
        enabled: true,
        sourceKind: null,
        sourceRef: null,
        sourceFingerprint: null,
        createdAt: now,
        updatedAt: now,
      });
      setAdding(false);
      setName("");
      setBaseUrl("");
    } catch (error) {
      onError(error);
    }
  };

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap justify-end gap-2">
        <Button
          size="compact"
          variant="quiet"
          onClick={() => {
            void catalogMutations.importAgentProviders
              .mutateAsync("claude")
              .then(() =>
                catalogMutations.importAgentProviders.mutateAsync("codex"),
              )
              .catch(onError);
          }}
        >
          <Plus className="h-3.5 w-3.5" />
          {t("gateway.importProviders", { defaultValue: "从现有 Agent 导入" })}
        </Button>
        <Button
          size="compact"
          variant="neutral"
          onClick={() => setAdding((v) => !v)}
        >
          <Plus className="h-3.5 w-3.5" />
          {t("gateway.addProvider", { defaultValue: "新增供应商" })}
        </Button>
      </div>
      {adding && (
        <div className="space-y-3 rounded-card border border-border bg-surface p-4">
          <div className="grid gap-3 md:grid-cols-3">
            <label className="space-y-1 text-caption text-fg-2">
              <span>{t("gateway.providerName", { defaultValue: "名称" })}</span>
              <input
                className="h-control w-full rounded-control border border-border-strong bg-app px-2 text-body text-fg-1"
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </label>
            <label className="space-y-1 text-caption text-fg-2">
              <span>{t("gateway.protocol", { defaultValue: "协议" })}</span>
              <select
                className="h-control w-full rounded-control border border-border-strong bg-app px-2 text-body text-fg-1"
                value={protocol}
                onChange={(e) =>
                  setProtocol(e.target.value as UpstreamProtocol)
                }
              >
                {PROTOCOLS.map((value) => (
                  <option key={value} value={value}>
                    {value}
                  </option>
                ))}
              </select>
            </label>
            <label className="space-y-1 text-caption text-fg-2">
              <span>{t("gateway.baseUrl", { defaultValue: "Base URL" })}</span>
              <input
                className="h-control w-full rounded-control border border-border-strong bg-app px-2 text-body text-fg-1"
                value={baseUrl}
                onChange={(e) => setBaseUrl(e.target.value)}
                placeholder="https://api.example.com"
              />
            </label>
          </div>
          <div className="flex justify-end gap-2">
            <Button
              size="compact"
              variant="quiet"
              onClick={() => setAdding(false)}
            >
              {t("common.cancel")}
            </Button>
            <Button
              size="compact"
              variant="solid"
              disabled={!name.trim() || !baseUrl.trim()}
              onClick={() => void create()}
            >
              {t("common.save")}
            </Button>
          </div>
        </div>
      )}
      {loading ? (
        <div className="text-body text-fg-2">{t("common.loading")}</div>
      ) : providers.length === 0 ? (
        <div className="rounded-card border border-dashed border-border px-4 py-8 text-center text-body text-fg-2">
          {t("gateway.emptyProviders", { defaultValue: "还没有网关供应商。" })}
        </div>
      ) : (
        <div className="overflow-hidden rounded-card border border-border">
          {providers.map((provider) => {
            const providerOfferings = offerings.filter(
              (item) => item.providerId === provider.id,
            );
            const modelNames = providerOfferings
              .map(
                (item) =>
                  models.find((model) => model.id === item.modelId)
                    ?.displayName,
              )
              .filter(Boolean);
            return (
              <div
                key={provider.id}
                className="flex flex-wrap items-center gap-3 border-b border-border bg-surface px-4 py-3 last:border-b-0"
              >
                <div className="min-w-48 flex-1">
                  <div className="text-body font-medium text-fg-1">
                    {provider.name}
                  </div>
                  <div className="text-caption text-fg-3">
                    {provider.protocol} · {provider.baseUrl}
                  </div>
                </div>
                <div className="text-caption text-fg-2">
                  {providerOfferings.length}{" "}
                  {t("gateway.offerings", { defaultValue: "个模型映射" })}
                  {modelNames.length > 0 ? ` · ${modelNames.join("、")}` : ""}
                </div>
                <Button
                  size="icon-compact"
                  variant="quiet"
                  aria-label={t("common.delete")}
                  onClick={() =>
                    void mutations.remove
                      .mutateAsync(provider.id)
                      .catch(onError)
                  }
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </Button>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
