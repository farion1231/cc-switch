import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowDown, ArrowUp, Plus, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { gatewayApi } from "@/lib/api/gateway";
import {
  useGatewayCatalogMutations,
  useGatewayGroup,
  useGatewayGroupMembers,
} from "@/lib/query/gateway";
import type {
  GatewayGroup,
  GatewayGroupMember,
  GatewayModel,
  GatewayOffering,
} from "@/types/gateway";
import { GatewayPolicyForm } from "./GatewayPolicyForm";

interface Props {
  groupId: string;
  models: GatewayModel[];
  offerings: GatewayOffering[];
  onClose: () => void;
  onError: (reason: unknown) => void;
}

export function GatewayGroupEditor({
  groupId,
  models,
  offerings,
  onClose,
  onError,
}: Props) {
  const { t } = useTranslation();
  const query = useGatewayGroup(groupId);
  const members = useGatewayGroupMembers(groupId);
  const mutations = useGatewayCatalogMutations();
  const [modelPolicy, setModelPolicy] = useState("");
  const [accountPolicy, setAccountPolicy] = useState("");
  const [status, setStatus] = useState<string | null>(null);
  const [selectedOffering, setSelectedOffering] = useState("");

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

  const addMember = async () => {
    if (!selectedOffering) return;
    try {
      const now = Math.floor(Date.now() / 1000);
      const current = members.data ?? [];
      await mutations.setMember.mutateAsync({
        id: crypto.randomUUID(),
        groupId,
        offeringId: selectedOffering,
        priority: current.length,
        weight: 1,
        enabled: true,
        accountPolicyOverride: null,
        createdAt: now,
        updatedAt: now,
      });
      setSelectedOffering("");
      await members.refetch();
    } catch (error) {
      onError(error);
    }
  };

  const removeMember = async (member: GatewayGroupMember) => {
    try {
      await mutations.setMember.mutateAsync({
        ...member,
        enabled: false,
        updatedAt: Math.floor(Date.now() / 1000),
      });
      await members.refetch();
    } catch (error) {
      onError(error);
    }
  };

  const moveMember = async (member: GatewayGroupMember, delta: -1 | 1) => {
    const current = [...(members.data ?? [])].sort(
      (a, b) => a.priority - b.priority,
    );
    const index = current.findIndex((item) => item.id === member.id);
    const target = index + delta;
    if (index < 0 || target < 0 || target >= current.length) return;
    const reordered = [...current];
    const [moved] = reordered.splice(index, 1);
    reordered.splice(target, 0, moved);
    try {
      await mutations.reorderMembers.mutateAsync({
        groupId,
        orderedIds: reordered.map((item) => item.id),
      });
      await members.refetch();
    } catch (error) {
      onError(error);
    }
  };

  const offeringLabel = (offering: GatewayOffering) => {
    const model = models.find((item) => item.id === offering.modelId);
    return `${model?.displayName ?? offering.modelId} · ${offering.upstreamModel}`;
  };
  const memberLabel = (offeringId: string) => {
    const offering = offerings.find((item) => item.id === offeringId);
    return offering ? offeringLabel(offering) : offeringId;
  };
  const sortedMembers = [...(members.data ?? [])].sort(
    (a, b) => a.priority - b.priority,
  );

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
    <div className="space-y-4 rounded-card border border-border bg-surface p-4">
      <div className="space-y-2">
        <div className="flex flex-wrap items-end gap-2">
          <label className="min-w-64 flex-1 space-y-1 text-caption text-fg-2">
            <span>
              {t("gateway.members", { defaultValue: "成员（按顺序尝试）" })}
            </span>
            <select
              className="h-control w-full rounded-control border border-border-strong bg-app px-2 text-body text-fg-1"
              value={selectedOffering}
              onChange={(event) => setSelectedOffering(event.target.value)}
            >
              <option value="">
                {t("gateway.chooseOffering", { defaultValue: "选择模型映射" })}
              </option>
              {offerings.map((offering) => (
                <option key={offering.id} value={offering.id}>
                  {offeringLabel(offering)}
                </option>
              ))}
            </select>
          </label>
          <Button
            size="compact"
            variant="neutral"
            disabled={!selectedOffering}
            onClick={() => void addMember()}
          >
            <Plus className="h-3.5 w-3.5" />
            {t("gateway.addMember", { defaultValue: "添加成员" })}
          </Button>
        </div>
        {sortedMembers.length === 0 ? (
          <div className="rounded-card border border-dashed border-border px-4 py-6 text-center text-caption text-fg-2">
            {t("gateway.emptyMembers", {
              defaultValue: "这个组还没有成员；先从上面的映射里添加。",
            })}
          </div>
        ) : (
          <div className="overflow-hidden rounded-card border border-border">
            {sortedMembers.map((member, index) => (
              <div
                key={member.id}
                className="flex flex-wrap items-center gap-2 border-b border-border bg-surface px-3 py-2 last:border-b-0"
              >
                <span className="w-6 text-caption text-fg-3">{index + 1}</span>
                <span className="min-w-0 flex-1 truncate text-body text-fg-1">
                  {memberLabel(member.offeringId)}
                </span>
                <Button
                  size="icon-compact"
                  variant="quiet"
                  aria-label={t("gateway.moveUp", { defaultValue: "上移" })}
                  disabled={index === 0}
                  onClick={() => void moveMember(member, -1)}
                >
                  <ArrowUp className="h-3.5 w-3.5" />
                </Button>
                <Button
                  size="icon-compact"
                  variant="quiet"
                  aria-label={t("gateway.moveDown", { defaultValue: "下移" })}
                  disabled={index === sortedMembers.length - 1}
                  onClick={() => void moveMember(member, 1)}
                >
                  <ArrowDown className="h-3.5 w-3.5" />
                </Button>
                <Button
                  size="icon-compact"
                  variant="quiet"
                  aria-label={t("common.delete")}
                  onClick={() => void removeMember(member)}
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </Button>
              </div>
            ))}
          </div>
        )}
      </div>

      <GatewayPolicyForm
        modelPolicy={modelPolicy}
        accountPolicy={accountPolicy}
        onModelPolicyChange={setModelPolicy}
        onAccountPolicyChange={setAccountPolicy}
      />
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
