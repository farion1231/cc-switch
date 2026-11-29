import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { gatewayApi } from "@/lib/api/gateway";
import type {
  GatewayAccount,
  GatewayAgentRoute,
  GatewayGroup,
  GatewayGroupMember,
  GatewayGroupModel,
  GatewayModel,
  GatewayOffering,
  GatewayProvider,
} from "@/types/gateway";

export const gatewayKeys = {
  all: ["gateway"] as const,
  overview: ["gateway", "overview"] as const,
  status: ["gateway", "status"] as const,
  providers: ["gateway", "providers"] as const,
  sharedPool: ["gateway", "shared-pool"] as const,
  accounts: ["gateway", "accounts"] as const,
  models: ["gateway", "models"] as const,
  offerings: ["gateway", "offerings"] as const,
  groups: ["gateway", "groups"] as const,
  group: (id: string) => ["gateway", "group", id] as const,
  groupMembers: (id: string) => ["gateway", "group", id, "members"] as const,
  groupModels: (id: string) => ["gateway", "group", id, "models"] as const,
  agentRoute: (id: string) => ["gateway", "agent-route", id] as const,
  traces: (agentId?: string) =>
    ["gateway", "traces", agentId ?? "all"] as const,
};

function useGatewayInvalidate() {
  const client = useQueryClient();
  return () => {
    void client.invalidateQueries({ queryKey: gatewayKeys.all });
    void client.invalidateQueries({ queryKey: ["providers"] });
    void client.invalidateQueries({ queryKey: ["proxy"] });
  };
}

export function useGatewayOverview() {
  return useQuery({
    queryKey: gatewayKeys.overview,
    queryFn: () => gatewayApi.getOverview(),
    refetchInterval: 5_000,
  });
}

export function useGatewayGroupMembers(groupId: string | null) {
  return useQuery({
    queryKey: groupId ? gatewayKeys.groupMembers(groupId) : gatewayKeys.groups,
    queryFn: () => gatewayApi.listGroupMembers(groupId as string),
    enabled: Boolean(groupId),
  });
}

export function useGatewayGroupModels(groupId: string | null) {
  return useQuery({
    queryKey: groupId ? gatewayKeys.groupModels(groupId) : gatewayKeys.groups,
    queryFn: () => gatewayApi.listGroupModels(groupId as string),
    enabled: Boolean(groupId),
  });
}

export function useGatewayAgentRoute(agentId: string) {
  return useQuery({
    queryKey: gatewayKeys.agentRoute(agentId),
    queryFn: () => gatewayApi.getAgentRoute(agentId),
  });
}

export function useGatewayTraces(agentId?: string) {
  return useQuery({
    queryKey: gatewayKeys.traces(agentId),
    queryFn: () => gatewayApi.listTraces(agentId, 50),
    refetchInterval: 3_000,
  });
}

export function useGatewayStatus() {
  return useQuery({
    queryKey: gatewayKeys.status,
    queryFn: () => gatewayApi.getStatus(),
    refetchInterval: 5_000,
  });
}

export function useGatewaySharedPool() {
  return useQuery({
    queryKey: gatewayKeys.sharedPool,
    queryFn: () => gatewayApi.getSharedPool(),
  });
}

export function useGatewayProviders() {
  return useQuery({
    queryKey: gatewayKeys.providers,
    queryFn: gatewayApi.listProviders,
  });
}

export function useGatewayAccounts() {
  return useQuery({
    queryKey: gatewayKeys.accounts,
    queryFn: gatewayApi.listAccounts,
  });
}

export function useGatewayModels() {
  return useQuery({
    queryKey: gatewayKeys.models,
    queryFn: gatewayApi.listModels,
  });
}

export function useGatewayOfferings() {
  return useQuery({
    queryKey: gatewayKeys.offerings,
    queryFn: gatewayApi.listOfferings,
  });
}

export function useGatewayGroups() {
  return useQuery({
    queryKey: gatewayKeys.groups,
    queryFn: gatewayApi.listGroups,
  });
}

export function useGatewayGroup(groupId: string | null) {
  return useQuery({
    queryKey: groupId ? gatewayKeys.group(groupId) : gatewayKeys.groups,
    queryFn: () => gatewayApi.getGroup(groupId as string),
    enabled: Boolean(groupId),
  });
}

export function useGatewayProviderMutations() {
  const invalidate = useGatewayInvalidate();
  return {
    upsert: useMutation({
      mutationFn: (provider: GatewayProvider) =>
        gatewayApi.upsertProvider(provider),
      onSuccess: invalidate,
    }),
    remove: useMutation({
      mutationFn: (providerId: string) => gatewayApi.deleteProvider(providerId),
      onSuccess: invalidate,
    }),
  };
}

