import { invoke } from "@tauri-apps/api/core";
import type {
  GatewayAccount,
  GatewayAgentRoute,
  GatewayGroup,
  GatewayGroupMember,
  GatewayModel,
  GatewayOffering,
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
  listProviders: () => invoke<GatewayProvider[]>("gateway_list_providers"),
  listAccounts: () => invoke<GatewayAccount[]>("gateway_list_accounts"),
  listModels: () => invoke<GatewayModel[]>("gateway_list_models"),
  listOfferings: () => invoke<GatewayOffering[]>("gateway_list_offerings"),
  listGroups: () => invoke<GatewayGroup[]>("gateway_list_groups"),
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
  upsertOffering: (offering: GatewayOffering) =>
    invoke<void>("gateway_upsert_offering", { offering }),
  upsertGroup: (group: GatewayGroup) =>
    invoke<void>("gateway_upsert_group", { group }),
  setGroupMember: (member: GatewayGroupMember) =>
    invoke<void>("gateway_set_group_member", { member }),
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
  modelsJson: (claudeShape: boolean) =>
    invoke<unknown>("gateway_models_json", { claudeShape }),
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
};
