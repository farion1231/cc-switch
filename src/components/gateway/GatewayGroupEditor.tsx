import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  ArrowDown,
  ArrowUp,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  Plus,
  Trash2,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Switch } from "@/components/ui/switch";
import { gatewayApi } from "@/lib/api/gateway";
import {
  useGatewayAccounts,
  useGatewayCatalogMutations,
  useGatewayGroup,
  useGatewayGroupMembers,
  useGatewayGroupModels,
  useGatewayProviders,
} from "@/lib/query/gateway";
import type {
  AccountRoutePolicy,
  GatewayAccount,
  GatewayGroup,
  GatewayGroupMember,
  GatewayGroupModel,
  GatewayModel,
  GatewayOffering,
  GatewayProvider,
  ModelRoutePolicy,
} from "@/types/gateway";
import { GatewayPolicyForm } from "./GatewayPolicyForm";
import {
  canonicalGroupModels,
  gatewayModelDisplayKey,
  reconcileGatewayGroupDraft,
} from "./gatewayModelDedupe";
import {
  defaultAccountPolicy,
  defaultModelPolicy,
} from "./gatewayPolicyDefaults";

interface Props {
  groupId: string;
  models: GatewayModel[];
  offerings: GatewayOffering[];
  onClose: () => void;
  onError: (reason: unknown) => void;
}

type DraftMember = GatewayGroupMember;

function nowSeconds() {
  return Math.floor(Date.now() / 1000);
}

/**
 * 路由组的三层编辑工作台。
 *
 * 草稿包含组本身、所有组模型和所有成员；校验和保存都以整组为单位。
 * 模型和供应商的增删排序也先落在草稿里，不再为每行提供一个隐式保存按钮。
 */
