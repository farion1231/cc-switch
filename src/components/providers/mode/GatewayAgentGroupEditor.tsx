import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Download, Loader2 } from "lucide-react";
import { FullScreenPanel } from "@/components/common/FullScreenPanel";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { gatewayApi } from "@/lib/api/gateway";
import {
  useGatewayCatalogMutations,
  useGatewayGroup,
  useGatewayGroupMembers,
  useGatewayGroupModels,
  useGatewayModels,
  useGatewayOfferings,
  useGatewayProviders,
} from "@/lib/query/gateway";
import type {
  GatewayGroup,
  GatewayGroupMember,
  GatewayGroupModel,
  GatewayModelRole,
  GatewayRoleMapping,
} from "@/types/gateway";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { canonicalModelOptions } from "@/components/gateway/gatewayModelDedupe";

interface Props {
  app: "claude" | "codex";
  groupId: string;
  groupName: string;
  onClose: () => void;
  onError: (reason: unknown) => void;
}

const ROLES: GatewayModelRole[] = [
  "sonnet",
  "opus",
  "fable",
  "haiku",
  "subagent",
];

const EMPTY_ROLE_MAPPING: GatewayRoleMapping = {
  sonnet: null,
  opus: null,
  fable: null,
  haiku: null,
  subagent: null,
};

/**
 * Agent 网关页的路由组编辑页：沿用路由供应商编辑页的形态，但只编辑路由组自身
 * （名称、备注和 Claude 档位模型映射），不重复配置供应商、账号、API Key 或请求地址。
 */
