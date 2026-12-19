/**
 * 官方余额查询供应商的 base_url 路由表，与后端
 * `src-tauri/src/services/balance.rs::detect_provider` 保持一致（按 host 标签边界匹配）。
 * 两边对同一组地址的识别结果由 tests/config/backendConstants.test.ts 校验。
 */
import { sub2ApiUsageCode } from "./sub2ApiUsage";
import { createUsageScript } from "@/types";
import { TEMPLATE_TYPES } from "@/config/constants";
import { extractBaseUrlForUsageDetection } from "@/config/codingPlanProviders";
import { urlHostPattern } from "@/utils/urlHostPattern";

export interface BalanceProviderEntry {
  id: string;
  /** UsageScriptModal 显示用 */
  label: string;
  /** base_url 匹配规则 */
  pattern: RegExp;
  /**
   * 新建供应商时是否自动启用余额查询。其余供应商同一地址可能还有别的查询方式，
   * 仍由用户自己选模板；88API 用推理 Key 就能查本站账户钱包，不需要额外凭据。
   */
  enabledByDefault?: boolean;
}

export const BALANCE_PROVIDERS: readonly BalanceProviderEntry[] = [
  {
    id: "deepseek",
    label: "DeepSeek",
    pattern: urlHostPattern(String.raw`api\.deepseek\.com`),
  },
  {
    id: "stepfun",
    label: "StepFun",
    pattern: urlHostPattern(String.raw`api\.stepfun\.(?:ai|com)`),
  },
  {
    id: "siliconflow",
    label: "SiliconFlow",
    pattern: urlHostPattern(String.raw`api\.siliconflow\.(?:cn|com)`),
  },
  {
    id: "openrouter",
    label: "OpenRouter",
    pattern: urlHostPattern(String.raw`openrouter\.ai`),
  },
  {
    id: "novita",
    label: "Novita AI",
    pattern: urlHostPattern(String.raw`api\.novita\.ai`),
  },
  {
    id: "mimo",
    label: "Xiaomi MiMo",
    pattern: urlHostPattern(String.raw`api\.xiaomimimo\.com`),
  },
  {
    // 88api.ai 和大陆直连域名 88api.net 及其子域名，只认 HTTPS（同后端
    // api88_origin）：不把 Key 用明文发出去
    id: "88api",
    label: "88API",
    pattern:
      /^\s*https:\/\/(?:[^/?#@]*@)?(?:[\w-]+\.)*88api\.(?:ai|net)\.?(?::\d+)?(?=[/?#]|\s*$)/i,
    enabledByDefault: true,
  },
];

/** 根据 Base URL 认出官方余额查询供应商；认不出返回 undefined */
export function detectBalanceProvider(
  baseUrl: string | undefined | null,
): BalanceProviderEntry | undefined {
  if (!baseUrl) return undefined;
  return BALANCE_PROVIDERS.find((bp) => bp.pattern.test(baseUrl));
}

// This gateway supports the existing Sub2API template. Only its root and
// versioned API base are eligible. Resolve credentials from the provider at
// query time, so a rotated key is never shadowed by an old copy.
export function injectLinkEasyUsageScript<
  T extends {
    settingsConfig?: Record<string, any>;
    meta?: Record<string, any>;
  },
>(appId: string, provider: T, queryFailedMessage: string): T {
  if (provider.meta?.usage_script != null) return provider;
  const baseUrl = extractBaseUrlForUsageDetection(
    appId,
    provider.settingsConfig,
  );
  if (
    !baseUrl ||
    !/^https:\/\/ai\.lyai-tech\.com(?::443)?(?:\/v1)?\/?$/.test(baseUrl)
  ) {
    return provider;
  }
  return {
    ...provider,
    meta: {
      ...provider.meta,
      usage_script: createUsageScript({
        enabled: true,
        templateType: TEMPLATE_TYPES.SUB2API,
        code: sub2ApiUsageCode(queryFailedMessage),
      }),
    },
  };
}

/**
 * 新建供应商时，若 base_url 命中默认启用的余额供应商（目前只有 88API），
 * 自动把 `meta.usage_script` 设为 balance 模板并启用，从预设添加后卡片直接显示余额。
 *
 * - 仅在 `meta.usage_script` 完全缺失时注入，不覆盖用户或深链接已带的配置
 * - code 置空：Rust 端走 `balance::get_balance`，不执行 JS 脚本
 */
export function injectBalanceUsageScript<
  T extends {
    settingsConfig?: Record<string, any>;
    meta?: Record<string, any>;
  },
>(appId: string, provider: T): T {
  if (provider.meta?.usage_script) return provider;

  const baseUrl = extractBaseUrlForUsageDetection(
    appId,
    provider.settingsConfig,
  );
  if (!detectBalanceProvider(baseUrl)?.enabledByDefault) return provider;

  return {
    ...provider,
    meta: {
      ...(provider.meta ?? {}),
      usage_script: createUsageScript({
        enabled: true,
        templateType: TEMPLATE_TYPES.BALANCE,
      }),
    },
  };
}
