import { invoke } from "@tauri-apps/api/core";
import type { OmoLocalFileData, OmoNativeAgentModels } from "@/types/omo";

export const omoNativeApi = {
  readAgentModels: (): Promise<OmoNativeAgentModels> =>
    invoke("read_omo_native_agent_models"),
  writeAgentModels: (
    agents: Record<string, unknown>,
    categories: Record<string, unknown>,
  ): Promise<OmoNativeAgentModels> =>
    invoke("write_omo_native_agent_models", { agents, categories }),
};

export const omoApi = {
  readLocalFile: (): Promise<OmoLocalFileData> => invoke("read_omo_local_file"),
  getCurrentOmoProviderId: (): Promise<string> =>
    invoke("get_current_omo_provider_id"),
  disableCurrentOmo: (): Promise<void> => invoke("disable_current_omo"),
};

export const omoSlimApi = {
  readLocalFile: (): Promise<OmoLocalFileData> =>
    invoke("read_omo_slim_local_file"),
  getCurrentProviderId: (): Promise<string> =>
    invoke("get_current_omo_slim_provider_id"),
  disableCurrent: (): Promise<void> => invoke("disable_current_omo_slim"),
};
