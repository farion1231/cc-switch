import { invoke } from "@tauri-apps/api/core";

/** 运行环境（Windows + WSL）。镜像 `src-tauri/src/app_env.rs`。 */
export type EnvKind = "windows" | "wsl";

export interface EnvSide {
  kind: EnvKind;
  /** 目录覆盖；默认目录是 null */
  dir: string | null;
  distro: string | null;
  linuxPath: string | null;
}

export interface AppEnvView {
  app: string;
  /** 接着的环境 */
  active: EnvSide;
  /** 能切过去的另一个环境；只有一个环境时是 null */
  other: EnvSide | null;
}

export interface AppEnvsPayload {
  apps: AppEnvView[];
  /** 「应用」页同时检测的 WSL 发行版 */
  detectDistro: string | null;
}

export interface WslDistro {
  name: string;
  running: boolean;
}

/** 有运行环境切换的应用 */
export const ENV_APP_IDS = ["claude", "codex", "gemini", "grokbuild"] as const;

/** 「应用」页的工具名 → 应用 ID */
export const ENV_TOOL_APPS: Record<string, string> = {
  claude: "claude",
  codex: "codex",
  gemini: "gemini",
  grok: "grokbuild",
};

/**
 * 工具命令里的环境参数（不传按目录覆盖推）。「应用」页主行传 `main`：打开「同时检测 WSL」时
 * 有运行环境切换的应用固定看本机，其余照旧；发行版里那一行传 `wsl:<发行版>`。
 */
export const TOOL_ENV_MAIN = "main";
export const wslToolEnv = (distro: string) => `wsl:${distro}`;

export const appEnvApi = {
  async getAppEnvs(): Promise<AppEnvsPayload> {
    return await invoke("get_app_envs");
  },

  async listWslDistros(): Promise<WslDistro[]> {
    return await invoke("list_wsl_distros");
  },

  async setWslDetectDistro(distro: string | null): Promise<void> {
    await invoke("set_wsl_detect_distro", { distro });
  },

  async switchAppEnv(appType: string): Promise<AppEnvView> {
    return await invoke("switch_app_env", { appType });
  },

  async connectAppWsl(appType: string, distro: string): Promise<AppEnvView> {
    return await invoke("connect_app_wsl", { appType, distro });
  },

  async disconnectAppEnv(appType: string): Promise<AppEnvView> {
    return await invoke("disconnect_app_env", { appType });
  },
};
