import { invoke } from "@tauri-apps/api/core";
import type { UsageScript } from "@/types";
import type { AppIdWith } from "@/config/appSpecs";

export interface PiLoginProvider {
  id: string;
  name: string;
}

export interface PiCurrentState {
  enabledProviderIds: string[];
  defaultProviderId: string | null;
  /** Runtime-only Pi `/login` projection; always empty for Oh My Pi. */
  loginProviders: PiLoginProvider[];
  defaultModel?: string | null;
  /** Step Code only. No credential values are returned. */
  nativeAuthProviderIds?: string[];
  reservedDefaultModelIds?: string[];
}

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

/**
 * `SwitchResult.warnings` code emitted when enabling a Pi provider succeeded but
 * its opt-in default-model sync failed. Mirrors
 * `PI_DEFAULT_MODEL_SYNC_FAILED_WARNING` in `services/provider/pi.rs`.
 */
export const PI_DEFAULT_MODEL_SYNC_FAILED_WARNING =
  "pi_default_model_sync_failed";

export const piApi = {
  async getCurrentState(
    app: AppIdWith<"piFamily"> = "pi",
  ): Promise<PiCurrentState> {
    return await invoke(`get_${app}_current_state`);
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

  /**
   * Run the opt-in default-model sync for a saved provider: the only step of a
   * save that writes Pi's `settings.json` (the save itself never writes it).
   * Resolves even when the provider's switch is off; rejects only when the file
   * could not be written.
   */
  async syncNativeDefault(id: string): Promise<void> {
    await invoke("sync_pi_native_default", { id });
  },

  async getSessionDiscovery(): Promise<PiSessionDiscovery> {
    return await invoke("get_pi_session_discovery");
  },

  async setStepcodeDefaultModel(
    providerId: string,
    modelId?: string | null,
  ): Promise<boolean> {
    return await invoke("set_stepcode_default_model", {
      providerId,
      modelId: modelId ?? null,
    });
  },
};