export function GatewayAgentGroupEditor({
  app,
  groupId,
  groupName,
  onClose,
  onError,
}: Props) {
  const { t } = useTranslation();
  const groupQuery = useGatewayGroup(groupId);
  const groupModelsQuery = useGatewayGroupModels(groupId);
  const catalogModelsQuery = useGatewayModels();
  const providersQuery = useGatewayProviders();
  const offeringsQuery = useGatewayOfferings();
  const membersQuery = useGatewayGroupMembers(groupId);
  const mutations = useGatewayCatalogMutations();
  const [group, setGroup] = useState<GatewayGroup | null>(null);
  const [groupModels, setGroupModels] = useState<GatewayGroupModel[]>([]);
  const [members, setMembers] = useState<GatewayGroupMember[]>([]);
  const [name, setName] = useState(groupName);
  const [description, setDescription] = useState("");
  const [roleMapping, setRoleMapping] =
    useState<GatewayRoleMapping>(EMPTY_ROLE_MAPPING);
  const [loadingModels, setLoadingModels] = useState(false);
  const [saving, setSaving] = useState(false);
  const [status, setStatus] = useState<string | null>(null);
  const [dirty, setDirty] = useState(false);

  useEffect(() => {
    if (!groupQuery.data) return;
    setGroup(groupQuery.data);
    setName(groupQuery.data.name);
    setDescription(groupQuery.data.description ?? "");
    setRoleMapping(groupQuery.data.roleMapping ?? EMPTY_ROLE_MAPPING);
  }, [groupQuery.data]);

  useEffect(() => {
    if (groupModelsQuery.data) setGroupModels(groupModelsQuery.data);
  }, [groupModelsQuery.data]);

  useEffect(() => {
    if (membersQuery.data) setMembers(membersQuery.data);
  }, [membersQuery.data]);

  const providers = providersQuery.data ?? [];
  const offerings = offeringsQuery.data ?? [];
  const membersByProvider = new Map<string, GatewayGroupMember[]>();
  for (const member of members) {
    const offering = offerings.find((item) => item.id === member.offeringId);
    if (!offering) continue;
    const list = membersByProvider.get(offering.providerId) ?? [];
    list.push(member);
    membersByProvider.set(offering.providerId, list);
  }
  const [providerBusy, setProviderBusy] = useState<string | null>(null);

  const modelsById = new Map(
    (catalogModelsQuery.data ?? []).map((model) => [model.id, model]),
  );
  const available = canonicalModelOptions(groupModels, modelsById);

  const fetchGroupModels = async () => {
    setLoadingModels(true);
    try {
      const fetched = await gatewayApi.listGroupModels(groupId);
      setGroupModels(fetched);
      setStatus(
        fetched.length > 0
          ? t("gatewayMode.modelsLoaded", {
              count: fetched.length,
              defaultValue: "已获取 {{count}} 个本组统一模型。",
            })
          : t("gatewayMode.noModels", {
              defaultValue: "本路由组还没有统一模型。",
            }),
      );
    } catch (reason) {
      onError(reason);
    } finally {
      setLoadingModels(false);
    }
  };

  const toggleProvider = async (providerId: string, enabled: boolean) => {
    setProviderBusy(providerId);
    try {
      await mutations.setGroupProvider.mutateAsync({
        groupId,
        providerId,
        enabled,
      });
      const [nextModels, nextMembers] = await Promise.all([
        gatewayApi.listGroupModels(groupId),
        gatewayApi.listGroupMembers(groupId),
      ]);
      setGroupModels(nextModels);
      setMembers(nextMembers);
      setDirty(false);
    } catch (reason) {
      onError(reason);
    } finally {
      setProviderBusy(null);
    }
  };

  const fetchProviderModels = async (providerId: string) => {
    setProviderBusy(providerId);
    try {
      const ids = await gatewayApi.fetchProviderModels(providerId);
      const now = Math.floor(Date.now() / 1000);
      const catalog = catalogModelsQuery.data ?? [];
      for (const [index, upstream] of ids.entries()) {
        const existingOffering = offerings.find(
          (item) =>
            item.providerId === providerId && item.upstreamModel === upstream,
        );
        const model =
          catalog.find(
            (item) =>
              item.id === existingOffering?.modelId ||
              item.clientId === upstream ||
              item.displayName === upstream,
          ) ??
          ({
            id: `${providerId}-model-${upstream}`,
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
          } satisfies import("@/types/gateway").GatewayModel);
        if (!catalog.some((item) => item.id === model.id)) {
          await mutations.upsertModel.mutateAsync(model);
        }
        if (!existingOffering) {
          await mutations.upsertOffering.mutateAsync({
            id: crypto.randomUUID(),
            providerId,
            modelId: model.id,
            upstreamModel: upstream,
            protocolOverride: null,
            enabled: true,
            contextWindowOverride: null,
            inputModalitiesOverride: null,
            reasoningLevelsOverride: null,
            createdAt: now,
            updatedAt: now,
          });
        } else if (!existingOffering.enabled) {
          await mutations.upsertOffering.mutateAsync({
            ...existingOffering,
            enabled: true,
            updatedAt: now,
          });
        }
        void index;
      }
      if (
        (membersByProvider.get(providerId) ?? []).some(
          (member) => member.enabled,
        )
      ) {
        await mutations.setGroupProvider.mutateAsync({
          groupId,
          providerId,
          enabled: true,
        });
      }
      const [nextModels, nextMembers] = await Promise.all([
        gatewayApi.listGroupModels(groupId),
        gatewayApi.listGroupMembers(groupId),
      ]);
      setGroupModels(nextModels);
      setMembers(nextMembers);
      setStatus(
        t("gatewayMode.modelsLoaded", {
          count: ids.length,
          defaultValue: "已获取 {{count}} 个本组统一模型。",
        }),
      );
    } catch (reason) {
      onError(reason);
    } finally {
      setProviderBusy(null);
    }
  };

  const save = async () => {
    if (!group) return;
    if (!name.trim()) {
      onError(t("provider.nameRequired", { defaultValue: "名称不能为空" }));
      return;
    }
    setSaving(true);
    try {
      await mutations.upsertGroup.mutateAsync({
        ...group,
        name: name.trim(),
        description: description.trim() || null,
        roleMapping,
        updatedAt: Math.floor(Date.now() / 1000),
      });
      setDirty(false);
      setStatus(t("gateway.policySaved", { defaultValue: "已保存" }));
      onClose();
    } catch (reason) {
      onError(reason);
    } finally {
      setSaving(false);
    }
  };

  return (
    <FullScreenPanel
      isOpen
      title={t("gatewayMode.editTitle", {
        name: name || groupName,
        defaultValue: "编辑 {{name}}",
      })}
      subtitle={APP_DISPLAY_NAME[app]}
      onClose={onClose}
      trackUnsavedChanges={dirty}
      contentClassName="px-6 py-4"
      footer={
        <div className="flex w-full justify-end gap-2">
          <Button variant="quiet" onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button
            variant="solid"
            disabled={saving || groupQuery.isLoading}
            onClick={() => void save()}
          >
            {saving ? t("common.saving") : t("common.save")}
          </Button>
        </div>
      }
    >
      {groupQuery.isLoading ? (
        <div className="text-body text-fg-2">{t("common.loading")}</div>
      ) : (
        <div className="space-y-5">
          <div className="grid gap-4 md:grid-cols-2">
            <label className="space-y-1 text-caption text-fg-2">
              <span>{t("gateway.groupName", { defaultValue: "组名" })}</span>
              <Input
                value={name}
                onChange={(event) => {
                  setName(event.target.value);
                  setDirty(true);
                }}
                aria-label={t("gateway.groupName", { defaultValue: "组名" })}
              />
            </label>
            <label className="space-y-1 text-caption text-fg-2">
              <span>{t("provider.notes", { defaultValue: "备注" })}</span>
              <Input
                value={description}
                placeholder={t("provider.notesPlaceholder", {
                  defaultValue: "例如：公司专用账号",
                })}
                onChange={(event) => {
                  setDescription(event.target.value);
                  setDirty(true);
                }}
                aria-label={t("provider.notes", { defaultValue: "备注" })}
              />
            </label>
          </div>

          <section className="space-y-3 rounded-card border border-border bg-surface p-3">
            <div>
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
                  const selectedMembers =
                    membersByProvider.get(provider.id) ?? [];
                  const selected = selectedMembers.some(
                    (member) => member.enabled,
                  );
                  return (
                    <div
                      key={provider.id}
                      className={`flex items-center gap-2 rounded-control border px-2 py-1 text-caption ${
                        selected
                          ? "border-gateway-border bg-gateway-soft text-fg-1"
                          : "border-border text-fg-2"
                      }`}
                    >
                      <label className="flex items-center gap-2">
                        <input
                          type="checkbox"
                          checked={selected}
                          disabled={providerBusy !== null}
                          onChange={(event) =>
                            void toggleProvider(
                              provider.id,
                              event.target.checked,
                            )
                          }
                        />
                        <span>{provider.name}</span>
                      </label>
                      <Button
                        size="compact"
                        variant="quiet"
                        disabled={providerBusy !== null}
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

          <section className="space-y-3 rounded-card border border-border bg-surface p-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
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
              <Button
                size="compact"
                variant="neutral"
                disabled={loadingModels}
                onClick={() => void fetchGroupModels()}
              >
                {loadingModels ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Download className="h-3.5 w-3.5" />
                )}
                {t("providerForm.fetchModels", {
                  defaultValue: "获取模型列表",
                })}
              </Button>
            </div>
            <div className="hidden grid-cols-[120px_1fr_1fr] gap-2 px-1 text-caption font-medium text-fg-2 md:grid">
              <span>
                {t("providerForm.modelRoleLabel", {
                  defaultValue: "模型角色",
                })}
              </span>
              <span>
                {t("gateway.mapping.standardName", {
                  defaultValue: "标准模型名称",
                })}
              </span>
              <span>
                {t("providerForm.requestModelLabel", {
                  defaultValue: "实际请求模型",
                })}
              </span>
            </div>
            {ROLES.map((role) => {
              const selected = roleMapping[role] ?? "";
              const selectedModel = selected
                ? modelsById.get(selected)
                : undefined;
              return (
                <div
                  key={role}
                  className="grid gap-2 md:grid-cols-[120px_1fr_1fr]"
                >
                  <div className="flex h-9 items-center rounded-control border border-input bg-subtle px-3 text-caption font-medium text-fg-2">
                    {t(`gateway.editor.role.${role}`, {
                      defaultValue:
                        role === "subagent"
                          ? "Subagent"
                          : role.charAt(0).toUpperCase() + role.slice(1),
                    })}
                  </div>
                  <select
                    aria-label={t(`gateway.editor.role.${role}`, {
                      defaultValue:
                        role === "subagent"
                          ? "Subagent"
                          : role.charAt(0).toUpperCase() + role.slice(1),
                    })}
                    className="h-control-sm w-full rounded-control border border-border-strong bg-surface px-2 text-caption text-fg-1"
                    value={selected}
                    onChange={(event) => {
                      setRoleMapping((current) => ({
                        ...current,
                        [role]: event.target.value || null,
                      }));
                      setDirty(true);
                    }}
                  >
                    <option value="">
                      {t("gateway.editor.roleDefault", {
                        defaultValue: "使用默认模型",
                      })}
                    </option>
                    {available.map((item) => (
                      <option key={item.modelId} value={item.modelId}>
                        {item.displayName}
                      </option>
                    ))}
                  </select>
                  <div className="flex h-9 items-center rounded-control border border-input bg-subtle px-3 font-mono text-caption text-fg-2">
                    {selectedModel?.clientId ?? "—"}
                  </div>
                </div>
              );
            })}
          </section>

          {status && (
            <div role="status" className="text-caption text-fg-2">
              {status}
            </div>
          )}
        </div>
      )}
    </FullScreenPanel>
  );
}
