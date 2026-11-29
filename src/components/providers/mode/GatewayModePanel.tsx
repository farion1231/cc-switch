import { useEffect, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { DndContext, closestCenter, type DragEndEvent } from "@dnd-kit/core";
import {
  SortableContext,
  arrayMove,
  useSortable,
  verticalListSortingStrategy,
} from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import { GripVertical, MoreHorizontal, Network, Pencil } from "lucide-react";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { gatewayApi } from "@/lib/api/gateway";
import {
  useGatewayAgentRoute,
  useGatewayCatalogMutations,
  useGatewayGroups,
} from "@/lib/query/gateway";
import { useAppMode } from "@/lib/query/proxy";
import type { GatewayAgentRoute, GatewayGroup } from "@/types/gateway";
import { GatewayAgentGroupEditor } from "./GatewayAgentGroupEditor";

interface Props {
  app: "claude" | "codex";
}

/**
 * 应用页的「网关」页签：只选择这个 Agent 使用哪个路由组。
 *
 * 供应商、账号、模型和三层策略都在全局网关页维护；这里既不新增供应商，
 * 也不重复维护策略，避免同一配置出现两个入口。
 */
export function GatewayModePanel({ app }: Props) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const groups = useGatewayGroups();
  const route = useGatewayAgentRoute(app);
  const mutations = useGatewayCatalogMutations();
  const mode = useAppMode(app);
  const gatewayAttached =
    mode.data?.mode === "gateway" && Boolean(mode.data.attached);
  const [selected, setSelected] = useState<string>("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [order, setOrder] = useState<string[]>([]);
  const [editingGroup, setEditingGroup] = useState<GatewayGroup | null>(null);

  useEffect(() => {
    if (route.data?.defaultGroupId) {
      setSelected(route.data.defaultGroupId);
    }
  }, [route.data?.defaultGroupId]);

  const enabledGroups = (groups.data ?? []).filter((group) => group.enabled);
  useEffect(() => {
    setOrder(enabledGroups.map((group) => group.id));
  }, [groups.data]);
  const orderedGroups = order
    .map((id) => enabledGroups.find((group) => group.id === id))
    .filter((group): group is GatewayGroup => Boolean(group));
  for (const group of enabledGroups) {
    if (!orderedGroups.some((item) => item.id === group.id)) {
      orderedGroups.push(group);
    }
  }
  const policySummary = (group: GatewayGroup) =>
    t("gateway.policySummary", {
      defaultValue:
        "网关 {{gateway}} · 模型 {{model}} · 供应商 {{supplier}} · {{stage}}",
      gateway: t(
        `gateway.policyLabel.strategy.${group.gatewayPolicy.strategy}`,
      ),
      model: t(`gateway.policyLabel.strategy.${group.modelPolicy.strategy}`),
      supplier: t(
        `gateway.policyLabel.strategy.${group.accountPolicy.strategy}`,
      ),
      stage: t(`gateway.stageMode.${group.stageMode}`),
    });

  const choose = async (group: GatewayGroup) => {
    setBusy(true);
    setError(null);
    try {
      const current: GatewayAgentRoute | null = route.data ?? null;
      await mutations.setAgentRoute.mutateAsync({
        agentId: app,
        displayName: current?.displayName ?? app,
        defaultGroupId: group.id,
        defaultModelId: group.defaultModelId ?? null,
        allowedGroupIds: [group.id],
        enabled: true,
        updatedAt: Math.floor(Date.now() / 1000),
      });
      // 切组后也要重新接入一次：客户端里的模型菜单和默认模型要跟着新组刷新。
      await gatewayApi.attachAgent(app);
      setSelected(group.id);
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["providers", app] }),
        queryClient.invalidateQueries({ queryKey: ["gateway"] }),
        queryClient.invalidateQueries({ queryKey: ["proxy"] }),
      ]);
      await Promise.all([mode.refetch(), route.refetch()]);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setBusy(false);
    }
  };

  const onDragEnd = (event: DragEndEvent) => {
    if (!event.over || event.active.id === event.over.id) return;
    const oldIndex = orderedGroups.findIndex(
      (group) => group.id === event.active.id,
    );
    const newIndex = orderedGroups.findIndex(
      (group) => group.id === event.over?.id,
    );
    if (oldIndex < 0 || newIndex < 0) return;
    const next = arrayMove(orderedGroups, oldIndex, newIndex);
    setOrder(next.map((group) => group.id));
    void gatewayApi
      .reorderGroups(next.map((group) => group.id))
      .catch((reason) =>
        setError(reason instanceof Error ? reason.message : String(reason)),
      );
  };

  const remove = async (group: GatewayGroup) => {
    setBusy(true);
    setError(null);
    try {
      await mutations.removeGroup.mutateAsync(group.id);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-3">
      {error && (
        <div
          role="alert"
          className="rounded-control border border-danger/40 bg-danger/5 px-3 py-2 text-caption text-danger"
        >
          {error}
        </div>
      )}

      {groups.isLoading || route.isLoading ? (
        <div className="text-body text-fg-2">{t("common.loading")}</div>
      ) : enabledGroups.length === 0 ? (
        <div className="rounded-card border border-dashed border-border px-4 py-8 text-center text-body text-fg-2">
          {t("gateway.agentNeedsGroup", {
            defaultValue: "先在全局网关页创建路由组，再回来选择。",
          })}
        </div>
      ) : (
        <DndContext collisionDetection={closestCenter} onDragEnd={onDragEnd}>
          <SortableContext
            items={orderedGroups.map((group) => group.id)}
            strategy={verticalListSortingStrategy}
          >
            <div className="space-y-2">
              {orderedGroups.map((group) => (
                <SortableGatewayGroup
                  key={group.id}
                  group={group}
                  active={gatewayAttached && selected === group.id}
                  busy={busy}
                  policySummary={policySummary(group)}
                  onChoose={() => void choose(group)}
                  onEdit={() => setEditingGroup(group)}
                  onRemove={() => void remove(group)}
                />
              ))}
            </div>
          </SortableContext>
        </DndContext>
      )}
      {editingGroup && (
        <GatewayAgentGroupEditor
          app={app}
          groupId={editingGroup.id}
          groupName={editingGroup.name}
          onClose={() => setEditingGroup(null)}
          onError={(reason) =>
            setError(reason instanceof Error ? reason.message : String(reason))
          }
        />
      )}
    </div>
  );
}

