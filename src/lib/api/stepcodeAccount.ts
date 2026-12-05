import { invoke } from "@tauri-apps/api/core";
import type { ManagedAuthAccount } from "./auth";
import type { SubscriptionQuota } from "@/types/subscription";

export type StepcodeRegion = "step_plan" | "step_plan_oversea";

interface StepcodeLiveSummary {
  status: "missing" | "collected" | "uncollected" | "platform" | "invalid";
  accountId?: string | null;
  login?: string | null;
  profile?: string | null;
}

export const stepcodeAccountApi = {
  async live(): Promise<StepcodeLiveSummary> {
    return invoke<StepcodeLiveSummary>("stepcode_account_live");
  },

  async importCurrent(): Promise<ManagedAuthAccount> {
    return invoke<ManagedAuthAccount>("stepcode_account_import_current");
  },

  async switchProvider(providerId: string): Promise<string> {
    return invoke<string>("stepcode_account_switch_provider", {
      providerId,
    });
  },

  async quota(accountId: string, force = false): Promise<SubscriptionQuota> {
    return invoke<SubscriptionQuota>("stepcode_account_quota", {
      accountId,
      force,
    });
  },
};
