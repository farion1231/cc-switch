import { invoke } from "@tauri-apps/api/core";

/**
 * Vibe 当前配置里的样子：哪些供应商被写进了配置、正在用哪个模型、默认的是哪家。
 *
 * 累加式的应用都一样（OpenCode / OpenClaw / Hermes）：卡片分「已添加 / 可添加」、默认那家
 * 要标出来，都靠现读客户端文件，不看库里的 `current_provider`。
 */
export interface VibeLiveState {
  /** 配置里已有的供应商标识（= 自定义供应商的 `provider.name`；官方卡是 `mistral`） */
  providerIds: string[];
  /** 配置里的默认模型（官方卡没写时是 Vibe 自己的默认值） */
  activeModel: string;
  /** 默认模型属于哪家；配置里一个供应商都没有时为 null */
  activeProviderId: string | null;
}

export interface VibeAccountStatus {
  credentialSource:
    | "process_env"
    | "vibe_home_env_file"
    | "os_keyring"
    | "cli_oidc"
    | null;
  supportsBrowserSignIn: boolean;
}

export const vibeApi = {
  getOfficialAccount: () =>
    invoke<VibeAccountStatus>("get_vibe_account_status"),
  openSetup: () => invoke<void>("open_vibe_setup"),
  /** 后端 `get_vibe_live_state`：无参数，现读 Vibe 的配置 */
  async getLiveState(): Promise<VibeLiveState> {
    return await invoke("get_vibe_live_state");
  },
};
