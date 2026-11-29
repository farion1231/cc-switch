import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Network } from "lucide-react";
import { AppPageHeader } from "@/components/shell/AppPageHeader";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { PageTabs } from "@/components/ui/page-tabs";
import {
  useGatewayCatalogMutations,
  useGatewayGroups,
  useGatewayModels,
  useGatewayOfferings,
  useGatewayOverview,
  useGatewayProviders,
} from "@/lib/query/gateway";
import { GatewayOverviewPanel } from "./GatewayOverviewPanel";
import { GatewayGroupPanel } from "./GatewayGroupPanel";
import { GatewayTracePanel } from "./GatewayTracePanel";
import { GatewaySettingsPanel } from "./GatewaySettingsPanel";
import { GatewayModelPanel } from "./GatewayModelPanel";

type GatewayTab = "overview" | "groups" | "models" | "traces" | "settings";

interface GatewayPageProps {
  /** 从 Agent 网关页打开时定位到路由组；`__new__` 表示直接新建。 */
  initialGroupId?: string | null;
}

export function GatewayPage({ initialGroupId }: GatewayPageProps = {}) {
  const { t } = useTranslation();
  const [tab, setTab] = useState<GatewayTab>(
    initialGroupId ? "groups" : "overview",
  );
  const [error, setError] = useState<string | null>(null);
  const overview = useGatewayOverview();
  const groups = useGatewayGroups();
  const models = useGatewayModels();
  const offerings = useGatewayOfferings();
  const providers = useGatewayProviders();
  const mutations = useGatewayCatalogMutations();

  useEffect(() => {
    if (initialGroupId) setTab("groups");
  }, [initialGroupId]);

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
              value: "groups",
              label: t("gateway.tab.groups", { defaultValue: "路由组" }),
            },
            {
              value: "models",
              label: t("gateway.tab.models", { defaultValue: "模型与映射" }),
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
              models={models.data ?? []}
              offerings={offerings.data ?? []}
              providers={providers.data ?? []}
            />
          )}
          {tab === "traces" && <GatewayTracePanel />}
          {tab === "models" && (
            <GatewayModelPanel
              models={models.data ?? []}
              offerings={offerings.data ?? []}
              providers={providers.data ?? []}
              loading={models.isLoading || offerings.isLoading}
              onError={onError}
            />
          )}
          {tab === "settings" && (
            <GatewaySettingsPanel
              overview={overview.data}
              onError={onError}
              onOpenGroups={() => setTab("groups")}
            />
          )}
          {tab === "groups" && (
            <GatewayGroupPanel
              groups={groups.data ?? []}
              models={models.data ?? []}
              offerings={offerings.data ?? []}
              loading={groups.isLoading}
              initialGroupId={
                initialGroupId === "__new__" ? null : initialGroupId
              }
              initialAdding={initialGroupId === "__new__"}
              onError={onError}
            />
          )}
        </div>
      </div>
    </>
  );
}
