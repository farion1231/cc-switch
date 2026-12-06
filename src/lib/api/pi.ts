import { invoke } from "@tauri-apps/api/core";
import type { UsageScript } from "@/types";
import type { AppIdWith } from "@/config/appSpecs";

export interface PiCurrentState {
  enabledProviderIds: string[];
  defaultProviderId: string | null;
}

export type PiCurrentStateAppId = AppIdWith<"piFamily"> | "omo-native";

export type PiSessionDiscovery =
  | {
      status: "available";
    }
  | {
      status: "requires_project_context";
      configuredPath: string;
    }
  | {
      status: "unavailable";
      reason: string;
    };

export const piApi = {
  async getCurrentState(
    app: PiCurrentStateAppId = "pi",
  ): Promise<PiCurrentState> {
    const command = {
      pi: "get_pi_current_state",
      omp: "get_omp_current_state",
      "omo-native": "get_omo_native_current_state",
    }[app];
    return await invoke(command);
  },

  async updateProviderUsageScript(
    id: string,
    usageScript: UsageScript,
    app: AppIdWith<"piFamily"> = "pi",
  ): Promise<boolean> {
    return await invoke("update_pi_provider_usage_script", {
      app,
      id,
      usageScript,
    });
  },

  async getSessionDiscovery(): Promise<PiSessionDiscovery> {
    return await invoke("get_pi_session_discovery");
  },
};
