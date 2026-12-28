/**
 * Coding Plan 供应商的 base_url 路由表。
 *
 * 与后端 `src-tauri/src/services/coding_plan.rs::detect_provider` 保持一致：
 * 都按 host 标签边界匹配（同后端 `codex_url_host_matches_any`），有的再要求路径前缀；
 * 出现在中转站路径或查询串里的域名、`api.z.ai.example.com` 这类伪造后缀都不认。
 * 前端这里用 RegExp 做同效匹配（见 `urlHostPattern`）。两边对同一组地址的识别结果由
 * tests/config/backendConstants.test.ts 校验。
 * 新增供应商时改这一处即可（UsageScriptModal 下拉 + useProviderActions
 * 新建自动注入 + 托盘识别全部复用）。
 */
import { createUsageScript, type Provider } from "@/types";
import { copilotByokConfigOf } from "@/config/copilotConfig";
import { TEMPLATE_TYPES } from "@/config/constants";
import { extractCodexBaseUrl } from "@/utils/codexConfigUtils";
import { extractGrokBuildBaseUrl } from "@/utils/grokBuildConfig";
import { urlHostPattern } from "@/utils/urlHostPattern";

export interface CodingPlanProviderEntry {
  /** 与后端 QuotaTier 的 `codingPlanProvider` 取值对齐 */
  id:
    | "kimi"
    | "zhipu"
    | "zhipu_team"
    | "minimax"
    | "zenmux"
    | "volcengine"
    | "opencode_go"
    | "command_code"
    | "ollama_cloud"
    | "mimo"
    | "openkodo"
    | "stepfun"
    | "qwen_token_plan";
  /** UsageScriptModal 下拉显示用 */
  label: string;
  /** base_url 匹配规则；null 表示不参与自动检测，只能由用户手动选择 */
  pattern: RegExp | null;
}

