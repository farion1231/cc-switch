import {
  useCallback,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type Ref,
} from "react";
import { useTranslation } from "react-i18next";
import {
  closestCenter,
  DndContext,
  KeyboardSensor,
  PointerSensor,
  useSensor,
  useSensors,
  type DragEndEvent,
  type Modifier,
} from "@dnd-kit/core";
import {
  arrayMove,
  SortableContext,
  sortableKeyboardCoordinates,
  useSortable,
  verticalListSortingStrategy,
} from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import { Button } from "@/components/ui/button";
import { HelpTip } from "@/components/ui/help-tip";
import { HoverTip } from "@/components/ui/hover-tip";
import { FormLabel } from "@/components/ui/form";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import { toast } from "@/lib/toast";
import {
  ChevronDown,
  ChevronRight,
  Download,
  GripVertical,
  Loader2,
  Plus,
  Trash2,
} from "lucide-react";
import EndpointSpeedTest from "./EndpointSpeedTest";
import { CopilotAuthSection } from "./CopilotAuthSection";
import {
  ApiKeySection,
  DirectModeFormatWarning,
  EndpointField,
  FullUrlToggle,
  GptContextWindowHint,
  ModelDropdown,
  TokenLimitInput,
  type DirectModeFormatNotice,
} from "./shared";
import {
  REASONING_LEVELS as CODEX_REASONING_LEVELS,
  ReasoningLevelsPicker,
} from "./shared/ReasoningLevelsPicker";
import { XaiOAuthSection } from "./XaiOAuthSection";
import {
  copilotGetModels,
  copilotGetModelsForAccount,
  type CopilotModel,
} from "@/lib/api/copilot";
import {
  copilotAutoCatalogModel,
  copilotFetchedModels,
  COPILOT_AUTO_MODEL_ID,
} from "@/lib/copilot-model-options";
import {
  fetchModelsForConfig,
  fetchXaiOauthModels,
  modelFetchRequestHeaders,
  probeCodexRemoteModelCatalog,
  showFetchModelsError,
  type CodexRemoteCatalogProbe,
  type FetchedModel,
} from "@/lib/api/model-fetch";
import { CustomUserAgentField } from "./CustomUserAgentField";
import { ProviderProxyField } from "./ProviderProxyField";
import {
  FetchedModelPicker,
  type FetchedModelSelection,
} from "./FetchedModelPicker";
import { LocalProxyRequestOverridesField } from "./LocalProxyRequestOverridesField";
import {
  UpstreamStreamModeField,
  type UpstreamStreamModeChoice,
} from "./UpstreamStreamModeField";
import { BillingMultiplierField } from "./BillingMultiplierField";
import { PeakPricingField } from "./PeakPricingField";
import { cn } from "@/lib/utils";
import { useCommittableRef } from "@/hooks/useLatestRef";
import { useModelMetadataFill } from "@/hooks/useModelMetadataFill";
import { useTypedModelId } from "@/hooks/useTypedModelId";
import { codexPresetModelSources } from "@/config/presetModelMetadata";
import {
  fillCodexCatalogModel,
  metadataFilledAnything,
} from "./modelMetadataFill";
import { normalizeEnabledCodexChatEffortParam } from "./helpers/codexChatReasoning";
import { stripClaudeOneMMarker } from "./hooks/useModelState";
import type {
  ClaudeApiKeyField,
  CodexApiFormat,
  CodexCopilotApiFormat,
  CodexCatalogModel,
  CodexChatReasoning,
  CodexChatThinkingParam,
  CodexToolMode,
  PromptCacheRoutingMode,
  ProviderCategory,
} from "@/types";
import type { ManagedAuthProvider } from "@/lib/api";
import type { AppId } from "@/lib/api";

interface EndpointCandidate {
  url: string;
}

export function isCopilotModelSupportedByCodex(
  model: CopilotModel,
  format: CodexCopilotApiFormat = "auto",
): boolean {
  const endpoints =
    format === "openai_responses"
      ? ["/responses", "/v1/responses"]
      : format === "openai_chat"
        ? ["/chat/completions", "/v1/chat/completions"]
        : [
            "/responses",
            "/v1/responses",
            "/chat/completions",
            "/v1/chat/completions",
          ];
  return (model.supported_endpoints ?? []).some((endpoint) =>
    endpoints.includes(
      endpoint.split("?")[0].replace(/\/+$/, "").toLowerCase(),
    ),
  );
}

export function resolveCopilotReportedPromptLimit(
  current: CodexCatalogModel["contextWindow"],
  reported: number | undefined,
): CodexCatalogModel["contextWindow"] {
  return reported ?? current;
}

interface CodexFormFieldsProps {
  appId?: AppId;
  providerId?: string;
  isCopilotPreset?: boolean;
  isCopilotAuthenticated?: boolean;
  selectedGitHubAccountId?: string | null;
  onGitHubAccountSelect?: (accountId: string | null) => void;
  // xAI OAuth 托管预设（Grok 订阅）：隐藏 API Key / 端点输入，挂账号选择区块
  isXaiOauthPreset?: boolean;
  isXaiOauthAuthenticated?: boolean;
  selectedXaiAccountId?: string | null;
  onXaiAccountSelect?: (accountId: string | null) => void;
  // API Key
  codexApiKey: string;
  onApiKeyChange: (key: string) => void;
  category?: ProviderCategory;
  shouldShowApiKeyLink: boolean;
  websiteUrl: string;
  isPartner?: boolean;
  partnerPromotionKey?: string;
  onManageAuthAccounts?: (target: ManagedAuthProvider) => void;

  // Base URL
  shouldShowSpeedTest: boolean;
  codexBaseUrl: string;
  onBaseUrlChange: (url: string) => void;
  isFullUrl: boolean;
  onFullUrlChange: (value: boolean) => void;
  isEndpointModalOpen: boolean;
  onEndpointModalToggle: (open: boolean) => void;
  onCustomEndpointsChange?: (endpoints: string[]) => void;
  autoSelect: boolean;
  onAutoSelectChange: (checked: boolean) => void;

  // Default model (config.toml top-level `model`)
  codexModel?: string;
  onModelChange?: (model: string) => void;

  // Subagent defaults (config.toml `[agents]`). Codex only: Grok Build has no
  // such keys, and the Stack layout omits them (subagents follow the main model).
  subagentModel?: string;
  onSubagentModelChange?: (model: string) => void;
  subagentReasoningEffort?: string;
  onSubagentReasoningEffortChange?: (effort: string) => void;
  // Sub-agent concurrency limit (config.toml `[agents] max_threads`): a Codex-wide
  // setting saved into live, shown wherever the config.toml editor is (classic layout).
  agentMaxThreads?: string;
  multiAgentV2Total?: number;
  onAgentMaxThreadsChange?: (value: string) => void;

  // API Format
  // Note: wire_api is always "responses" for Codex; apiFormat controls proxy-layer conversion
  apiFormat: CodexApiFormat;
  onApiFormatChange: (format: CodexApiFormat) => void;
  copilotApiFormat?: CodexCopilotApiFormat;
  onCopilotApiFormatChange?: (format: CodexCopilotApiFormat) => void;
  // Auth field for the Anthropic Messages upstream (only used when apiFormat === "anthropic")
  anthropicAuthField: ClaudeApiKeyField;
  onAnthropicAuthFieldChange: (value: ClaudeApiKeyField) => void;
  // Anthropic path: whether to emulate the Claude Code client
  impersonateClaudeCode: boolean;
  onImpersonateClaudeCodeChange: (value: boolean) => void;
  // Anthropic path: output ceiling override (empty string = use default). Digits only.
  maxOutputTokens: string;
  onMaxOutputTokensChange: (value: string) => void;
  codexChatReasoning?: CodexChatReasoning;
  onCodexChatReasoningChange?: (value: CodexChatReasoning) => void;
  promptCacheRouting: PromptCacheRoutingMode;
  onPromptCacheRoutingChange: (value: PromptCacheRoutingMode) => void;

  // Model Catalog
  /** 用上游 model_catalog_url 拉模型列表，不生成 cc-switch-model-catalog.json */
  useRemoteCatalogUrl?: boolean;
  onUseRemoteCatalogUrlChange?: (enabled: boolean) => void;
  catalogModels?: CodexCatalogModel[];
  onCatalogModelsChange?: (models: CodexCatalogModel[]) => void;
  // Auto Review (approval reviewer) model: `modelCatalog.autoReviewModel`, one of
  // the catalog rows. Codex only; the Stack layout omits it (aggregation settings apply).
  autoReviewModel?: string;
  onAutoReviewModelChange?: (model: string) => void;

  // Speed Test Endpoints
  speedTestEndpoints: EndpointCandidate[];

  // Local proxy User-Agent override
  customUserAgent: string;
  onCustomUserAgentChange: (value: string) => void;
  /** 供应商费用倍率；不传 onBillingMultiplierChange 时不显示（官方卡等）。 */
  billingMultiplier?: string;
  onBillingMultiplierChange?: (value: string) => void;
  /** DeepSeek 峰谷计价；不传 onPeakPricingChange 就不显示 */
  peakPricing?: boolean;
  onPeakPricingChange?: (value: boolean | undefined) => void;
  // Per-provider outbound proxy
  proxyUrl: string;
  onProxyUrlChange: (value: string) => void;
  localProxyHeadersOverride: string;
  onLocalProxyHeadersOverrideChange: (value: string) => void;
  localProxyBodyOverride: string;
  onLocalProxyBodyOverrideChange: (value: string) => void;
  /** 不传则不显示「上游流式」（官方卡等不走这层的场景）。 */
  upstreamStreamMode?: UpstreamStreamModeChoice;
  onUpstreamStreamModeChange?: (value: UpstreamStreamModeChoice) => void;

  /**
   * 布局：`classic` 是直连 / 路由用的完整表单；`stack` 是 Stack 模式的简化面板（连接 +
   * 模型列表 + 高级），没有默认模型字段，列表第一行就是默认模型。
   */
  variant?: "classic" | "stack";
  /** 应用实际在直连时传：选了要靠路由转换的格式就在格式下面提示后果。 */
  directModeFormatNotice?: DirectModeFormatNotice;

  /** 保存校验（`useFormIssues`）：字段现在该显示的红字 */
  errorFor?: (field: string) => string | undefined;
  /** 凭据写在别处（Grok Build 的 `env_key`）时传 false，不标必填 */
  apiKeyRequired?: boolean;
  actionsRef?: Ref<CodexFormFieldsActions>;
}

export interface CodexFormFieldsActions {
  /** 展开「高级选项」，好聚焦里面出错的字段 */
  expandAdvanced: () => void;
}

type CodexCatalogRow = CodexCatalogModel & { rowId: string };

function createCatalogRow(seed?: Partial<CodexCatalogModel>): CodexCatalogRow {
  return {
    rowId: crypto.randomUUID(),
    model: seed?.model ?? "",
    displayName: seed?.displayName ?? "",
    contextWindow: seed?.contextWindow ?? "",
    ...(typeof seed?.fast === "boolean" ? { fast: seed.fast } : {}),
    ...(typeof seed?.lite === "boolean" ? { lite: seed.lite } : {}),
    ...(seed?.toolMode ? { toolMode: seed.toolMode } : {}),
    ...(typeof seed?.searchTool === "boolean"
      ? { searchTool: seed.searchTool }
      : {}),
    // Carry native-profile overrides verbatim (not user-editable in the row UI,
    // but must survive load->save so the official catalog fidelity is kept).
    ...(seed?.supportsParallelToolCalls !== undefined
      ? { supportsParallelToolCalls: seed.supportsParallelToolCalls }
      : {}),
    ...(seed?.inputModalities ? { inputModalities: seed.inputModalities } : {}),
    ...(seed?.baseInstructions
      ? { baseInstructions: seed.baseInstructions }
      : {}),
    ...(seed?.reasoningLevels && seed.reasoningLevels.length > 0
      ? { reasoningLevels: seed.reasoningLevels }
      : {}),
    ...(seed?.defaultReasoningLevel
      ? { defaultReasoningLevel: seed.defaultReasoningLevel }
      : {}),
  };
}

// 行换了模型 ID：上一个模型的图片输入声明（界面上看不到也改不了）不再算数。去掉后由后端
// 按纯文本注册表判断，认不出的按支持图片处理；从拉取列表选的模型随后还会按查到的资料补。
// 留着的话，glm-5.3 行改成 glm-5.3-flash 会沿用 ["text"]，Codex 就拦下图片（#7688）。
function withCatalogRowModel<T extends CodexCatalogModel>(
  row: T,
  model: string,
): T {
  if (model.trim() === row.model.trim()) return { ...row, model };
  const { inputModalities: _previousModel, ...rest } = row;
  return { ...rest, model } as T;
}

