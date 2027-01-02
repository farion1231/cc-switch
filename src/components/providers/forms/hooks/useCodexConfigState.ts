import { useState, useCallback, useEffect, useMemo, useRef } from "react";
import { useTranslation } from "react-i18next";
import {
  extractCodexAgentsMaxThreads,
  extractCodexAgentsString,
  extractCodexBaseUrl,
  extractCodexExperimentalBearerToken,
  extractCodexModelName,
  extractCodexMultiAgentV2Total,
  setCodexAgentsMaxThreads,
  setCodexBaseUrl as setCodexBaseUrlInConfig,
  setCodexAgentsString,
  setCodexModelName as setCodexModelNameInConfig,
  updateCodexExperimentalBearerToken,
} from "@/utils/codexConfigUtils";
import { normalizeTomlText } from "@/utils/textNormalization";
import type { CodexCatalogModel } from "@/types";
import { isGptModelId } from "@/lib/modelMetadata";

interface UseCodexConfigStateProps {
  initialData?: {
    settingsConfig?: Record<string, unknown>;
  };
}

// auth.json 缺 OPENAI_API_KEY 时回退到 config.toml 的 experimental_bearer_token
// (Mobile 兼容形态：保留 ChatGPT 登录态但用第三方 token)
function pickCodexApiKey(
  authObj: { OPENAI_API_KEY?: unknown } | null | undefined,
  configText: string,
): string {
  if (authObj && typeof authObj.OPENAI_API_KEY === "string") {
    const key = authObj.OPENAI_API_KEY;
    if (key) return key;
  }
  return extractCodexExperimentalBearerToken(configText) || "";
}

// 目录行 load 映射（隐藏字段白名单重建）。抽成可导出的纯函数，与
// normalizeCodexCatalogModelsForSave 成对做 load→save 回环测试——
// 任一侧丢字段都会静默清空供应商的逐模型声明（reasoningLevels、
// baseInstructions 等），且 UI 无可察觉。
export const mapCodexCatalogModelForForm = (item: any): CodexCatalogModel => {
  // 隐藏字段（原生 Responses profile 用）不在行 UI 暴露，但必须 load→save
  // 原样保留，否则编辑保存 MiMo/MiniMax 等会丢官方 base_instructions、
  // 并行工具、图像模态。DB SSOT 为 camelCase、live 反解兜底可能为 snake_case，
  // 双格式兼容（与 displayName/contextWindow 一致）。
  const supportsParallelToolCalls =
    typeof item?.supportsParallelToolCalls === "boolean"
      ? item.supportsParallelToolCalls
      : typeof item?.supports_parallel_tool_calls === "boolean"
        ? item.supports_parallel_tool_calls
        : undefined;
  const inputModalities = Array.isArray(item?.inputModalities)
    ? item.inputModalities
    : Array.isArray(item?.input_modalities)
      ? item.input_modalities
      : undefined;
  const baseInstructions =
    typeof item?.baseInstructions === "string"
      ? item.baseInstructions
      : typeof item?.base_instructions === "string"
        ? item.base_instructions
        : undefined;
  const reasoningLevels = Array.isArray(item?.reasoningLevels)
    ? item.reasoningLevels
    : Array.isArray(item?.reasoning_levels)
      ? item.reasoning_levels
      : undefined;
  const defaultReasoningLevel =
    typeof item?.defaultReasoningLevel === "string"
      ? item.defaultReasoningLevel
      : typeof item?.default_reasoning_level === "string"
        ? item.default_reasoning_level
        : undefined;
  const toolMode = item?.toolMode ?? item?.tool_mode;
  return {
    model: typeof item?.model === "string" ? item.model : "",
    displayName:
      typeof item?.displayName === "string"
        ? item.displayName
        : typeof item?.display_name === "string"
          ? item.display_name
          : "",
    contextWindow:
      typeof item?.contextWindow === "string" ||
      typeof item?.contextWindow === "number"
        ? item.contextWindow
        : typeof item?.context_window === "string" ||
            typeof item?.context_window === "number"
          ? item.context_window
          : "",
    ...(typeof item?.fast === "boolean" ? { fast: item.fast } : {}),
    ...(typeof item?.lite === "boolean" ? { lite: item.lite } : {}),
    ...(toolMode === "direct" || toolMode === "code_mode_only"
      ? { toolMode }
      : {}),
    ...(typeof item?.searchTool === "boolean"
      ? { searchTool: item.searchTool }
      : {}),
    ...(supportsParallelToolCalls !== undefined
      ? { supportsParallelToolCalls }
      : {}),
    ...(inputModalities ? { inputModalities } : {}),
    ...(baseInstructions ? { baseInstructions } : {}),
    ...(reasoningLevels && reasoningLevels.length > 0
      ? { reasoningLevels }
      : {}),
    ...(defaultReasoningLevel ? { defaultReasoningLevel } : {}),
  };
};

