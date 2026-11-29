import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { gatewayApi } from "@/lib/api/gateway";
import { useGatewayCatalogMutations } from "@/lib/query/gateway";
import type { GatewayImportCandidate } from "@/types/gateway";
import type { GatewayOverview } from "@/lib/api/gateway";
import { GatewayImportDialog } from "./GatewayImportDialog";

interface Props {
  overview?: GatewayOverview;
  onError: (reason: unknown) => void;
  onOpenGroups: () => void;
}

/** 网关设置：Agent 接入/断开、网关令牌轮换和一次性导入。 */
export function GatewaySettingsPanel({
  overview,
  onError,
  onOpenGroups,
}: Props) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const mutations = useGatewayCatalogMutations();
  const [importOpen, setImportOpen] = useState(false);
  const [candidates, setCandidates] = useState<GatewayImportCandidate[]>([]);
  const [loadingImports, setLoadingImports] = useState(false);
  const [applying, setApplying] = useState(false);
  const [agentBusy, setAgentBusy] = useState<string | null>(null);

  const refreshAll = async () => {
    await queryClient.invalidateQueries({ queryKey: ["gateway"] });
    await queryClient.invalidateQueries({ queryKey: ["providers"] });
    await queryClient.invalidateQueries({ queryKey: ["proxy"] });
  };

  const scan = async () => {
    setImportOpen(true);
    setLoadingImports(true);
    try {
      setCandidates(await gatewayApi.scanImports());
    } catch (error) {
      onError(error);
    } finally {
      setLoadingImports(false);
    }
  };

  const apply = async (chosen: GatewayImportCandidate[]) => {
    setApplying(true);
    try {
      await gatewayApi.applyImports(chosen);
      setImportOpen(false);
      await refreshAll();
    } catch (error) {
      // 错误交给对话框就地显示：设置页的横幅在弹层背后，用户看不到。
      throw error;
    } finally {
      setApplying(false);
    }
  };

  const setAgent = async (agentId: string, attached: boolean) => {
    setAgentBusy(agentId);
    try {
      if (attached) await gatewayApi.attachAgent(agentId);
      else await gatewayApi.detachAgent(agentId);
      await refreshAll();
    } catch (error) {
      onError(error);
    } finally {
      setAgentBusy(null);
    }
  };

  const rotate = async (agentId: string) => {
    try {
      await mutations.rotateToken.mutateAsync(agentId);
      await refreshAll();
    } catch (error) {
      onError(error);
    }
  };

  const attached = new Set(overview?.attachedAgents ?? []);
  return (
    <div className="space-y-4">
      <section className="space-y-2 rounded-card border border-border bg-surface p-4">
        <h2 className="text-title">
          {t("gatewaySettings.connection", { defaultValue: "Agent 接入" })}
        </h2>
        <p className="text-caption text-fg-3">
          {t("gatewaySettings.connectionHint", {
            defaultValue:
              "接入后客户端指向本地网关，首次接入需要重启一次客户端。断开会把直连供应商写回客户端。",
          })}
        </p>
        {[
          { id: "claude", name: "Claude Code" },
          { id: "codex", name: "Codex" },
        ].map((agent) => {
          const connected = attached.has(agent.id);
          return (
            <div
              key={agent.id}
              className="flex flex-wrap items-center gap-2 border-t border-border pt-2 first:border-t-0"
            >
              <span className="min-w-40 flex-1 text-body text-fg-1">
                {agent.name}
              </span>
              <Button
                size="compact"
                variant="neutral"
                disabled={agentBusy !== null}
                onClick={() => void setAgent(agent.id, !connected)}
              >
                {connected
                  ? t("gatewaySettings.detach", { defaultValue: "断开" })
                  : t("gatewaySettings.attach", { defaultValue: "接入" })}
              </Button>
              <Button
                size="compact"
                variant="quiet"
                disabled={mutations.rotateToken.isPending}
                onClick={() => void rotate(agent.id)}
              >
                {t("gatewaySettings.rotate", {
                  defaultValue: "轮换网关令牌",
                })}
              </Button>
            </div>
          );
        })}
      </section>

      <section className="space-y-2 rounded-card border border-border bg-surface p-4">
        <h2 className="text-title">
          {t("gatewaySettings.imports", { defaultValue: "从现有配置导入" })}
        </h2>
        <p className="text-caption text-fg-3">
          {t("gatewaySettings.importsHint", {
            defaultValue:
              "扫描 Claude Code、Codex 的现有供应商和旧统一供应商，先预览再选择导入。不会复制 API Key。",
          })}
        </p>
        <div className="flex flex-wrap items-center gap-2">
          <Button size="compact" variant="neutral" onClick={() => void scan()}>
            {t("gatewaySettings.scan", { defaultValue: "扫描并预览" })}
          </Button>
          <Button size="compact" variant="quiet" onClick={onOpenGroups}>
            {t("gatewaySettings.manageGroups", {
              defaultValue: "去路由组配置三层策略",
            })}
          </Button>
        </div>
      </section>

      <GatewayImportDialog
        open={importOpen}
        candidates={candidates}
        loading={loadingImports}
        busy={applying}
        onClose={() => setImportOpen(false)}
        onApply={apply}
      />
    </div>
  );
}
