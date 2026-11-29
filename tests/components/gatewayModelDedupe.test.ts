import { describe, expect, it } from "vitest";
import {
  canonicalGroupModels,
  reconcileGatewayGroupDraft,
} from "@/components/gateway/gatewayModelDedupe";
import type {
  AccountRoutePolicy,
  GatewayGroupMember,
  GatewayGroupModel,
  GatewayModel,
  ModelRoutePolicy,
} from "@/types/gateway";

const modelPolicy: ModelRoutePolicy = {
  strategy: "smart",
  weights: {},
  smartWeights: {
    quota: 0.35,
    reset: 0.2,
    weight: 0.15,
    latency: 0.15,
    failure: 0.1,
    cost: 0.05,
  },
  rules: [],
  affinity: "session",
  affinityTtlSeconds: 1800,
  failover: "next_member",
  maxAttempts: 3,
  cooldownSeconds: 60,
  firstTokenTimeoutMs: 60000,
  idleTimeoutMs: 120000,
  totalTimeoutMs: 600000,
};

const accountPolicy: AccountRoutePolicy = {
  strategy: "smart",
  weights: {},
  smartWeights: { ...modelPolicy.smartWeights },
  rules: [],
  affinity: "session",
  affinityTtlSeconds: 1800,
  failover: "next_account",
  maxAttempts: 3,
  cooldownSeconds: 60,
  circuitFailureThreshold: 4,
  circuitSuccessThreshold: 2,
  circuitTimeoutSeconds: 60,
  circuitErrorRateThreshold: 0.6,
  circuitMinRequests: 10,
  maxConcurrency: 4,
  rpmLimit: 0,
  queueLimit: 32,
  queueWaitMs: 5000,
  quotaGuardPercent: 95,
  usageWindowSeconds: 3600,
  drainExistingConcurrency: true,
  firstTokenTimeoutMs: 60000,
  idleTimeoutMs: 120000,
  totalTimeoutMs: 600000,
};

const sharedModel: GatewayModel = {
  id: "shared-model",
  clientId: "deepseek-v4.1-flash",
  displayName: "DeepSeek-V4.1-Flash",
  family: null,
  contextWindow: 200000,
  maxOutputTokens: 8192,
  inputModalities: ["text"],
  reasoningLevels: [],
  defaultReasoningLevel: null,
  aliases: [],
  enabled: true,
  createdAt: 1,
  updatedAt: 1,
};

const legacyModel: GatewayModel = {
  ...sharedModel,
  id: "legacy-model",
  clientId: "legacy-deepseek",
};

const sharedGroupModel: GatewayGroupModel = {
  id: "shared-group-model",
  groupId: "shared",
  modelId: sharedModel.id,
  priority: 0,
  weight: 1,
  enabled: true,
  modelPolicy: { ...modelPolicy },
  createdAt: 1,
  updatedAt: 1,
};

const legacyGroupModel: GatewayGroupModel = {
  ...sharedGroupModel,
  id: "legacy-group-model",
  modelId: legacyModel.id,
  priority: 1,
  createdAt: 0,
  updatedAt: 0,
};

const member: GatewayGroupMember = {
  id: "member",
  groupId: "shared",
  groupModelId: legacyGroupModel.id,
  offeringId: "offering",
  priority: 0,
  weight: 1,
  enabled: true,
  accountPolicyOverride: { ...accountPolicy },
  createdAt: 1,
  updatedAt: 1,
};

const modelsById = new Map([
  [sharedModel.id, sharedModel],
  [legacyModel.id, legacyModel],
]);

describe("gatewayModelDedupe", () => {
  it("keeps the lower-priority enabled group model when display names match", () => {
    expect(
      canonicalGroupModels([legacyGroupModel, sharedGroupModel], modelsById),
    ).toEqual([sharedGroupModel]);
  });

  it("moves members from a hidden duplicate to the canonical group model", () => {
    const result = reconcileGatewayGroupDraft(
      [legacyGroupModel, sharedGroupModel],
      [member],
      modelsById,
    );
    expect(result.groupModels).toEqual([sharedGroupModel]);
    expect(result.members).toHaveLength(1);
    expect(result.members[0]).toMatchObject({
      id: member.id,
      groupModelId: sharedGroupModel.id,
      priority: 0,
    });
  });

  it("restores a missing group model for an orphan member from its offering", () => {
    const orphan = {
      ...member,
      id: "orphan",
      groupModelId: "deleted-group-model",
    };
    const result = reconcileGatewayGroupDraft([], [orphan], modelsById, {
      modelIdByOfferingId: new Map([["offering", legacyModel.id]]),
      createGroupModel: (modelId, priority) => ({
        id: `recovered-${modelId}`,
        groupId: "shared",
        modelId,
        priority,
        weight: 1,
        enabled: true,
        modelPolicy: { ...modelPolicy },
        createdAt: 1,
        updatedAt: 1,
      }),
    });
    expect(result.changed).toBe(true);
    expect(result.groupModels).toEqual([
      expect.objectContaining({
        id: `recovered-${legacyModel.id}`,
        modelId: legacyModel.id,
      }),
    ]);
    expect(result.members[0]).toMatchObject({
      id: "orphan",
      groupModelId: `recovered-${legacyModel.id}`,
      enabled: true,
    });
  });

  it("treats standard names with different letter case as distinct models", () => {
    const upperModel: GatewayModel = {
      ...sharedModel,
      id: "upper-model",
      clientId: "upper-client",
      displayName: "Kimi-k3",
    };
    const lowerModel: GatewayModel = {
      ...sharedModel,
      id: "lower-model",
      clientId: "lower-client",
      displayName: "kimi-k3",
    };
    const upperGroupModel: GatewayGroupModel = {
      ...sharedGroupModel,
      id: "upper-group-model",
      modelId: upperModel.id,
    };
    const lowerGroupModel: GatewayGroupModel = {
      ...sharedGroupModel,
      id: "lower-group-model",
      modelId: lowerModel.id,
      priority: 1,
    };
    const distinctModels = new Map([
      [upperModel.id, upperModel],
      [lowerModel.id, lowerModel],
    ]);

    expect(
      canonicalGroupModels([upperGroupModel, lowerGroupModel], distinctModels),
    ).toEqual([upperGroupModel, lowerGroupModel]);
  });

  it("keeps one active member per offering and avoids duplicate rows", () => {
    const duplicate = {
      ...member,
      id: "duplicate",
      groupModelId: sharedGroupModel.id,
      enabled: false,
    };
    const result = reconcileGatewayGroupDraft(
      [legacyGroupModel, sharedGroupModel],
      [duplicate, member],
      modelsById,
    );
    expect(result.members).toEqual([
      expect.objectContaining({
        id: member.id,
        groupModelId: sharedGroupModel.id,
        enabled: true,
      }),
    ]);
  });
});
