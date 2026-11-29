import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { gatewayApi, type GatewayOverview } from "@/lib/api/gateway";
import { useGatewayCatalogMutations } from "@/lib/query/gateway";
import { useQueryClient } from "@tanstack/react-query";
import { Layers3 } from "lucide-react";
import type {
  GatewayModel,
  GatewayOffering,
  GatewayProvider,
} from "@/types/gateway";

interface Props {
  overview?: GatewayOverview;
  loading: boolean;
  error: unknown;
  models?: GatewayModel[];
  offerings?: GatewayOffering[];
  providers?: GatewayProvider[];
}

function Metric({ label, value }: { label: string; value: string | number }) {
  return (
    <div className="rounded-card border border-border bg-surface px-4 py-3">
      <div className="text-caption text-fg-3">{label}</div>
      <div className="mt-1 text-title font-semibold text-fg-1">{value}</div>
    </div>
  );
}

const NAME_COLLATOR = new Intl.Collator("en", {
  sensitivity: "base",
  numeric: true,
});

export function GatewayOverviewPanel({
  overview,
  loading,
  error,
  models = [],
  offerings = [],
  providers = [],
}: Props) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const mutations = useGatewayCatalogMutations();
  const [agentBusy, setAgentBusy] = useState<string | null>(null);
  const [agentError, setAgentError] = useState<string | null>(null);
  const setAgent = async (agentId: string, attached: boolean) => {
    setAgentBusy(agentId);
    setAgentError(null);
    try {
      if (attached) await gatewayApi.attachAgent(agentId);
      else await gatewayApi.detachAgent(agentId);
      await queryClient.invalidateQueries({ queryKey: ["gateway"] });
      await queryClient.invalidateQueries({ queryKey: ["proxy"] });
    } catch (reason) {
      setAgentError(String(reason));
    } finally {
      setAgentBusy(null);
    }
  };
  if (loading)
    return <div className="text-body text-fg-2">{t("common.loading")}</div>;
  if (error)
    return (
      <div className="rounded-control border border-danger/40 bg-danger/5 px-3 py-2 text-caption text-danger">
        {String(error)}
      </div>
    );
  if (!overview) return null;
  const providerNames = new Map(
    providers.map((provider) => [provider.id, provider.name]),
  );
  const offeringCounts = new Map<string, number>();
  for (const offering of offerings) {
    offeringCounts.set(
      offering.modelId,
      (offeringCounts.get(offering.modelId) ?? 0) + 1,
    );
  }
  const unifiedModels = models
    .filter((model) => (offeringCounts.get(model.id) ?? 0) > 0)
    .sort(
      (a, b) =>
        NAME_COLLATOR.compare(a.displayName, b.displayName) ||
        NAME_COLLATOR.compare(a.clientId, b.clientId),
    );
  return (
    <div className="space-y-4">
      <div className="rounded-card border border-border bg-surface px-4 py-4">
        <div className="text-caption text-fg-3">
          {t("gateway.baseUrl", { defaultValue: "网关地址" })}
        </div>
        <code className="mt-1 block text-body text-fg-1">
          {overview.gatewayBaseUrl}
        </code>
        <p className="mt-2 text-caption text-fg-2">
          {t("gateway.baseUrlHint", {
            defaultValue:
              "Claude Code 使用 /gateway，Codex 使用 /gateway/v1。首次接入需要重启一次客户端。",
          })}
        </p>
      </div>
      <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
        <Metric
          label={t("gateway.sharedSuppliers", {
            defaultValue: "共享供应商",
          })}
          value={overview.providerCount}
        />
        <Metric
          label={t("gateway.sharedAccounts", { defaultValue: "账号引用" })}
          value={overview.accountCount}
        />
        <Metric
          label={t("gateway.sharedModels", { defaultValue: "共享模型" })}
          value={overview.modelCount}
        />
        <Metric
          label={t("gateway.groups", { defaultValue: "路由组" })}
          value={overview.groupCount}
        />
      </div>
      <div className="rounded-card border border-border bg-surface px-4 py-3">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-caption text-fg-3">
            {t("gateway.agentsAttached", {
              defaultValue: "已接入 Agent：{{agents}}",
              agents: overview.attachedAgents.join("、") || "—",
            })}
          </span>
          {["claude", "codex"].map((agentId) => {
            const attached = overview.attachedAgents.includes(agentId);
            return (
              <Button
                key={agentId}
                size="compact"
                variant="neutral"
                disabled={agentBusy !== null}
                onClick={() => void setAgent(agentId, !attached)}
              >
                {attached
                  ? t("gateway.detachAgent", {
                      defaultValue: "断开 {{agent}}",
                      agent: agentId,
                    })
                  : t("gateway.attachAgent", {
                      defaultValue: "接入 {{agent}}",
                      agent: agentId,
                    })}
              </Button>
            );
          })}
          {agentError && (
            <span className="text-caption text-danger">{agentError}</span>
          )}
        </div>
      </div>
      <section className="space-y-2">
        <div className="flex flex-wrap items-end justify-between gap-2">
          <div>
            <h2 className="text-title text-fg-1">
              {t("gateway.mapping.summaryTitle", {
                defaultValue: "统一模型",
              })}
            </h2>
            <p className="text-caption text-fg-3">
              {t("gateway.mapping.summaryHint", {
                defaultValue:
                  "以下是当前映射结果；名称和供应商归属在「模型与映射」页维护。",
              })}
            </p>
          </div>
          <span className="text-caption text-fg-3">
            {t("gateway.mapping.modelCount", {
              defaultValue: "{{count}} 个模型",
              count: unifiedModels.length,
            })}
          </span>
        </div>
        {unifiedModels.length === 0 ? (
          <div className="rounded-card border border-dashed border-border px-4 py-8 text-center text-caption text-fg-2">
            {t("gateway.mapping.summaryEmpty", {
              defaultValue: "还没有统一模型。",
            })}
          </div>
        ) : (
          <div className="grid gap-3 lg:grid-cols-2">
            {unifiedModels.map((model) => {
              const mapped = offerings
                .filter((offering) => offering.modelId === model.id)
                .sort(
                  (a, b) =>
                    NAME_COLLATOR.compare(
                      providerNames.get(a.providerId) ?? a.providerId,
                      providerNames.get(b.providerId) ?? b.providerId,
                    ) ||
                    NAME_COLLATOR.compare(a.upstreamModel, b.upstreamModel),
                );
              return (
                <UnifiedModelCard
                  key={model.id}
                  model={model}
                  mapped={mapped}
                  providerNames={providerNames}
                  providerCount={offeringCounts.get(model.id) ?? 0}
                  onSave={(next) => mutations.upsertModel.mutateAsync(next)}
                  onError={setAgentError}
                />
              );
            })}
          </div>
        )}
      </section>
    </div>
  );
}

