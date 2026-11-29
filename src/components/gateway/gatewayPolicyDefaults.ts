import type { AccountRoutePolicy, ModelRoutePolicy } from "@/types/gateway";

export const defaultModelPolicy: ModelRoutePolicy = {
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

export const defaultGatewayPolicy: ModelRoutePolicy = {
  ...defaultModelPolicy,
};

export const defaultRoleMapping = {
  sonnet: null,
  opus: null,
  fable: null,
  haiku: null,
  subagent: null,
};

export const defaultAccountPolicy: AccountRoutePolicy = {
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
