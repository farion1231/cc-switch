/**
 * GitHub Copilot OAuth API
 *
 * 提供 GitHub Copilot OAuth 设备码流程相关的 API 函数。
 * 支持多账号管理。
 */

import { invoke } from "@tauri-apps/api/core";

/**
 * GitHub 账号信息（公开信息）
 */
export interface GitHubAccount {
  /** GitHub 用户 ID（唯一标识） */
  id: string;
  /** GitHub 用户名 */
  login: string;
  /** 头像 URL */
  avatar_url: string | null;
  /** 认证时间戳（Unix 秒） */
  authenticated_at: number;
  /** GitHub 域名（github.com 或 GHES 域名） */
  github_domain: string;
}

/**
 * Copilot 可用模型
 */
export type CopilotReasoningEffort =
  | "none"
  | "minimal"
  | "low"
  | "medium"
  | "high"
  | "xhigh"
  | "max"
  | "ultra";

export interface CopilotModel {
  id: string;
  name: string;
  vendor: string;
  model_picker_enabled: boolean;
  context_window?: number;
  supported_endpoints?: string[];
  supports_parallel_tool_calls?: boolean;
  supports_vision?: boolean;
  reasoning_effort?: CopilotReasoningEffort[];
  billing?: { auto_discount?: number };
}

export interface CopilotModelOptions {
  models: CopilotModel[];
  autoRoutingSupported: boolean;
}

/**
 * 获取 Copilot 可用模型列表
 *
 * @returns 可用模型列表
 */
export async function copilotGetModels(): Promise<CopilotModelOptions> {
  return invoke<CopilotModelOptions>("copilot_get_models");
}

// ==================== 多账号管理 API ====================

/**
 * 获取指定账号的 Copilot 可用模型列表
 *
 * @param accountId - GitHub 用户 ID
 * @returns 可用模型列表
 */
export async function copilotGetModelsForAccount(
  accountId: string,
): Promise<CopilotModelOptions> {
  return invoke<CopilotModelOptions>("copilot_get_models_for_account", {
    accountId,
  });
}