export const CODING_PLAN_PROVIDERS: readonly CodingPlanProviderEntry[] = [
  // Kimi For Coding 分国内站（kimi.com / api.kimi.com）与海外站（kimi.ai /
  // api.kimi.ai，「Kimi For Coding Global」预设），两套账号体系不互通，
  // 额度端点各自在所属区域的 {host}/coding/v1 下，两个 host 都要认。
  {
    id: "kimi",
    label: "Kimi For Coding",
    pattern: urlHostPattern(String.raw`api\.kimi\.(?:com|ai)`, "/coding"),
  },
  {
    id: "zhipu",
    label: "Zhipu GLM (智谱)",
    pattern: urlHostPattern(String.raw`(?:bigmodel\.cn|api\.z\.ai)`),
  },
  {
    // 智谱团队套餐（Team Plan）。base_url 与个人版智谱（open.bigmodel.cn）相同，
    // 无法靠 base_url 自动区分——靠显式 codingPlanProvider === "zhipu_team" 路由，
    // 只能由用户手动选择。
    id: "zhipu_team",
    label: "Zhipu GLM Team (智谱团队)",
    pattern: null,
  },
  {
    id: "minimax",
    label: "MiniMax",
    pattern: urlHostPattern(
      String.raw`api\.(?:minimaxi\.com|minimax\.(?:io|cn))`,
    ),
  },
  {
    id: "zenmux",
    label: "ZenMux",
    pattern: urlHostPattern(String.raw`zenmux\.ai`),
  },
  {
    // 火山方舟 Agent Plan / Coding Plan。base_url 形如
    // ark.cn-beijing.volces.com/api/plan[/v3]（Agent Plan）或
    // /api/coding[/v3]（Coding Plan）。
    id: "volcengine",
    label: "火山方舟 (Volcengine)",
    pattern: urlHostPattern(String.raw`volces\.com`, "/api/(?:plan|coding)"),
  },
  {
    // OpenCode Go（$10/月订阅，三时间窗口美元额度）。用量端点
    // GET /inference/go/v1/usage 只认 Authorization: Bearer，两个入口共用。
    // base 分两档：Anthropic 端 /inference/go/anthropic 与旧入口 /zen/go，
    // OpenAI Chat 端分别是 /inference/go/openai/v1 与 /zen/go/v1；
    // Zen 按量版（/zen/v1）没有用量 API，刻意不命中。
    id: "opencode_go",
    label: "OpenCode Go",
    pattern: urlHostPattern(String.raw`opencode\.ai`, "/(?:zen|inference)/go"),
  },
  {
    // Command Code 的余额与窗口接口由官方 CLI 使用，当前未公开文档化。
    // Claude 使用 /provider，Codex 使用 /provider/v1。
    id: "command_code",
    label: "Command Code",
    pattern: urlHostPattern(
      String.raw`api\.commandcode\.ai`,
      "/provider(?:[/?#]|\\s*$)",
    ),
  },
  {
    // Ollama Cloud（GET https://ollama.com/api/balance，Bearer Key）。
    // 本地 localhost:11434 不命中。
    id: "ollama_cloud",
    label: "Ollama Cloud",
    pattern: urlHostPattern(String.raw`ollama\.com`),
  },
  {
    // 小米 MiMo Token Plan（GET /v1/platform/token_plan，tp- 专属 Key）。
    // 按量付费的 api.xiaomimimo.com 走余额查询，不在此命中。
    id: "mimo",
    label: "Xiaomi MiMo Token Plan",
    pattern: urlHostPattern(String.raw`token-plan-cn\.xiaomimimo\.com`),
  },
  {
    // OpenKodo（GET https://api.openkodo.ai/api/plugin/usage，Bearer 推理 Key）。
    // 旧域名 api.openkodo.dev 仍在服务，同一套账号。
    id: "openkodo",
    label: "OpenKodo",
    pattern: urlHostPattern(String.raw`api\.openkodo\.(?:ai|dev)`),
  },
  {
    // 阶跃星辰 Step Plan（国内 api.stepfun.com/step_plan，海外 api.stepfun.ai/step_plan）。
    id: "stepfun",
    label: "StepFun Step Plan",
    pattern: urlHostPattern(String.raw`api\.stepfun\.(?:com|ai)`, "/step_plan"),
  },
  {
    // 千问AI平台 Token Plan（阿里云百炼个人订阅）。套餐 Key（sk-sp-）只授权推理，
    // 个人版额度需单独授权。预选但不默认启用，不用推理 Key 查询。
    // 只认国内站：qianwenaiapi 无地域段；aliyuncs 只认北京地域（ap-southeast-1
    // 与 qwencloudapi 是国际站，网关不同，刻意不命中）。
    id: "qwen_token_plan",
    label: "Qwen Token Plan (千问AI平台)",
    pattern: urlHostPattern(
      String.raw`(?:token-plan\.maas\.qianwenaiapi\.com|token-plan\.cn-beijing\.maas\.aliyuncs\.com)`,
      "",
      { exact: true },
    ),
  },
] as const;

/** 根据 Base URL 自动检测 Coding Plan 供应商；未命中返回 null */
export function detectCodingPlanProvider(
  baseUrl: string | undefined | null,
): CodingPlanProviderEntry["id"] | null {
  if (!baseUrl) return null;
  for (const cp of CODING_PLAN_PROVIDERS) {
    if (cp.pattern?.test(baseUrl)) return cp.id;
  }
  return null;
}

/**
 * 认出套餐地址后，额度查询是否默认启用。火山和千问需额外授权，
 * 新建或导入时还没有用量凭据，启用了只会在卡片上显示
 * 「额度查询失败」，被误读成供应商没生效（#8494）。所以两者只预选套餐、不启用，
 * 等用户在额度设置里填好凭据再打开。与后端深链接导入的默认值一致。
 */
export function codingPlanEnabledByDefault(
  id: CodingPlanProviderEntry["id"],
): boolean {
  return id !== "volcengine" && id !== "qwen_token_plan";
}

/**
 * 按 app 从 settingsConfig 里取出 base_url，供自动注入检测用。
 * 提取路径与后端 `Provider::resolve_usage_credentials` 的各 app 分支对齐
 * （token_plan 查询最终用的就是那份凭据，两边不一致会注入了却查不到）。
 */