// 有模型列表时第一行就是默认模型（`model`）。旧数据里默认模型可以是列表的任意一行，
// 这样的行挪到最前面显示；不在列表里时不动。
function withDefaultModelFirst<T extends CodexCatalogModel>(
  models: T[],
  defaultModel: string,
): T[] {
  const target = defaultModel.trim();
  const index = target
    ? models.findIndex((model) => model.model.trim() === target)
    : -1;
  if (index <= 0) return models;
  return [models[index], ...models.filter((_, i) => i !== index)];
}

// 拖动行首手柄换行序。`currentDefault` 是第一行代表的默认模型（`model`），为 null 时第一行
// 不代表它（没填、或不在列表里）；否则换到最前面的那一行成为新的默认模型，和删行一样取第一个
// 填了名字的行。
export function reorderCatalogRows<T extends { rowId: string; model: string }>(
  rows: T[],
  activeId: string,
  overId: string,
  currentDefault: string | null,
): { rows: T[]; defaultModel?: string } | null {
  const from = rows.findIndex((row) => row.rowId === activeId);
  const to = rows.findIndex((row) => row.rowId === overId);
  if (from === -1 || to === -1 || from === to) return null;
  const next = arrayMove(rows, from, to);
  if (currentDefault === null) return { rows: next };
  const first = next.map((row) => row.model.trim()).find(Boolean);
  return first && first !== currentDefault
    ? { rows: next, defaultModel: first }
    : { rows: next };
}

// 模型列表只能上下拖。
const verticalOnly: Modifier[] = [({ transform }) => ({ ...transform, x: 0 })];

