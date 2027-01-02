import { parse as parseToml, stringify as stringifyToml } from "smol-toml";
import type { CodexApiFormat } from "@/types";

export const GROK_BUILD_DEFAULT_MODEL = "grok-4.7";
export const GROK_BUILD_DEFAULT_API_BACKEND = "responses";
export const GROK_BUILD_DEFAULT_CONTEXT_WINDOW = 500000;

export interface GrokBuildConfigValues {
  /** Client-visible profile selected by [models].default. */
  model: string;
  /** Real model sent to the upstream provider. */
  upstreamModel?: string;
  baseUrl: string;
  name: string;
  apiKey: string;
  envKey?: string;
  apiBackend: string;
  contextWindow: number;
}

const asRecord = (value: unknown): Record<string, unknown> | undefined =>
  value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;

const asString = (value: unknown, fallback = "") =>
  typeof value === "string" ? value : fallback;

export function parseGrokBuildConfig(
  configToml: string | undefined,
  fallbackName = "",
): GrokBuildConfigValues {
  const fallback: GrokBuildConfigValues = {
    model: GROK_BUILD_DEFAULT_MODEL,
    upstreamModel: GROK_BUILD_DEFAULT_MODEL,
    baseUrl: "",
    name: fallbackName,
    apiKey: "",
    apiBackend: GROK_BUILD_DEFAULT_API_BACKEND,
    contextWindow: GROK_BUILD_DEFAULT_CONTEXT_WINDOW,
  };

  if (!configToml?.trim()) return fallback;

  try {
    const root = asRecord(parseToml(configToml));
    const models = asRecord(root?.models);
    const defaultModel = asString(models?.default, GROK_BUILD_DEFAULT_MODEL);
    const modelTables = asRecord(root?.model);
    const selectedModel = asRecord(modelTables?.[defaultModel]);
    const rawContextWindow = selectedModel?.context_window;

    return {
      model: defaultModel,
      upstreamModel: asString(selectedModel?.model, defaultModel),
      baseUrl: asString(selectedModel?.base_url),
      name: asString(selectedModel?.name, fallbackName),
      apiKey: asString(selectedModel?.api_key),
      envKey: asString(selectedModel?.env_key),
      apiBackend: asString(
        selectedModel?.api_backend,
        GROK_BUILD_DEFAULT_API_BACKEND,
      ),
      contextWindow:
        typeof rawContextWindow === "number" &&
        Number.isInteger(rawContextWindow) &&
        rawContextWindow > 0
          ? rawContextWindow
          : GROK_BUILD_DEFAULT_CONTEXT_WINDOW,
    };
  } catch {
    return fallback;
  }
}

export function buildGrokBuildConfig(values: GrokBuildConfigValues): string {
  return updateGrokBuildConfig(undefined, values);
}

export function updateGrokBuildConfig(
  configToml: string | undefined,
  values: GrokBuildConfigValues,
): string {
  const profile = values.model.trim() || GROK_BUILD_DEFAULT_MODEL;
  const upstreamModel = values.upstreamModel?.trim() || profile;
  let config: Record<string, unknown>;

  try {
    config = asRecord(configToml?.trim() ? parseToml(configToml) : {}) ?? {};
  } catch {
    // 解析不了就原样返回：从空文档重写会丢掉用户的全局设置
    return configToml ?? "";
  }

  const existingModels = asRecord(config.models) ?? {};
  const previousProfile = asString(existingModels.default, profile);
  config.models = { ...existingModels, default: profile };

  const modelTables = asRecord(config.model) ?? {};
  const existingSelected =
    asRecord(modelTables[profile]) ??
    asRecord(modelTables[previousProfile]) ??
    {};
  const apiKey = values.apiKey.trim();
  const envKey =
    values.envKey?.trim() || asString(existingSelected.env_key).trim();
  const updatedSelected: Record<string, unknown> = {
    ...existingSelected,
    model: upstreamModel,
    base_url: values.baseUrl.trim(),
    name: values.name.trim(),
    api_backend: values.apiBackend.trim() || GROK_BUILD_DEFAULT_API_BACKEND,
    context_window:
      Number.isInteger(values.contextWindow) && values.contextWindow > 0
        ? values.contextWindow
        : GROK_BUILD_DEFAULT_CONTEXT_WINDOW,
  };
  if (apiKey) updatedSelected.api_key = apiKey;
  else delete updatedSelected.api_key;
  if (envKey) updatedSelected.env_key = envKey;
  else delete updatedSelected.env_key;

  config.model = {
    ...modelTables,
    [profile]: updatedSelected,
  };

  if (previousProfile !== profile && previousProfile in modelTables) {
    delete (config.model as Record<string, unknown>)[previousProfile];
  }

  return `${stringifyToml(config).trim()}\n`;
}

