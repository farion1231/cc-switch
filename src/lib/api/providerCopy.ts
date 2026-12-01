import { invoke } from "@tauri-apps/api/core";
import type { Provider } from "@/types";
import type { AppId } from "./types";

/** 深链 `apiFormat` 的取值 */
export type ProviderCopyFormat =
  | "anthropic"
  | "openai_chat"
  | "openai_responses"
  | "gemini_native";

export interface ProviderCopyDraft {
  provider: Provider;
  /** 目标应用不支持源协议、改用了它的默认协议时才有 */
  fallback?: { from: ProviderCopyFormat; to: ProviderCopyFormat };
}

/** Read-only. The ordinary destination add form is the sole owner of saving. */
export function prepareProviderCopy(
  sourceApp: AppId,
  provider: Provider,
  targetApp: AppId,
) {
  return invoke<ProviderCopyDraft>("prepare_provider_copy", {
    sourceApp,
    sourceId: provider.id,
    targetApp,
  });
}