function SortableCatalogRow({
  id,
  canDrag,
  children,
}: {
  id: string;
  canDrag: boolean;
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const {
    setNodeRef,
    setActivatorNodeRef,
    attributes,
    listeners,
    transform,
    transition,
    isDragging,
  } = useSortable({ id, disabled: !canDrag });
  return (
    <div
      ref={setNodeRef}
      style={{
        transform: CSS.Translate.toString(transform),
        transition,
        position: "relative",
        zIndex: isDragging ? 10 : undefined,
      }}
      className={cn(
        "flex items-start gap-1",
        isDragging && "rounded-control bg-surface shadow-v7-md",
      )}
    >
      {/* 只有一行时没东西可换，手柄隐藏但留着位置，各列照旧和表头对齐 */}
      <button
        ref={setActivatorNodeRef}
        type="button"
        disabled={!canDrag}
        className="flex h-8 w-4 shrink-0 cursor-grab items-center justify-center text-fg-3 hover:text-fg-1 active:cursor-grabbing disabled:invisible"
        aria-label={t("provider.dragHandle", { defaultValue: "拖拽排序" })}
        {...attributes}
        {...listeners}
      >
        <GripVertical className="h-4 w-4" />
      </button>
      <div className="min-w-0 flex-1">{children}</div>
    </div>
  );
}

// Compares rows (with rowId) to incoming models (without) by data fields only,
// so both sync effects can use the same equality definition. Hidden native-profile
// fields are included so switching between providers with identical visible fields
// but different base_instructions / tools / modalities still rebuilds the rows.
function catalogRowsMatchModels(
  rows: CodexCatalogModel[],
  models: CodexCatalogModel[],
): boolean {
  if (rows.length !== models.length) return false;
  return rows.every((row, i) => {
    const incoming = models[i];
    return (
      row.model === (incoming.model ?? "") &&
      (row.displayName ?? "") === (incoming.displayName ?? "") &&
      String(row.contextWindow ?? "") ===
        String(incoming.contextWindow ?? "") &&
      (row.fast ?? null) === (incoming.fast ?? null) &&
      (row.lite ?? null) === (incoming.lite ?? null) &&
      (row.toolMode ?? null) === (incoming.toolMode ?? null) &&
      (row.searchTool ?? null) === (incoming.searchTool ?? null) &&
      (row.supportsParallelToolCalls ?? null) ===
        (incoming.supportsParallelToolCalls ?? null) &&
      (row.baseInstructions ?? "") === (incoming.baseInstructions ?? "") &&
      JSON.stringify(row.inputModalities ?? []) ===
        JSON.stringify(incoming.inputModalities ?? []) &&
      JSON.stringify(row.reasoningLevels ?? []) ===
        JSON.stringify(incoming.reasoningLevels ?? []) &&
      (row.defaultReasoningLevel ?? "") ===
        (incoming.defaultReasoningLevel ?? "")
    );
  });
}

// Select value standing for "don't write the effort key" (Radix Select items
// can't use an empty string). Shared by the main and subagent effort pickers.
const EFFORT_INHERIT = "__inherit__";

// 模型列表每行的 Fast / Lite 下拉（`modelCatalog.models[].fast` / `.lite`）。
const CATALOG_TIERS = ["fast", "lite"] as const;
type CatalogTier = (typeof CATALOG_TIERS)[number];
const TIER_DEFAULT = "__default__";
// 自动审批模型下拉的「不写覆盖、用 Codex 的默认」（Radix Select 不收空值）。
const AUTO_REVIEW_DEFAULT = "__codex_default__";

const REMOTE_CATALOG_PROBE_TEXT = {
  checking: {
    key: "codexConfig.remoteCatalogChecking",
    defaultValue: "正在确认这家供应商是否支持…",
  },
  unsupported: {
    key: "codexConfig.remoteCatalogUnsupported",
    defaultValue: "这家供应商没有提供 Codex 能用的模型列表。",
  },
  authFailed: {
    key: "codexConfig.remoteCatalogAuthFailed",
    defaultValue: "API Key 无效或没有权限，暂时无法确认是否支持。",
  },
  unreachable: {
    key: "codexConfig.remoteCatalogUnreachable",
    defaultValue: "暂时连不上这家供应商，请稍后再试。",
  },
} as const;
// Codex 不写覆盖时用的审批模型（codex-rs `DEFAULT_APPROVAL_REVIEW_PREFERRED_MODEL`）。
const CODEX_AUTO_REVIEW_MODEL = "codex-auto-review";

export function CodexFormFields({
  appId = "codex",
  providerId,
  isCopilotPreset,
  isCopilotAuthenticated,
  selectedGitHubAccountId,
  onGitHubAccountSelect,
  isXaiOauthPreset,
  isXaiOauthAuthenticated,
  selectedXaiAccountId,
  onXaiAccountSelect,
  codexApiKey,
  onApiKeyChange,
  category,
  shouldShowApiKeyLink,
  websiteUrl,
  isPartner,
  partnerPromotionKey,
  onManageAuthAccounts,
  shouldShowSpeedTest,
  codexBaseUrl,
  onBaseUrlChange,
  isFullUrl,
  onFullUrlChange,
  isEndpointModalOpen,
  onEndpointModalToggle,
  onCustomEndpointsChange,
  autoSelect,
  onAutoSelectChange,
  codexModel = "",
  onModelChange,
  subagentModel = "",
  onSubagentModelChange,
  subagentReasoningEffort = "",
  onSubagentReasoningEffortChange,
  agentMaxThreads = "",
  multiAgentV2Total,
  onAgentMaxThreadsChange,
  apiFormat,
  onApiFormatChange,
  copilotApiFormat = "auto",
  onCopilotApiFormatChange,
  anthropicAuthField,
  onAnthropicAuthFieldChange,
  impersonateClaudeCode,
  onImpersonateClaudeCodeChange,
  maxOutputTokens,
  onMaxOutputTokensChange,
  codexChatReasoning = {},
  onCodexChatReasoningChange,
  promptCacheRouting,
  onPromptCacheRoutingChange,
  useRemoteCatalogUrl = false,
  onUseRemoteCatalogUrlChange,
  catalogModels = [],
  autoReviewModel = "",
  onAutoReviewModelChange,
  onCatalogModelsChange,
  speedTestEndpoints,
  customUserAgent,
  onCustomUserAgentChange,
  billingMultiplier = "",
  onBillingMultiplierChange,
  peakPricing,
  onPeakPricingChange,
  proxyUrl,
  onProxyUrlChange,
  localProxyHeadersOverride,
  onLocalProxyHeadersOverrideChange,
  localProxyBodyOverride,
  onLocalProxyBodyOverrideChange,
  upstreamStreamMode = "auto",
  onUpstreamStreamModeChange,
  variant = "classic",
  directModeFormatNotice,
  errorFor,
  apiKeyRequired = true,
  actionsRef,
}: CodexFormFieldsProps) {
  const { t } = useTranslation();

  const [fetchedModels, setFetchedModels] = useState<FetchedModel[]>([]);
  const [isFetchingModels, setIsFetchingModels] = useState(false);
  // 拉取请求序号：请求身份（Base URL / 完整地址开关 / API Key / 自定义 UA /
  // Header 覆盖）一变即自增，清空旧列表并作废在途响应——/models 结果可能按
  // Key 的模型授权或请求头身份返回，换号/换 Header 后残留旧列表会误导选择
  const fetchModelsSeqRef = useRef(0);

  useEffect(() => {
    fetchModelsSeqRef.current += 1;
    setFetchedModels((prev) => (prev.length === 0 ? prev : []));
  }, [
    codexBaseUrl,
    isFullUrl,
    codexApiKey,
    customUserAgent,
    proxyUrl,
    isCopilotPreset,
    copilotApiFormat,
    isCopilotAuthenticated,
    selectedGitHubAccountId,
    localProxyHeadersOverride,
    isXaiOauthPreset,
    isXaiOauthAuthenticated,
    selectedXaiAccountId,
  ]);
  // 思考能力随 Chat 格式显示（仅 Chat Completions 转换路径用得上）；模型映射常驻
  //（填了才生成 catalog）。两者都已与「路由接管」概念解耦。
  const effectiveApiFormat = isCopilotPreset
    ? copilotApiFormat === "auto"
      ? "openai_chat"
      : copilotApiFormat
    : apiFormat;
  const isChatFormat = effectiveApiFormat === "openai_chat";
  const isAnthropicFormat = effectiveApiFormat === "anthropic";
  const isGeminiNativeFormat = effectiveApiFormat === "gemini_native";
  // Grok Build 复用本表单，但语义与 Codex 有差异（无模型映射、协议由 TOML 的
  // api_backend 声明、请求体也不是 Codex 发出的）——提示文案按 appId 分流，
  // 对应词条在 grokBuild.* 下。
  const isGrokBuild = appId === "grokbuild";
  const canEditCatalog = Boolean(onCatalogModelsChange);
  // 有模型列表的卡（两种布局）：列表第一行就是默认模型，没有单独的默认模型框；列表为空时
  // 直连布局才显示默认模型框。Grok Build 没有列表，官方卡不显示列表。
  const firstRowIsDefault = canEditCatalog && category !== "official";
  // 「直连时由 Codex 自动更新模型列表」只出现在 Codex 经典布局。打开表单时探测
  // `{base}/models`，不支持就不能打开。Copilot、xAI 和 Grok Build 不走这条。
  const probeRemoteCatalog =
    variant !== "stack" &&
    !isGrokBuild &&
    !isCopilotPreset &&
    !isXaiOauthPreset &&
    firstRowIsDefault &&
    Boolean(onUseRemoteCatalogUrlChange);
  const probeInputs = useMemo(
    () => ({ baseUrl: codexBaseUrl.trim(), apiKey: codexApiKey.trim() }),
    [codexBaseUrl, codexApiKey],
  );
  const [openingProbeInputs] = useState(() =>
    probeRemoteCatalog ? probeInputs : undefined,
  );
  const [probeStatus, setProbeStatus] = useState<{
    inputs: typeof probeInputs;
    result: CodexRemoteCatalogProbe | "checking";
  }>();
  const activeProbe = useRef<symbol | null>(null);
  const runRemoteCatalogProbe = useCallback(
    async (inputs: typeof probeInputs, onAllowed?: () => void) => {
      const probe = Symbol();
      activeProbe.current = probe;
      setProbeStatus({ inputs, result: "checking" });
      const result = await probeCodexRemoteModelCatalog(
        inputs.baseUrl,
        inputs.apiKey,
      ).catch(() => "unreachable" as const);
      if (activeProbe.current !== probe) return;
      setProbeStatus({ inputs, result });
      if (result === "supported") onAllowed?.();
    },
    [],
  );
  useEffect(() => {
    return () => {
      activeProbe.current = null;
    };
  }, [probeInputs, probeRemoteCatalog]);
  useEffect(() => {
    if (!openingProbeInputs?.baseUrl || !openingProbeInputs.apiKey) return;
    // The timer lets Strict Mode clean up its first mount before sending a request.
    const timer = window.setTimeout(() => {
      if (!activeProbe.current) void runRemoteCatalogProbe(openingProbeInputs);
    });
    return () => window.clearTimeout(timer);
  }, [openingProbeInputs, runRemoteCatalogProbe]);
  const remoteCatalogProbe =
    probeStatus?.inputs === probeInputs ? probeStatus.result : "idle";
  // 只拦打开：已经开着的随时能关。
  const remoteCatalogBlocked =
    remoteCatalogProbe === "checking" ||
    (!useRemoteCatalogUrl &&
      (!probeInputs.baseUrl ||
        !probeInputs.apiKey ||
        remoteCatalogProbe === "unsupported" ||
        remoteCatalogProbe === "authFailed"));
  // 开着时重新确认不显示「正在确认」，免得每次打开表单都闪一行。
  const remoteCatalogNotice =
    remoteCatalogProbe === "idle" ||
    remoteCatalogProbe === "supported" ||
    (useRemoteCatalogUrl && remoteCatalogProbe === "checking")
      ? undefined
      : REMOTE_CATALOG_PROBE_TEXT[remoteCatalogProbe];
  const canEditReasoning = Boolean(onCodexChatReasoningChange);
  const supportsThinking =
    codexChatReasoning.supportsThinking === true ||
    codexChatReasoning.supportsEffort === true;
  const supportsEffort = codexChatReasoning.supportsEffort === true;

  // 高级区在有任何可见配置时自动展开（仅折叠→展开，不会自动折叠）：自定义 UA /
  // 请求覆盖 / 非默认的上游格式 / 已配置思考能力。模型列表在高级区外面，不算。
  const hasRequestOverrides = Boolean(
    localProxyHeadersOverride.trim() ||
      localProxyBodyOverride.trim() ||
      upstreamStreamMode !== "auto",
  );
  const hasAnyAdvancedValue =
    isCopilotPreset ||
    !!customUserAgent ||
    !!billingMultiplier ||
    peakPricing !== undefined ||
    !!proxyUrl.trim() ||
    hasRequestOverrides ||
    isAnthropicFormat ||
    isGeminiNativeFormat ||
    supportsThinking ||
    supportsEffort ||
    promptCacheRouting !== "auto" ||
    !!maxOutputTokens ||
    isFullUrl;
  const [advancedExpanded, setAdvancedExpanded] = useState(
    isXaiOauthPreset ? false : hasAnyAdvancedValue,
  );

  // 预设/编辑加载填充高级值后自动展开（仅从折叠→展开，不会自动折叠）；
  // xAI OAuth 托管预设的高级值都是预设自带的，无需展示，保持折叠
  useEffect(() => {
    if (isXaiOauthPreset) {
      return;
    }
    if (hasAnyAdvancedValue) {
      setAdvancedExpanded(true);
    }
  }, [hasAnyAdvancedValue, isXaiOauthPreset]);

  // Stack 布局的高级区（思考能力、Anthropic 专有项、代理、User-Agent、请求覆盖）：填了代理、UA 或请求
  // 覆盖才展开，其余多是预设自带的。
  const [stackAdvancedExpanded, setStackAdvancedExpanded] = useState(
    isFullUrl ||
      !!customUserAgent ||
      !!billingMultiplier ||
      peakPricing !== undefined ||
      !!proxyUrl.trim() ||
      hasRequestOverrides,
  );

  useImperativeHandle(
    actionsRef,
    () => ({
      expandAdvanced: () => {
        setAdvancedExpanded(true);
        setStackAdvancedExpanded(true);
      },
    }),
    [],
  );

  // 显示用的顺序。挪动默认那一行不算修改：没动过列表时保存仍是原来的顺序。
  const orderCatalogModels = (models: CodexCatalogModel[]) =>
    firstRowIsDefault ? withDefaultModelFirst(models, codexModel) : models;

  const [catalogRows, setCatalogRows] = useState<CodexCatalogRow[]>(() =>
    orderCatalogModels(catalogModels).map((m) => createCatalogRow(m)),
  );

  // 记录上次发送给父组件的数据，避免重复触发
  const lastSentModelsRef = useRef<CodexCatalogModel[]>(
    orderCatalogModels(catalogModels),
  );

  // 父 → 子：仅当 prop 数据真的变化（预设切换 / 编辑加载）时才重建 rowId；
  // 同 shape 时保留现有 rowId，避免编辑过程中焦点丢失。
  useEffect(() => {
    const models = orderCatalogModels(catalogModels);
    setCatalogRows((current) => {
      if (catalogRowsMatchModels(current, models)) return current;
      return models.map((m) => createCatalogRow(m));
    });
    // 同步更新 ref，避免父组件传入新数据时子→父 effect 误判为本地修改
    lastSentModelsRef.current = models;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [catalogModels]);

  // 子 → 父：rowId 是视图层概念，不应进入持久化数据；剥离后再回传。
  // 注意：依赖数组不包含 catalogModels，避免父→子更新触发子→父回调形成循环。
  useEffect(() => {
    if (!onCatalogModelsChange) return;
    const next: CodexCatalogModel[] = catalogRows.map(
      ({ rowId: _rowId, ...rest }) => rest,
    );
    // 只有当数据真的变化时才通知父组件
    if (catalogRowsMatchModels(catalogRows, lastSentModelsRef.current)) return;
    lastSentModelsRef.current = next;
    onCatalogModelsChange(next);
  }, [catalogRows, onCatalogModelsChange]);

  // `model` 比列表晚到（编辑加载时父组件先给列表、再从 TOML 读出 `model`）：在当前行上把它
  // 挪到第一行，行 id 不变，也不回传父组件。编辑中 `model` 只会跟着第一行变，这里不会动。
  // 放在子 → 父 effect 之后：同一次渲染里改了的行先回传，再看要不要挪。
  useEffect(() => {
    if (!firstRowIsDefault) return;
    const ordered = withDefaultModelFirst(catalogRows, codexModel);
    if (ordered === catalogRows) return;
    lastSentModelsRef.current = ordered.map(
      ({ rowId: _rowId, ...rest }) => rest,
    );
    setCatalogRows(ordered);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [codexModel, firstRowIsDefault]);

  const handleReasoningThinkingChange = useCallback(
    (checked: boolean) => {
      if (!onCodexChatReasoningChange) return;
      onCodexChatReasoningChange({
        ...codexChatReasoning,
        supportsThinking: checked,
        supportsEffort: checked ? codexChatReasoning.supportsEffort : false,
      });
    },
    [codexChatReasoning, onCodexChatReasoningChange],
  );

  const handleReasoningEffortChange = useCallback(
    (checked: boolean) => {
      if (!onCodexChatReasoningChange) return;
      onCodexChatReasoningChange({
        ...codexChatReasoning,
        supportsThinking: checked ? true : codexChatReasoning.supportsThinking,
        supportsEffort: checked,
        effortParam: checked
          ? normalizeEnabledCodexChatEffortParam(codexChatReasoning.effortParam)
          : "none",
      });
    },
    [codexChatReasoning, onCodexChatReasoningChange],
  );

  const receiveFetchedModels = useCallback((models: FetchedModel[]) => {
    setFetchedModels(models);
    return models.length;
  }, []);

  const runModelFetch = useCallback(
    <T,>(
      fetchModels: () => Promise<T>,
      receiveModels: (models: T) => number,
      errorLogMessage: string,
      getEmptyMessage?: (models: T) => string,
    ) => {
      const seq = ++fetchModelsSeqRef.current;
      setIsFetchingModels(true);
      fetchModels()
        .then((models) => {
          if (seq !== fetchModelsSeqRef.current) return;
          const count = receiveModels(models);
          if (count === 0) {
            toast.info(
              getEmptyMessage?.(models) ?? t("providerForm.fetchModelsEmpty"),
            );
          } else if (!canEditCatalog) {
            // 有模型列表时拉取成功会直接打开选择弹窗，不再提示成功。
            toast.success(t("providerForm.fetchModelsSuccess", { count }));
          }
        })
        .catch((err) => {
          if (seq !== fetchModelsSeqRef.current) return;
          console.warn(errorLogMessage, err);
          showFetchModelsError(err, t);
        })
        .finally(() => setIsFetchingModels(false));
    },
    [canEditCatalog, t],
  );

  const handleFetchModels = useCallback(() => {
    if (isCopilotPreset) {
      if (!isCopilotAuthenticated) {
        toast.error(
          t("copilot.loginRequired", {
            defaultValue: "请先登录 GitHub Copilot",
          }),
        );
        return;
      }
      runModelFetch(
        () =>
          selectedGitHubAccountId
            ? copilotGetModelsForAccount(
                selectedGitHubAccountId,
                proxyUrl.trim() || undefined,
              )
            : copilotGetModels(proxyUrl.trim() || undefined),
        (options) => {
          const usableModels = options.models.filter((model) =>
            isCopilotModelSupportedByCodex(model, copilotApiFormat),
          );
          const hasAuto = options.autoRoutingSupported;
          const autoName = t("copilot.autoModelName", {
            defaultValue: "GitHub Copilot Auto",
          });
          const autoCatalogModel = copilotAutoCatalogModel(autoName);
          const existingAuto = catalogModels.find(
            (model) =>
              model.model === autoCatalogModel.model ||
              stripClaudeOneMMarker(model.model) ===
                stripClaudeOneMMarker(autoCatalogModel.model),
          );
          const mergedAutoCatalogModel = {
            ...(existingAuto ?? {}),
            ...autoCatalogModel,
            displayName: existingAuto?.displayName?.trim()
              ? existingAuto.displayName
              : autoName,
            contextWindow:
              existingAuto?.contextWindow ?? autoCatalogModel.contextWindow,
            baseInstructions:
              existingAuto?.baseInstructions ??
              autoCatalogModel.baseInstructions,
            reasoningLevels:
              existingAuto?.reasoningLevels ?? autoCatalogModel.reasoningLevels,
            inputModalities:
              existingAuto?.inputModalities ?? autoCatalogModel.inputModalities,
          };
          const fetched = copilotFetchedModels(
            { models: usableModels, autoRoutingSupported: hasAuto },
            autoName,
          );
          setFetchedModels(fetched);

          if (onCatalogModelsChange) {
            const existing = new Map(
              catalogModels.map((model) => [model.model, model]),
            );
            onCatalogModelsChange([
              ...(hasAuto ? [mergedAutoCatalogModel] : []),
              ...usableModels.map((model) => ({
                ...(existing.get(model.id) ?? {}),
                model: model.id,
                displayName: model.name || model.id,
                contextWindow: resolveCopilotReportedPromptLimit(
                  existing.get(model.id)?.contextWindow,
                  model.context_window,
                ),
                supportsParallelToolCalls:
                  model.supports_parallel_tool_calls ??
                  existing.get(model.id)?.supportsParallelToolCalls ??
                  false,
                ...(model.supports_vision !== undefined
                  ? {
                      inputModalities: model.supports_vision
                        ? ["text", "image"]
                        : ["text"],
                    }
                  : {}),
                ...(model.reasoning_effort !== undefined
                  ? { reasoningLevels: model.reasoning_effort }
                  : {}),
              })),
            ]);
          }
          // 默认模型是用户的显式选择（虚拟模型本就不在上游列表里）：刷新列表
          // 不能自动改写默认模型，那会静默换掉用户选中的项。[1M] 标记的写法
          // 与干净 id 算同一个虚拟模型。
          const defaultPinned =
            stripClaudeOneMMarker(codexModel) === COPILOT_AUTO_MODEL_ID;
          if (
            usableModels.length > 0 &&
            onModelChange &&
            !defaultPinned &&
            !usableModels.some((model) => model.id === codexModel)
          ) {
            const defaultModel =
              usableModels.find((model) =>
                model.id.toLowerCase().startsWith("gpt-"),
              ) ?? usableModels[0];
            onModelChange(defaultModel.id);
          }
          return usableModels.length + Number(hasAuto);
        },
        "[Copilot] Failed to fetch models:",
        // 后端返回 0 个＝账号本身无可选模型（Copilot Free 通常如此）；
        // 否则是有模型但都不支持当前上游格式
        (models) =>
          models.models.length === 0 && !models.autoRoutingSupported
            ? t("copilot.noPickerModels")
            : t("copilot.noModelsForApiFormat"),
      );
      return;
    }

    // xAI OAuth 托管预设：不走 base_url + key 的 /models 探测，
    // 直接用托管账号 token 拉取（与 Claude 表单同一后端命令）
    if (isXaiOauthPreset) {
      if (!isXaiOauthAuthenticated) {
        toast.error(
          t("xaiOauth.loginRequired", {
            defaultValue: "请先登录 xAI 账号",
          }),
        );
        return;
      }
      runModelFetch(
        () => fetchXaiOauthModels(selectedXaiAccountId ?? null),
        receiveFetchedModels,
        "[XaiOAuth] Failed to fetch models:",
      );
      return;
    }

    if (!codexBaseUrl || !codexApiKey) {
      showFetchModelsError(null, t, {
        hasApiKey: !!codexApiKey,
        hasBaseUrl: !!codexBaseUrl,
      });
      return;
    }
    runModelFetch(
      () =>
        fetchModelsForConfig(
          codexBaseUrl,
          codexApiKey,
          isFullUrl,
          undefined,
          customUserAgent,
          {
            apiFormat: isGeminiNativeFormat
              ? "google-generative-ai"
              : undefined,
            requestHeaders: modelFetchRequestHeaders(localProxyHeadersOverride),
            proxyUrl: proxyUrl.trim() || undefined,
          },
        ),
      receiveFetchedModels,
      "[ModelFetch] Failed:",
    );
  }, [
    runModelFetch,
    receiveFetchedModels,
    codexBaseUrl,
    codexApiKey,
    codexModel,
    catalogModels,
    isFullUrl,
    isGeminiNativeFormat,
    customUserAgent,
    proxyUrl,
    isCopilotPreset,
    copilotApiFormat,
    isCopilotAuthenticated,
    selectedGitHubAccountId,
    onCatalogModelsChange,
    onModelChange,
    localProxyHeadersOverride,
    isXaiOauthPreset,
    isXaiOauthAuthenticated,
    selectedXaiAccountId,
    t,
  ]);

  const typedModelId = useTypedModelId();
  const fillModelMetadata = useModelMetadataFill({
    baseUrl: codexBaseUrl,
    presets: codexPresetModelSources,
    prefetch: fetchedModels.length > 0,
  });
  // 补全要在「改模型名」提交后立刻读到那一行，所以这两处经 ref 同步提交。
  const [catalogRowsRef, commitCatalogRows] = useCommittableRef(
    catalogRows,
    setCatalogRows,
  );

  // 按模型名补上这一行已知的窗口、档位和模态（只补空着的）。
  const fillCatalogRowMetadata = useCallback(
    (rowId: string, modelId: string, silent?: boolean) =>
      fillModelMetadata(
        modelId,
        (metadata) => {
          const rows = catalogRowsRef.current;
          const current = rows.find((row) => row.rowId === rowId);
          if (current?.model.trim() !== modelId) return false;
          const filled = fillCodexCatalogModel(
            current,
            metadata,
            CODEX_REASONING_LEVELS,
          );
          if (!metadataFilledAnything(current, filled)) return false;
          commitCatalogRows(
            rows.map((row) => (row.rowId === rowId ? filled : row)),
          );
          return true;
        },
        { silent },
      ),
    [catalogRowsRef, commitCatalogRows, fillModelMetadata],
  );

  // 第一行就是 `model`（加载时已挪到最前面）：它不在列表里时没有这样的行；没填时保存会用
  // 第一行。
  const trimmedDefaultModel = codexModel.trim();
  const defaultRowIndex = trimmedDefaultModel
    ? catalogRows.findIndex((row) => row.model.trim() === trimmedDefaultModel)
    : 0;
  // 默认模型那一行就代表 `model`：改它的名字、删掉它，`model` 当场跟着变。没有这样的行时
  // 是 -1。
  const linkedDefaultIndex =
    firstRowIsDefault && trimmedDefaultModel ? defaultRowIndex : -1;

  // 列表从空变成有行时，当前默认模型排第一行（已在新增的行里就挪到最前，否则补一行），
  // 默认模型框随之隐藏，默认值不会悄悄换掉。
  const seedWithDefaultModel = useCallback(
    (additions: CodexCatalogRow[]): CodexCatalogRow[] => {
      if (!firstRowIsDefault || !trimmedDefaultModel) return additions;
      const ordered = withDefaultModelFirst(additions, trimmedDefaultModel);
      if (ordered[0]?.model.trim() === trimmedDefaultModel) return ordered;
      return [
        createCatalogRow({
          model: trimmedDefaultModel,
          displayName: trimmedDefaultModel,
        }),
        ...additions,
      ];
    },
    [firstRowIsDefault, trimmedDefaultModel],
  );

  const handleAddCatalogRow = useCallback(() => {
    if (!onCatalogModelsChange) return;
    const rows = catalogRowsRef.current;
    const added =
      rows.length === 0
        ? seedWithDefaultModel([createCatalogRow()])
        : [createCatalogRow()];
    commitCatalogRows([...rows, ...added]);
    for (const row of added) {
      if (row.model) fillCatalogRowMetadata(row.rowId, row.model);
    }
  }, [
    catalogRowsRef,
    commitCatalogRows,
    fillCatalogRowMetadata,
    onCatalogModelsChange,
    seedWithDefaultModel,
  ]);

  const handleUpdateCatalogRow = useCallback(
    (index: number, patch: Partial<CodexCatalogModel>) => {
      if (patch.model !== undefined && index === linkedDefaultIndex) {
        onModelChange?.(patch.model);
      }
      setCatalogRows((current) =>
        current.map((row, i) =>
          i === index
            ? {
                ...(patch.model === undefined
                  ? row
                  : withCatalogRowModel(row, patch.model)),
                ...patch,
              }
            : row,
        ),
      );
    },
    [linkedDefaultIndex, onModelChange],
  );

  const handleSelectFetchedCatalogModel = useCallback(
    (rowId: string, modelId: string) => {
      const rows = catalogRowsRef.current;
      if (rows.findIndex((row) => row.rowId === rowId) === linkedDefaultIndex) {
        onModelChange?.(modelId);
      }
      commitCatalogRows(
        rows.map((row) =>
          row.rowId === rowId
            ? {
                ...withCatalogRowModel(row, modelId),
                displayName: row.displayName?.trim()
                  ? row.displayName
                  : modelId,
              }
            : row,
        ),
      );
      fillCatalogRowMetadata(rowId, modelId);
    },
    [
      catalogRowsRef,
      commitCatalogRows,
      fillCatalogRowMetadata,
      linkedDefaultIndex,
      onModelChange,
    ],
  );

  const handleRemoveCatalogRow = useCallback(
    (index: number) => {
      if (index === linkedDefaultIndex) {
        const next = catalogRows
          .filter((_, i) => i !== index)
          .map((row) => row.model.trim())
          .find(Boolean);
        // 删光了就留着 `model`：列表为空时发布的正是它。
        if (next) onModelChange?.(next);
      }
      setCatalogRows((current) => current.filter((_, i) => i !== index));
    },
    [catalogRows, linkedDefaultIndex, onModelChange],
  );

  const catalogDragSensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 4 } }),
    useSensor(KeyboardSensor, {
      coordinateGetter: sortableKeyboardCoordinates,
    }),
  );

  // 拖动换行序：第一行就是默认模型，换到最前面的那一行当场成为新的 `model`。
  const handleCatalogDragEnd = useCallback(
    ({ active, over }: DragEndEvent) => {
      if (!over) return;
      const result = reorderCatalogRows(
        catalogRowsRef.current,
        String(active.id),
        String(over.id),
        linkedDefaultIndex >= 0 ? trimmedDefaultModel : null,
      );
      if (!result) return;
      if (result.defaultModel) onModelChange?.(result.defaultModel);
      commitCatalogRows(result.rows);
    },
    [
      catalogRowsRef,
      commitCatalogRows,
      linkedDefaultIndex,
      onModelChange,
      trimmedDefaultModel,
    ],
  );

  // 按弹窗里的勾选增删列表行：留下的行原样不动，新勾的追加到末尾并补参数。
  const handleApplyFetchedCatalogRows = useCallback(
    ({ add, remove }: FetchedModelSelection) => {
      const current = catalogRowsRef.current;
      const removed = new Set(remove);
      const kept = current.filter((row) => !removed.has(row.model.trim()));
      const configured = new Set(kept.map((row) => row.model.trim()));
      const picked = add
        .filter((id) => !configured.has(id))
        .map((id) => createCatalogRow({ model: id, displayName: id }));
      const additions =
        current.length === 0 ? seedWithDefaultModel(picked) : picked;
      const next = [...kept, ...additions];
      // 默认模型那一行被取消：和删行一样改用新的第一行；删光了就留着 `model`。
      if (linkedDefaultIndex >= 0 && removed.has(trimmedDefaultModel)) {
        const first = next.map((row) => row.model.trim()).find(Boolean);
        if (first) onModelChange?.(first);
      }
      commitCatalogRows(next);
      // 弹窗里已经显示过这些参数，补完不再提示。
      for (const row of additions) {
        fillCatalogRowMetadata(row.rowId, row.model, true);
      }
    },
    [
      catalogRowsRef,
      commitCatalogRows,
      fillCatalogRowMetadata,
      linkedDefaultIndex,
      onModelChange,
      seedWithDefaultModel,
      trimmedDefaultModel,
    ],
  );

  // 默认模型下拉建议 = 模型映射的"实际请求模型"列 ∪ 拉取到的 /models 列表；
  // Copilot 卡再补上代理发布的虚拟项（上游目录不含它），让用户随时能选回。
  const defaultModelSuggestions = useMemo<FetchedModel[]>(() => {
    const seen = new Set<string>();
    const suggestions: FetchedModel[] = [];
    if (isCopilotPreset && fetchedModels.some((model) => model.isCopilotAuto)) {
      suggestions.push({
        id: COPILOT_AUTO_MODEL_ID,
        ownedBy: t("copilot.autoModelName", {
          defaultValue: "GitHub Copilot Auto",
        }),
      });
      seen.add(COPILOT_AUTO_MODEL_ID);
    }
    for (const row of catalogRows) {
      const id = row.model.trim();
      if (!id || seen.has(id)) continue;
      seen.add(id);
      suggestions.push({
        id,
        ownedBy: t("codexConfig.modelListTitle", {
          defaultValue: "模型列表",
        }),
      });
    }
    for (const model of fetchedModels) {
      if (seen.has(model.id)) continue;
      seen.add(model.id);
      suggestions.push(model);
    }
    return suggestions;
  }, [catalogRows, fetchedModels, isCopilotPreset, t]);

  // 填了映射时才提示"默认模型不在映射中"（无映射的供应商本来就直接请求任意模型名）。
  // 虚拟模型不提示：能力标记会让发布目录带上虚拟项（直连与聚合都覆盖），
  // 「/model 里没有这一项」的前提不成立。
  const isDefaultModelOutsideCatalog =
    stripClaudeOneMMarker(trimmedDefaultModel) !== COPILOT_AUTO_MODEL_ID &&
    catalogRows.length > 0 &&
    !!trimmedDefaultModel &&
    !catalogRows.some((row) => row.model.trim() === trimmedDefaultModel);

  const handleAddDefaultModelToCatalog = useCallback(() => {
    if (!onCatalogModelsChange || !trimmedDefaultModel) return;
    const row = createCatalogRow({
      model: trimmedDefaultModel,
      displayName: trimmedDefaultModel,
    });
    // 默认模型排第一位。
    const rows = catalogRowsRef.current;
    commitCatalogRows(firstRowIsDefault ? [row, ...rows] : [...rows, row]);
    fillCatalogRowMetadata(row.rowId, trimmedDefaultModel);
  }, [
    catalogRowsRef,
    commitCatalogRows,
    fillCatalogRowMetadata,
    firstRowIsDefault,
    onCatalogModelsChange,
    trimmedDefaultModel,
  ]);

  // 自动审批模型只能选列表里的：审批请求和主对话发给同一家，后端也只写目录里有的模型。
  const autoReviewChoices = useMemo(() => {
    const seen = new Set<string>();
    const choices: { model: string; label: string }[] = [];
    for (const row of catalogRows) {
      const model = row.model.trim();
      if (!model || seen.has(model)) continue;
      seen.add(model);
      choices.push({ model, label: row.displayName?.trim() || model });
    }
    return choices;
  }, [catalogRows]);
  const trimmedAutoReviewModel = autoReviewModel.trim();
  const autoReviewSelectValue = autoReviewChoices.some(
    (choice) => choice.model === trimmedAutoReviewModel,
  )
    ? trimmedAutoReviewModel
    : AUTO_REVIEW_DEFAULT;
  // 不写覆盖时 Codex 先找目录里的 codex-auto-review：没有列表（用 Codex 自带的列表）或列表里
  // 就有它时用它，否则由主模型自己审批。
  const autoReviewDefaultIsCodex =
    autoReviewChoices.length === 0 ||
    autoReviewChoices.some(
      (choice) => choice.model === CODEX_AUTO_REVIEW_MODEL,
    );

  // 子代理模型不在模型映射里：Codex 拿不到它的窗口和推理档位；经路由转成 Chat / Anthropic
  // 协议时还会被换成默认模型（转换路径只放行映射里的模型）。没有映射、走原生 Responses 的
  // 供应商直接请求任意模型名，不提示。
  const trimmedSubagentModel = subagentModel.trim();
  const isSubagentModelOutsideCatalog =
    !!trimmedSubagentModel &&
    (catalogRows.length > 0 || isChatFormat || isAnthropicFormat) &&
    !catalogRows.some((row) => row.model.trim() === trimmedSubagentModel);

  const handleAddSubagentModelToCatalog = useCallback(() => {
    if (!onCatalogModelsChange || !trimmedSubagentModel) return;
    const rows = catalogRowsRef.current;
    const added: CodexCatalogRow[] = [];
    // 映射原本为空时默认模型也一起加进去，不然加完它就成了映射外的模型。
    if (
      rows.length === 0 &&
      trimmedDefaultModel &&
      trimmedDefaultModel !== trimmedSubagentModel
    ) {
      added.push(
        createCatalogRow({
          model: trimmedDefaultModel,
          displayName: trimmedDefaultModel,
        }),
      );
    }
    added.push(
      createCatalogRow({
        model: trimmedSubagentModel,
        displayName: trimmedSubagentModel,
      }),
    );
    commitCatalogRows([...rows, ...added]);
    for (const row of added) fillCatalogRowMetadata(row.rowId, row.model);
  }, [
    catalogRowsRef,
    commitCatalogRows,
    fillCatalogRowMetadata,
    onCatalogModelsChange,
    trimmedDefaultModel,
    trimmedSubagentModel,
  ]);

  const renderCatalogActionButtons = (onAdd: () => void, addLabel: string) => (
    <div className="flex gap-1">
      <FetchedModelPicker
        models={fetchedModels}
        configuredModelIds={catalogRows.map((row) => row.model)}
        onApply={handleApplyFetchedCatalogRows}
        onFetch={handleFetchModels}
        isFetching={isFetchingModels}
        metadataSource={{
          baseUrl: codexBaseUrl,
          presets: codexPresetModelSources,
        }}
      />
      <Button
        type="button"
        variant="outline"
        size="sm"
        onClick={onAdd}
        className="h-7 gap-1"
      >
        <Plus className="h-3.5 w-3.5" />
        {addLabel}
      </Button>
    </div>
  );

  // 上游格式及 Anthropic 格式专有的几项：经典布局都在高级选项里；Stack 布局把上游格式和
  // 认证字段放进连接区，其余留在高级选项里。
  // 字段名后面的「?」：规则和术语解释收进去；后果（要开路由、会报错）仍写在页面上。
  const labelWithHelp = (label: string, help: ReactNode, htmlFor?: string) => (
    <div className="flex items-center gap-0.5">
      <FormLabel htmlFor={htmlFor}>{label}</FormLabel>
      <HelpTip title={label}>{help}</HelpTip>
    </div>
  );

  const upstreamFormatSelect = (
    <div className="space-y-1.5">
      {labelWithHelp(
        t("codexConfig.upstreamFormatLabel", { defaultValue: "上游格式" }),
        isCopilotPreset
          ? t("codexConfig.upstreamFormatCopilotHint")
          : t("codexConfig.upstreamFormatHint", {
              defaultValue:
                "看供应商原生支持哪种协议：Responses 原样转发、不转换格式；Chat 或 Anthropic 由路由转成 Responses。",
            }),
        "codex-upstream-format",
      )}
      <Select
        value={isCopilotPreset ? copilotApiFormat : apiFormat}
        onValueChange={(value) => {
          if (isCopilotPreset) {
            if (
              value === "auto" ||
              value === "openai_chat" ||
              value === "openai_responses"
            ) {
              onCopilotApiFormatChange?.(value);
            }
          } else if (
            value === "openai_chat" ||
            value === "openai_responses" ||
            value === "anthropic" ||
            value === "gemini_native"
          ) {
            onApiFormatChange(value);
          }
        }}
      >
        <SelectTrigger id="codex-upstream-format" className="w-full">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {isCopilotPreset && (
            <SelectItem value="auto">
              {t("codexConfig.upstreamFormatAuto")}
            </SelectItem>
          )}
          <SelectItem value="openai_chat">
            {t("codexConfig.upstreamFormatChat", {
              defaultValue: "Chat Completions（需转换）",
            })}
          </SelectItem>
          <SelectItem value="openai_responses">
            {isCopilotPreset
              ? t("codexConfig.upstreamFormatCopilotResponses")
              : t("codexConfig.upstreamFormatResponses", {
                  defaultValue: "Responses（原生）",
                })}
          </SelectItem>
          {!isCopilotPreset && (
            <>
              <SelectItem value="anthropic">
                {t("codexConfig.upstreamFormatAnthropic", {
                  defaultValue: "Anthropic Messages（需转换）",
                })}
              </SelectItem>
              <SelectItem value="gemini_native">
                {t("codexConfig.upstreamFormatGeminiNative", {
                  defaultValue: "Gemini Native（需转换）",
                })}
              </SelectItem>
            </>
          )}
        </SelectContent>
      </Select>
      {/* 直连下 Chat / Anthropic / Gemini Native 发不出请求，按实际模式提示后果；Copilot 恒需路由，单独提示。 */}
      {directModeFormatNotice &&
        !isCopilotPreset &&
        (isChatFormat || isAnthropicFormat || isGeminiNativeFormat) && (
          <DirectModeFormatWarning notice={directModeFormatNotice} />
        )}
      {isCopilotPreset && (
        <p className="text-xs leading-relaxed text-fg-2">
          {t("codexConfig.upstreamFormatCopilotRouteHint")}
        </p>
      )}
    </div>
  );

  const anthropicAuthFieldSelect = (
    <div className="space-y-1.5">
      {labelWithHelp(
        t("codexConfig.anthropicAuthFieldLabel", { defaultValue: "认证字段" }),
        t("codexConfig.anthropicAuthFieldHint", {
          defaultValue: "按网关读取 API Key 的请求头选择，两者只发其一。",
        }),
        "codex-anthropic-auth-field",
      )}
      <Select
        value={anthropicAuthField}
        onValueChange={(value) =>
          onAnthropicAuthFieldChange(value as ClaudeApiKeyField)
        }
      >
        <SelectTrigger id="codex-anthropic-auth-field" className="w-full">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          <SelectItem value="ANTHROPIC_AUTH_TOKEN">
            {t("codexConfig.anthropicAuthFieldAuthToken", {
              defaultValue: "ANTHROPIC_AUTH_TOKEN（Authorization）",
            })}
          </SelectItem>
          <SelectItem value="ANTHROPIC_API_KEY">
            {t("codexConfig.anthropicAuthFieldApiKey", {
              defaultValue: "ANTHROPIC_API_KEY（x-api-key）",
            })}
          </SelectItem>
        </SelectContent>
      </Select>
    </div>
  );

  const impersonateClaudeCodeToggle = (
    <div className="flex items-center justify-between gap-4 border-t border-border pt-3">
      {labelWithHelp(
        t("codexConfig.impersonateClaudeCodeLabel", {
          defaultValue: "模拟 Claude Code 客户端",
        }),
        t("codexConfig.impersonateClaudeCodeHint", {
          defaultValue:
            "网关只允许 Claude Code 使用时打开：伪装 Claude Code 的请求头，并在系统提示首行注入它的身份。",
        }),
      )}
      <Switch
        checked={impersonateClaudeCode}
        onCheckedChange={onImpersonateClaudeCodeChange}
        aria-label={t("codexConfig.impersonateClaudeCodeLabel", {
          defaultValue: "模拟 Claude Code 客户端",
        })}
      />
    </div>
  );

  const maxOutputTokensField = (
    <div className="space-y-1.5 border-t border-border pt-3">
      {labelWithHelp(
        t("providerForm.tokenLimits.maxOutputTokens", {
          defaultValue: "最大输出 Token",
        }),
        isGrokBuild
          ? t("grokBuild.maxOutputTokensHint", {
              defaultValue:
                "默认上限 32000，思考也算在内。网关的输出上限更低时会报 400，在这里填它支持的值。这里的值会作为 Anthropic 的 max_tokens 发出。",
            })
          : t("codexConfig.maxOutputTokensHint", {
              defaultValue:
                "Codex 不带输出上限，默认按 32000 发出，思考也算在内。网关的输出上限更低时会报 400，在这里填它支持的值。这里的值会作为 Anthropic 的 max_tokens 发出。",
            }),
        "codex-anthropic-max-output-tokens",
      )}
      <TokenLimitInput
        kind="output"
        id="codex-anthropic-max-output-tokens"
        value={maxOutputTokens}
        onChange={onMaxOutputTokensChange}
        placeholder={t("codexConfig.maxOutputTokensPlaceholder", {
          defaultValue: "留空则使用默认 32000",
        })}
      />
      <p className="text-xs leading-relaxed text-fg-2">
        {t("codexConfig.maxOutputTokensWarning", {
          defaultValue: "不要超过模型或网关的真实输出上限，否则会返回 400。",
        })}
      </p>
    </div>
  );

  const reasoningFields = (
    <>
      <div className="space-y-2">
        {labelWithHelp(
          t("codexConfig.promptCacheRoutingLabel", {
            defaultValue: "提示词缓存路由",
          }),
          t("codexConfig.promptCacheRoutingHint", {
            defaultValue:
              "自动：只对确认兼容的上游发送 prompt_cache_key。开启：用于其他兼容网关。关闭：避免严格网关因未知字段返回 400。",
          }),
        )}
        <Select
          value={promptCacheRouting}
          onValueChange={(value) =>
            onPromptCacheRoutingChange(value as PromptCacheRoutingMode)
          }
        >
          <SelectTrigger
            aria-label={t("codexConfig.promptCacheRoutingLabel", {
              defaultValue: "提示词缓存路由",
            })}
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="auto">
              {t("codexConfig.promptCacheRoutingAuto", {
                defaultValue: "自动（推荐）",
              })}
            </SelectItem>
            <SelectItem value="enabled">
              {t("codexConfig.promptCacheRoutingEnabled", {
                defaultValue: "开启",
              })}
            </SelectItem>
            <SelectItem value="disabled">
              {t("codexConfig.promptCacheRoutingDisabled", {
                defaultValue: "关闭",
              })}
            </SelectItem>
          </SelectContent>
        </Select>
      </div>

      <FormLabel>
        {t("codexConfig.reasoningGroupTitle", {
          defaultValue: "思考能力",
        })}
      </FormLabel>

      <div className="flex items-center justify-between gap-4">
        {labelWithHelp(
          t("codexConfig.reasoningModeToggle", {
            defaultValue: "支持思考模式",
          }),
          t("codexConfig.reasoningModeHint", {
            defaultValue:
              "上游 Chat 接口能开关 thinking 时打开，Kimi、GLM、Qwen 等通常属于这一类。",
          }),
        )}
        <Switch
          checked={supportsThinking}
          onCheckedChange={handleReasoningThinkingChange}
          aria-label={t("codexConfig.reasoningModeToggle", {
            defaultValue: "支持思考模式",
          })}
        />
      </div>

      {supportsThinking ? (
        <div className="space-y-2">
          {labelWithHelp(
            t("codexConfig.thinkingParamLabel", {
              defaultValue: "思考开关字段",
            }),
            t("codexConfig.thinkingParamHint", {
              defaultValue:
                "用哪个请求字段告诉上游开 / 关思考。上游只认 reasoning_effort、不认 thinking 字段时选「不发送」。",
            }),
          )}
          <Select
            value={codexChatReasoning.thinkingParam ?? "thinking"}
            onValueChange={(value) =>
              onCodexChatReasoningChange?.({
                ...codexChatReasoning,
                thinkingParam: value as CodexChatThinkingParam,
              })
            }
          >
            <SelectTrigger
              aria-label={t("codexConfig.thinkingParamLabel", {
                defaultValue: "思考开关字段",
              })}
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="thinking">thinking</SelectItem>
              <SelectItem value="enable_thinking">enable_thinking</SelectItem>
              <SelectItem value="reasoning_split">reasoning_split</SelectItem>
              <SelectItem value="none">
                {t("codexConfig.thinkingParamNone", {
                  defaultValue: "不发送",
                })}
              </SelectItem>
            </SelectContent>
          </Select>
        </div>
      ) : null}

      <div className="flex items-center justify-between gap-4 border-t border-border pt-3">
        {labelWithHelp(
          t("codexConfig.reasoningEffortToggle", {
            defaultValue: "支持思考等级",
          }),
          isGrokBuild
            ? t("grokBuild.reasoningEffortHint", {
                defaultValue:
                  "上游支持 low/high/max 等思考深度时打开。会同时打开思考模式，并把请求中的 reasoning effort 转成上游 Chat 参数。",
              })
            : t("codexConfig.reasoningEffortHint", {
                defaultValue:
                  "上游支持 low/high/max 等思考深度时打开。会同时打开思考模式，并把 Codex 的 reasoning.effort 转成上游 Chat 参数。",
              }),
        )}
        <Switch
          checked={supportsEffort}
          onCheckedChange={handleReasoningEffortChange}
          aria-label={t("codexConfig.reasoningEffortToggle", {
            defaultValue: "支持思考等级",
          })}
        />
      </div>
    </>
  );

  // 峰谷计价之后的几项只在路由模式下生效：在它们前面说一次，各自的作用收进字段名后的「?」。
  // Copilot 的请求由转发层按 Copilot 客户端的样子发，UA 和请求覆盖都会被跳过，不显示。
  const userAgentAndOverrides = isCopilotPreset ? null : (
    <>
      {onPeakPricingChange && (
        <PeakPricingField
          id="codex-peak-pricing"
          value={peakPricing}
          baseUrl={codexBaseUrl}
          onChange={onPeakPricingChange}
        />
      )}
      <p className="border-t border-border pt-3 text-xs leading-relaxed text-fg-2">
        {isGrokBuild
          ? t("grokBuild.routeOnlySettingsHint", {
              defaultValue: "以下设置只在路由模式下生效。",
            })
          : t("codexConfig.routeOnlySettingsHint", {
              defaultValue: "以下设置只在路由、聚合模式下生效。",
            })}
      </p>
      {onBillingMultiplierChange && (
        <BillingMultiplierField
          id="codex-billing-multiplier"
          value={billingMultiplier}
          onChange={onBillingMultiplierChange}
        />
      )}
      <CustomUserAgentField
        id="codex-custom-user-agent"
        value={customUserAgent}
        onChange={onCustomUserAgentChange}
        help={t("providerForm.customUserAgentHelp", {
          defaultValue: "替换转发到供应商的请求里的 User-Agent。",
        })}
      />
      <div className="space-y-3 border-t border-border pt-3">
        {onUpstreamStreamModeChange && (
          <UpstreamStreamModeField
            id="codex-upstream-stream-mode"
            value={upstreamStreamMode}
            onChange={onUpstreamStreamModeChange}
          />
        )}
        <LocalProxyRequestOverridesField
          headersJson={localProxyHeadersOverride}
          bodyJson={localProxyBodyOverride}
          onHeadersJsonChange={onLocalProxyHeadersOverrideChange}
          onBodyJsonChange={onLocalProxyBodyOverrideChange}
          help={t("providerForm.localProxyRequestOverridesHelp", {
            defaultValue: "作用于格式转换后发给上游的请求。",
          })}
        />
      </div>
    </>
  );

  // 模型映射 / 模型列表的行。
  const renderCatalogRows = () => (
    <div className="space-y-2">
      {/* 列头：md+ 显示 */}
      <div className="hidden grid-cols-[minmax(0,1fr)_minmax(0,1fr)_140px_minmax(0,1fr)_36px] gap-2 pe-1 ps-6 text-xs font-medium text-fg-2 md:grid">
        <span>
          {t("codexConfig.catalogColumnDisplay", {
            defaultValue: "菜单显示名",
          })}
        </span>
        <span>
          {t("codexConfig.catalogColumnModel", {
            defaultValue: "实际请求模型",
          })}
        </span>
        <span>
          {t("providerForm.tokenLimits.contextWindow", {
            defaultValue: "上下文窗口",
          })}
        </span>
        <span>
          {t("codexConfig.catalogColumnReasoning", {
            defaultValue: "思考等级",
          })}
        </span>
        <span />
      </div>

      <DndContext
        sensors={catalogDragSensors}
        modifiers={verticalOnly}
        collisionDetection={closestCenter}
        onDragEnd={handleCatalogDragEnd}
      >
        <SortableContext
          items={catalogRows.map((row) => row.rowId)}
          strategy={verticalListSortingStrategy}
        >
          <div className="space-y-2">
            {catalogRows.map((row, index) => (
              <SortableCatalogRow
                key={row.rowId}
                id={row.rowId}
                canDrag={catalogRows.length > 1}
              >
                <div className="grid grid-cols-1 gap-2 md:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_140px_minmax(0,1fr)_36px]">
                  <Input
                    value={row.displayName ?? ""}
                    onChange={(event) =>
                      handleUpdateCatalogRow(index, {
                        displayName: event.target.value,
                      })
                    }
                    placeholder={t(
                      "codexConfig.catalogDisplayNamePlaceholder",
                      {
                        defaultValue: "例如: DeepSeek V4.1 Flash",
                      },
                    )}
                    aria-label={t("codexConfig.catalogColumnDisplay", {
                      defaultValue: "菜单显示名",
                    })}
                  />
                  <div className="flex gap-1">
                    <Input
                      value={row.model}
                      onChange={(event) =>
                        handleUpdateCatalogRow(index, {
                          model: event.target.value,
                        })
                      }
                      {...typedModelId((id) =>
                        fillCatalogRowMetadata(row.rowId, id.trim()),
                      )}
                      placeholder={t("codexConfig.catalogModelPlaceholder", {
                        defaultValue: "例如: deepseek-flash",
                      })}
                      aria-label={t("codexConfig.catalogColumnModel", {
                        defaultValue: "实际请求模型",
                      })}
                      className="flex-1"
                    />
                    {fetchedModels.length > 0 && (
                      <ModelDropdown
                        models={fetchedModels}
                        onSelect={(id) =>
                          handleSelectFetchedCatalogModel(row.rowId, id)
                        }
                      />
                    )}
                  </div>
                  <TokenLimitInput
                    kind="context"
                    value={row.contextWindow}
                    onChange={(contextWindow) =>
                      handleUpdateCatalogRow(index, { contextWindow })
                    }
                  />
                  <ReasoningLevelsPicker
                    levels={row.reasoningLevels}
                    defaultLevel={row.defaultReasoningLevel}
                    onLevelsChange={(levels) =>
                      handleUpdateCatalogRow(index, {
                        reasoningLevels: levels,
                      })
                    }
                    onDefaultLevelChange={(level) =>
                      handleUpdateCatalogRow(index, {
                        defaultReasoningLevel: level,
                      })
                    }
                  />
                  <HoverTip
                    content={t("common.delete", { defaultValue: "删除" })}
                  >
                    <Button
                      aria-label={t("common.delete", { defaultValue: "删除" })}
                      type="button"
                      variant="ghost"
                      size="icon"
                      className="text-fg-2 hover:text-destructive"
                      onClick={() => handleRemoveCatalogRow(index)}
                    >
                      <Trash2 className="h-4 w-4" />
                    </Button>
                  </HoverTip>
                  {!isCopilotPreset &&
                    effectiveApiFormat === "openai_responses" && (
                      <div className="col-span-full flex flex-wrap items-center gap-x-5 gap-y-1 text-xs text-fg-2">
                        {CATALOG_TIERS.map((tier) =>
                          renderCatalogTierSelect(row, index, tier),
                        )}
                        {renderCatalogToolModeSelect(row, index)}
                        {renderCatalogSearchToolSelect(row, index)}
                      </div>
                    )}
                  <GptContextWindowHint
                    modelId={row.model}
                    contextWindow={row.contextWindow}
                    className="col-span-full px-1"
                  />
                </div>
              </SortableCatalogRow>
            ))}
          </div>
        </SortableContext>
      </DndContext>
    </div>
  );

  const oauthSections = (
    <>
      {isCopilotPreset && (
        <CopilotAuthSection
          mode="select"
          selectedAccountId={selectedGitHubAccountId}
          onAccountSelect={onGitHubAccountSelect}
          onManageAccounts={
            onManageAuthAccounts
              ? () => onManageAuthAccounts("github_copilot")
              : undefined
          }
        />
      )}

      {/* xAI OAuth 认证（Grok 订阅托管账号） */}
      {isXaiOauthPreset && (
        <XaiOAuthSection
          selectedAccountId={selectedXaiAccountId}
          onAccountSelect={onXaiAccountSelect}
        />
      )}
    </>
  );

  const apiKeySection = (
    <>
      {/* Codex API Key 输入框（托管 OAuth 预设与官方卡无需 Key） */}
      {!isCopilotPreset && !isXaiOauthPreset && category !== "official" && (
        <ApiKeySection
          id="codexApiKey"
          label="API Key"
          value={codexApiKey}
          onChange={onApiKeyChange}
          category={category}
          required={apiKeyRequired}
          error={errorFor?.("codexApiKey")}
          shouldShowLink={shouldShowApiKeyLink}
          websiteUrl={websiteUrl}
          isPartner={isPartner}
          partnerPromotionKey={partnerPromotionKey}
          placeholder={{
            official: t("providerForm.codexOfficialNoApiKey", {
              defaultValue: "官方供应商无需 API Key",
            }),
            thirdParty: t("providerForm.codexApiKeyAutoFill", {
              defaultValue: "输入 API Key，将自动填充到配置",
            }),
          }}
        />
      )}
    </>
  );

  const endpointSection = (
    <>
      {/* Codex Base URL 输入框（托管 OAuth 端点由 adapter 硬定向，不展示） */}
      {shouldShowSpeedTest && !isCopilotPreset && !isXaiOauthPreset && (
        <EndpointField
          id="codexBaseUrl"
          label={t("codexConfig.apiUrlLabel")}
          value={codexBaseUrl}
          onChange={onBaseUrlChange}
          placeholder={
            isGeminiNativeFormat
              ? "https://generativelanguage.googleapis.com"
              : t("providerForm.codexApiEndpointPlaceholder")
          }
          help={
            isGeminiNativeFormat
              ? t("providerForm.apiHintGeminiNative")
              : t("providerForm.codexApiHint")
          }
          error={errorFor?.("codexBaseUrl")}
          onManageClick={() => onEndpointModalToggle(true)}
        />
      )}
    </>
  );

  // 完整 URL 跟着地址框（托管 OAuth 端点由 adapter 硬定向，没有这个开关）。
  const showFullUrlToggle =
    shouldShowSpeedTest && !isCopilotPreset && !isXaiOauthPreset;
  const fullUrlToggle = (
    <FullUrlToggle
      checked={isFullUrl}
      onCheckedChange={onFullUrlChange}
      geminiNative={isGeminiNativeFormat}
      className="border-t border-border pt-3"
    />
  );

  const speedTestModal = (
    <>
      {/* 端点测速弹窗 - Codex */}
      {shouldShowSpeedTest && isEndpointModalOpen && (
        <EndpointSpeedTest
          appId={appId}
          providerId={providerId}
          value={codexBaseUrl}
          onChange={onBaseUrlChange}
          initialEndpoints={speedTestEndpoints}
          visible={isEndpointModalOpen}
          onClose={() => onEndpointModalToggle(false)}
          autoSelect={autoSelect}
          onAutoSelectChange={onAutoSelectChange}
          onCustomEndpointsChange={onCustomEndpointsChange}
          proxyUrl={proxyUrl}
        />
      )}
    </>
  );

  // 默认模型（`model`）不在列表里：没有哪一行是默认，提示并给出加入列表（排第一行）。
  const defaultModelNotInListNotice = isDefaultModelOutsideCatalog && (
    <p className="flex flex-wrap items-center gap-x-2 text-xs leading-relaxed text-fg-2">
      {t("codexConfig.defaultModelNotInList", {
        model: trimmedDefaultModel,
        defaultValue:
          "默认模型 {{model}} 不在列表里：Codex 默认仍请求它，但 /model 里没有这一项。",
      })}
      <Button
        type="button"
        variant="link"
        size="sm"
        className="h-auto p-0 text-xs"
        onClick={handleAddDefaultModelToCatalog}
      >
        {t("codexConfig.addToModelList", {
          defaultValue: "加入列表",
        })}
      </Button>
    </p>
  );

  // 模型列表每行的 Fast / Lite：不选（默认）就不写这个键，两个都默认关（模型列表里的模型
  // 不带速度档、不用 Lite）。只给原生 Responses：转换协议不认这些字段。
  const renderCatalogTierSelect = (
    row: CodexCatalogRow,
    index: number,
    tier: CatalogTier,
  ) => {
    const label =
      tier === "fast"
        ? t("codexConfig.catalogFastLabel", { defaultValue: "Fast" })
        : t("codexConfig.catalogLiteLabel", { defaultValue: "Lite" });
    const defaultLabel = t("codexConfig.tierDefaultOff", {
      defaultValue: "默认（关）",
    });
    const value = row[tier];
    return (
      <div key={tier} className="flex items-center gap-1.5">
        <div className="flex items-center gap-0.5">
          <span>{label}</span>
          <HelpTip title={label}>
            {tier === "fast"
              ? t("codexConfig.catalogFastHint", {
                  defaultValue:
                    "开启后这个模型在 Codex 里可以选 Fast 速度档，请求会带 service_tier=priority；官方 GPT 模型沿用官方的速度档。只有转发官方 ChatGPT 账号的中转（如 CPA）才认，会更快消耗额度；其他上游可能报错或按更高价计费。Codex 桌面版要登录 ChatGPT 才显示 Fast：在桌面版登录后，打开设置里的「非接管切换时保留官方登录」（或使用路由模式），请求仍发往这张卡；不登录时只有命令行版能用（/fast）。之前在官方卡下选过的 Fast 会立刻在这家生效。聚合模式下也生效。改完需要重启 Codex。",
                })
              : t("codexConfig.catalogLiteHint", {
                  defaultValue:
                    "开启后 Codex 用 Responses Lite 格式请求这个模型：工具定义放进输入、带上全部轮次的推理，用量按包含历史推理计算，不会因为重复估算推理而提前压缩上下文。只有转发官方 ChatGPT 账号的中转认这种格式；其他上游可能丢工具或报错，那就保持默认。改完需要重启 Codex。",
                })}
          </HelpTip>
        </div>
        <Select
          value={value === undefined ? TIER_DEFAULT : String(value)}
          onValueChange={(next) =>
            handleUpdateCatalogRow(index, {
              [tier]: next === TIER_DEFAULT ? undefined : next === "true",
            })
          }
        >
          <SelectTrigger
            aria-label={label}
            className="h-7 w-auto gap-1.5 px-2 text-xs"
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={TIER_DEFAULT}>{defaultLabel}</SelectItem>
            <SelectItem value="true">
              {t("codexConfig.tierEnabled", { defaultValue: "开启" })}
            </SelectItem>
            <SelectItem value="false">
              {t("codexConfig.tierDisabled", { defaultValue: "关闭" })}
            </SelectItem>
          </SelectContent>
        </Select>
      </div>
    );
  };

  // 模型列表每行的工具模式。xAI 登录的请求一律经路由，路由会去掉 xAI 不收的自定义工具，
  // Code Mode 靠的正是它，所以不显示。
  const renderCatalogToolModeSelect = (row: CodexCatalogRow, index: number) => {
    if (isXaiOauthPreset) return null;
    const label = t("codexConfig.catalogToolModeLabel", {
      defaultValue: "工具模式",
    });
    return (
      <div className="flex items-center gap-1.5">
        <div className="flex items-center gap-0.5">
          <span>{label}</span>
          <HelpTip title={label}>
            {t("codexConfig.catalogToolModeHint", {
              defaultValue:
                "MCP 工具太多、超过上游上限时选 Code Mode：只发少数几个工具，其余由模型写代码调用。上游不支持自定义工具时选直接调用。",
            })}
          </HelpTip>
        </div>
        <Select
          value={row.toolMode ?? TIER_DEFAULT}
          onValueChange={(next) =>
            handleUpdateCatalogRow(index, {
              toolMode:
                next === TIER_DEFAULT ? undefined : (next as CodexToolMode),
            })
          }
        >
          <SelectTrigger
            aria-label={label}
            className="h-7 w-auto gap-1.5 px-2 text-xs"
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={TIER_DEFAULT}>
              {t("codexConfig.toolModeDefault", { defaultValue: "默认" })}
            </SelectItem>
            <SelectItem value="direct">
              {t("codexConfig.toolModeDirect", { defaultValue: "直接调用" })}
            </SelectItem>
            <SelectItem value="code_mode_only">
              {t("codexConfig.toolModeCode", { defaultValue: "Code Mode" })}
            </SelectItem>
          </SelectContent>
        </Select>
      </div>
    );
  };

  // 模型列表每行的 MCP 工具按需加载（`supports_search_tool`）。不选跟全局默认策略走；
  // 开了之后 Codex 只把工具搜索工具发给模型，用到哪个 MCP 工具再按需取定义（#10608）。
  // 只给原生 Responses：转换协议不认这个字段（Gemini Native 转换层自己处理）。
  const renderCatalogSearchToolSelect = (
    row: CodexCatalogRow,
    index: number,
  ) => {
    if (isXaiOauthPreset) return null;
    const label = t("codexConfig.catalogSearchToolLabel", {
      defaultValue: "MCP 按需加载",
    });
    return (
      <div className="flex items-center gap-1.5">
        <div className="flex items-center gap-0.5">
          <span>{label}</span>
          <HelpTip title={label}>
            {t("codexConfig.catalogSearchToolHint", {
              defaultValue:
                "开启后 Codex 只把工具搜索工具发给模型，用到哪个 MCP 工具再按需取定义，首轮上下文会小很多。上游不支持 Tool Search（如部分第三方 Responses 网关）时保持默认或关闭。改完需要重启 Codex。",
            })}
          </HelpTip>
        </div>
        <Select
          value={
            row.searchTool === undefined
              ? TIER_DEFAULT
              : row.searchTool
                ? "true"
                : "false"
          }
          onValueChange={(next) =>
            handleUpdateCatalogRow(index, {
              searchTool: next === TIER_DEFAULT ? undefined : next === "true",
            })
          }
        >
          <SelectTrigger
            aria-label={label}
            className="h-7 w-auto gap-1.5 px-2 text-xs"
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={TIER_DEFAULT}>
              {t("codexConfig.toolModeDefault", { defaultValue: "默认" })}
            </SelectItem>
            <SelectItem value="true">
              {t("codexConfig.tierEnabled", { defaultValue: "开启" })}
            </SelectItem>
            <SelectItem value="false">
              {t("codexConfig.tierDisabled", { defaultValue: "关闭" })}
            </SelectItem>
          </SelectContent>
        </Select>
      </div>
    );
  };

  // 子代理推理强度下拉：第一项是不写这个键；值不在已知档位里时原样列出，
  // 免得手写的值被下拉吞掉。
  const renderEffortSelect = (
    value: string,
    onChange: (effort: string) => void,
    ariaLabel: string,
    inheritLabel: string,
    className: string,
  ) => (
    <Select
      value={value || EFFORT_INHERIT}
      onValueChange={(next) => onChange(next === EFFORT_INHERIT ? "" : next)}
    >
      <SelectTrigger aria-label={ariaLabel} className={className}>
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        <SelectItem value={EFFORT_INHERIT}>{inheritLabel}</SelectItem>
        {value &&
          !(CODEX_REASONING_LEVELS as readonly string[]).includes(value) && (
            <SelectItem value={value}>{value}</SelectItem>
          )}
        {CODEX_REASONING_LEVELS.map((level) => (
          <SelectItem key={level} value={level}>
            {level}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );

  // 默认模型 —— config.toml 顶层 model，Codex 启动时默认请求的模型。实时写回 TOML；留空则删行。
  // 有模型列表时第一行就是它，不显示这个框（Grok Build 没有列表，一直显示）；列表为空时
  // 两种布局都显示，聚合模式下发布的就是它。默认模型是虚拟项、不在列表里时也要显示，
  // 否则用户没有把默认模型切回具体模型的入口。
  const defaultModelField = category !== "official" &&
    onModelChange &&
    (!firstRowIsDefault ||
      catalogRows.length === 0 ||
      stripClaudeOneMMarker(trimmedDefaultModel) === COPILOT_AUTO_MODEL_ID) && (
      <div className="space-y-1.5">
        {labelWithHelp(
          t("codexConfig.defaultModelLabel", { defaultValue: "默认模型" }),
          isGrokBuild
            ? t("grokBuild.defaultModelHint", {
                defaultValue: "Grok Build 默认请求的模型，随时可改。",
              })
            : t("codexConfig.defaultModelHint", {
                defaultValue:
                  "Codex 默认请求的模型。添加模型列表后，列表第一行就是默认模型。",
              }),
          "codexDefaultModel",
        )}
        <div className="flex gap-1">
          <Input
            id="codexDefaultModel"
            value={codexModel}
            onChange={(event) => onModelChange(event.target.value)}
            placeholder={
              isGrokBuild
                ? t("grokBuild.defaultModelPlaceholder", {
                    defaultValue: "例如: grok-4.7",
                  })
                : t("codexConfig.defaultModelPlaceholder", {
                    defaultValue: "例如: gpt-6.2-sol",
                  })
            }
            className="flex-1"
          />
          {/* 有模型列表时用列表上的「获取模型列表」，这里不再放一个。 */}
          {!canEditCatalog && (
            <HoverTip content={t("providerForm.fetchModels")}>
              <Button
                aria-label={t("providerForm.fetchModels")}
                type="button"
                variant="outline"
                size="icon"
                onClick={handleFetchModels}
                disabled={isFetchingModels}
                className="shrink-0"
              >
                {isFetchingModels ? (
                  <Loader2 className="h-4 w-4 animate-spin" />
                ) : (
                  <Download className="h-4 w-4" />
                )}
              </Button>
            </HoverTip>
          )}
          {defaultModelSuggestions.length > 0 && (
            <ModelDropdown
              models={defaultModelSuggestions}
              onSelect={(id) => onModelChange(id)}
            />
          )}
        </div>
      </div>
    );

  if (variant === "stack") {
    const showFormatFields = shouldShowSpeedTest && !isXaiOauthPreset;
    const showReasoning = isChatFormat && canEditReasoning;
    return (
      <>
        {oauthSections}
        {showFormatFields && upstreamFormatSelect}
        {apiKeySection}
        {showFormatFields && isAnthropicFormat && anthropicAuthFieldSelect}
        {endpointSection}

        {canEditCatalog && (
          <div className="space-y-3">
            <div className="space-y-1">
              <div className="flex items-center justify-between gap-3">
                <div className="flex items-center gap-0.5">
                  <FormLabel>
                    {t("codexConfig.modelListTitle", {
                      defaultValue: "模型列表",
                    })}
                  </FormLabel>
                  <HelpTip
                    title={t("codexConfig.modelListTitle", {
                      defaultValue: "模型列表",
                    })}
                  >
                    {t("codexConfig.stackModelDefaultHelp", {
                      defaultValue:
                        "这些模型会出现在 Codex 的 /model 里，选中后请求直达这家。第一行是默认模型：这家被设为默认时，Codex 默认用它。",
                    })}
                  </HelpTip>
                </div>
                {renderCatalogActionButtons(
                  handleAddCatalogRow,
                  t("codexConfig.addCatalogModel", {
                    defaultValue: "手动添加",
                  }),
                )}
              </div>
              <p className="text-xs leading-relaxed text-fg-2">
                {t("codexConfig.modelListHint", {
                  defaultValue: "修改后需要重启 Codex。",
                })}
              </p>
            </div>
            {defaultModelNotInListNotice}
            {catalogRows.length > 0 ? (
              renderCatalogRows()
            ) : (
              <p className="text-xs leading-relaxed text-fg-2">
                {t("codexConfig.modelListEmpty", {
                  defaultValue: "未配置模型：聚合模式下只发布下面的默认模型。",
                })}
              </p>
            )}
          </div>
        )}
        {defaultModelField}

        <Collapsible
          open={stackAdvancedExpanded}
          onOpenChange={setStackAdvancedExpanded}
          className="rounded-lg border border-border p-4"
        >
          <CollapsibleTrigger asChild>
            <Button
              type="button"
              variant={null}
              size="sm"
              className="h-8 w-full justify-start gap-1.5 px-0 text-sm font-medium text-fg-1 hover:opacity-70 active:scale-100"
            >
              {stackAdvancedExpanded ? (
                <ChevronDown className="h-4 w-4" />
              ) : (
                <ChevronRight className="h-4 w-4" />
              )}
              {t("providerForm.advancedOptionsToggle", {
                defaultValue: "高级选项",
              })}
            </Button>
          </CollapsibleTrigger>
          <CollapsibleContent className="space-y-3 pt-3">
            {showFullUrlToggle && (
              <FullUrlToggle
                checked={isFullUrl}
                onCheckedChange={onFullUrlChange}
                geminiNative={isGeminiNativeFormat}
              />
            )}
            {showFormatFields &&
              isAnthropicFormat &&
              impersonateClaudeCodeToggle}
            {showFormatFields && isAnthropicFormat && maxOutputTokensField}
            {showReasoning && (
              <div
                className={cn(
                  "space-y-3",
                  showFormatFields &&
                    isAnthropicFormat &&
                    "border-t border-border pt-3",
                )}
              >
                {reasoningFields}
              </div>
            )}
            <div
              className={cn(
                "space-y-3",
                (showFullUrlToggle ||
                  (showFormatFields && isAnthropicFormat) ||
                  showReasoning) &&
                  "border-t border-border pt-3",
              )}
            >
              <ProviderProxyField
                id="codex-provider-proxy-url"
                value={proxyUrl}
                onChange={onProxyUrlChange}
              />
              {userAgentAndOverrides}
            </div>
          </CollapsibleContent>
        </Collapsible>

        {speedTestModal}
      </>
    );
  }

  return (
    <>
      {oauthSections}
      {apiKeySection}
      {endpointSection}

      {/* 模型列表 —— 生成 Codex 的模型目录（model_catalog_json）：/model 菜单列哪些模型，
          各自的窗口和思考等级。留空不生成。第一行是默认模型，子代理也从这里选。 */}
      {firstRowIsDefault && (
        <div className="space-y-3">
          <div className="space-y-1">
            <div className="flex items-center justify-between gap-3">
              <div className="flex items-center gap-0.5">
                <FormLabel>
                  {t("codexConfig.modelListTitle", {
                    defaultValue: "模型列表",
                  })}
                </FormLabel>
                <HelpTip
                  title={t("codexConfig.modelListTitle", {
                    defaultValue: "模型列表",
                  })}
                >
                  {t("codexConfig.modelListDefaultHelp", {
                    defaultValue:
                      "这些模型会出现在 Codex 的 /model 里，第一行是默认模型。名字是官方 GPT 模型的行按官方条目生成，行里的显示名、窗口和思考等级不生效。",
                  })}
                </HelpTip>
              </div>
              {renderCatalogActionButtons(
                handleAddCatalogRow,
                t("codexConfig.addCatalogModel", {
                  defaultValue: "手动添加",
                }),
              )}
            </div>
            <p className="text-xs leading-relaxed text-fg-2">
              {t("codexConfig.modelListHint", {
                defaultValue: "修改后需要重启 Codex。",
              })}
            </p>
          </div>

          {probeRemoteCatalog && (
            <div className="flex items-center justify-between gap-3">
              <div className="space-y-1">
                <FormLabel htmlFor="codexRemoteCatalog">
                  {t("codexConfig.useRemoteCatalogUrlLabel", {
                    defaultValue: "直连时由 Codex 自动更新模型列表",
                  })}
                </FormLabel>
                {(useRemoteCatalogUrl || !remoteCatalogNotice) && (
                  <p className="text-xs leading-relaxed text-fg-2">
                    {t("codexConfig.useRemoteCatalogUrlHint", {
                      defaultValue: "打开后，下方列表只用于路由和聚合。",
                    })}
                  </p>
                )}
                {remoteCatalogNotice && (
                  <p
                    role="status"
                    className="text-xs leading-relaxed text-fg-2"
                  >
                    {t(remoteCatalogNotice.key, {
                      defaultValue: remoteCatalogNotice.defaultValue,
                    })}
                  </p>
                )}
              </div>
              <Switch
                id="codexRemoteCatalog"
                checked={useRemoteCatalogUrl}
                disabled={remoteCatalogBlocked}
                onCheckedChange={(enabled) => {
                  if (!enabled) {
                    onUseRemoteCatalogUrlChange?.(false);
                    return;
                  }
                  void runRemoteCatalogProbe(probeInputs, () =>
                    onUseRemoteCatalogUrlChange?.(true),
                  );
                }}
              />
            </div>
          )}

          {defaultModelNotInListNotice}
          {catalogRows.length > 0 && renderCatalogRows()}
        </div>
      )}

      {/* 默认模型：列表为空（或没有列表）时才显示 */}
      {defaultModelField}

      {/* 子代理 —— config.toml 的 [agents] default_subagent_model / default_subagent_reasoning_effort。
          留空删键，子代理跟随主模型；聚合模式下不写进 live（改用聚合设置）。 */}
      {category !== "official" && onSubagentModelChange && (
        <div className="space-y-1.5">
          {labelWithHelp(
            t("codexConfig.subagentModelLabel", {
              defaultValue: "子代理模型",
            }),
            t("codexConfig.subagentModelHint", {
              defaultValue:
                "Codex 派出的子代理默认用的模型和推理强度。留空时沿用主代理的；只填模型时用该模型自己的默认强度。聚合模式下不生效，改用聚合页签「聚合设置」里的子代理模型。",
            }),
            "codexSubagentModel",
          )}
          <div className="flex gap-1">
            <Input
              id="codexSubagentModel"
              value={subagentModel}
              onChange={(event) => onSubagentModelChange(event.target.value)}
              placeholder={t("codexConfig.subagentModelPlaceholder", {
                defaultValue: "留空则跟随主模型",
              })}
              className="flex-1"
            />
            {defaultModelSuggestions.length > 0 && (
              <ModelDropdown
                models={defaultModelSuggestions}
                onSelect={(id) => onSubagentModelChange(id)}
              />
            )}
            {onSubagentReasoningEffortChange &&
              renderEffortSelect(
                subagentReasoningEffort,
                onSubagentReasoningEffortChange,
                t("codexConfig.subagentReasoningEffortLabel", {
                  defaultValue: "子代理推理强度",
                }),
                t("codexConfig.subagentReasoningEffortDefault", {
                  defaultValue: "默认强度",
                }),
                "w-36 shrink-0",
              )}
          </div>
          {isSubagentModelOutsideCatalog && (
            <p className="flex flex-wrap items-center gap-x-2 text-xs leading-relaxed text-fg-2">
              {t("codexConfig.subagentModelNotInCatalog", {
                defaultValue:
                  "该模型不在模型列表中：Codex 拿不到它的上下文窗口；经路由转成 Chat / Anthropic 协议时会被换成默认模型。",
              })}
              {onCatalogModelsChange && (
                <Button
                  type="button"
                  variant="link"
                  size="sm"
                  className="h-auto p-0 text-xs"
                  onClick={handleAddSubagentModelToCatalog}
                >
                  {t("codexConfig.addToModelList", {
                    defaultValue: "加入列表",
                  })}
                </Button>
              )}
            </p>
          )}
        </div>
      )}

      {/* 子代理并发上限 —— config.toml 的 [agents] max_threads，Codex 的全局设置（官方供应商也显示），
          保存时写进 live。留空删键，回到 Codex 默认值。 */}
      {onAgentMaxThreadsChange && (
        <div className="space-y-1.5">
          {labelWithHelp(
            t("codexConfig.agentMaxThreadsLabel", {
              defaultValue: "子代理并发上限",
            }),
            t("codexConfig.agentMaxThreadsHint", {
              defaultValue:
                "一个 Codex 会话里最多同时开多少个子代理（不含主代理），切换供应商时保持不变。留空用 Codex 默认值（经典子 agent 工具 6 个，新版工具 3 个），最小为 1，不支持不限。新对话生效。",
            }),
            "codexAgentMaxThreads",
          )}
          <Input
            id="codexAgentMaxThreads"
            value={agentMaxThreads}
            inputMode="numeric"
            onChange={(event) => onAgentMaxThreadsChange(event.target.value)}
            placeholder={t("codexConfig.agentMaxThreadsPlaceholder", {
              defaultValue: "留空则用 Codex 默认值",
            })}
          />
          {multiAgentV2Total !== undefined && (
            <p className="text-xs leading-relaxed text-fg-2">
              {t("codexConfig.agentMaxThreadsV2Override", {
                total: multiAgentV2Total,
                defaultValue:
                  "config.toml 的 [features.multi_agent_v2] 写了总数 {{total}}（含主代理），使用新版子 agent 工具时以它为准。",
              })}
            </p>
          )}
        </div>
      )}

      {/* 自动审批 —— 写进模型目录每一行的 auto_review_model_override，Codex 按主模型那一行
          选审批模型。只能选列表里的模型；聚合模式下不生效，改用聚合设置。 */}
      {category !== "official" && onAutoReviewModelChange && (
        <div className="space-y-1.5">
          {labelWithHelp(
            t("codexConfig.autoReviewModelLabel", {
              defaultValue: "自动审批模型",
            }),
            t("codexConfig.autoReviewModelHint", {
              defaultValue:
                "Codex 开了自动审批（Approve for me）时，判断操作能不能放行用的模型。审批请求和主对话发给同一家，所以只能选这张卡模型列表里的。聚合模式下不生效，改用聚合页签「聚合设置」里的自动审批模型。改完需要重启 Codex。",
            }),
            "codexAutoReviewModel",
          )}
          <Select
            value={autoReviewSelectValue}
            onValueChange={(next) => {
              // 表单里的 Radix Select 带一个隐藏的原生 select：编辑页加载时列表和已存的值同时
              // 到达，值先于选项注册，它会回报一次空串。选项都不是空值，空串只能是这个，忽略。
              if (!next) return;
              onAutoReviewModelChange(next === AUTO_REVIEW_DEFAULT ? "" : next);
            }}
            disabled={autoReviewChoices.length === 0}
          >
            <SelectTrigger
              id="codexAutoReviewModel"
              aria-label={t("codexConfig.autoReviewModelLabel", {
                defaultValue: "自动审批模型",
              })}
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={AUTO_REVIEW_DEFAULT}>
                {autoReviewDefaultIsCodex
                  ? t("codexConfig.autoReviewModelCodexDefault", {
                      defaultValue: "Codex 默认（codex-auto-review）",
                    })
                  : t("codexConfig.autoReviewModelMainDefault", {
                      defaultValue: "主模型自己审批（默认）",
                    })}
              </SelectItem>
              {autoReviewChoices.map((choice) => (
                <SelectItem key={choice.model} value={choice.model}>
                  {choice.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          {autoReviewChoices.length === 0 && (
            <p className="text-xs leading-relaxed text-fg-2">
              {t("codexConfig.autoReviewModelNoList", {
                defaultValue:
                  "没有模型列表时用官方的 codex-auto-review 审批，中转不支持就会报 404。先在上面添加模型才能选。",
              })}
            </p>
          )}
        </div>
      )}

      {/* 高级选项 —— 上游格式/思考能力/自定义 UA；预设供应商通常无需展开 */}
      {category !== "official" && (
        <Collapsible
          open={advancedExpanded}
          onOpenChange={setAdvancedExpanded}
          className="rounded-lg border border-border p-4"
        >
          <CollapsibleTrigger asChild>
            <Button
              type="button"
              variant={null}
              size="sm"
              className="h-8 w-full justify-start gap-1.5 px-0 text-sm font-medium text-fg-1 hover:opacity-70 active:scale-100"
            >
              {advancedExpanded ? (
                <ChevronDown className="h-4 w-4" />
              ) : (
                <ChevronRight className="h-4 w-4" />
              )}
              {t("providerForm.advancedOptionsToggle", {
                defaultValue: "高级选项",
              })}
            </Button>
          </CollapsibleTrigger>
          <CollapsibleContent className="space-y-3 pt-3">
            {/* Copilot supports automatic capability routing or an explicit protocol;
                other providers retain their existing format controls. */}
            {(shouldShowSpeedTest || isCopilotPreset) && !isXaiOauthPreset && (
              <div className="space-y-3">
                {upstreamFormatSelect}
                {isAnthropicFormat && anthropicAuthFieldSelect}
                {isAnthropicFormat && impersonateClaudeCodeToggle}
                {isAnthropicFormat && maxOutputTokensField}
                {showFullUrlToggle && fullUrlToggle}
              </div>
            )}

            {isChatFormat && canEditReasoning && (
              <div
                className={cn(
                  "space-y-3",
                  shouldShowSpeedTest && "border-t border-border pt-3",
                )}
              >
                {reasoningFields}
              </div>
            )}

            <div
              className={cn(
                "space-y-3",
                (shouldShowSpeedTest ||
                  isCopilotPreset ||
                  (isChatFormat && canEditReasoning)) &&
                  "border-t border-border pt-3",
              )}
            >
              <ProviderProxyField
                id="codex-provider-proxy-url"
                value={proxyUrl}
                onChange={onProxyUrlChange}
              />
              {userAgentAndOverrides}
            </div>
          </CollapsibleContent>
        </Collapsible>
      )}

      {speedTestModal}
    </>
  );
}