/** `[models].default` 指向的模型表在不在：在才能从文本里读出地址、Key 这些字段。 */
export function hasDefaultGrokModelTable(configToml: string): boolean {
  try {
    const root = asRecord(parseToml(configToml));
    const profile = asString(asRecord(root?.models)?.default).trim();
    return Boolean(profile && asRecord(asRecord(root?.model)?.[profile]));
  } catch {
    return false;
  }
}

/**
 * 官方条目（Grok Official）走 Grok CLI 自带的 OAuth 登录：config 里不需要自定义模型表，
 * 只要求 TOML 语法合法（空文档也合法）。与后端 `validate_config_toml_syntax` 同语义。
 */
export function validateGrokBuildConfigSyntax(
  configToml: string,
): string | null {
  try {
    parseToml(configToml);
    return null;
  } catch (error) {
    return error instanceof Error ? error.message : "Invalid TOML";
  }
}

export function extractGrokBuildBaseUrl(configToml: string): string {
  return parseGrokBuildConfig(configToml).baseUrl;
}

/**
 * 默认模型表里显式写着的 `api_backend`，没写就是 undefined。
 * 和 parseGrokBuildConfig 不同，这里不补默认值：删掉这一行不该被当成
 * 「改成了 responses」。
 */
export function extractGrokBuildApiBackend(
  configToml: string,
): string | undefined {
  try {
    const root = asRecord(parseToml(configToml));
    const profile = asString(asRecord(root?.models)?.default).trim();
    const selected = profile
      ? asRecord(asRecord(root?.model)?.[profile])
      : undefined;
    const apiBackend = asString(selected?.api_backend).trim();
    return apiBackend || undefined;
  } catch {
    return undefined;
  }
}

/**
 * config 里的 `api_backend` 对应的上游格式。deeplink 导入会原样保留
 * `chat_completions` / `messages`，但链接没写 apiFormat 时 meta 里没有格式；
 * 表单若只看 meta 就会按 responses 保存，把既有协议静默改掉。
 */
export function grokApiFormatFromApiBackend(
  apiBackend: string | undefined,
): CodexApiFormat | undefined {
  switch (apiBackend?.trim()) {
    case "chat_completions":
      return "openai_chat";
    case "messages":
      return "anthropic";
    case "responses":
      return "openai_responses";
    default:
      return undefined;
  }
}

/**
 * 这张卡能不能同步到 Grok Build Desktop，和后端 `grok_desktop_byok::from_provider` 同一套规则。
 * 地址还没填时算可以，缺地址和 Key 由表单自己的必填检查管。
 */
export function supportsGrokDesktopSync({
  baseUrl,
  model,
  apiFormat,
  isFullUrl,
}: {
  baseUrl: string;
  model: string;
  apiFormat: CodexApiFormat;
  isFullUrl: boolean;
}): boolean {
  return (
    !isFullUrl &&
    (apiFormat === "openai_responses" || apiFormat === "openai_chat") &&
    !/^(claude|gemini)-/.test(model.trim()) &&
    !isLoopbackUrl(baseUrl)
  );
}

function isLoopbackUrl(value: string): boolean {
  try {
    const host = new URL(value.trim()).hostname.replace(/\.$/, "");
    return (
      host === "localhost" ||
      host.endsWith(".localhost") ||
      host === "[::1]" ||
      /^127\.\d+\.\d+\.\d+$/.test(host)
    );
  } catch {
    return false;
  }
}
