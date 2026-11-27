import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Network } from "lucide-react";
import { AppPageHeader } from "@/components/shell/AppPageHeader";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { PageTabs } from "@/components/ui/page-tabs";
import {
  useGatewayAccounts,
  useGatewayCatalogMutations,
  useGatewayGroups,
  useGatewayModels,
  useGatewayOfferings,
  useGatewayOverview,
  useGatewayProviders,
} from "@/lib/query/gateway";
import { GatewayOverviewPanel } from "./GatewayOverviewPanel";
import { GatewayProviderPanel } from "./GatewayProviderPanel";
import { GatewayAccountPanel } from "./GatewayAccountPanel";
import { GatewayGroupPanel } from "./GatewayGroupPanel";
import { GatewayModelPanel } from "./GatewayModelPanel";
import { GatewayAgentPanel } from "./GatewayAgentPanel";
import { GatewayTracePanel } from "./GatewayTracePanel";
import { GatewaySettingsPanel } from "./GatewaySettingsPanel";

type GatewayTab =
  | "overview"
  | "providers"
  | "models"
  | "accounts"
  | "groups"
  | "agents"
  | "traces"
  | "settings";

export function GatewayPage() {
  const { t } = useTranslation();
  const [tab, setTab] = useState<GatewayTab>("overview");
  const [error, setError] = useState<string | null>(null);
  const overview = useGatewayOverview();
  const providers = useGatewayProviders();
  const accounts = useGatewayAccounts();
  const groups = useGatewayGroups();
  const models = useGatewayModels();
  const offerings = useGatewayOfferings();
  const mutations = useGatewayCatalogMutations();

  const onError = (reason: unknown) => {
    setError(reason instanceof Error ? reason.message : String(reason));
  };

  return (
    <>
      <AppPageHeader
        icon={<Network className="h-5 w-5" strokeWidth={1.5} />}
        title={t("gateway.pageTitle", { defaultValue: "统一网关" })}
        titleExtra={
          <Badge variant="outline" className="h-5 px-1.5 text-badge">
            {overview.data?.running
              ? t("gateway.running", { defaultValue: "服务运行中" })
              : t("gateway.stopped", { defaultValue: "服务未启动" })}
          </Badge>
        }
        actions={
          <Button
            size="compact"
            variant="neutral"
            onClick={() => {
              void mutations.ensureToken.mutateAsync("claude").catch(onError);
              void mutations.ensureToken.mutateAsync("codex").catch(onError);
            }}
          >
            {t("gateway.prepareAgents", { defaultValue: "准备 Agent 接入" })}
          </Button>
        }
      />
      <div className="min-h-0 flex-1 overflow-y-auto px-6 pb-10">
        <PageTabs
          aria-label={t("gateway.tabs", { defaultValue: "网关页签" })}
          value={tab}
          onValueChange={setTab}
          items={[
            {
              value: "overview",
              label: t("gateway.tab.overview", { defaultValue: "概览" }),
            },
            {
              value: "providers",
              label: t("gateway.tab.providers", { defaultValue: "供应商" }),
            },
            {
              value: "models",
              label: t("gateway.tab.models", { defaultValue: "模型与映射" }),
            },
            {
              value: "accounts",
              label: t("gateway.tab.accounts", { defaultValue: "账号" }),
            },
            {
              value: "groups",
              label: t("gateway.tab.groups", { defaultValue: "路由组" }),
            },
            {
              value: "agents",
              label: t("gateway.tab.agents", { defaultValue: "Agent 路由" }),
            },
            {
              value: "traces",
              label: t("gateway.tab.traces", { defaultValue: "路由轨迹" }),
            },
            {
              value: "settings",
              label: t("gateway.tab.settings", { defaultValue: "设置" }),
            },
          ]}
        />
        {error && (
          <div className="mt-3 rounded-control border border-danger/40 bg-danger/5 px-3 py-2 text-caption text-danger">
            {error}
          </div>
        )}
        <div className="pt-4">
          {tab === "overview" && (
            <GatewayOverviewPanel
              overview={overview.data}
              loading={overview.isLoading}
              error={overview.error}
            />
          )}
          {tab === "providers" && (
            <GatewayProviderPanel
              providers={providers.data ?? []}
              models={models.data ?? []}
              offerings={offerings.data ?? []}
              loading={providers.isLoading}
              onError={onError}
            />
          )}
          {tab === "models" && (
            <GatewayModelPanel
              models={models.data ?? []}
              offerings={offerings.data ?? []}
              providers={providers.data ?? []}
              loading={models.isLoading || offerings.isLoading}
              onError={onError}
            />
          )}
          {tab === "accounts" && (
            <GatewayAccountPanel
              accounts={accounts.data ?? []}
              providers={providers.data ?? []}
              loading={accounts.isLoading}
              onError={onError}
            />
          )}
          {tab === "agents" && (
            <GatewayAgentPanel
              groupIds={(groups.data ?? []).map((group) => group.id)}
              groups={groups.data ?? []}
              onError={onError}
            />
          )}
          {tab === "traces" && <GatewayTracePanel />}
          {tab === "settings" && (
            <GatewaySettingsPanel overview={overview.data} onError={onError} />
          )}
          {tab === "groups" && (
            <GatewayGroupPanel
              groups={groups.data ?? []}
              models={models.data ?? []}
              offerings={offerings.data ?? []}
              loading={groups.isLoading}
              onError={onError}
            />
          )}
        </div>
      </div>
    </>
  );
}