function UnifiedModelCard({
  model,
  mapped,
  providerNames,
  providerCount,
  onSave,
  onError,
}: {
  model: GatewayModel;
  mapped: GatewayOffering[];
  providerNames: Map<string, string>;
  providerCount: number;
  onSave: (model: GatewayModel) => Promise<void>;
  onError: (reason: string) => void;
}) {
  const { t } = useTranslation();
  const [editing, setEditing] = useState(false);
  const [saving, setSaving] = useState(false);
  const [displayName, setDisplayName] = useState(model.displayName);
  const [clientId, setClientId] = useState(model.clientId);
  const [aliases, setAliases] = useState(model.aliases.join(", "));
  const rootRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (editing) return;
    setDisplayName(model.displayName);
    setClientId(model.clientId);
    setAliases(model.aliases.join(", "));
  }, [editing, model]);

  const save = async () => {
    if (saving) return;
    const name = displayName.trim();
    const id = clientId.trim();
    if (!name || !id) {
      onError(t("gateway.mapping.emptyClientId"));
      return;
    }
    if (
      name === model.displayName &&
      id === model.clientId &&
      aliases === model.aliases.join(", ")
    ) {
      setEditing(false);
      return;
    }
    setSaving(true);
    try {
      await onSave({
        ...model,
        displayName: name,
        clientId: id,
        aliases: aliases
          .split(",")
          .map((item) => item.trim())
          .filter(Boolean),
        updatedAt: Math.floor(Date.now() / 1000),
      });
      setEditing(false);
    } catch (reason) {
      onError(
        t("gateway.mapping.saveFailed") +
          (reason instanceof Error ? reason.message : String(reason)),
      );
    } finally {
      setSaving(false);
    }
  };

  useEffect(() => {
    if (!editing) return;
    const listener = (event: MouseEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) void save();
    };
    document.addEventListener("mousedown", listener);
    return () => document.removeEventListener("mousedown", listener);
  });

  return (
    <article
      ref={rootRef}
      className="rounded-card border border-border bg-surface p-3"
    >
      <div className="flex items-start gap-2">
        <Layers3 className="mt-0.5 h-4 w-4 shrink-0 text-gateway-text" />
        <div className="min-w-0 flex-1">
          {!editing ? (
            <>
              <button
                type="button"
                className="max-w-full truncate text-start text-body font-medium text-fg-1 hover:underline"
                aria-label={t("gateway.mapping.editModel", {
                  name: model.displayName,
                })}
                onClick={() => setEditing(true)}
              >
                {model.displayName}
              </button>
              <div className="truncate text-caption text-fg-3">
                {model.clientId} ·{" "}
                {t("gateway.mapping.providerCount", {
                  defaultValue: "{{count}} 个供应商",
                  count: providerCount,
                })}
              </div>
            </>
          ) : (
            <div className="space-y-2">
              <Input
                aria-label={t("gateway.mapping.displayName")}
                className="h-control-sm text-caption"
                value={displayName}
                disabled={saving}
                autoFocus
                onChange={(event) => setDisplayName(event.target.value)}
              />
              <Input
                aria-label={t("gateway.mapping.clientModelId")}
                className="h-control-sm font-mono text-caption"
                value={clientId}
                disabled={saving}
                onChange={(event) => setClientId(event.target.value)}
              />
              <Input
                aria-label={t("gateway.mapping.aliases")}
                className="h-control-sm font-mono text-caption"
                value={aliases}
                disabled={saving}
                placeholder={t("gateway.mapping.aliasesHint")}
                onChange={(event) => setAliases(event.target.value)}
              />
              <Button
                size="compact"
                variant="solid"
                disabled={saving}
                onClick={() => void save()}
              >
                {t("gateway.mapping.saveEdit")}
              </Button>
            </div>
          )}
        </div>
      </div>
      <div className="mt-2 space-y-1">
        {mapped.length === 0 ? (
          <div className="rounded-control border border-dashed border-border px-2.5 py-2 text-caption text-fg-3">
            {t("gateway.mapping.summaryNoProviders")}
          </div>
        ) : (
          mapped.map((offering) => (
            <div
              key={offering.id}
              className="rounded-control border border-border bg-subtle/40 px-2.5 py-1.5 text-caption text-fg-2"
            >
              <span className="font-medium text-fg-1">
                {providerNames.get(offering.providerId) ?? offering.providerId}
              </span>{" "}
              → {offering.upstreamModel}
            </div>
          ))
        )}
      </div>
    </article>
  );
}
