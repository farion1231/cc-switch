import { invoke } from "@tauri-apps/api/core";
import type {
  GatewayAccount,
  GatewayAgentRoute,
  GatewayGroup,
  GatewayGroupMember,
  GatewayGroupModel,
  GatewayModel,
  GatewayOffering,
  GatewayImportCandidate,
  GatewayProvider,
} from "@/types/gateway";

export interface GatewayOverview {
  running: boolean;
  gatewayBaseUrl: string;
  providerCount: number;
  accountCount: number;
  modelCount: number;
  groupCount: number;
  attachedAgents: string[];
}

export interface GatewayAgentStatus {
  agentId: string;
  displayName: string;
  allowed: boolean;
  tokenConfigured: boolean;
  defaultGroupId?: string | null;
  enabled: boolean;
}

export const gatewayApi = {
  getOverview: () => invoke<GatewayOverview>("gateway_get_overview"),
  getStatus: () =>
    invoke<import("@/types/proxy").ProxyStatus>("gateway_get_status"),
  syncSharedProviders: () =>
    invoke<GatewayProvider[]>("gateway_sync_shared_providers"),
  getSharedPool: () => invoke<string[]>("gateway_get_shared_pool"),
  setSharedProvider: (providerId: string, shared: boolean) =>
    invoke<void>("gateway_set_shared_provider", { providerId, shared }),
  listProviders: () => invoke<GatewayProvider[]>("gateway_list_providers"),
  listAccounts: () => invoke<GatewayAccount[]>("gateway_list_accounts"),
  listModels: () => invoke<GatewayModel[]>("gateway_list_models"),
  fetchProviderModels: (providerId: string) =>
    invoke<string[]>("gateway_fetch_provider_models", { providerId }),
  listOfferings: () => invoke<GatewayOffering[]>("gateway_list_offerings"),
  listGroups: () => invoke<GatewayGroup[]>("gateway_list_groups"),
  listGroupMembers: (groupId: string) =>
    invoke<GatewayGroupMember[]>("gateway_list_group_members", { groupId }),
  listGroupModels: (groupId: string) =>
    invoke<GatewayGroupModel[]>("gateway_list_group_models", { groupId }),
  upsertGroupModel: (groupModel: GatewayGroupModel) =>
    invoke<void>("gateway_upsert_group_model", { groupModel }),
  deleteGroupModel: (groupModelId: string) =>
    invoke<void>("gateway_delete_group_model", { groupModelId }),
  getAgentRoute: (agentId: string) =>
    invoke<GatewayAgentRoute | null>("gateway_get_agent_route", { agentId }),
  listTraces: (agentId?: string, limit?: number) =>
    invoke<import("@/types/gateway").GatewayTrace[]>("gateway_list_traces", {
      agentId,
      limit,
    }),
  getGroup: (groupId: string) =>
    invoke<GatewayGroup | null>("gateway_get_group", { groupId }),
  upsertProvider: (provider: GatewayProvider) =>
    invoke<void>("gateway_upsert_provider", { provider }),
  deleteProvider: (providerId: string) =>
    invoke<void>("gateway_delete_provider", { providerId }),
  upsertAccount: (account: GatewayAccount) =>
    invoke<void>("gateway_upsert_account", { account }),
  deleteAccount: (accountId: string) =>
    invoke<void>("gateway_delete_account", { accountId }),
  setAccountSecret: (accountId: string, apiKey: string) =>
    invoke<void>("gateway_set_account_secret", { accountId, apiKey }),
  upsertModel: (model: GatewayModel) =>
    invoke<void>("gateway_upsert_model", { model }),
  deleteModel: (modelId: string) =>
    invoke<void>("gateway_delete_model", { modelId }),
  upsertOffering: (offering: GatewayOffering) =>
    invoke<void>("gateway_upsert_offering", { offering }),
  deleteOffering: (offeringId: string) =>
    invoke<void>("gateway_delete_offering", { offeringId }),
  upsertGroup: (group: GatewayGroup) =>
    invoke<void>("gateway_upsert_group", { group }),
  deleteGroup: (groupId: string) =>
    invoke<void>("gateway_delete_group", { groupId }),
  reorderAccounts: (orderedIds: string[]) =>
    invoke<void>("gateway_reorder_accounts", { orderedIds }),
  reorderGroups: (orderedIds: string[]) =>
    invoke<void>("gateway_reorder_groups", { orderedIds }),
  reorderGroupMembers: (groupId: string, orderedIds: string[]) =>
    invoke<void>("gateway_reorder_group_members", { groupId, orderedIds }),
  setGroupMember: (member: GatewayGroupMember) =>
    invoke<void>("gateway_set_group_member", { member }),
  setGroupProvider: (groupId: string, providerId: string, enabled: boolean) =>
    invoke<void>("gateway_set_group_provider", {
      groupId,
      providerId,
      enabled,
    }),
  setAgentRoute: (route: GatewayAgentRoute) =>
    invoke<void>("gateway_set_agent_route", { route }),
  ensureToken: (agentId: string) =>
    invoke<GatewayAgentStatus>("gateway_ensure_token", { agentId }),
  rotateToken: (agentId: string) =>
    invoke<void>("gateway_rotate_token", { agentId }),
  attachAgent: (agentId: string) =>
    invoke<GatewayAgentStatus>("gateway_attach_agent", { agentId }),
  detachAgent: (agentId: string) =>
    invoke<void>("gateway_detach_agent", { agentId }),
  validateModelPolicy: (policy: unknown) =>
    invoke<void>("gateway_validate_model_policy", {
      policyJson: JSON.stringify(policy),
    }),
  validateAccountPolicy: (policy: unknown) =>
    invoke<void>("gateway_validate_account_policy", {
      policyJson: JSON.stringify(policy),
    }),
  importAgentProviders: (appType: string) =>
    invoke<GatewayProvider[]>("gateway_upgrade_accounts_from_agent_providers", {
      appType,
    }),
  scanImports: () => invoke<GatewayImportCandidate[]>("gateway_scan_imports"),
  applyImports: (candidates: GatewayImportCandidate[]) =>
    invoke<void>("gateway_apply_imports", { candidates }),
};
