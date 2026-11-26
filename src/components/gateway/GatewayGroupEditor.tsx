import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { gatewayApi } from "@/lib/api/gateway";
import {
  useGatewayCatalogMutations,
  useGatewayGroup,
} from "@/lib/query/gateway";
import type { GatewayGroup } from "@/types/gateway";

interface Props {
  groupId: string;
  onClose: () => void;
  onError: (reason: unknown) => void;
}

export function GatewayGroupEditor({ groupId, onClose, onError }: Props) {
  const { t } = useTranslation();
  const query = useGatewayGroup(groupId);
  const mutations = useGatewayCatalogMutations();
  const [modelPolicy, setModelPolicy] = useState("");
  const [accountPolicy, setAccountPolicy] = useState("");
  const [status, setStatus] = useState<string | null>(null);

  useEffect(() => {
    if (!query.data) return;
    setModelPolicy(JSON.stringify(query.data.modelPolicy, null, 2));
    setAccountPolicy(JSON.stringify(query.data.accountPolicy, null, 2));
  }, [query.data]);

  const parse = (text: string, kind: string) => {
    try {
      return JSON.parse(text) as Record<string, unknown>;
    } catch (error) {
      throw new Error(`${kind} JSON 无效: ${String(error)}`);
    }
  };

  const validate = async () => {
    try {
      setStatus(null);
      await gatewayApi.validateModelPolicy(parse(modelPolicy, "L1"));
      await gatewayApi.validateAccountPolicy(parse(accountPolicy, "L2"));
      setStatus(t("gateway.policyValid", { defaultValue: "两层策略校验通过" }));
    } catch (error) {
      onError(error);
    }
  };

  const save = async () => {
    if (!query.data) return;
    try {
      setStatus(null);
      const next: GatewayGroup = {
        ...query.data,
        modelPolicy: parse(
          modelPolicy,
          "L1",
        ) as unknown as GatewayGroup["modelPolicy"],
        accountPolicy: parse(
          accountPolicy,
          "L2",
        ) as unknown as GatewayGroup["accountPolicy"],
        updatedAt: Math.floor(Date.now() / 1000),
      };
      await mutations.upsertGroup.mutateAsync(next);
      setStatus(t("gateway.policySaved", { defaultValue: "已保存" }));
    } catch (error) {
      onError(error);
    }
  };

  if (query.isLoading) {
    return <div className="text-caption text-fg-2">{t("common.loading")}</div>;
  }
  if (!query.data) {
    return (
      <div className="text-caption text-danger">
        {t("gateway.groupMissing", { defaultValue: "Route group not found" })}
      </div>
    );
  }

  return (
    <div className="space-y-3 rounded-card border border-border bg-surface p-4">
      <div className="grid gap-3 lg:grid-cols-2">
        <label className="space-y-1 text-caption text-fg-2">
          <span>
            L1 · {t("gateway.modelPolicy", { defaultValue: "模型层策略" })}
          </span>
          <textarea
            className="min-h-64 w-full rounded-control border border-border-strong bg-app p-2 font-mono text-caption text-fg-1"
            value={modelPolicy}
            onChange={(event) => setModelPolicy(event.target.value)}
          />
        </label>
        <label className="space-y-1 text-caption text-fg-2">
          <span>
            L2 · {t("gateway.accountPolicy", { defaultValue: "账号层策略" })}
          </span>
          <textarea
            className="min-h-64 w-full rounded-control border border-border-strong bg-app p-2 font-mono text-caption text-fg-1"
            value={accountPolicy}
            onChange={(event) => setAccountPolicy(event.target.value)}
          />
        </label>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <Button size="compact" variant="quiet" onClick={() => void validate()}>
          {t("gateway.validatePolicy", { defaultValue: "校验两层策略" })}
        </Button>
        <Button size="compact" variant="solid" onClick={() => void save()}>
          {t("common.save")}
        </Button>
        <Button size="compact" variant="quiet" onClick={onClose}>
          {t("common.close", { defaultValue: "关闭" })}
        </Button>
        {status && <span className="text-caption text-fg-2">{status}</span>}
      </div>
    </div>
  );
}