function SortableGatewayGroup({
  group,
  active,
  busy,
  policySummary,
  onChoose,
  onEdit,
  onRemove,
}: {
  group: GatewayGroup;
  active: boolean;
  busy: boolean;
  policySummary: string;
  onChoose: () => void;
  onEdit: () => void;
  onRemove: () => void;
}) {
  const { t } = useTranslation();
  const {
    setNodeRef,
    transform,
    transition,
    attributes,
    listeners,
    isDragging,
  } = useSortable({ id: group.id });
  const startLabel = t("gatewayMode.start", { defaultValue: "启动网关" });
  const startedLabel = t("gatewayMode.started", {
    defaultValue: "网关已启动",
  });
  return (
    <div
      ref={setNodeRef}
      style={{ transform: CSS.Translate.toString(transform), transition }}
      className={`group relative rounded-panel border transition-[border-color,box-shadow,background-color] duration-150 ${
        active
          ? "border-gateway bg-gateway-soft"
          : "border-border bg-surface hover:border-border-strong hover:shadow-v7-sm"
      } ${isDragging ? "relative z-10 cursor-grabbing shadow-v7-md" : ""}`}
    >
      <div className="flex min-h-card items-center gap-3 py-card-y pe-3 ps-2">
        <button
          type="button"
          className="flex h-6 w-4 shrink-0 cursor-grab items-center justify-center text-fg-3 opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100 active:cursor-grabbing"
          aria-label={t("provider.dragHandle")}
          {...attributes}
          {...listeners}
        >
          <GripVertical className="h-4 w-4" />
        </button>
        <span
          className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-control ${
            active ? "bg-gateway text-white" : "bg-subtle text-fg-2"
          }`}
          aria-hidden="true"
        >
          <Network className="h-4 w-4" strokeWidth={1.5} />
        </span>
        <div className="min-w-0 flex-1">
          <h3 className="m-0 truncate text-strong text-fg-1">{group.name}</h3>
          <div
            className="mt-0.5 truncate text-caption text-fg-2"
            title={group.description || group.clientId}
          >
            {group.description || group.clientId}
          </div>
          <div className="mt-0.5 truncate text-caption text-fg-3">
            {policySummary}
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          <div className="flex min-w-20 items-center justify-end">
            {active ? (
              <span className="inline-flex items-center gap-1.5 whitespace-nowrap px-1 text-body font-medium text-fg-1">
                <span
                  aria-hidden="true"
                  className="h-1.5 w-1.5 rounded-full bg-gateway"
                />
                {startedLabel}
              </span>
            ) : (
              <HoverTip content={startLabel}>
                <Button
                  variant="quiet"
                  size="icon-compact"
                  aria-label={startLabel}
                  disabled={busy}
                  onClick={onChoose}
                >
                  <Network className="h-4 w-4" strokeWidth={1.5} />
                </Button>
              </HoverTip>
            )}
          </div>
          <HoverTip
            content={t("gateway.editPolicies", {
              defaultValue: "编辑",
            })}
          >
            <Button
              variant="quiet"
              size="icon-compact"
              aria-label={t("gateway.editPolicies", {
                defaultValue: "编辑",
              })}
              onClick={onEdit}
            >
              <Pencil className="h-4 w-4" strokeWidth={1.5} />
            </Button>
          </HoverTip>
          <DropdownMenu>
            <HoverTip content={t("common.more")}>
              <DropdownMenuTrigger asChild>
                <Button
                  variant="quiet"
                  size="icon-compact"
                  aria-label={t("providerCard.action.more", {
                    name: group.name,
                  })}
                >
                  <MoreHorizontal className="h-4 w-4" strokeWidth={1.5} />
                </Button>
              </DropdownMenuTrigger>
            </HoverTip>
            <DropdownMenuContent align="end" className="min-w-[180px]">
              <DropdownMenuItem
                disabled={busy}
                onSelect={onRemove}
                className="text-danger-text focus:text-danger-text"
              >
                {t("common.delete")}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
      </div>
    </div>
  );
}
