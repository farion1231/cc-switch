import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import {
  gatewayKeys,
  useGatewayAgentRoute,
  useGatewayCatalogMutations,
} from "@/lib/query/gateway";
import type { GatewayGroup } from "@/types/gateway";

interface Props {
  groupIds: string[];
  groups: GatewayGroup[];
  onError: (reason: unknown) => void;
}

const AGENTS = [
  { id: "claude", name: "Claude Code" },
  { id: "codex", name: "Codex" },
];

/** Agent 的默认路由组、允许组和启用状态。接入/断开仍在概览页。 */
export function GatewayAgentPanel({ groupIds, groups, onError }: Props) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const mutations = useGatewayCatalogMutations();
  const [drafts, setDrafts] = useState<
    Record<string, { group: string; allowed: string[]; enabled: boolean }>
  >({});
  const claude = useGatewayAgentRoute("claude");
  const codex = useGatewayAgentRoute("codex");

  useEffect(() => {
    const next: typeof drafts = {};
    for (const agent of AGENTS) {
      const route = agent.id === "claude" ? claude.data : codex.data;
      if (!route) continue;
      next[agent.id] = {
        group: route.defaultGroupId ?? groupIds[0] ?? "",
        allowed: route.allowedGroupIds,
        enabled: route.enabled,
      };
    }
    setDrafts((current) => ({ ...next, ...current }));
    // 只在首次加载路由时填默认值；用户改过的草稿不覆盖
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [claude.data?.updatedAt, codex.data?.updatedAt, groupIds.join(",")]);

  const save = async (agentId: string) => {
    const draft = drafts[agentId];
    if (!draft) return;
    const current = agentId === "claude" ? claude.data : codex.data;
    try {
      await mutations.setAgentRoute.mutateAsync({
        agentId,
        displayName: current?.displayName ?? agentId,
        defaultGroupId: draft.group || null,
        defaultModelId: current?.defaultModelId ?? null,
        allowedGroupIds: draft.allowed,
        enabled: draft.enabled,
        updatedAt: Math.floor(Date.now() / 1000),
      });
      await queryClient.invalidateQueries({
        queryKey: gatewayKeys.agentRoute(agentId),
      });
    } catch (error) {
      onError(error);
    }
  };

  const setDraft = (
    agentId: string,
    patch: Partial<{ group: string; allowed: string[]; enabled: boolean }>,
  ) =>
    setDrafts((current) => ({
      ...current,
      [agentId]: {
        group: current[agentId]?.group ?? groupIds[0] ?? "",
        allowed: current[agentId]?.allowed ?? groupIds,
        enabled: current[agentId]?.enabled ?? true,
        ...patch,
      },
    }));

  if (groupIds.length === 0) {
    return (
      <div className="rounded-card border border-dashed border-border px-4 py-8 text-center text-body text-fg-2">
        {t("gateway.agentNeedsGroup", {
          defaultValue: "先创建路由组，才能给 Agent 指定默认组。",
        })}
      </div>
    );
  }

  return (
    <div className="space-y-3">
      {AGENTS.map((agent) => {
        const draft = drafts[agent.id] ?? {
          group: groupIds[0] ?? "",
          allowed: groupIds,
          enabled: true,
        };
        return (
          <div
            key={agent.id}
            className="space-y-3 rounded-card border border-border bg-surface p-4"
          >
            <div className="flex flex-wrap items-center gap-3">
              <div className="min-w-40 flex-1">
                <div className="text-body font-medium text-fg-1">
                  {agent.name}
                </div>
                <div className="text-caption text-fg-3">{agent.id}</div>
              </div>
              <label className="flex items-center gap-2 text-caption text-fg-2">
                <input
                  type="checkbox"
                  checked={draft.enabled}
                  onChange={(event) =>
                    setDraft(agent.id, { enabled: event.target.checked })
                  }
                />
                {t("gateway.agentEnabled", { defaultValue: "允许使用网关" })}
              </label>
            </div>
            <label className="block max-w-md space-y-1 text-caption text-fg-2">
              <span>
                {t("gateway.defaultGroup", { defaultValue: "默认路由组" })}
              </span>
              <select
                className="h-control w-full rounded-control border border-border-strong bg-app px-2 text-body text-fg-1"
                value={draft.group}
                onChange={(event) =>
                  setDraft(agent.id, { group: event.target.value })
                }
              >
                {groups.map((group) => (
                  <option key={group.id} value={group.id}>
                    {group.name}
                  </option>
                ))}
              </select>
            </label>
            <div className="space-y-1 text-caption text-fg-2">
              <span>
                {t("gateway.allowedGroups", { defaultValue: "允许的路由组" })}
              </span>
              <div className="flex flex-wrap gap-3">
                {groups.map((group) => (
                  <label key={group.id} className="flex items-center gap-1.5">
                    <input
                      type="checkbox"
                      checked={draft.allowed.includes(group.id)}
                      onChange={(event) => {
                        const allowed = event.target.checked
                          ? [...draft.allowed, group.id]
                          : draft.allowed.filter((id) => id !== group.id);
                        setDraft(agent.id, { allowed });
                      }}
                    />
                    {group.name}
                  </label>
                ))}
              </div>
            </div>
            <div className="flex justify-end">
              <Button
                size="compact"
                variant="solid"
                disabled={mutations.setAgentRoute.isPending}
                onClick={() => void save(agent.id)}
              >
                {t("common.save")}
              </Button>
            </div>
          </div>
        );
      })}
    </div>
  );
}
