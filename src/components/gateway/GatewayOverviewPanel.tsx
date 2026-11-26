import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { gatewayApi, type GatewayOverview } from "@/lib/api/gateway";
import { useQueryClient } from "@tanstack/react-query";

interface Props {
  overview?: GatewayOverview;
  loading: boolean;
  error: unknown;
}

function Metric({ label, value }: { label: string; value: string | number }) {
  return (
    <div className="rounded-card border border-border bg-surface px-4 py-3">
      <div className="text-caption text-fg-3">{label}</div>
      <div className="mt-1 text-title font-semibold text-fg-1">{value}</div>
    </div>
  );
}

export function GatewayOverviewPanel({ overview, loading, error }: Props) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [agentBusy, setAgentBusy] = useState<string | null>(null);
  const [agentError, setAgentError] = useState<string | null>(null);
  const [catalog, setCatalog] = useState<{
    count: number;
    shape: string;
  } | null>(null);
  const [catalogError, setCatalogError] = useState<string | null>(null);
  const previewCatalog = async (claudeShape: boolean) => {
    try {
      const result = (await gatewayApi.modelsJson(claudeShape)) as {
        data?: unknown[];
      };
      setCatalog({
        count: Array.isArray(result?.data) ? result.data.length : 0,
        shape: claudeShape ? "Anthropic" : "OpenAI",
      });
      setCatalogError(null);
    } catch (reason) {
      setCatalogError(String(reason));
    }
  };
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
          label={t("gateway.providers", { defaultValue: "供应商" })}
          value={overview.providerCount}
        />
        <Metric
          label={t("gateway.accounts", { defaultValue: "账号" })}
          value={overview.accountCount}
        />
        <Metric
          label={t("gateway.models", { defaultValue: "模型" })}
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
      <div className="rounded-card border border-border bg-surface px-4 py-3">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-caption text-fg-3">
            {t("gateway.catalogPreview", { defaultValue: "模型目录预览" })}
          </span>
          <Button
            size="compact"
            variant="quiet"
            onClick={() => void previewCatalog(true)}
          >
            Claude
          </Button>
          <Button
            size="compact"
            variant="quiet"
            onClick={() => void previewCatalog(false)}
          >
            Codex / OpenAI
          </Button>
          {catalog && (
            <span className="text-caption text-fg-2">
              {catalog.shape} · {catalog.count}
            </span>
          )}
          {catalogError && (
            <span className="text-caption text-danger">{catalogError}</span>
          )}
        </div>
      </div>
    </div>
  );
}