export function extractBaseUrlForUsageDetection(
  appId: string,
  settingsConfig: Record<string, any> | undefined,
): string | null {
  if (!settingsConfig) return null;
  let raw: unknown;
  switch (appId) {
    case "claude":
    case "claude-desktop":
      raw = settingsConfig.env?.ANTHROPIC_BASE_URL;
      break;
    case "codex":
      raw = extractCodexBaseUrl(
        typeof settingsConfig.config === "string"
          ? settingsConfig.config
          : null,
      );
      break;
    case "gemini":
      raw = settingsConfig.env?.GOOGLE_GEMINI_BASE_URL;
      break;
    case "grokbuild":
      raw =
        typeof settingsConfig.config === "string"
          ? extractGrokBuildBaseUrl(settingsConfig.config)
          : null;
      break;
    case "opencode":
    case "mcode":
    case "dsh":
    case "zcode":
      raw = settingsConfig.options?.baseURL;
      break;
    case "pi":
    case "omp":
    case "stepcode":
    case "openclaw":
      raw = settingsConfig.baseUrl;
      break;
    case "kimi":
      raw = settingsConfig.provider?.base_url;
      break;
    case "hermes":
      raw = settingsConfig.base_url;
      break;
    default:
      return null;
  }
  return typeof raw === "string" ? raw : null;
}

// Saved plans also exist on clients without automatic script injection.
// Match Provider::resolve_usage_credentials, including model fallback order.
export function codingPlanBaseUrl(
  appId: string,
  settings: Provider["settingsConfig"],
) {
  const nonempty = (value: unknown) =>
    typeof value === "string" && value.length ? value : null;
  const models = Array.isArray(settings?.models) ? settings.models : [];
  switch (appId) {
    case "agy":
      return extractBaseUrlForUsageDetection("gemini", settings);
    case "qoder":
      return nonempty(settings?.baseUrl);
    case "copilot":
      return copilotByokConfigOf(settings).provider.baseUrl;
    case "codebuddy":
    case "workbuddy": {
      const url =
        nonempty(settings?.url) ??
        (appId === "workbuddy" ? nonempty(models[0]?.url) : null);
      return (
        url?.replace(/\/+$/, "").replace(/\/chat\/completions$/, "") ?? null
      );
    }
    case "pi":
    case "omp":
    case "stepcode":
      return (
        nonempty(settings?.baseUrl) ??
        nonempty(models.find((model) => nonempty(model?.baseUrl))?.baseUrl)
      );
    default:
      return extractBaseUrlForUsageDetection(appId, settings);
  }
}

export function effectiveCodingPlanProvider(
  appId: string,
  provider: Pick<Provider, "settingsConfig" | "meta">,
): string | null {
  const script = provider.meta?.usage_script;
  if (script?.templateType !== TEMPLATE_TYPES.TOKEN_PLAN) return null;
  // Like Rust's Option::or_else, an explicit ID (even "") wins.
  return (
    script.codingPlanProvider ??
    detectCodingPlanProvider(codingPlanBaseUrl(appId, provider.settingsConfig))
  );
}

/**
 * 新建供应商时，若 base_url 命中 Coding Plan 路由表，自动把
 * `meta.usage_script` 标记为 token_plan 并启用。
 *
 * - 仅在 `meta.usage_script` 完全缺失时注入，不覆盖用户/UsageScriptModal 已有配置
 * - 所有 app 一视同仁：套餐额度只按 Key（智谱另看 host）查固定端点，与
 *   客户端协议、base_url 路径无关；凭据提取与后端 `resolve_usage_credentials` 对齐
 * - ZenMux 例外，仍只在 Claude 注入：它的查询直接 GET 用户填的 base_url，
 *   其他 app 的推理地址未验证能返回额度
 * - code 置空：Rust 端走专用 `coding_plan::get_coding_plan_quota`，不执行 JS 脚本
 */
export function injectCodingPlanUsageScript<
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
  const codingPlanProvider = detectCodingPlanProvider(baseUrl);
  if (!codingPlanProvider) return provider;
  if (codingPlanProvider === "zenmux" && appId !== "claude") return provider;

  return {
    ...provider,
    meta: {
      ...(provider.meta ?? {}),
      usage_script: createUsageScript({
        enabled: codingPlanEnabledByDefault(codingPlanProvider),
        templateType: TEMPLATE_TYPES.TOKEN_PLAN,
        codingPlanProvider,
      }),
    },
  };
}
