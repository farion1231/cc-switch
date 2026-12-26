import { invoke } from "@tauri-apps/api/core";
import type { CodexRemoteHost, CodexRemoteRestartPolicy } from "@/types";

export interface SshConfigAlias {
  alias: string;
  hostName?: string | null;
  user?: string | null;
}

export interface CodexRemoteProbeReport {
  ok: boolean;
  hostId: string;
  usesKeyring: boolean;
  appServerRunning: boolean;
  hasAuth: boolean;
  remoteEmail?: string | null;
  remoteAccountId?: string | null;
  remoteAuthMode?: string | null;
  remoteLastRefresh?: string | null;
  error?: string | null;
}

export interface CodexRemoteSyncHostResult {
  hostId: string;
  label: string;
  sshTarget: string;
  ok: boolean;
  appServerRunning: boolean;
  restartedRemote: boolean;
  needsRestartConfirm: boolean;
  adoptedRefreshToken: boolean;
  remoteEmail?: string | null;
  error?: string | null;
}

export interface CodexRemoteSyncBatchEvent {
  hosts: CodexRemoteSyncHostResult[];
  localRestarted: boolean;
  localRestartError?: string | null;
}

export const codexRemoteApi = {
  listSshConfigHosts: (): Promise<SshConfigAlias[]> =>
    invoke("list_ssh_config_hosts"),
  probeHost: (host: CodexRemoteHost): Promise<CodexRemoteProbeReport> =>
    invoke("probe_codex_remote_host", { host }),
  syncHost: (
    host: CodexRemoteHost,
    restartPolicy?: CodexRemoteRestartPolicy,
  ): Promise<CodexRemoteSyncHostResult> =>
    invoke("sync_codex_remote_host", {
      host,
      restartPolicy: restartPolicy ?? null,
    }),
  restartHost: (host: CodexRemoteHost): Promise<boolean> =>
    invoke("restart_codex_remote_host", { host }),
};