/**
 * 卡上旧的「保留官方 Fast 档」（`modelCatalog.officialSpeedTiers`）已由逐行的 Fast 取代：
 * 打开过的卡，给没单独设过 Fast 的 GPT 模型补上 Fast=开启，保存时只存逐行的值。
 * 后端对没重新保存过的卡仍按旧开关生成目录，所以升级后不保存也不变。
 */
export function migrateLegacyOfficialSpeedTiers(
  models: CodexCatalogModel[],
  officialSpeedTiers: boolean,
): CodexCatalogModel[] {
  if (!officialSpeedTiers) return models;
  return models.map((model) =>
    model.fast === undefined && isGptModelId(model.model)
      ? { ...model, fast: true }
      : model,
  );
}

/** 编辑已有供应商时，从它的 settingsConfig 读出表单的初始值；没有可用的配置时为 null */
function readCodexInitialState(
  initialData: UseCodexConfigStateProps["initialData"],
) {
  const config = initialData?.settingsConfig;
  if (typeof config !== "object" || config === null) return null;
  const configStr =
    typeof (config as any).config === "string" ? (config as any).config : "";
  const auth = (config as any).auth || {};
  const modelCatalog = (config as any).modelCatalog;
  const rawCatalogModels = Array.isArray(modelCatalog?.models)
    ? modelCatalog.models
    : [];
  const useRemoteCatalogUrl = modelCatalog?.useRemoteCatalogUrl === true;
  return {
    config: configStr as string,
    auth: JSON.stringify(auth, null, 2),
    useRemoteCatalogUrl,
    catalogModels: migrateLegacyOfficialSpeedTiers(
      rawCatalogModels
        .map(mapCodexCatalogModelForForm)
        .filter((item: CodexCatalogModel) =>
          item.model.trim(),
        ) as CodexCatalogModel[],
      modelCatalog?.officialSpeedTiers === true,
    ),
    autoReviewModel:
      typeof modelCatalog?.autoReviewModel === "string"
        ? (modelCatalog.autoReviewModel.trim() as string)
        : "",
    baseUrl: extractCodexBaseUrl(configStr) || "",
    apiKey: pickCodexApiKey(auth, configStr),
  };
}

/**
 * 管理 Codex 配置状态
 * Codex 配置包含两部分：auth.json (JSON) 和 config.toml (TOML 字符串)
 */