export function useGatewayAccountMutations() {
  const invalidate = useGatewayInvalidate();
  return {
    upsert: useMutation({
      mutationFn: (account: GatewayAccount) =>
        gatewayApi.upsertAccount(account),
      onSuccess: invalidate,
    }),
    remove: useMutation({
      mutationFn: (accountId: string) => gatewayApi.deleteAccount(accountId),
      onSuccess: invalidate,
    }),
    setSecret: useMutation({
      mutationFn: ({
        accountId,
        apiKey,
      }: {
        accountId: string;
        apiKey: string;
      }) => gatewayApi.setAccountSecret(accountId, apiKey),
      onSuccess: invalidate,
    }),
  };
}

export function useGatewayCatalogMutations() {
  const invalidate = useGatewayInvalidate();
  return {
    upsertModel: useMutation({
      mutationFn: (model: GatewayModel) => gatewayApi.upsertModel(model),
      onSuccess: invalidate,
    }),
    removeModel: useMutation({
      mutationFn: (modelId: string) => gatewayApi.deleteModel(modelId),
      onSuccess: invalidate,
    }),
    upsertOffering: useMutation({
      mutationFn: (offering: GatewayOffering) =>
        gatewayApi.upsertOffering(offering),
      onSuccess: invalidate,
    }),
    removeOffering: useMutation({
      mutationFn: (offeringId: string) => gatewayApi.deleteOffering(offeringId),
      onSuccess: invalidate,
    }),
    upsertGroup: useMutation({
      mutationFn: (group: GatewayGroup) => gatewayApi.upsertGroup(group),
      onSuccess: invalidate,
    }),
    removeGroup: useMutation({
      mutationFn: (groupId: string) => gatewayApi.deleteGroup(groupId),
      onSuccess: invalidate,
    }),
    reorderAccounts: useMutation({
      mutationFn: (orderedIds: string[]) =>
        gatewayApi.reorderAccounts(orderedIds),
      onSuccess: invalidate,
    }),
    reorderGroups: useMutation({
      mutationFn: (orderedIds: string[]) =>
        gatewayApi.reorderGroups(orderedIds),
      onSuccess: invalidate,
    }),
    reorderMembers: useMutation({
      mutationFn: ({
        groupId,
        orderedIds,
      }: {
        groupId: string;
        orderedIds: string[];
      }) => gatewayApi.reorderGroupMembers(groupId, orderedIds),
      onSuccess: invalidate,
    }),
    upsertGroupModel: useMutation({
      mutationFn: (groupModel: GatewayGroupModel) =>
        gatewayApi.upsertGroupModel(groupModel),
      onSuccess: invalidate,
    }),
    removeGroupModel: useMutation({
      mutationFn: (groupModelId: string) =>
        gatewayApi.deleteGroupModel(groupModelId),
      onSuccess: invalidate,
    }),
    setGroupProvider: useMutation({
      mutationFn: ({
        groupId,
        providerId,
        enabled,
      }: {
        groupId: string;
        providerId: string;
        enabled: boolean;
      }) => gatewayApi.setGroupProvider(groupId, providerId, enabled),
      onSuccess: invalidate,
    }),
    setMember: useMutation({
      mutationFn: (member: GatewayGroupMember) =>
        gatewayApi.setGroupMember(member),
      onSuccess: invalidate,
    }),
    setAgentRoute: useMutation({
      mutationFn: (route: GatewayAgentRoute) => gatewayApi.setAgentRoute(route),
      onSuccess: invalidate,
    }),
    syncSharedProviders: useMutation({
      mutationFn: () => gatewayApi.syncSharedProviders(),
      onSuccess: invalidate,
    }),
    setSharedProvider: useMutation({
      mutationFn: ({
        providerId,
        shared,
      }: {
        providerId: string;
        shared: boolean;
      }) => gatewayApi.setSharedProvider(providerId, shared),
      onSuccess: invalidate,
    }),
    ensureToken: useMutation({
      mutationFn: (agentId: string) => gatewayApi.ensureToken(agentId),
      onSuccess: invalidate,
    }),
    rotateToken: useMutation({
      mutationFn: (agentId: string) => gatewayApi.rotateToken(agentId),
      onSuccess: invalidate,
    }),
    importAgentProviders: useMutation({
      mutationFn: (appType: string) => gatewayApi.importAgentProviders(appType),
      onSuccess: invalidate,
    }),
  };
}