export function GatewayGroupEditor({
  groupId,
  models,
  offerings,
  onClose,
  onError,
}: Props) {
  const { t } = useTranslation();
  const query = useGatewayGroup(groupId);
  const membersQuery = useGatewayGroupMembers(groupId);
  const groupModelsQuery = useGatewayGroupModels(groupId);
  const accountsQuery = useGatewayAccounts();
  const providersQuery = useGatewayProviders();
  const mutations = useGatewayCatalogMutations();

  const [group, setGroup] = useState<GatewayGroup | null>(null);
  const [groupModels, setGroupModels] = useState<GatewayGroupModel[]>([]);
  const [members, setMembers] = useState<DraftMember[]>([]);
  const [openGroups, setOpenGroups] = useState<Set<string>>(new Set());
  const [selectedModelId, setSelectedModelId] = useState("");
  const [selectedOfferingByModel, setSelectedOfferingByModel] = useState<
    Record<string, string>
  >({});
  const [status, setStatus] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [confirmClose, setConfirmClose] = useState(false);
  const [fetchingProvider, setFetchingProvider] = useState<string | null>(null);
  const [accountOrder, setAccountOrder] = useState<Record<string, string[]>>(
    {},
  );
  const initializedGroup = useRef<string | null>(null);

  const providers = providersQuery.data ?? [];
  const accounts = accountsQuery.data ?? [];
  const providerById = useMemo(
    () => new Map(providers.map((provider) => [provider.id, provider])),
    [providers],
  );
  const offeringById = useMemo(
    () => new Map(offerings.map((offering) => [offering.id, offering])),
    [offerings],
  );
  const modelById = useMemo(
    () => new Map(models.map((model) => [model.id, model])),
    [models],
  );

  useEffect(() => {
    if (!query.data || membersQuery.isLoading || groupModelsQuery.isLoading) {
      return;
    }
    if (initializedGroup.current === groupId) return;
    initializedGroup.current = groupId;
    const loadedGroupModels = [...(groupModelsQuery.data ?? [])].sort(
      (a, b) => a.priority - b.priority,
    );
    const loadedMembers = [...(membersQuery.data ?? [])].sort(
      (a, b) => a.priority - b.priority,
    );
    const reconciled = reconcileGatewayGroupDraft(
      loadedGroupModels,
      loadedMembers,
      modelById,
      {
        modelIdByOfferingId: new Map(
          offerings.map((offering) => [offering.id, offering.modelId]),
        ),
        createGroupModel: (modelId, priority) => ({
          id: `recovered-group-model-${modelId}`,
          groupId,
          modelId,
          priority,
          weight: 1,
          enabled: true,
          modelPolicy: { ...defaultModelPolicy },
          createdAt: nowSeconds(),
          updatedAt: nowSeconds(),
        }),
      },
    );
    setGroup(query.data);
    setGroupModels(reconciled.groupModels);
    setMembers(reconciled.members);
    setDirty(reconciled.changed);
  }, [
    groupId,
    query.data,
    groupModelsQuery.data,
    groupModelsQuery.isLoading,
    membersQuery.data,
    membersQuery.isLoading,
    offerings,
    modelById,
  ]);

  const membersByProvider = useMemo(() => {
    const map = new Map<string, GatewayGroupMember[]>();
    for (const member of members) {
      const offering = offeringById.get(member.offeringId);
      if (!offering) continue;
      const list = map.get(offering.providerId) ?? [];
      list.push(member);
      map.set(offering.providerId, list);
    }
    return map;
  }, [members, offeringById]);

  const accountsByProvider = useMemo(() => {
    const map = new Map<string, GatewayAccount[]>();
    for (const account of accounts) {
      const list = map.get(account.providerId) ?? [];
      list.push(account);
      map.set(account.providerId, list);
    }
    for (const [providerId, list] of map) {
      const savedOrder = accountOrder[providerId];
      const rank = (account: GatewayAccount) => {
        if (savedOrder) {
          const index = savedOrder.indexOf(account.id);
          if (index >= 0) return index;
        }
        return Number.MAX_SAFE_INTEGER + (account.priority ?? 0);
      };
      list.sort(
        (a, b) =>
          rank(a) - rank(b) ||
          a.label.localeCompare(b.label) ||
          a.id.localeCompare(b.id),
      );
    }
    return map;
  }, [accounts, accountOrder]);

  const markDirty = () => {
    setDirty(true);
    setStatus(null);
  };

  const requestClose = () => {
    if (dirty) {
      setConfirmClose(true);
      return;
    }
    onClose();
  };

  const updateGroup = (patch: Partial<GatewayGroup>) => {
    setGroup((current) => (current ? { ...current, ...patch } : current));
    markDirty();
  };
  const updateGroupModel = (
    groupModelId: string,
    patch: Partial<GatewayGroupModel>,
  ) => {
    setGroupModels((current) =>
      current.map((item) =>
        item.id === groupModelId ? { ...item, ...patch } : item,
      ),
    );
    markDirty();
  };
  const updateMember = (
    memberId: string,
    patch: Partial<GatewayGroupMember>,
  ) => {
    setMembers((current) =>
      current.map((item) =>
        item.id === memberId ? { ...item, ...patch } : item,
      ),
    );
    markDirty();
  };

  const toggleGroup = (id: string) =>
    setOpenGroups((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const addGroupModel = () => {
    if (!selectedModelId) return;
    const selectedKey = gatewayModelDisplayKey(selectedModelId, modelById);
    if (
      canonicalGroupModels(groupModels, modelById).some(
        (item) =>
          gatewayModelDisplayKey(item.modelId, modelById) === selectedKey,
      )
    ) {
      setStatus(t("gateway.editor.modelAlreadyInGroup"));
      return;
    }
    const item: GatewayGroupModel = {
      id: crypto.randomUUID(),
      groupId,
      modelId: selectedModelId,
      priority: groupModels.length,
      weight: 1,
      enabled: true,
      modelPolicy: { ...defaultModelPolicy },
      createdAt: nowSeconds(),
      updatedAt: nowSeconds(),
    };
    setGroupModels((current) => [...current, item]);
    setOpenGroups((current) => new Set(current).add(item.id));
    setSelectedModelId("");
    markDirty();
  };

  const removeGroupModel = (groupModel: GatewayGroupModel) => {
    setGroupModels((current) =>
      current
        .filter((item) => item.id !== groupModel.id)
        .map((item, index) => ({ ...item, priority: index })),
    );
    setMembers((current) =>
      current
        .filter((member) => member.groupModelId !== groupModel.id)
        .map((member, index) => ({ ...member, priority: index })),
    );
    markDirty();
  };

  const addMember = (groupModel: GatewayGroupModel) => {
    const selectedOfferingId = selectedOfferingByModel[groupModel.id] ?? "";
    const offering = offeringById.get(selectedOfferingId);
    if (!offering) return;
    if (offering.modelId !== groupModel.modelId) {
      setStatus(t("gateway.editor.mappingMismatch"));
      return;
    }
    const existing = members.find(
      (member) => member.offeringId === selectedOfferingId,
    );
    if (existing?.groupModelId === groupModel.id && existing.enabled) {
      setStatus(t("gateway.editor.providerAlreadyInModel"));
      return;
    }
    const persisted =
      existing ??
      (membersQuery.data ?? []).find(
        (member) => member.offeringId === selectedOfferingId,
      );
    const item: DraftMember = persisted
      ? {
          ...persisted,
          groupModelId: groupModel.id,
          priority: members.filter(
            (member) => member.groupModelId === groupModel.id,
          ).length,
          enabled: true,
          updatedAt: nowSeconds(),
        }
      : {
          id: crypto.randomUUID(),
          groupId,
          groupModelId: groupModel.id,
          offeringId: selectedOfferingId,
          priority: members.filter(
            (member) => member.groupModelId === groupModel.id,
          ).length,
          weight: 1,
          enabled: true,
          accountPolicyOverride: { ...defaultAccountPolicy },
          createdAt: nowSeconds(),
          updatedAt: nowSeconds(),
        };
    setMembers((current) => [
      ...current.filter((member) => member.offeringId !== selectedOfferingId),
      item,
    ]);
    setSelectedOfferingByModel((current) => ({
      ...current,
      [groupModel.id]: "",
    }));
    markDirty();
  };

  const removeMember = (member: GatewayGroupMember) => {
    setMembers((current) =>
      current
        .filter((item) => item.id !== member.id)
        .map((item, index) => ({ ...item, priority: index })),
    );
    markDirty();
  };

  const fetchProviderModels = async (providerId: string) => {
    setFetchingProvider(providerId);
    try {
      const ids = await gatewayApi.fetchProviderModels(providerId);
      const now = nowSeconds();
      for (const upstream of ids) {
        const existingOffering = offerings.find(
          (item) =>
            item.providerId === providerId && item.upstreamModel === upstream,
        );
        const model = models.find(
          (item) =>
            item.id === existingOffering?.modelId ||
            item.clientId === upstream ||
            item.displayName === upstream,
        );
        let modelId = model?.id;
        if (!modelId) {
          modelId = `${providerId}-model-${upstream}`;
          await mutations.upsertModel.mutateAsync({
            id: modelId,
            clientId: upstream,
            displayName: upstream,
            family: null,
            contextWindow: null,
            maxOutputTokens: null,
            inputModalities: ["text"],
            reasoningLevels: [],
            defaultReasoningLevel: null,
            aliases: [],
            enabled: true,
            createdAt: now,
            updatedAt: now,
          });
        }
        if (!existingOffering) {
          await mutations.upsertOffering.mutateAsync({
            id: crypto.randomUUID(),
            providerId,
            modelId,
            upstreamModel: upstream,
            protocolOverride: null,
            enabled: true,
            contextWindowOverride: null,
            inputModalitiesOverride: null,
            reasoningLevelsOverride: null,
            createdAt: now,
            updatedAt: now,
          });
        }
      }
      setStatus(
        t("gatewayMode.modelsLoaded", {
          count: ids.length,
          defaultValue: "已获取 {{count}} 个本组统一模型。",
        }),
      );
    } catch (error) {
      onError(error);
    } finally {
      setFetchingProvider(null);
    }
  };

  /**
   * 本组供应商勾选：启用时把该供应商的所有 offering 加入本组，
   * 禁用时只把本组内该供应商的成员置为停用。草稿统一保存。
   */
  const toggleProvider = (providerId: string, enabled: boolean) => {
    const providerOfferings = offerings.filter(
      (offering) => offering.providerId === providerId && offering.enabled,
    );
    if (providerOfferings.length === 0) {
      setStatus(
        t("gateway.editor.providerNoModels", {
          defaultValue: "这个供应商还没有可用模型，请先获取模型列表。",
        }),
      );
      return;
    }
    const nextModels = [...canonicalGroupModels(groupModels, modelById)];
    const modelIdByDisplay = new Map(
      nextModels.map((item) => [
        gatewayModelDisplayKey(item.modelId, modelById),
        item.id,
      ]),
    );
    const nextMembers = [...members];
    for (const offering of providerOfferings) {
      const key = gatewayModelDisplayKey(offering.modelId, modelById);
      let groupModelId = modelIdByDisplay.get(key);
      if (!groupModelId) {
        const created: GatewayGroupModel = {
          id: crypto.randomUUID(),
          groupId,
          modelId: offering.modelId,
          priority: nextModels.length,
          weight: 1,
          enabled: true,
          modelPolicy: { ...defaultModelPolicy },
          createdAt: nowSeconds(),
          updatedAt: nowSeconds(),
        };
        nextModels.push(created);
        groupModelId = created.id;
        modelIdByDisplay.set(key, groupModelId);
      }
      const existingIndex = nextMembers.findIndex(
        (member) => member.offeringId === offering.id,
      );
      if (existingIndex >= 0) {
        nextMembers[existingIndex] = {
          ...nextMembers[existingIndex],
          groupModelId,
          enabled,
          updatedAt: nowSeconds(),
        };
      } else if (enabled) {
        nextMembers.push({
          id: crypto.randomUUID(),
          groupId,
          groupModelId,
          offeringId: offering.id,
          priority: nextMembers.length,
          weight: 1,
          enabled: true,
          accountPolicyOverride: { ...defaultAccountPolicy },
          createdAt: nowSeconds(),
          updatedAt: nowSeconds(),
        });
      }
    }
    setGroupModels(nextModels);
    setMembers(nextMembers);
    markDirty();
  };

  const moveInOrder = <T extends { id: string; priority: number }>(
    items: T[],
    id: string,
    delta: -1 | 1,
  ) => {
    const ordered = [...items].sort((a, b) => a.priority - b.priority);
    const index = ordered.findIndex((item) => item.id === id);
    const target = index + delta;
    if (index < 0 || target < 0 || target >= ordered.length) return items;
    const [moved] = ordered.splice(index, 1);
    ordered.splice(target, 0, moved);
    return ordered.map((item, priority) => ({ ...item, priority }));
  };

  const moveGroupModel = (id: string, delta: -1 | 1) => {
    setGroupModels((current) => moveInOrder(current, id, delta));
    markDirty();
  };

  const moveMember = (id: string, delta: -1 | 1) => {
    const member = members.find((item) => item.id === id);
    if (!member) return;
    const siblings = members.filter(
      (item) => item.groupModelId === member.groupModelId,
    );
    const reordered = moveInOrder(siblings, id, delta);
    const byId = new Map(reordered.map((item) => [item.id, item]));
    setMembers((current) => current.map((item) => byId.get(item.id) ?? item));
    markDirty();
  };

  const moveAccount = (
    providerId: string,
    accountId: string,
    delta: -1 | 1,
  ) => {
    const list = accountsByProvider.get(providerId) ?? [];
    const index = list.findIndex((account) => account.id === accountId);
    const target = index + delta;
    if (index < 0 || target < 0 || target >= list.length) return;
    const next = [...list];
    const [moved] = next.splice(index, 1);
    next.splice(target, 0, moved);
    setAccountOrder((current) => ({
      ...current,
      [providerId]: next.map((account) => account.id),
    }));
    markDirty();
  };

  const validate = async () => {
    if (!group) return false;
    try {
      setStatus(null);
      await gatewayApi.validateModelPolicy(group.gatewayPolicy);
      for (const groupModel of groupModels) {
        await gatewayApi.validateModelPolicy(groupModel.modelPolicy);
      }
      for (const member of members) {
        if (member.accountPolicyOverride) {
          await gatewayApi.validateAccountPolicy(member.accountPolicyOverride);
        }
      }
      await gatewayApi.validateAccountPolicy(group.accountPolicy);
      return true;
    } catch (error) {
      onError(error);
      return false;
    }
  };

  const save = async () => {
    if (!group) return;
    setSaving(true);
    try {
      if (!(await validate())) return;
      await mutations.upsertGroup.mutateAsync({
        ...group,
        updatedAt: nowSeconds(),
      });
      for (const groupModel of groupModels) {
        await mutations.upsertGroupModel.mutateAsync({
          ...groupModel,
          updatedAt: nowSeconds(),
        });
      }
      for (const member of members) {
        await mutations.setMember.mutateAsync({
          ...member,
          updatedAt: nowSeconds(),
        });
      }
      for (const original of membersQuery.data ?? []) {
        const keep = members.some(
          (item) =>
            item.id === original.id || item.offeringId === original.offeringId,
        );
        if (!keep) {
          await mutations.setMember.mutateAsync({
            ...original,
            enabled: false,
            updatedAt: nowSeconds(),
          });
        }
      }
      for (const original of groupModelsQuery.data ?? []) {
        if (!groupModels.some((item) => item.id === original.id)) {
          for (const member of (membersQuery.data ?? []).filter(
            (item) => item.groupModelId === original.id,
          )) {
            if (
              members.some(
                (item) =>
                  item.id === member.id ||
                  item.offeringId === member.offeringId,
              )
            ) {
              continue;
            }
            await mutations.setMember.mutateAsync({
              ...member,
              enabled: false,
              updatedAt: nowSeconds(),
            });
          }
          await mutations.removeGroupModel.mutateAsync(original.id);
        }
      }
      await mutations.reorderMembers.mutateAsync({
        groupId,
        orderedIds: members
          .filter((member) => member.enabled)
          .sort((a, b) => a.priority - b.priority)
          .map((member) => member.id),
      });
      for (const orderedIds of Object.values(accountOrder)) {
        if (orderedIds.length > 0) {
          await mutations.reorderAccounts.mutateAsync(orderedIds);
        }
      }
      setDirty(false);
      onClose();
    } catch (error) {
      onError(error);
    } finally {
      setSaving(false);
    }
  };

  if (query.isLoading) {
    return <div className="text-caption text-fg-2">{t("common.loading")}</div>;
  }
  if (!group) {
    return (
      <div className="text-caption text-danger">
        {t("gateway.groupMissing", { defaultValue: "路由组不存在" })}
      </div>
    );
  }

  const orderedGroupModels = canonicalGroupModels(groupModels, modelById);
  const occupiedModelNames = new Set(
    orderedGroupModels.map((item) =>
      gatewayModelDisplayKey(item.modelId, modelById),
    ),
  );
  const selectableModels = [...models]
    .filter(
      (model) =>
        !occupiedModelNames.has(gatewayModelDisplayKey(model.id, modelById)),
    )
    .filter(
      (model, index, all) =>
        all.findIndex(
          (item) =>
            gatewayModelDisplayKey(item.id, modelById) ===
            gatewayModelDisplayKey(model.id, modelById),
        ) === index,
    );

  return (
    <div className="space-y-4 rounded-card border border-border bg-surface p-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-64 flex-1">
          <div className="grid gap-2 md:grid-cols-2">
            <label className="space-y-1 text-caption text-fg-2">
              <span>{t("gateway.editor.groupName")}</span>
              <input
                className="h-control w-full rounded-control border border-border-strong bg-surface px-2.5 text-body text-fg-1"
                value={group.name}
                onChange={(event) => updateGroup({ name: event.target.value })}
              />
            </label>
            <label className="space-y-1 text-caption text-fg-2">
              <span>{t("gateway.editor.groupDescription")}</span>
              <input
                className="h-control w-full rounded-control border border-border-strong bg-surface px-2.5 text-body text-fg-1"
                value={group.description ?? ""}
                onChange={(event) =>
                  updateGroup({ description: event.target.value || null })
                }
              />
            </label>
          </div>
          <p className="mt-0.5 text-caption text-fg-3">
            {t("gateway.editor.description")}
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button size="compact" variant="quiet" onClick={requestClose}>
            {t("common.cancel")}
          </Button>
          <Button
            size="compact"
            variant="solid"
            disabled={saving}
            onClick={() => void save()}
          >
            {saving ? t("common.saving") : t("common.save")}
          </Button>
        </div>
      </div>

      {dirty && (
        <div className="flex items-center gap-2 rounded-control border border-warning/40 bg-warning/5 px-3 py-2 text-caption text-fg-2">
          <CircleAlert className="h-3.5 w-3.5 text-warning" />
          {t("gateway.editor.unsaved")}
        </div>
      )}

      <section className="rounded-card border border-border bg-surface p-3">
        <div className="mb-2">
          <h3 className="text-body font-semibold text-fg-1">
            {t("gateway.editor.groupProviders", {
              defaultValue: "本组供应商",
            })}
          </h3>
          <p className="text-caption text-fg-3">
            {t("gateway.editor.groupProvidersHint", {
              defaultValue:
                "勾选后，该供应商的模型会加入本路由组；取消只移出本组，不影响其他组。",
            })}
          </p>
        </div>
        <div className="flex flex-wrap gap-2">
          {providers.length === 0 ? (
            <span className="text-caption text-fg-3">
              {t("gateway.noSharedProviders", {
                defaultValue:
                  "还没有供应商引用，先点上方“从 Agent 同步供应商”。",
              })}
            </span>
          ) : (
            providers.map((provider) => {
              const selected = (membersByProvider.get(provider.id) ?? []).some(
                (member) => member.enabled,
              );
              const providerOfferings = offerings.filter(
                (offering) =>
                  offering.providerId === provider.id && offering.enabled,
              );
              return (
                <div
                  key={provider.id}
                  className={`flex items-center gap-1 rounded-control border px-2 py-1 text-caption ${
                    selected
                      ? "border-gateway-border bg-gateway-soft text-fg-1"
                      : "border-border text-fg-2"
                  }`}
                  title={
                    providerOfferings.length === 0
                      ? t("gateway.editor.providerNoModels", {
                          defaultValue:
                            "这个供应商还没有可用模型，请先获取模型列表。",
                        })
                      : undefined
                  }
                >
                  <label className="flex cursor-pointer items-center gap-2">
                    <input
                      type="checkbox"
                      checked={selected}
                      disabled={providerOfferings.length === 0}
                      onChange={(event) =>
                        toggleProvider(provider.id, event.target.checked)
                      }
                    />
                    <span>{provider.name}</span>
                    <span className="text-fg-3">
                      {t("gateway.mapping.modelCount", {
                        defaultValue: "{{count}} 个模型",
                        count: providerOfferings.length,
                      })}
                    </span>
                  </label>
                  <Button
                    size="compact"
                    variant="quiet"
                    disabled={fetchingProvider !== null}
                    aria-label={t("gatewayMode.fetchProviderModels", {
                      name: provider.name,
                      defaultValue: "获取 {{name}} 的模型列表",
                    })}
                    onClick={() => void fetchProviderModels(provider.id)}
                  >
                    {t("providerForm.fetchModels", {
                      defaultValue: "获取模型列表",
                    })}
                  </Button>
                </div>
              );
            })
          )}
        </div>
      </section>

      <PolicyLayer
        step={1}
        title={t("gateway.editor.gatewayLayer")}
        hint={t("gateway.editor.gatewayLayerHint")}
        total={3}
      >
        <GatewayPolicyForm
          kind="model"
          idPrefix="gateway-policy"
          value={group.gatewayPolicy}
          onChange={(value) =>
            updateGroup({ gatewayPolicy: value as ModelRoutePolicy })
          }
        />
      </PolicyLayer>

      <section className="rounded-card border border-border bg-surface">
        <div className="border-b border-border px-3 py-2.5">
          <h3 className="text-body font-semibold text-fg-1">
            {t("gateway.editor.claudeRoles", {
              defaultValue: "Claude Code 模型档位",
            })}
          </h3>
          <p className="text-caption text-fg-3">
            {t("gateway.editor.claudeRolesHint", {
              defaultValue:
                "为 Sonnet、Opus、Fable、Haiku 和子代理分别选择本组内的统一模型；留空时使用组的默认模型。",
            })}
          </p>
        </div>
        <div className="grid gap-2 p-3 md:grid-cols-2">
          {(
            [
              ["sonnet", "Sonnet"],
              ["opus", "Opus"],
              ["fable", "Fable"],
              ["haiku", "Haiku"],
              ["subagent", "Subagent"],
            ] as const
          ).map(([role, label]) => (
            <label key={role} className="space-y-1 text-caption text-fg-2">
              <span>{label}</span>
              <select
                aria-label={t(`gateway.editor.role.${role}`, {
                  defaultValue: label,
                })}
                className="h-control-sm w-full rounded-control border border-border-strong bg-surface px-2 text-caption text-fg-1"
                value={group.roleMapping?.[role] ?? ""}
                onChange={(event) =>
                  updateGroup({
                    roleMapping: {
                      ...group.roleMapping,
                      [role]: event.target.value || null,
                    },
                  })
                }
              >
                <option value="">
                  {t("gateway.editor.roleDefault", {
                    defaultValue: "使用默认模型",
                  })}
                </option>
                {canonicalGroupModels(groupModels, modelById)
                  .filter((item) => item.enabled)
                  .map((item) => (
                    <option key={item.modelId} value={item.modelId}>
                      {modelById.get(item.modelId)?.displayName ?? item.modelId}
                    </option>
                  ))}
              </select>
            </label>
          ))}
        </div>
      </section>

      <section className="rounded-card border border-border bg-surface">
        <LayerHeader
          step={2}
          title={t("gateway.editor.modelLayer")}
          hint={t("gateway.editor.modelLayerHint")}
          total={3}
          action={
            <div className="flex flex-wrap items-center gap-2">
              <select
                aria-label={t("gateway.editor.modelToAdd")}
                className="h-control-sm rounded-control border border-border-strong bg-surface px-2 text-caption text-fg-1"
                value={selectedModelId}
                onChange={(event) => setSelectedModelId(event.target.value)}
              >
                <option value="">{t("gateway.editor.chooseModel")}</option>
                {selectableModels.map((model) => (
                  <option key={model.id} value={model.id}>
                    {model.displayName}
                  </option>
                ))}
              </select>
              <Button
                size="compact"
                variant="neutral"
                disabled={!selectedModelId}
                onClick={addGroupModel}
              >
                <Plus className="h-3.5 w-3.5" />
                {t("gateway.editor.addModel")}
              </Button>
            </div>
          }
        />
        <div className="space-y-2 p-3">
          {orderedGroupModels.length === 0 ? (
            <EmptyState>{t("gateway.editor.emptyGroupModels")}</EmptyState>
          ) : (
            orderedGroupModels.map((groupModel, index) => (
              <GroupModelCard
                key={groupModel.id}
                index={index}
                total={orderedGroupModels.length}
                groupModel={groupModel}
                model={modelById.get(groupModel.modelId) ?? null}
                members={members.filter(
                  (member) => member.groupModelId === groupModel.id,
                )}
                offerings={offerings}
                providerById={providerById}
                accountsByProvider={accountsByProvider}
                selectedOfferingId={
                  selectedOfferingByModel[groupModel.id] ?? ""
                }
                opened={openGroups.has(groupModel.id)}
                onToggle={() => toggleGroup(groupModel.id)}
                onUpdate={(patch) => updateGroupModel(groupModel.id, patch)}
                onMove={(delta) => moveGroupModel(groupModel.id, delta)}
                onRemove={() => removeGroupModel(groupModel)}
                onSelectOffering={(offeringId) =>
                  setSelectedOfferingByModel((current) => ({
                    ...current,
                    [groupModel.id]: offeringId,
                  }))
                }
                onAddMember={() => addMember(groupModel)}
                onUpdateMember={updateMember}
                onMoveMember={moveMember}
                onRemoveMember={removeMember}
                onMoveAccount={moveAccount}
              />
            ))
          )}
        </div>
      </section>

      <section className="rounded-card border border-border bg-surface px-3 py-2.5">
        <div className="flex items-center gap-2 text-caption text-fg-3">
          <CircleAlert className="h-3.5 w-3.5" />
          {t("gateway.editor.accountPolicyHint")}
        </div>
      </section>

      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border pt-3">
        <span className="text-caption text-fg-3">
          {t("gateway.editor.step", { step: 3, total: 3 })} ·{" "}
          {t("gateway.editor.providerLayer")}
        </span>
        <div className="flex flex-wrap items-center gap-2">
          <Button size="compact" variant="quiet" onClick={requestClose}>
            {t("common.close")}
          </Button>
          <Button
            size="compact"
            variant="solid"
            disabled={saving}
            onClick={() => void save()}
          >
            {saving ? t("common.saving") : t("common.save")}
          </Button>
        </div>
      </div>
      {status && <div className="text-caption text-fg-2">{status}</div>}
      <ConfirmDialog
        isOpen={confirmClose}
        title={t("common.unsavedLeaveTitle")}
        message={t("common.unsavedLeaveMessage")}
        confirmText={t("common.unsavedLeaveConfirm")}
        cancelText={t("common.unsavedLeaveCancel")}
        variant="info"
        zIndex="alert"
        onConfirm={() => {
          setConfirmClose(false);
          onClose();
        }}
        onCancel={() => setConfirmClose(false)}
      />
    </div>
  );
}

function PolicyLayer({
  step,
  title,
  hint,
  total,
  children,
  action,
}: {
  step: number;
  title: string;
  hint: string;
  total: number;
  children?: React.ReactNode;
  action?: React.ReactNode;
}) {
  return (
    <section className="rounded-card border border-border bg-surface">
      <LayerHeader
        step={step}
        title={title}
        hint={hint}
        total={total}
        action={action}
      />
      {children && <div className="p-3">{children}</div>}
    </section>
  );
}

function LayerHeader({
  step,
  title,
  hint,
  total,
  action,
}: {
  step: number;
  title: string;
  hint: string;
  total: number;
  action?: React.ReactNode;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-wrap items-center gap-2 border-b border-border px-3 py-2.5">
      <span className="rounded-full bg-gateway-soft px-2 py-0.5 text-caption font-medium text-gateway-text">
        {step}
      </span>
      <div className="min-w-0 flex-1">
        <h3 className="text-body font-semibold text-fg-1">{title}</h3>
        <p className="text-caption text-fg-3">{hint}</p>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-caption text-fg-3">
          {t("gateway.editor.step", { step, total })}
        </span>
        {action}
      </div>
    </div>
  );
}

function EmptyState({ children }: { children: React.ReactNode }) {
  return (
    <div className="rounded-card border border-dashed border-border px-4 py-6 text-center text-caption text-fg-2">
      {children}
    </div>
  );
}

function GroupModelCard({
  index,
  total,
  groupModel,
  model,
  members,
  offerings,
  providerById,
  accountsByProvider,
  selectedOfferingId,
  opened,
  onToggle,
  onUpdate,
  onMove,
  onRemove,
  onSelectOffering,
  onAddMember,
  onUpdateMember,
  onMoveMember,
  onRemoveMember,
  onMoveAccount,
}: {
  index: number;
  total: number;
  groupModel: GatewayGroupModel;
  model: GatewayModel | null;
  members: GatewayGroupMember[];
  offerings: GatewayOffering[];
  providerById: Map<string, GatewayProvider>;
  accountsByProvider: Map<string, GatewayAccount[]>;
  selectedOfferingId: string;
  opened: boolean;
  onToggle: () => void;
  onUpdate: (patch: Partial<GatewayGroupModel>) => void;
  onMove: (delta: -1 | 1) => void;
  onRemove: () => void;
  onSelectOffering: (offeringId: string) => void;
  onAddMember: () => void;
  onUpdateMember: (
    memberId: string,
    patch: Partial<GatewayGroupMember>,
  ) => void;
  onMoveMember: (memberId: string, delta: -1 | 1) => void;
  onRemoveMember: (member: GatewayGroupMember) => void;
  onMoveAccount: (providerId: string, accountId: string, delta: -1 | 1) => void;
}) {
  const { t } = useTranslation();
  return (
    <article className="rounded-card border border-border bg-surface">
      <div className="flex flex-wrap items-center gap-2 px-3 py-2.5">
        <Button
          size="icon-compact"
          variant="quiet"
          aria-label={opened ? t("common.collapse") : t("common.more")}
          onClick={onToggle}
        >
          {opened ? (
            <ChevronDown className="h-4 w-4" />
          ) : (
            <ChevronRight className="h-4 w-4" />
          )}
        </Button>
        <span className="text-caption text-fg-3">{index + 1}</span>
        <div className="min-w-0 flex-1">
          <div className="truncate text-body font-medium text-fg-1">
            {model?.displayName ?? groupModel.modelId}
          </div>
          <div className="text-caption text-fg-3">
            {t("gateway.editor.providerCount", { count: members.length })} ·{" "}
            {t(
              `gateway.policyLabel.strategy.${groupModel.modelPolicy.strategy}`,
            )}{" "}
            ·{" "}
            {t(
              `gateway.policyLabel.affinity.${groupModel.modelPolicy.affinity}`,
            )}{" "}
            ·{" "}
            {t(
              `gateway.policyLabel.failover.${groupModel.modelPolicy.failover}`,
            )}
          </div>
        </div>
        <label className="flex items-center gap-1.5 text-caption text-fg-2">
          {t("gateway.editor.modelWeight")}
          <input
            type="number"
            min={1}
            className="h-control-sm w-16 rounded-control border border-border-strong bg-surface px-2 text-caption text-fg-1"
            value={groupModel.weight}
            onChange={(event) =>
              onUpdate({ weight: Math.max(1, Number(event.target.value) || 1) })
            }
          />
        </label>
        <Switch
          size="sm"
          checked={groupModel.enabled}
          onCheckedChange={(checked) => onUpdate({ enabled: checked })}
          aria-label={t("gateway.editor.publishModel")}
        />
        <Button
          size="icon-compact"
          variant="quiet"
          aria-label={t("gateway.moveUp", { defaultValue: "上移" })}
          disabled={index === 0}
          onClick={() => onMove(-1)}
        >
          <ArrowUp className="h-3.5 w-3.5" />
        </Button>
        <Button
          size="icon-compact"
          variant="quiet"
          aria-label={t("gateway.moveDown", { defaultValue: "下移" })}
          disabled={index === total - 1}
          onClick={() => onMove(1)}
        >
          <ArrowDown className="h-3.5 w-3.5" />
        </Button>
        <Button
          size="icon-compact"
          variant="quiet"
          aria-label={t("common.delete")}
          onClick={onRemove}
        >
          <Trash2 className="h-3.5 w-3.5" />
        </Button>
      </div>
      {opened && (
        <div className="space-y-3 border-t border-border p-3">
          <GatewayPolicyForm
            kind="model"
            idPrefix={`model-policy-${groupModel.id}`}
            value={groupModel.modelPolicy}
            onChange={(value) =>
              onUpdate({ modelPolicy: value as ModelRoutePolicy })
            }
            compact
          />
          <ProviderLayer
            offerings={offerings.filter(
              (offering) => offering.modelId === groupModel.modelId,
            )}
            members={members}
            providerById={providerById}
            accountsByProvider={accountsByProvider}
            selectedOfferingId={selectedOfferingId}
            onSelectOffering={onSelectOffering}
            onAddMember={onAddMember}
            onUpdateMember={onUpdateMember}
            onMoveMember={onMoveMember}
            onRemoveMember={onRemoveMember}
            onMoveAccount={onMoveAccount}
          />
        </div>
      )}
    </article>
  );
}

function ProviderLayer({
  offerings,
  members,
  providerById,
  accountsByProvider,
  selectedOfferingId,
  onSelectOffering,
  onAddMember,
  onUpdateMember,
  onMoveMember,
  onRemoveMember,
  onMoveAccount,
}: {
  offerings: GatewayOffering[];
  members: GatewayGroupMember[];
  providerById: Map<string, GatewayProvider>;
  accountsByProvider: Map<string, GatewayAccount[]>;
  selectedOfferingId: string;
  onSelectOffering: (offeringId: string) => void;
  onAddMember: () => void;
  onUpdateMember: (
    memberId: string,
    patch: Partial<GatewayGroupMember>,
  ) => void;
  onMoveMember: (memberId: string, delta: -1 | 1) => void;
  onRemoveMember: (member: GatewayGroupMember) => void;
  onMoveAccount: (providerId: string, accountId: string, delta: -1 | 1) => void;
}) {
  const { t } = useTranslation();
  const [openMemberId, setOpenMemberId] = useState<string | null>(null);
  return (
    <div className="space-y-2 rounded-control border border-border bg-subtle/20 p-2.5">
      <div>
        <span className="text-caption font-semibold text-fg-2">
          {t("gateway.editor.providerLayer")}
        </span>
        <p className="text-caption text-fg-3">
          {t("gateway.editor.providerLayerHint", { count: members.length })}
        </p>
      </div>
      <div className="flex flex-wrap items-end gap-2">
        <label className="min-w-52 flex-1 space-y-1 text-caption text-fg-2">
          <span>{t("gateway.editor.providerMapping")}</span>
          <select
            className="h-control-sm w-full rounded-control border border-border-strong bg-surface px-2 text-caption text-fg-1"
            value={selectedOfferingId}
            onChange={(event) => onSelectOffering(event.target.value)}
          >
            <option value="">{t("gateway.editor.chooseProvider")}</option>
            {offerings.map((offering) => {
              const provider = providerById.get(offering.providerId);
              const taken = members.some(
                (member) => member.offeringId === offering.id,
              );
              return (
                <option key={offering.id} value={offering.id} disabled={taken}>
                  {(provider?.name ?? offering.providerId) +
                    " → " +
                    offering.upstreamModel +
                    (taken ? t("gateway.editor.alreadyInGroup") : "")}
                </option>
              );
            })}
          </select>
        </label>
        <Button
          size="compact"
          variant="neutral"
          disabled={!selectedOfferingId}
          onClick={onAddMember}
        >
          <Plus className="h-3.5 w-3.5" />
          {t("gateway.editor.addProvider")}
        </Button>
      </div>
      {members.length === 0 ? (
        <EmptyState>{t("gateway.editor.emptyProviders")}</EmptyState>
      ) : (
        <div className="space-y-1.5">
          {[...members]
            .sort((a, b) => a.priority - b.priority)
            .map((member, index) => {
              const offering = offerings.find(
                (item) => item.id === member.offeringId,
              );
              const provider = offering
                ? (providerById.get(offering.providerId) ?? null)
                : null;
              const accountList = provider
                ? (accountsByProvider.get(provider.id) ?? [])
                : [];
              const policy =
                member.accountPolicyOverride ?? defaultAccountPolicy;
              return (
                <div
                  key={member.id}
                  className="rounded-control border border-border bg-surface"
                >
                  <div className="flex flex-wrap items-center gap-2 px-2.5 py-2">
                    <span className="text-caption text-fg-3">{index + 1}</span>
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-caption font-medium text-fg-1">
                        {provider?.name ??
                          offering?.providerId ??
                          member.offeringId}
                      </div>
                      <div className="text-caption text-fg-3">
                        {offering?.upstreamModel} ·{" "}
                        {t("gateway.editor.accountCount", {
                          count: accountList.length,
                        })}
                      </div>
                    </div>
                    <span className="text-caption text-fg-2">
                      {t(`gateway.policyLabel.strategy.${policy.strategy}`)} ·{" "}
                      {t(`gateway.policyLabel.affinity.${policy.affinity}`)} ·{" "}
                      {t(`gateway.policyLabel.failover.${policy.failover}`)}
                    </span>
                    <Button
                      size="compact"
                      variant={openMemberId === member.id ? "neutral" : "quiet"}
                      aria-expanded={openMemberId === member.id}
                      onClick={() =>
                        setOpenMemberId((current) =>
                          current === member.id ? null : member.id,
                        )
                      }
                    >
                      {t("gateway.editor.accountPolicy")}
                    </Button>
                    <Switch
                      size="sm"
                      checked={member.enabled}
                      onCheckedChange={(checked) =>
                        onUpdateMember(member.id, { enabled: checked })
                      }
                      aria-label={t("gateway.editor.enableProvider")}
                    />
                    <Button
                      size="icon-compact"
                      variant="quiet"
                      aria-label={t("gateway.moveUp", { defaultValue: "上移" })}
                      disabled={index === 0}
                      onClick={() => onMoveMember(member.id, -1)}
                    >
                      <ArrowUp className="h-3.5 w-3.5" />
                    </Button>
                    <Button
                      size="icon-compact"
                      variant="quiet"
                      aria-label={t("gateway.moveDown", {
                        defaultValue: "下移",
                      })}
                      disabled={index === members.length - 1}
                      onClick={() => onMoveMember(member.id, 1)}
                    >
                      <ArrowDown className="h-3.5 w-3.5" />
                    </Button>
                    <Button
                      size="icon-compact"
                      variant="quiet"
                      aria-label={t("common.delete")}
                      onClick={() => onRemoveMember(member)}
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </Button>
                  </div>
                  {openMemberId === member.id && (
                    <div className="space-y-2 border-t border-border p-2.5">
                      <div className="flex flex-wrap items-center gap-2">
                        <label className="text-caption text-fg-2">
                          {t("gateway.editor.providerWeight")}
                          <input
                            type="number"
                            min={1}
                            className="ms-2 h-control-sm w-16 rounded-control border border-border-strong bg-surface px-2 text-caption text-fg-1"
                            value={member.weight}
                            onChange={(event) =>
                              onUpdateMember(member.id, {
                                weight: Math.max(
                                  1,
                                  Number(event.target.value) || 1,
                                ),
                              })
                            }
                          />
                        </label>
                        <div className="flex flex-wrap gap-1">
                          {accountList.length === 0 ? (
                            <span className="text-caption text-fg-3">
                              {t("gateway.editor.noAccounts")}
                            </span>
                          ) : (
                            accountList.map((account, accountIndex) => (
                              <span
                                key={account.id}
                                className="inline-flex items-center gap-1 rounded-full border border-border bg-subtle px-2 py-0.5 text-caption text-fg-2"
                                title={
                                  account.enabled
                                    ? account.label
                                    : account.label +
                                      " · " +
                                      t("gateway.editor.disabledAccount")
                                }
                              >
                                <span
                                  className={`h-1.5 w-1.5 rounded-full ${
                                    account.enabled ? "bg-action" : "bg-fg-3"
                                  }`}
                                />
                                {account.label}
                                {accountIndex > 0 && (
                                  <Button
                                    size="icon-compact"
                                    variant="quiet"
                                    aria-label={t("gateway.moveUp", {
                                      defaultValue: "上移",
                                    })}
                                    disabled={accountIndex === 0}
                                    onClick={() =>
                                      onMoveAccount(
                                        provider?.id ?? "",
                                        account.id,
                                        -1,
                                      )
                                    }
                                  >
                                    <ArrowUp className="h-3 w-3" />
                                  </Button>
                                )}
                                {accountIndex < accountList.length - 1 && (
                                  <Button
                                    size="icon-compact"
                                    variant="quiet"
                                    aria-label={t("gateway.moveDown", {
                                      defaultValue: "下移",
                                    })}
                                    onClick={() =>
                                      onMoveAccount(
                                        provider?.id ?? "",
                                        account.id,
                                        1,
                                      )
                                    }
                                  >
                                    <ArrowDown className="h-3 w-3" />
                                  </Button>
                                )}
                              </span>
                            ))
                          )}
                        </div>
                      </div>
                      <GatewayPolicyForm
                        kind="account"
                        idPrefix={`member-policy-${member.id}`}
                        value={policy}
                        onChange={(value) =>
                          onUpdateMember(member.id, {
                            accountPolicyOverride: value as AccountRoutePolicy,
                          })
                        }
                        compact
                      />
                    </div>
                  )}
                </div>
              );
            })}
        </div>
      )}
    </div>
  );
}