export function useCodexConfigState({ initialData }: UseCodexConfigStateProps) {
  const { t } = useTranslation();
  // 初始值直接按 initialData 算好，不在挂载后的 effect 里再设一遍：那样每次打开编辑页
  // 整张表单都要多渲染几轮。
  const [initial] = useState(() => readCodexInitialState(initialData));
  const [codexAuth, setCodexAuthState] = useState(initial?.auth ?? "");
  const [codexConfig, setCodexConfigState] = useState(initial?.config ?? "");
  const [codexApiKey, setCodexApiKey] = useState(initial?.apiKey ?? "");
  const [codexBaseUrl, setCodexBaseUrl] = useState(initial?.baseUrl ?? "");
  const [codexModel, setCodexModel] = useState(
    () => extractCodexModelName(initial?.config ?? "") || "",
  );
  const [codexCatalogModels, setCodexCatalogModels] = useState<
    CodexCatalogModel[]
  >(initial?.catalogModels ?? []);
  // 自动审批（Auto Review）用的模型：`modelCatalog.autoReviewModel`，空串 = 用 Codex 的默认
  const [codexAutoReviewModel, setCodexAutoReviewModel] = useState(
    initial?.autoReviewModel ?? "",
  );
  const [codexUseRemoteCatalogUrl, setCodexUseRemoteCatalogUrl] = useState(
    initial?.useRemoteCatalogUrl ?? false,
  );
  const [codexAuthError, setCodexAuthError] = useState("");

  const isUpdatingCodexBaseUrlRef = useRef(false);
  const isUpdatingCodexModelRef = useRef(false);

  // initialData 之后换了（编辑模式）：重新读一遍。挂载时的那份已经用作初始值。
  const initializedFor = useRef(initialData);
  useEffect(() => {
    if (initializedFor.current === initialData) return;
    initializedFor.current = initialData;
    const next = readCodexInitialState(initialData);
    if (!next) return;
    setCodexConfigState(next.config);
    setCodexAuthState(next.auth);
    setCodexCatalogModels(next.catalogModels);
    setCodexAutoReviewModel(next.autoReviewModel);
    setCodexUseRemoteCatalogUrl(next.useRemoteCatalogUrl);
    if (next.baseUrl) {
      setCodexBaseUrl(next.baseUrl);
    }
    setCodexApiKey(next.apiKey);
  }, [initialData]);

  // 与 TOML 配置保持基础 URL 同步
  useEffect(() => {
    if (isUpdatingCodexBaseUrlRef.current) {
      return;
    }
    const extracted = extractCodexBaseUrl(codexConfig) || "";
    setCodexBaseUrl((prev) => (prev === extracted ? prev : extracted));
  }, [codexConfig]);

  // 与 TOML 配置保持默认模型同步（顶层 model 键）
  useEffect(() => {
    if (isUpdatingCodexModelRef.current) {
      return;
    }
    const extracted = extractCodexModelName(codexConfig) || "";
    setCodexModel((prev) => (prev === extracted ? prev : extracted));
  }, [codexConfig]);

  // 获取 API Key（从 auth JSON）
  const getCodexAuthApiKey = useCallback((authString: string): string => {
    try {
      const auth = JSON.parse(authString || "{}");
      return typeof auth.OPENAI_API_KEY === "string" ? auth.OPENAI_API_KEY : "";
    } catch {
      return "";
    }
  }, []);

  // 从 codexAuth 中提取并同步 API Key
  useEffect(() => {
    let parsed: { OPENAI_API_KEY?: unknown } | null = null;
    try {
      parsed = JSON.parse(codexAuth || "{}");
    } catch {
      parsed = null;
    }
    const extractedKey = pickCodexApiKey(parsed, codexConfig);
    setCodexApiKey((prev) => (prev === extractedKey ? prev : extractedKey));
  }, [codexAuth, codexConfig]);

  // 验证 Codex Auth JSON
  const validateCodexAuth = useCallback(
    (value: string): string => {
      if (!value.trim()) return "";
      try {
        const parsed = JSON.parse(value);
        if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
          return t("jsonEditor.mustBeObject");
        }
        return "";
      } catch {
        return t("jsonEditor.invalidJson");
      }
    },
    [t],
  );

  // 设置 auth 并验证
  const setCodexAuth = useCallback(
    (value: string) => {
      setCodexAuthState(value);
      setCodexAuthError(validateCodexAuth(value));
    },
    [validateCodexAuth],
  );

  // 设置 config (支持函数更新)
  const setCodexConfig = useCallback(
    (value: string | ((prev: string) => string)) => {
      setCodexConfigState((prev) =>
        typeof value === "function"
          ? (value as (input: string) => string)(prev)
          : value,
      );
    },
    [],
  );

  // 处理 Codex API Key 输入并写回 auth.json
  // 同步: 若 config.toml 当前含 experimental_bearer_token (Mobile 兼容形态),
  // 也一并更新/清除——否则用户清空输入框会被 pickCodexApiKey 的 fallback 又填回去
  const handleCodexApiKeyChange = useCallback(
    (key: string) => {
      const trimmed = key.trim();
      setCodexApiKey(trimmed);
      try {
        const auth = JSON.parse(codexAuth || "{}");
        auth.OPENAI_API_KEY = trimmed;
        setCodexAuth(JSON.stringify(auth, null, 2));
      } catch {
        // ignore
      }
      setCodexConfig((prev) =>
        updateCodexExperimentalBearerToken(prev, trimmed),
      );
    },
    [codexAuth, setCodexAuth, setCodexConfig],
  );

  // 处理 Codex Base URL 变化
  const handleCodexBaseUrlChange = useCallback(
    (url: string) => {
      const sanitized = url.trim();
      setCodexBaseUrl(sanitized);

      isUpdatingCodexBaseUrlRef.current = true;
      setCodexConfig((prev) => setCodexBaseUrlInConfig(prev, sanitized));
      setTimeout(() => {
        isUpdatingCodexBaseUrlRef.current = false;
      }, 0);
    },
    [setCodexConfig],
  );

  // 处理默认模型变化（写回 TOML 顶层 model；清空则删掉该行，交回 Codex 内置默认）
  // 剥控制字符：值可能来自 /models 下拉（远端数据），换行等会破坏单行 TOML 语义
  const handleCodexModelChange = useCallback(
    (model: string) => {
      const sanitized = model.replace(/[\u0000-\u001f\u007f]/g, "").trim();
      setCodexModel(sanitized);

      isUpdatingCodexModelRef.current = true;
      setCodexConfig((prev) => setCodexModelNameInConfig(prev, sanitized));
      setTimeout(() => {
        isUpdatingCodexModelRef.current = false;
      }, 0);
    },
    [setCodexConfig],
  );

  // 子代理的默认模型和推理强度（`[agents]` 表）：直接从 TOML 读，改动实时写回，清空则删键
  const codexSubagentModel = useMemo(
    () => extractCodexAgentsString(codexConfig, "default_subagent_model") || "",
    [codexConfig],
  );
  const codexSubagentReasoningEffort = useMemo(
    () =>
      extractCodexAgentsString(
        codexConfig,
        "default_subagent_reasoning_effort",
      ) || "",
    [codexConfig],
  );

  const handleCodexSubagentModelChange = useCallback(
    (model: string) => {
      const sanitized = model.replace(/[\u0000-\u001f\u007f]/g, "").trim();
      setCodexConfig((prev) =>
        setCodexAgentsString(prev, "default_subagent_model", sanitized),
      );
    },
    [setCodexConfig],
  );

  const handleCodexSubagentReasoningEffortChange = useCallback(
    (effort: string) => {
      setCodexConfig((prev) =>
        setCodexAgentsString(prev, "default_subagent_reasoning_effort", effort),
      );
    },
    [setCodexConfig],
  );

  // 子代理并发上限（`[agents] max_threads`）：Codex 的全局设置，保存时写进 live，不随供应商切换。
  // 只收数字，清空或 0 删键，回到 Codex 默认值
  const codexAgentMaxThreads = useMemo(
    () => extractCodexAgentsMaxThreads(codexConfig)?.toString() ?? "",
    [codexConfig],
  );
  const codexMultiAgentV2Total = useMemo(
    () => extractCodexMultiAgentV2Total(codexConfig),
    [codexConfig],
  );

  const handleCodexAgentMaxThreadsChange = useCallback(
    (value: string) => {
      const digits = value.replace(/\D/g, "").slice(0, 4);
      setCodexConfig((prev) =>
        setCodexAgentsMaxThreads(prev, digits ? Number(digits) : undefined),
      );
    },
    [setCodexConfig],
  );

  // 处理 config 变化（同步 Base URL）
  const handleCodexConfigChange = useCallback(
    (value: string) => {
      // 归一化中文/全角/弯引号，避免 TOML 解析报错
      const normalized = normalizeTomlText(value);
      setCodexConfig(normalized);

      if (!isUpdatingCodexBaseUrlRef.current) {
        const extracted = extractCodexBaseUrl(normalized) || "";
        if (extracted !== codexBaseUrl) {
          setCodexBaseUrl(extracted);
        }
      }
    },
    [setCodexConfig, codexBaseUrl],
  );

  // 重置配置（用于预设切换）
  const resetCodexConfig = useCallback(
    (
      auth: Record<string, unknown>,
      config: string,
      modelCatalogModels: CodexCatalogModel[] = [],
    ) => {
      const authString = JSON.stringify(auth, null, 2);
      setCodexAuth(authString);
      setCodexConfig(config);
      setCodexCatalogModels(modelCatalogModels);
      setCodexAutoReviewModel("");
      setCodexUseRemoteCatalogUrl(false);

      const baseUrl = extractCodexBaseUrl(config);
      setCodexBaseUrl(baseUrl || "");

      setCodexApiKey(pickCodexApiKey(auth, config));
    },
    [setCodexAuth, setCodexConfig, setCodexCatalogModels],
  );

  return {
    codexAuth,
    codexConfig,
    codexApiKey,
    codexBaseUrl,
    codexModel,
    codexSubagentModel,
    codexSubagentReasoningEffort,
    codexAgentMaxThreads,
    codexMultiAgentV2Total,
    codexCatalogModels,
    codexAutoReviewModel,
    codexUseRemoteCatalogUrl,
    codexAuthError,
    setCodexAuth,
    setCodexConfig,
    setCodexCatalogModels,
    setCodexAutoReviewModel,
    setCodexUseRemoteCatalogUrl,
    handleCodexApiKeyChange,
    handleCodexBaseUrlChange,
    handleCodexModelChange,
    handleCodexSubagentModelChange,
    handleCodexSubagentReasoningEffortChange,
    handleCodexAgentMaxThreadsChange,
    handleCodexConfigChange,
    resetCodexConfig,
    getCodexAuthApiKey,
    validateCodexAuth,
  };
}
