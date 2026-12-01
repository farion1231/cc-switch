import { invoke } from "@tauri-apps/api/core";
import type { LocalRelayConfig, LocalRelayProtocol } from "@/types";
import type { AppId } from "@/lib/api/types";

export function localRelayDefaults(
  value?: Partial<LocalRelayConfig>,
): LocalRelayConfig {
  return {
    enabled: false,
    chatBaseUrl: "",
    responsesBaseUrl: "",
    anthropicBaseUrl: "",
    apiKey: "",
    chatApiKey: "",
    responsesApiKey: "",
    anthropicApiKey: "",
    localKey: "",
    models: [],
    catalog: {},
    clientProfile: "standard",
    systemPromptAppend: "",
    ...value,
  };
}

export function generateLocalRelayKey(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(24));
  return (
    "ccs-" + Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("")
  );
}

export function localRelayUrl(
  appId: string,
  providerId: string,
  port: number,
  address = "127.0.0.1",
  scoped = false,
): string {
  const host = address === "::" || address === "::1" ? "[::1]" : "127.0.0.1";
  const prefix = scoped
    ? `/relay/${encodeURIComponent(appId)}/${encodeURIComponent(providerId)}`
    : "";
  return `http://${host}:${port}${prefix}/v1`;
}

export const localRelayApi = {
  save(
    app: AppId,
    providerId: string,
    config: LocalRelayConfig,
  ): Promise<LocalRelayConfig> {
    return invoke("save_local_relay_config", { app, providerId, config });
  },
  discover(config: LocalRelayConfig): Promise<{
    catalog: Record<string, LocalRelayProtocol[]>;
    errors: Record<string, string>;
  }> {
    return invoke("discover_local_relay_models", { config });
  },
  probe(
    config: LocalRelayConfig,
    protocol: LocalRelayProtocol,
    model: string,
  ): Promise<{ ok: boolean; status: number; message: string }> {
    return invoke("probe_local_relay_model", { config, protocol, model });
  },
};
