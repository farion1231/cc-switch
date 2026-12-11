import { invoke } from "@tauri-apps/api/core";
import type { StreamCheckResult } from "./connectivity-check";

interface JoyCodeIdentity {
  name: string | null;
  account: string | null;
  tenant: string | null;
}

function getJoyCodeAccountStatus(): Promise<JoyCodeIdentity | null> {
  return invoke("get_joycode_account_status");
}

export const joyCodeAccountQuery = {
  queryKey: ["joycode", "account"] as const,
  queryFn: getJoyCodeAccountStatus,
};

export function openJoyCodeAccount(): Promise<void> {
  return invoke("open_joycode_account");
}

export interface JoyCodeNativeModel {
  id: string;
  label: string;
  model: string;
  providerName: string;
  protocol: "responses" | "openai_chat" | "anthropic";
  enabled: boolean;
}

export function getJoyCodeNativeModels(): Promise<JoyCodeNativeModel[]> {
  return invoke("get_joycode_native_models");
}

export function checkJoyCodeNativeModel(
  modelId: string,
): Promise<StreamCheckResult> {
  return invoke("check_joycode_native_model", { modelId });
}
