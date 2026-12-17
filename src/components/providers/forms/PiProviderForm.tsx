import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import {
  ChevronDown,
  ChevronRight,
  GripVertical,
  Plus,
  Trash2,
} from "lucide-react";
import {
  DndContext,
  KeyboardSensor,
  PointerSensor,
  closestCenter,
  useSensor,
  useSensors,
  type DragEndEvent,
  type DraggableAttributes,
  type DraggableSyntheticListeners,
  type Modifier,
} from "@dnd-kit/core";
import {
  SortableContext,
  sortableKeyboardCoordinates,
  useSortable,
  verticalListSortingStrategy,
} from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import { useForm } from "react-hook-form";
import { zodResolver } from "@hookform/resolvers/zod";
import { toast } from "@/lib/toast";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import {
  Form,
  FormField,
  FormItem,
  FormLabel,
  FormMessage,
} from "@/components/ui/form";
import { ImeSafeInput } from "@/components/ui/ime-safe-input";
import { Label } from "@/components/ui/label";
import { HelpTip } from "@/components/ui/help-tip";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import {
  Popover,
  PopoverAnchor,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { Switch } from "@/components/ui/switch";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import type { ProviderFormProps, ProviderFormValues } from "./ProviderForm";
import { ProviderProxyField } from "./ProviderProxyField";
import { withProviderProxy } from "@/lib/proxyUrl";
import JsonEditor from "@/components/JsonEditor";
import { BasicFormFields, REQUIRED_LABEL } from "./BasicFormFields";
import { ProviderPresetSelector } from "./ProviderPresetSelector";
import { useProvidersQuery } from "@/lib/query/queries";
import { cn } from "@/lib/utils";
import {
  FetchedModelPicker,
  type FetchedModelSelection,
} from "./FetchedModelPicker";
import { RequestHeadersEditor } from "./RequestHeadersEditor";
import { StructuredOptionsEditor } from "./StructuredOptionsEditor";
import {
  ApiKeySection,
  EndpointField,
  FieldError,
  fieldErrorProps,
  GptContextWindowHint,
  ModelDropdown,
  NativeConfigEditor,
  NoModels,
  ProviderKeyField,
  TokenLimitInput,
} from "./shared";
import {
  apiKeyIssues,
  modelIssues,
  NAME_FIELD,
  nameIssues,
  providerKeyIssues,
  urlIssues,
  type FormIssue,
} from "./helpers/formIssues";
import { useFormIssues } from "./hooks";
import {
  findRequestHeaderValue,
  normalizeRequestHeaders,
} from "./helpers/requestHeaders";
import { normalizeProviderKey } from "./helpers/providerKey";
import {
  yamlNodeFromText,
  yamlNodeToText,
  type YamlNodeError,
} from "./helpers/yamlNode";
import {
  OMP_API_FORMATS,
  ompProviderPresets,
  type OmpProviderPreset,
} from "@/config/ompProviderPresets";
import {
  STEPCODE_API_FORMATS,
  STEPCODE_OFFICIAL_AUTH_PROVIDER,
  stepcodeProviderPresets,
} from "@/config/stepcodeProviderPresets";
import { resolveManagedAccountId } from "@/lib/authBinding";
import {
  OfficialAccountAddForm,
  OfficialAccountManagedInfo,
  useOfficialAccountAddStep,
} from "./shared";
import {
  buildPiProviderMeta,
  reorderPiModels,
  syncPiNativeDefaultAfterSave,
} from "./helpers/piModels";
import {
  piProviderPresets,
  type PiApiFormat,
  type PiProviderPreset,
} from "@/config/piProviderPresets";
import {
  isPiThinkingLevelMap,
  PI_THINKING_LEVELS,
  type PiThinkingLevel,
  type PiThinkingLevelMap,
} from "@/config/piThinkingProfiles";
import {
  fetchModelsForConfig,
  showFetchModelsError,
  type FetchedModel,
} from "@/lib/api/model-fetch";
import { useDarkMode } from "@/hooks/useDarkMode";
import { useLatestRef } from "@/hooks/useLatestRef";
import { useModelMetadataFill } from "@/hooks/useModelMetadataFill";
import type { KnownModelMetadata } from "@/lib/modelMetadata";
import { piPresetModelSources } from "@/config/presetModelMetadata";
import {
  metadataFilledAnything,
  type PiProviderProtocol,
  piPresetThinkingFor,
  piSendsReasoningEffort,
  piThinkingLevelMapFromEfforts,
} from "./modelMetadataFill";
import { piKeys, usePiCurrentState } from "@/lib/query/pi";
import { providerSchema, type ProviderFormData } from "@/lib/schemas/provider";
import type { ProviderCategory } from "@/types";
import { translatePiProviderMutationError } from "@/utils/errorUtils";

const PI_API_FORMATS = [
  { value: "openai-completions", label: "OpenAI Chat Completions" },
  { value: "openai-responses", label: "OpenAI Responses" },
  { value: "anthropic-messages", label: "Anthropic Messages" },
  { value: "google-generative-ai", label: "Google Generative AI" },
  { value: "bedrock-converse-stream", label: "Amazon Bedrock" },
  { value: "mistral-conversations", label: "Mistral" },
] as const satisfies ReadonlyArray<{ value: PiApiFormat; label: string }>;

const ROOT_CONTROLLED_KEYS = new Set([
  "name",
  "baseUrl",
  "api",
  "apiKey",
  "headers",
  "compat",
  "models",
]);
const OMP_ROOT_CONTROLLED_KEYS = new Set(
  [...ROOT_CONTROLLED_KEYS].filter((key) => key !== "name"),
);
// omp 的 `discovery.type`（docs/models.md）：运行时从端点拉模型列表，可以不写 models。
// proxy 每个模型自己判断接口格式，其余类型要求供应商级 api（后端校验）。
// 值里有点号，不能直接当 i18n key，所以另配一个 key。
const OMP_DISCOVERY_TYPES: ReadonlyArray<{ value: string; labelKey: string }> =
  [
    { value: "openai-models-list", labelKey: "openaiModelsList" },
    { value: "proxy", labelKey: "proxy" },
    { value: "ollama", labelKey: "ollama" },
    { value: "llama.cpp", labelKey: "llamaCpp" },
    { value: "lm-studio", labelKey: "lmStudio" },
    { value: "litellm", labelKey: "litellm" },
    { value: "apple-foundation-models", labelKey: "appleFoundationModels" },
  ];
const OMP_DISCOVERY_OFF = "__off__";
const MODEL_CONTROLLED_KEYS = new Set([
  "id",
  "name",
  "reasoning",
  "input",
  "contextWindow",
  "maxTokens",
  "thinkingLevelMap",
]);

interface PiModelDraft {
  key: string;
  id: string;
  name: string;
  hasName: boolean;
  reasoning: boolean;
  hasReasoning: boolean;
  input: unknown;
  hasInput: boolean;
  contextWindow: string;
  hasContextWindow: boolean;
  maxTokens: string;
  hasMaxTokens: boolean;
  thinkingLevelMap: unknown;
  hasThinkingLevelMap: boolean;
  passthrough: Record<string, unknown>;
}

const OMP_SECTION = "providers";
const CONFIG_FIELD = "pi-settings-config";

function objectWithout(
  value: Record<string, unknown>,
  denied: Set<string>,
): Record<string, unknown> {
  return Object.fromEntries(
    Object.entries(value).filter(([key]) => !denied.has(key)),
  );
}

function asObject(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function parseJsonObject(value: string): Record<string, unknown> | null {
  try {
    const parsed: unknown = JSON.parse(value);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

function optionalText(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function optionalNumberText(value: unknown): string {
  return typeof value === "number" && Number.isFinite(value)
    ? String(value)
    : "";
}

function hasOwn(value: Record<string, unknown>, key: string): boolean {
  return Object.prototype.hasOwnProperty.call(value, key);
}

function jsonValuesEqual(left: unknown, right: unknown): boolean {
  if (Object.is(left, right)) return true;
  if (Array.isArray(left) && Array.isArray(right)) {
    return (
      left.length === right.length &&
      left.every((value, index) => jsonValuesEqual(value, right[index]))
    );
  }
  if (
    left &&
    right &&
    typeof left === "object" &&
    typeof right === "object" &&
    !Array.isArray(left) &&
    !Array.isArray(right)
  ) {
    const leftObject = left as Record<string, unknown>;
    const rightObject = right as Record<string, unknown>;
    const leftKeys = Object.keys(leftObject);
    const rightKeys = Object.keys(rightObject);
    return (
      leftKeys.length === rightKeys.length &&
      leftKeys.every(
        (key) =>
          hasOwn(rightObject, key) &&
          jsonValuesEqual(leftObject[key], rightObject[key]),
      )
    );
  }
  return false;
}

function stringRecord(value: Record<string, unknown>): Record<string, string> {
  return Object.fromEntries(
    Object.entries(value).filter(
      (entry): entry is [string, string] => typeof entry[1] === "string",
    ),
  );
}

function isPositiveNumber(value: string): boolean {
  const parsed = Number(value);
  return value.trim() !== "" && Number.isFinite(parsed) && parsed > 0;
}

function supportsImageInput(value: unknown): boolean {
  return Array.isArray(value) && value.includes("image");
}

function withImageInput(value: unknown, enabled: boolean): string[] {
  const additionalInputTypes = Array.isArray(value)
    ? value.filter(
        (item): item is string =>
          typeof item === "string" && item !== "text" && item !== "image",
      )
    : [];
  return [
    "text",
    ...(enabled ? ["image"] : []),
    ...new Set(additionalInputTypes),
  ];
}

function modelDraft(
  value: unknown,
  options: {
    key?: string;
  } = {},
): PiModelDraft {
  const model = asObject(value);
  return {
    key: options.key ?? crypto.randomUUID(),
    id: optionalText(model.id),
    name: optionalText(model.name),
    hasName: hasOwn(model, "name"),
    reasoning: model.reasoning === true,
    hasReasoning: hasOwn(model, "reasoning"),
    input: Array.isArray(model.input) ? model.input : ["text"],
    hasInput: hasOwn(model, "input"),
    contextWindow: optionalNumberText(model.contextWindow),
    hasContextWindow: hasOwn(model, "contextWindow"),
    maxTokens: optionalNumberText(model.maxTokens),
    hasMaxTokens: hasOwn(model, "maxTokens"),
    thinkingLevelMap: model.thinkingLevelMap,
    hasThinkingLevelMap: hasOwn(model, "thinkingLevelMap"),
    passthrough: objectWithout(model, MODEL_CONTROLLED_KEYS),
  };
}

/** 这一行实际使用的协议：模型级的 `api`、`baseUrl`、`compat` 覆盖供应商级。 */
function piModelProtocol(
  model: PiModelDraft,
  provider: PiProviderProtocol,
): PiProviderProtocol {
  const { passthrough } = model;
  return {
    ...provider,
    api: optionalText(passthrough.api) || provider.api,
    baseUrl: optionalText(passthrough.baseUrl) || provider.baseUrl,
    compat: { ...provider.compat, ...asObject(passthrough.compat) },
  };
}

/**
 * 选中拉取到的模型后补上已知参数：数字只补空的，推理和图片输入只往「支持」补。
 * `thinkingLevelMap` 只在模型还没有映射且支持推理时补：同地址 Pi 预设核对过的
 * 映射优先，但只在协议相同、且预设依赖的 compat 不与用户已写的值冲突时采用，
 * 缺的 compat 一并补进模型；否则仅当 Pi 会把档位原样作为 `reasoning_effort` 发出
 * 时，按 Pi 官方规则从 effort 档位生成。
 */
function fillPiModelDraft(
  model: PiModelDraft,
  metadata: KnownModelMetadata,
  provider: PiProviderProtocol,
  allowPiThinking = true,
): PiModelDraft {
  const next = { ...model };
  if (!model.contextWindow.trim() && metadata.contextWindow) {
    next.contextWindow = String(metadata.contextWindow);
    next.hasContextWindow = true;
  }
  if (!model.maxTokens.trim() && metadata.maxOutputTokens) {
    next.maxTokens = String(metadata.maxOutputTokens);
    next.hasMaxTokens = true;
  }
  if (metadata.reasoning === true && !model.reasoning) {
    next.reasoning = true;
    next.hasReasoning = true;
  }
  if (
    metadata.inputModalities?.includes("image") &&
    !supportsImageInput(model.input)
  ) {
    next.input = withImageInput(model.input, true);
    next.hasInput = true;
  }
  if (allowPiThinking && !model.hasThinkingLevelMap && next.reasoning) {
    const effective = piModelProtocol(model, provider);
    const preset = piPresetThinkingFor(metadata.piThinking, effective);
    const map =
      preset?.map ??
      (piSendsReasoningEffort(effective)
        ? piThinkingLevelMapFromEfforts(metadata.reasoningEfforts)
        : undefined);
    if (map) {
      next.thinkingLevelMap = map;
      next.hasThinkingLevelMap = true;
      if (preset && Object.keys(preset.missingCompat).length > 0) {
        next.passthrough = {
          ...model.passthrough,
          compat: {
            ...asObject(model.passthrough.compat),
            ...preset.missingCompat,
          },
        };
      }
    }
  }
  return next;
}

function newModel(): PiModelDraft {
  return {
    key: crypto.randomUUID(),
    id: "",
    name: "",
    hasName: true,
    reasoning: false,
    hasReasoning: true,
    input: ["text"],
    hasInput: true,
    contextWindow: "",
    hasContextWindow: true,
    maxTokens: "",
    hasMaxTokens: true,
    thinkingLevelMap: undefined,
    hasThinkingLevelMap: false,
    passthrough: {},
  };
}

type PiThinkingLevelMode = "default" | "unsupported" | "value";

function thinkingLevelMode(
  map: PiThinkingLevelMap,
  level: PiThinkingLevel,
): PiThinkingLevelMode {
  if (!hasOwn(map, level)) return "default";
  return map[level] === null ? "unsupported" : "value";
}

function piModelPreview(model: PiModelDraft): Record<string, unknown> {
  const displayName = model.name.trim();
  const previewNumber = (value: string): number | string | undefined => {
    if (!value.trim()) return undefined;
    const parsed = Number(value);
    return Number.isFinite(parsed) && parsed > 0 ? parsed : value;
  };
  const contextWindow = previewNumber(model.contextWindow);
  const maxTokens = previewNumber(model.maxTokens);

  return {
    ...model.passthrough,
    id: model.id,
    ...(model.hasName ? { name: displayName } : {}),
    ...(model.hasReasoning ? { reasoning: model.reasoning } : {}),
    ...(model.hasInput
      ? { input: withImageInput(model.input, supportsImageInput(model.input)) }
      : {}),
    ...(model.hasContextWindow && contextWindow !== undefined
      ? { contextWindow }
      : {}),
    ...(model.hasMaxTokens && maxTokens !== undefined ? { maxTokens } : {}),
    ...(model.hasThinkingLevelMap
      ? { thinkingLevelMap: model.thinkingLevelMap }
      : {}),
  };
}

function buildPiSettingsConfig({
  passthrough,
  nativeName,
  baseUrl,
  api,
  includeApi,
  apiKey,
  headers,
  compat,
  includeCompat,
  models,
  includeModels,
}: {
  passthrough: Record<string, unknown>;
  nativeName?: string;
  baseUrl: string;
  api: string;
  includeApi: boolean;
  apiKey: string;
  headers: Record<string, string>;
  compat: Record<string, unknown>;
  includeCompat: boolean;
  models: Record<string, unknown>[];
  includeModels: boolean;
}): Record<string, unknown> {
  return {
    ...passthrough,
    ...(nativeName !== undefined ? { name: nativeName } : {}),
    ...(baseUrl.trim() ? { baseUrl: baseUrl.trim() } : {}),
    ...(includeApi && api.trim() ? { api: api.trim() } : {}),
    ...(apiKey ? { apiKey } : {}),
    ...(Object.keys(headers).length > 0 ? { headers } : {}),
    ...(includeCompat ? { compat } : {}),
    ...(includeModels ? { models } : {}),
  };
}

export function PiProviderForm({
  appId,
  providerId,
  submitLabel,
  onSubmit,
  onCancel,
  onManageAuthAccounts,
  onAccountLoginChange,
  onSubmittingChange,
  initialData,
  showButtons = true,
}: ProviderFormProps) {
  const { t } = useTranslation();
  const isOmp = appId === "omp";
  const isStepCode = appId === "stepcode";
  const rootControlledKeys = isOmp
    ? OMP_ROOT_CONTROLLED_KEYS
    : ROOT_CONTROLLED_KEYS;
  const presets = isOmp
    ? ompProviderPresets
    : isStepCode
      ? stepcodeProviderPresets
      : piProviderPresets;
  const modelPreview = (model: PiModelDraft) => {
    const value = piModelPreview(model);
    if (isOmp) delete value.thinkingLevelMap;
    return value;
  };
  const isDarkMode = useDarkMode();
  // Opt-in on purpose: it rewrites Pi's own settings.json, so it only turns on
  // when the saved provider already carries an explicit `true` (and never for omp).
  const [piDefaultModelSync, setPiDefaultModelSync] = useState(
    () => !isOmp && initialData?.meta?.piDefaultModelSync === true,
  );
  const initialConfig = useMemo(
    () => asObject(initialData?.settingsConfig),
    [initialData?.settingsConfig],
  );
  const isEdit = Boolean(initialData);
  const queryClient = useQueryClient();
  const { data: piCurrentState, isLoading: isPiCurrentStateLoading } =
    usePiCurrentState(
      isEdit || isStepCode,
      isStepCode ? "stepcode" : isOmp ? "omp" : "pi",
    );
  const isProviderKeyLockStateLoading =
    isEdit && !isStepCode && isPiCurrentStateLoading;
  const isProviderKeyLocked =
    isEdit &&
    (isStepCode ||
      Boolean(
        providerId && piCurrentState?.enabledProviderIds.includes(providerId),
      ));
  const initialNativeName = optionalText(initialConfig.name);
  const initialDisplayName = initialData?.name ?? initialNativeName;
  const initialConfigHasNativeName = hasOwn(initialConfig, "name");
  const [nativeNameFollowsDisplay, setNativeNameFollowsDisplay] = useState(
    () =>
      !isOmp &&
      (!isEdit ||
        (initialConfigHasNativeName &&
          initialNativeName === initialDisplayName.trim())),
  );
  const [nativeNameOverride, setNativeNameOverride] = useState<
    string | undefined
  >(() => (initialConfigHasNativeName ? initialNativeName : undefined));
  const displayNameBaselineRef = useRef(initialDisplayName.trim());
  const resolveNativeName = useCallback(
    (displayName: string): string | undefined => {
      return nativeNameFollowsDisplay ? displayName.trim() : nativeNameOverride;
    },
    [nativeNameFollowsDisplay, nativeNameOverride],
  );
  const [selectedPresetId, setSelectedPresetId] = useState<string | null>(
    isEdit ? null : "custom",
  );
  const initialPreset = useMemo(() => {
    if (!providerId) return null;
    const preset =
      presets.find((candidate) => candidate.providerKey === providerId) ?? null;
    if (!preset || !isEdit) return preset;

    return optionalText(initialConfig.baseUrl) ===
      preset.settingsConfig.baseUrl &&
      optionalText(initialConfig.api) === preset.settingsConfig.api
      ? preset
      : null;
  }, [initialConfig.api, initialConfig.baseUrl, isEdit, providerId]);
  const [selectedPreset, setSelectedPreset] = useState<
    PiProviderPreset | OmpProviderPreset | null
  >(initialPreset);
  const [category, setCategory] = useState<ProviderCategory>(
    initialData?.category ?? "custom",
  );
  const isStepcodeOfficial =
    isStepCode &&
    (category === "official" ||
      initialData?.meta?.authBinding?.authProvider ===
        STEPCODE_OFFICIAL_AUTH_PROVIDER);
  const officialAccountId = resolveManagedAccountId(
    initialData?.meta,
    STEPCODE_OFFICIAL_AUTH_PROVIDER,
  );
  const isOfficialAccountAdd = !isEdit && isStepcodeOfficial;
  const { showOfficialAccountAdd } = useOfficialAccountAddStep(
    isOfficialAccountAdd,
    onAccountLoginChange,
  );
  const [proxyUrl, setProxyUrl] = useState(initialData?.meta?.proxyUrl ?? "");
  const [providerKey, setProviderKey] = useState(providerId ?? "");
  // Pi / omp / Step Code 的供应商各管各的，查重只看当前应用。
  const { data: existingProviders } = useProvidersQuery(appId);
  const trimmedProviderKey = providerKey.trim();
  // 预设自带标识；同一家加第二次时会撞上已有的卡，在字段下直接提示。
  const isDuplicateProviderKey =
    (!isEdit || trimmedProviderKey !== providerId) &&
    Object.prototype.hasOwnProperty.call(
      existingProviders?.providers ?? {},
      trimmedProviderKey,
    );
  const isReservedStepKey =
    !isEdit && isStepCode && trimmedProviderKey.toLowerCase() === "step";
  const [baseUrl, setBaseUrl] = useState(optionalText(initialConfig.baseUrl));
  const [api, setApi] = useState(
    () => optionalText(initialConfig.api) || "openai-completions",
  );
  const [includeApi, setIncludeApi] = useState(
    () => !isEdit || hasOwn(initialConfig, "api"),
  );
  const includeModelsRef = useRef(!isEdit || hasOwn(initialConfig, "models"));
  const [apiKey, setApiKey] = useState(optionalText(initialConfig.apiKey));
  const initialHeaders = useMemo(
    () => asObject(initialConfig.headers),
    [initialConfig.headers],
  );
  const [providerHeaders, setProviderHeaders] = useState<
    Record<string, string>
  >(() => stringRecord(initialHeaders));
  const [providerCompat, setProviderCompat] = useState<Record<string, unknown>>(
    () => asObject(initialConfig.compat),
  );
  const includeCompatRef = useRef(hasOwn(initialConfig, "compat"));
  const [providerPassthrough, setProviderPassthrough] = useState<
    Record<string, unknown>
  >(() => objectWithout(initialConfig, rootControlledKeys));
  const [fetchedModels, setFetchedModels] = useState<FetchedModel[]>([]);
  const [isFetchingModels, setIsFetchingModels] = useState(false);
  // 请求头、自动发现和兼容性很少需要动，默认收起；预设填了值也不自动展开。
  const [advancedExpanded, setAdvancedExpanded] = useState(false);
  const modelFetchGenerationRef = useRef(0);
  const [formError, setFormError] = useState<string | null>(null);
  const initialModels = useMemo<PiModelDraft[]>(() => {
    const configured = Array.isArray(initialConfig.models)
      ? initialConfig.models
      : [];
    return configured.map((model) => modelDraft(model));
  }, [initialConfig.models]);
  const [models, setModelsState] = useState<PiModelDraft[]>(initialModels);
  const modelsRef = useRef(initialModels);
  const editedModelKey = useRef<string | null>(null);
  const [expandedModelKeys, setExpandedModelKeys] = useState<Set<string>>(
    () => new Set(),
  );
  const [expandedThinkingMapKeys, setExpandedThinkingMapKeys] = useState<
    Set<string>
  >(() => new Set());
  const [editingThinkingLevel, setEditingThinkingLevel] = useState<{
    modelKey: string;
    level: PiThinkingLevel;
  } | null>(null);
  const initialSettingsConfigText = useMemo(
    () =>
      JSON.stringify(
        isEdit
          ? {
              ...initialConfig,
              ...(Array.isArray(initialConfig.models)
                ? { models: initialModels.map(modelPreview) }
                : {}),
            }
          : buildPiSettingsConfig({
              passthrough: {},
              nativeName: isOmp ? undefined : initialDisplayName.trim(),
              baseUrl: "",
              api: "openai-completions",
              includeApi: true,
              apiKey: "",
              headers: {},
              compat: {},
              includeCompat: false,
              models: [],
              includeModels: true,
            }),
        null,
        2,
      ),
    [initialConfig, initialDisplayName, initialModels, isEdit],
  );
  const identityDefaults = useMemo<ProviderFormData>(
    () => ({
      name: initialData?.name ?? optionalText(initialConfig.name),
      websiteUrl: initialData?.websiteUrl ?? "",
      notes: initialData?.notes ?? "",
      settingsConfig: initialSettingsConfigText,
      icon: initialData?.icon ?? "",
      iconColor: initialData?.iconColor ?? "",
    }),
    [initialConfig, initialData, initialSettingsConfigText],
  );
  const form = useForm<ProviderFormData>({
    resolver: zodResolver(providerSchema),
    defaultValues: identityDefaults,
    mode: "onSubmit",
  });
  const lastValidSettingsConfigRef = useRef<Record<string, unknown>>(
    parseJsonObject(initialSettingsConfigText) ?? {},
  );
  const settingsConfigText = form.watch("settingsConfig");
  const isSettingsConfigValid = parseJsonObject(settingsConfigText) !== null;
  const displayName = form.watch("name");
  const hasConfigurationSelection = isEdit || selectedPresetId !== null;

  const replaceModelsState = useCallback((nextModels: PiModelDraft[]) => {
    modelsRef.current = nextModels;
    setModelsState(nextModels);
  }, []);

  const invalidateFetchedModels = useCallback(() => {
    modelFetchGenerationRef.current += 1;
    setFetchedModels([]);
    setIsFetchingModels(false);
  }, []);

  useEffect(
    () => () => {
      modelFetchGenerationRef.current += 1;
    },
    [],
  );

  const updateSettingsConfig = useCallback(
    (update: (config: Record<string, unknown>) => void) => {
      const config = parseJsonObject(form.getValues("settingsConfig"));
      if (!config) return false;
      update(config);
      lastValidSettingsConfigRef.current = config;
      form.setValue("settingsConfig", JSON.stringify(config, null, 2), {
        shouldDirty: true,
        shouldValidate: true,
      });
      return true;
    },
    [form],
  );

  const syncModelsToSettingsConfig = useCallback(
    (nextModels: PiModelDraft[]) => {
      return updateSettingsConfig((config) => {
        if (includeModelsRef.current || nextModels.length > 0) {
          config.models = nextModels.map(modelPreview);
        } else {
          delete config.models;
        }
      });
    },
    [updateSettingsConfig],
  );

  // Returns false when the settings JSON draft cannot be parsed, so callers
  // can roll back state they mutated alongside the models (see addModel).
  // That is not a user-visible rejection path: every control that commits
  // models sits inside the fieldset isSettingsConfigValid disables, so a
  // keystroke cannot reach an unparseable draft.
  const commitModels = useCallback(
    (nextModels: PiModelDraft[]) => {
      if (!syncModelsToSettingsConfig(nextModels)) return false;
      replaceModelsState(nextModels);
      return true;
    },
    [replaceModelsState, syncModelsToSettingsConfig],
  );

  const applySettingsConfig = useCallback(
    (
      config: Record<string, unknown>,
      previousConfig: Record<string, unknown> | null,
    ) => {
      const currentDisplayName = form.getValues("name").trim();
      const hasNativeName =
        hasOwn(config, "name") && typeof config.name === "string";
      const nextNativeName = hasNativeName
        ? (config.name as string)
        : undefined;

      setNativeNameOverride(nextNativeName);
      setNativeNameFollowsDisplay(
        !isOmp && hasNativeName && nextNativeName === currentDisplayName,
      );
      setBaseUrl(optionalText(config.baseUrl));
      const nextApi = optionalText(config.api) || "openai-completions";
      setApi(nextApi);
      setIncludeApi(hasOwn(config, "api"));
      setApiKey(optionalText(config.apiKey));
      setProviderHeaders(stringRecord(asObject(config.headers)));
      setProviderCompat(asObject(config.compat));
      includeCompatRef.current = hasOwn(config, "compat");
      setProviderPassthrough(objectWithout(config, rootControlledKeys));
      includeModelsRef.current = hasOwn(config, "models");

      const requestConfigChanged =
        !previousConfig ||
        optionalText(previousConfig.baseUrl) !== optionalText(config.baseUrl) ||
        (optionalText(previousConfig.api) || "openai-completions") !==
          (optionalText(config.api) || "openai-completions") ||
        optionalText(previousConfig.apiKey) !== optionalText(config.apiKey) ||
        !jsonValuesEqual(
          stringRecord(asObject(previousConfig.headers)),
          stringRecord(asObject(config.headers)),
        );
      if (requestConfigChanged) invalidateFetchedModels();

      const previousModelValues =
        previousConfig && Array.isArray(previousConfig.models)
          ? previousConfig.models
          : [];
      const previousDrafts = modelsRef.current;
      const configModels = Array.isArray(config.models) ? config.models : [];
      const reservedPreviousIndexes = new Set<number>();
      const exactPreviousIndexes = configModels.map((model) => {
        const id = optionalText(asObject(model).id);
        const previousIndex = previousDrafts.findIndex(
          (candidate, candidateIndex) =>
            !reservedPreviousIndexes.has(candidateIndex) && candidate.id === id,
        );
        if (previousIndex >= 0) reservedPreviousIndexes.add(previousIndex);
        return previousIndex;
      });
      const usedPreviousIndexes = new Set(reservedPreviousIndexes);
      const canUsePositionalFallback =
        configModels.length === previousModelValues.length &&
        previousDrafts.length === previousModelValues.length;
      const nextModels = configModels.map((model, index) => {
        let previousIndex = exactPreviousIndexes[index];
        if (
          previousIndex < 0 &&
          canUsePositionalFallback &&
          previousDrafts[index] &&
          !usedPreviousIndexes.has(index)
        ) {
          previousIndex = index;
          usedPreviousIndexes.add(index);
        }

        const previousDraft =
          previousIndex >= 0 ? previousDrafts[previousIndex] : undefined;
        return modelDraft(model, { key: previousDraft?.key });
      });
      replaceModelsState(nextModels);
      const nextKeys = new Set(nextModels.map((model) => model.key));
      setExpandedModelKeys(
        (current) => new Set([...current].filter((key) => nextKeys.has(key))),
      );

      if (
        Array.isArray(config.models) &&
        !jsonValuesEqual(config.models, nextModels.map(modelPreview))
      ) {
        const normalizedConfig = {
          ...config,
          models: nextModels.map(modelPreview),
        };
        lastValidSettingsConfigRef.current = normalizedConfig;
        form.setValue(
          "settingsConfig",
          JSON.stringify(normalizedConfig, null, 2),
          {
            shouldDirty: true,
            shouldValidate: true,
          },
        );
      } else {
        lastValidSettingsConfigRef.current = config;
      }
    },
    [
      form,
      invalidateFetchedModels,
      isOmp,
      replaceModelsState,
      rootControlledKeys,
    ],
  );

  const handleSettingsConfigChange = useCallback(
    (value: string) => {
      // JsonEditor also emits when an external value is written into its
      // document. Structured controls already own that update, so applying it
      // again would recreate model row keys and collapse their details.
      if (value === form.getValues("settingsConfig")) return;

      const previousConfig =
        parseJsonObject(form.getValues("settingsConfig")) ??
        lastValidSettingsConfigRef.current;
      form.setValue("settingsConfig", value, {
        shouldDirty: true,
        shouldValidate: true,
      });

      const config = parseJsonObject(value);
      if (!config) {
        try {
          JSON.parse(value);
          form.setError("settingsConfig", {
            type: "validate",
            message: t("jsonEditor.mustBeObject"),
          });
        } catch {
          // providerSchema reports syntax errors without replacing the draft.
        }
        return;
      }

      form.clearErrors("settingsConfig");
      applySettingsConfig(config, previousConfig);
    },
    [applySettingsConfig, form, t],
  );

  useEffect(() => {
    const nextDisplayName = displayName.trim();
    if (displayNameBaselineRef.current === nextDisplayName) return;
    if (!nativeNameFollowsDisplay) {
      displayNameBaselineRef.current = nextDisplayName;
      return;
    }

    const applied = updateSettingsConfig((config) => {
      config.name = nextDisplayName;
    });
    if (!applied) {
      form.setValue("name", displayNameBaselineRef.current);
      return;
    }
    displayNameBaselineRef.current = nextDisplayName;
    setNativeNameOverride(nextDisplayName);
  }, [displayName, form, nativeNameFollowsDisplay, updateSettingsConfig]);

  // omp 的供应商在 models.yml 的 `providers.<标识>` 下：编辑框按这个位置显示 YAML，
  // 表单内部仍以 JSON 的 settingsConfig 为准，改动经 handleSettingsConfigChange 同步。
  const ompKey = providerKey.trim() || "custom";
  const [ompText, setOmpText] = useState("");
  const [ompError, setOmpError] = useState<YamlNodeError | null>(null);
  const ompEmittedRef = useRef<{ json: string; key: string } | null>(null);
  useEffect(() => {
    if (!isOmp) return;
    const emitted = ompEmittedRef.current;
    if (emitted?.json === settingsConfigText && emitted.key === ompKey) return;
    const config = parseJsonObject(settingsConfigText);
    if (!config) return;
    ompEmittedRef.current = { json: settingsConfigText, key: ompKey };
    setOmpText(yamlNodeToText(OMP_SECTION, ompKey, config));
    setOmpError(null);
  }, [isOmp, ompKey, settingsConfigText]);
  const ompErrorMessage = !ompError
    ? null
    : ompError.kind === "syntax"
      ? t("providerForm.nativeConfig.invalid", {
          format: "YAML",
          error: ompError.detail,
        })
      : t("providerForm.nativeConfig.scope", {
          section: `${OMP_SECTION}.${ompKey}`,
        });
  const handleOmpTextChange = (text: string) => {
    setOmpText(text);
    const parsed = yamlNodeFromText(text, OMP_SECTION, ompKey);
    if (!parsed.ok) {
      setOmpError(parsed.error);
      return;
    }
    setOmpError(null);
    const json = JSON.stringify(parsed.value, null, 2);
    ompEmittedRef.current = { json, key: ompKey };
    handleSettingsConfigChange(json);
  };

  const presetEntries = useMemo(
    () =>
      presets.map((preset, index) => ({
        id: `pi-${index}`,
        preset,
      })),
    [presets],
  );

  const selectPreset = (id: string) => {
    setFormError(null);
    // The switch belongs to the provider being configured, not to the dialog
    // session: a new preset must not inherit the previous selection.
    setPiDefaultModelSync(false);
    setSelectedPresetId(id);
    setProxyUrl("");
    invalidateFetchedModels();
    if (id === "custom") {
      setSelectedPreset(null);
      setCategory("custom");
      setProviderKey("");
      setNativeNameFollowsDisplay(!isOmp);
      setNativeNameOverride(isOmp ? undefined : identityDefaults.name.trim());
      displayNameBaselineRef.current = identityDefaults.name.trim();
      lastValidSettingsConfigRef.current =
        parseJsonObject(identityDefaults.settingsConfig) ?? {};
      form.reset(identityDefaults);
      setBaseUrl("");
      setApi("openai-completions");
      setIncludeApi(true);
      includeModelsRef.current = true;
      setApiKey("");
      setProviderHeaders({});
      setProviderCompat({});
      includeCompatRef.current = false;
      setProviderPassthrough({});
      replaceModelsState([]);
      setExpandedModelKeys(new Set());
      setExpandedThinkingMapKeys(new Set());
      return;
    }
    const entry = presetEntries.find((candidate) => candidate.id === id);
    if (!entry) return;
    const preset = entry.preset;
    if (isStepCode && preset.category === "official") {
      setSelectedPreset(preset);
      setCategory("official");
      setProviderKey("");
      setNativeNameFollowsDisplay(false);
      setNativeNameOverride(undefined);
      displayNameBaselineRef.current = "";
      lastValidSettingsConfigRef.current = {};
      form.reset({
        name: "",
        websiteUrl: preset.websiteUrl,
        notes: "",
        settingsConfig: "{}",
        icon: preset.icon ?? "stepfun",
        iconColor: preset.iconColor ?? "",
      });
      setBaseUrl("");
      setApi("openai-completions");
      setIncludeApi(false);
      includeModelsRef.current = false;
      setApiKey("");
      setProviderHeaders({});
      setProviderCompat({});
      includeCompatRef.current = false;
      setProviderPassthrough({});
      replaceModelsState([]);
      setExpandedModelKeys(new Set());
      setExpandedThinkingMapKeys(new Set());
      return;
    }
    const presetConfig = asObject(preset.settingsConfig);
    const nextModels = preset.settingsConfig.models.map((model) =>
      modelDraft(model),
    );
    setSelectedPreset(preset);
    setCategory(preset.category ?? "custom");
    setProviderKey(preset.providerKey);
    const presetName =
      optionalText(asObject(preset.settingsConfig).name) || preset.name;
    setNativeNameFollowsDisplay(!isOmp);
    setNativeNameOverride(isOmp ? undefined : presetName);
    displayNameBaselineRef.current = presetName.trim();
    lastValidSettingsConfigRef.current = presetConfig;
    form.reset({
      name: presetName,
      websiteUrl: preset.websiteUrl,
      notes: "",
      settingsConfig: JSON.stringify(presetConfig, null, 2),
      icon: preset.icon ?? "",
      iconColor: preset.iconColor ?? "",
    });
    setBaseUrl(preset.settingsConfig.baseUrl);
    setApi(preset.settingsConfig.api);
    setIncludeApi(true);
    includeModelsRef.current = true;
    setApiKey("");
    setProviderHeaders(stringRecord(asObject(presetConfig.headers)));
    setProviderCompat(asObject(presetConfig.compat));
    includeCompatRef.current = hasOwn(presetConfig, "compat");
    setProviderPassthrough(objectWithout(presetConfig, rootControlledKeys));
    replaceModelsState(nextModels);
    setExpandedModelKeys(new Set());
    setExpandedThinkingMapKeys(new Set());
  };

  const updateModelOverride = (
    key: string,
    update: Partial<Omit<PiModelDraft, "key">>,
  ) => {
    commitModels(
      modelsRef.current.map((model) =>
        model.key === key ? { ...model, ...update } : model,
      ),
    );
  };

  const changeModelId = (key: string, id: string) => {
    commitModels(
      modelsRef.current.map((model) =>
        model.key === key
          ? {
              ...model,
              id,
              name:
                model.hasName &&
                (model.name.length === 0 || model.name === model.id)
                  ? id
                  : model.name,
            }
          : model,
      ),
    );
  };

  const commitModelsRef = useLatestRef(commitModels);
  const protocolRef = useLatestRef<PiProviderProtocol>({
    api,
    baseUrl,
    providerId: providerKey,
    compat: providerCompat,
  });
  const fillModelMetadata = useModelMetadataFill({
    baseUrl,
    presets: piPresetModelSources,
    prefetch: fetchedModels.length > 0,
  });

  // 补上模型已知的窗口、输出上限、推理、图片输入和思考档位。补全可能晚到：
  // 读最新的模型行，确认这一行仍是这个模型再补。
  const fillModelMetadataFor = (key: string, id: string, silent?: boolean) => {
    const row = modelsRef.current.find((model) => model.key === key);
    if (!row || row.id !== id || !id.trim()) return;
    // 模型单独指向别的地址时，按它实际请求的地址查参数。
    const rowBaseUrl = piModelProtocol(row, protocolRef.current).baseUrl;
    fillModelMetadata(
      id,
      (metadata) => {
        const current = modelsRef.current.find((model) => model.key === key);
        if (current?.id !== id) return false;
        if (
          piModelProtocol(current, protocolRef.current).baseUrl !== rowBaseUrl
        )
          return false;
        const filled = fillPiModelDraft(
          current,
          metadata,
          protocolRef.current,
          !isOmp,
        );
        if (!metadataFilledAnything(current, filled)) return false;
        return commitModelsRef.current(
          modelsRef.current.map((model) =>
            model.key === key ? filled : model,
          ),
        );
      },
      { baseUrl: rowBaseUrl, silent },
    );
  };

  const selectFetchedModelId = (key: string, id: string) => {
    changeModelId(key, id);
    fillModelMetadataFor(key, id);
  };

  // 弹窗里勾选：去掉取消勾选的模型，追加新勾选的模型（已有同 ID 的行不重复加）。
  const handleApplyFetchedModels = ({ add, remove }: FetchedModelSelection) => {
    const removed = new Set(remove);
    const removedKeys = new Set(
      modelsRef.current
        .filter((model) => removed.has(model.id))
        .map((model) => model.key),
    );
    const kept = modelsRef.current.filter(
      (model) => !removedKeys.has(model.key),
    );
    const configured = new Set(kept.map((model) => model.id));
    const added = add
      .filter((id) => !configured.has(id))
      .map((id) => ({ ...newModel(), id, name: id }));
    const previouslyIncluded = includeModelsRef.current;
    if (added.length > 0) includeModelsRef.current = true;
    if (!commitModels([...kept, ...added])) {
      includeModelsRef.current = previouslyIncluded;
      return;
    }
    if (removedKeys.size > 0) {
      const prune = (current: Set<string>) =>
        new Set([...current].filter((key) => !removedKeys.has(key)));
      setExpandedModelKeys(prune);
      setExpandedThinkingMapKeys(prune);
      setEditingThinkingLevel((current) =>
        current && removedKeys.has(current.modelKey) ? null : current,
      );
    }
    // 弹窗里已经显示过这些参数，补完不再提示。
    for (const model of added) fillModelMetadataFor(model.key, model.id, true);
  };

  const updateThinkingLevelMap = (
    key: string,
    update: (map: PiThinkingLevelMap) => PiThinkingLevelMap,
  ) => {
    commitModels(
      modelsRef.current.map((model) => {
        if (model.key !== key) return model;
        const current = isPiThinkingLevelMap(model.thinkingLevelMap)
          ? { ...model.thinkingLevelMap }
          : {};
        return {
          ...model,
          thinkingLevelMap: update(current),
          hasThinkingLevelMap: true,
        };
      }),
    );
  };

  const updateThinkingLevelMode = (
    key: string,
    level: PiThinkingLevel,
    mode: PiThinkingLevelMode,
  ) => {
    updateThinkingLevelMap(key, (map) => {
      if (mode === "default") {
        delete map[level];
      } else if (mode === "unsupported") {
        map[level] = null;
      } else if (typeof map[level] !== "string") {
        map[level] = level;
      }
      return map;
    });
  };

  const addModel = () => {
    const model = newModel();
    const previouslyIncluded = includeModelsRef.current;
    includeModelsRef.current = true;
    if (!commitModels([...modelsRef.current, model])) {
      includeModelsRef.current = previouslyIncluded;
    }
  };

  const removeModel = (key: string) => {
    const nextModels = modelsRef.current.filter((model) => model.key !== key);
    commitModels(nextModels);
    setExpandedModelKeys((current) => {
      const next = new Set(current);
      next.delete(key);
      return next;
    });
    setExpandedThinkingMapKeys((current) => {
      const next = new Set(current);
      next.delete(key);
      return next;
    });
    setEditingThinkingLevel((current) =>
      current?.modelKey === key ? null : current,
    );
  };

  const toggleModelDetails = (key: string) => {
    setExpandedModelKeys((current) => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  // Drag-and-drop is limited to the grip handle (attributes + listeners live
  // only there), so the inline inputs, switches and detail toggles keep their
  // native behaviour. Activation matches useDragSort: 8px of pointer travel.
  // omp shares this form but is not part of the drag-reorder design: it gets
  // neither handles nor the default-model switch (which writes Pi's own
  // settings.json), so its model section renders exactly as it did before.
  const sortableModels = !isOmp;
  const canDragModels = sortableModels && models.length > 1;
  const modelKeys = useMemo(() => models.map((model) => model.key), [models]);
  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 8 } }),
    useSensor(KeyboardSensor, {
      coordinateGetter: sortableKeyboardCoordinates,
    }),
  );
  const handleModelDragEnd = useCallback(
    ({ active, over }: DragEndEvent) => {
      if (!over) return;
      const nextModels = reorderPiModels(
        modelsRef.current,
        String(active.id),
        String(over.id),
      );
      if (nextModels === modelsRef.current) return;
      commitModels(nextModels);
    },
    [commitModels],
  );

  const handleFetchModels = useCallback(() => {
    const endpoint = baseUrl.trim();
    const requestHeaders = normalizeRequestHeaders(providerHeaders);
    const hasCredentials =
      Boolean(apiKey) || Object.keys(requestHeaders).length > 0;
    if (!endpoint || !hasCredentials) {
      showFetchModelsError(null, t, {
        hasApiKey: hasCredentials,
        hasBaseUrl: Boolean(endpoint),
      });
      return;
    }

    const customUserAgent = findRequestHeaderValue(
      requestHeaders,
      "user-agent",
    );

    const requestGeneration = ++modelFetchGenerationRef.current;
    setFetchedModels([]);
    setIsFetchingModels(true);
    fetchModelsForConfig(
      endpoint,
      apiKey,
      undefined,
      undefined,
      customUserAgent,
      {
        apiFormat: api,
        requestHeaders,
        proxyUrl,
      },
    )
      .then((result) => {
        if (modelFetchGenerationRef.current !== requestGeneration) return;
        const models = [
          ...new Map(result.map((model) => [model.id, model])).values(),
        ];
        setFetchedModels(models);
        // 拉到模型时直接打开选择弹窗，不再提示成功。
        if (models.length === 0) {
          toast.info(t("providerForm.fetchModelsEmpty"));
        }
      })
      .catch((error) => {
        if (modelFetchGenerationRef.current !== requestGeneration) return;
        console.warn("[ModelFetch] Failed:", error);
        showFetchModelsError(error, t);
      })
      .finally(() => {
        if (modelFetchGenerationRef.current === requestGeneration) {
          setIsFetchingModels(false);
        }
      });
  }, [api, apiKey, baseUrl, providerHeaders, proxyUrl, t]);

  const handleApiChange = useCallback(
    (value: string) => {
      const applied = updateSettingsConfig((config) => {
        config.api = value;
      });
      if (!applied) return;
      invalidateFetchedModels();
      setApi(value);
      setIncludeApi(true);
    },
    [invalidateFetchedModels, updateSettingsConfig],
  );

  // discovery 不受表单控制（在 passthrough 里），这里只改它的 type，其余子键原样保留。
  // 例外是 injectV1：omp 只允许它出现在 openai-models-list 上，留着会让整份 models.yml 失效。
  const ompDiscoveryType = optionalText(
    asObject(providerPassthrough.discovery).type,
  );
  const handleOmpDiscoveryChange = useCallback(
    (value: string) => {
      // 下拉在 <form> 里随折叠区挂载，Radix 可能回报一次空串，不能当成「关闭」
      if (!value) return;
      const next = { ...providerPassthrough };
      const { type: _previous, injectV1, ...extra } = asObject(next.discovery);
      if (value === "openai-models-list" && injectV1 !== undefined) {
        extra.injectV1 = injectV1;
      }
      if (value === OMP_DISCOVERY_OFF) delete next.discovery;
      else next.discovery = { type: value, ...extra };
      const applied = updateSettingsConfig((config) => {
        if (next.discovery) config.discovery = next.discovery;
        else delete config.discovery;
      });
      if (applied) setProviderPassthrough(next);
    },
    [providerPassthrough, updateSettingsConfig],
  );

  const handleApiKeyChange = useCallback(
    (value: string) => {
      const applied = updateSettingsConfig((config) => {
        if (value) config.apiKey = value;
        else delete config.apiKey;
      });
      if (!applied) return;
      invalidateFetchedModels();
      setApiKey(value);
    },
    [invalidateFetchedModels, updateSettingsConfig],
  );

  const handleBaseUrlChange = useCallback(
    (value: string) => {
      const applied = updateSettingsConfig((config) => {
        const trimmed = value.trim();
        if (trimmed) config.baseUrl = trimmed;
        else delete config.baseUrl;
      });
      if (!applied) return;
      invalidateFetchedModels();
      setBaseUrl(value);
    },
    [invalidateFetchedModels, updateSettingsConfig],
  );

  const handleProviderHeadersChange = useCallback(
    (value: Record<string, string>) => {
      const applied = updateSettingsConfig((config) => {
        const normalized = normalizeRequestHeaders(value);
        if (Object.keys(normalized).length > 0) config.headers = normalized;
        else delete config.headers;
      });
      if (!applied) return;
      invalidateFetchedModels();
      setProviderHeaders(value);
    },
    [invalidateFetchedModels, updateSettingsConfig],
  );

  const handleProviderCompatChange = useCallback(
    (value: Record<string, unknown>) => {
      const includeCompat = Object.keys(value).length > 0;
      const applied = updateSettingsConfig((config) => {
        if (includeCompat) config.compat = value;
        else delete config.compat;
      });
      if (!applied) return;
      includeCompatRef.current = includeCompat;
      setProviderCompat(value);
    },
    [updateSettingsConfig],
  );

  const isDraftReadable = isSettingsConfigValid && !ompError;
  const modelText = (model: PiModelDraft, key: "api" | "baseUrl") =>
    optionalText(model.passthrough[key]).trim();
  const canSkipModels = isEdit || Boolean(isOmp && ompDiscoveryType);
  // omp 的后端要求：写了模型的供应商必须自带地址和 Key，`auth` 为 none / oauth 时不用 Key。
  // Pi 的卡可以只覆盖内置供应商的几个字段，缺的由 Pi 补，所以只在新建时要求填全。
  const baseUrlRequired =
    models.length === 0
      ? !canSkipModels
      : isOmp || (!isEdit && models.some((m) => !modelText(m, "baseUrl")));
  const ompNeedsNoKey =
    providerPassthrough.auth === "none" || providerPassthrough.auth === "oauth";
  const apiKeyRequired = isOmp
    ? !ompNeedsNoKey &&
      (models.length > 0 ||
        !canSkipModels ||
        (!isEdit && selectedPreset !== null))
    : isStepCode
      ? (!isEdit || models.length > 0) &&
        !piCurrentState?.nativeAuthProviderIds?.includes(trimmedProviderKey)
      : !isEdit && selectedPreset !== null;

  const detailIssues = (model: PiModelDraft): FormIssue[] => {
    const reveal = () =>
      setExpandedModelKeys((current) => new Set(current).add(model.key));
    const limitIssue = (
      field: string,
      label: string,
      included: boolean,
      value: string,
    ): FormIssue[] =>
      !included || isPositiveNumber(value)
        ? []
        : [
            {
              field,
              message: t("pi.form.positiveNumberRequired", { label }),
              reveal,
            },
          ];
    return [
      ...((!isEdit || model.hasName) && !model.name.trim()
        ? [
            {
              field: `pi-model-name-${model.key}`,
              message: t("pi.form.modelNameRequired"),
            },
          ]
        : []),
      ...limitIssue(
        `pi-model-context-window-${model.key}`,
        t("providerForm.tokenLimits.contextWindow"),
        !isEdit || model.hasContextWindow,
        model.contextWindow,
      ),
      ...limitIssue(
        `pi-model-max-tokens-${model.key}`,
        t("providerForm.tokenLimits.maxOutputTokens"),
        !isEdit || model.hasMaxTokens,
        model.maxTokens,
      ),
      ...(!isOmp &&
      model.hasThinkingLevelMap &&
      !isPiThinkingLevelMap(model.thinkingLevelMap)
        ? [
            {
              // 没开思考的模型不显示档位，只能到配置编辑框里改
              field: model.reasoning
                ? `pi-model-thinking-levels-${model.key}`
                : CONFIG_FIELD,
              message: t("pi.form.thinkingLevelMapInvalid"),
              live: true,
              reveal: () => {
                reveal();
                setExpandedThinkingMapKeys((current) =>
                  new Set(current).add(model.key),
                );
              },
            },
          ]
        : []),
    ];
  };
  const modelWithoutApi =
    isEdit || api.trim()
      ? undefined
      : models.find((model) => !modelText(model, "api"));
  const modelIdIssues =
    models.length === 0 && canSkipModels
      ? []
      : modelIssues(
          t,
          "pi-add-model",
          models.map(({ key, id }) => ({ field: `pi-model-id-${key}`, id })),
          // Pi 把模型 ID 当成不透明的字符串，去掉空格就成了另一个模型
          { exactIds: true },
        );
  // 配置编辑框没读通时，上面的字段都锁着、也可能是旧的，只提示去修编辑框
  const issues: FormIssue[] = isStepcodeOfficial
    ? nameIssues(t, displayName)
    : !isDraftReadable
      ? [{ field: CONFIG_FIELD, message: "" }]
      : [
          ...(isReservedStepKey
            ? [
                {
                  field: "pi-provider-key",
                  message: t("stepcode.errors.reservedStepKey"),
                },
              ]
            : providerKeyIssues(t, "pi-provider-key", {
                value: trimmedProviderKey,
                valid: true,
                duplicate: isDuplicateProviderKey,
              })),
          ...nameIssues(t, displayName),
          ...(modelWithoutApi
            ? [
                {
                  field: "pi-provider-api-select",
                  message: t("pi.form.effectiveApiRequired", {
                    id: modelWithoutApi.id,
                  }),
                },
              ]
            : []),
          ...apiKeyIssues(
            t,
            "pi-api-key",
            !apiKeyRequired || (isStepCode ? apiKey.trim() : apiKey).length > 0,
          ),
          ...(baseUrlRequired || baseUrl.trim()
            ? urlIssues(t, "pi-provider-base-url", baseUrl)
            : []),
          ...(models.length === 0
            ? modelIdIssues
            : models.flatMap((model) => [
                ...modelIdIssues.filter(
                  ({ field }) => field === `pi-model-id-${model.key}`,
                ),
                ...detailIssues(model),
              ])),
        ];
  const { errorFor, blockSave } = useFormIssues(issues, selectedPresetId ?? "");

  const submit = async (identity: ProviderFormData) => {
    setFormError(null);
    if (blockSave()) return;
    onSubmittingChange?.(true);
    try {
      const trimmedName = identity.name.trim();
      if (isStepcodeOfficial) {
        const officialMeta = initialData?.meta
          ? { ...initialData.meta }
          : undefined;
        if (officialMeta) delete officialMeta.proxyUrl;
        await onSubmit({
          ...identity,
          name: trimmedName,
          icon: identity.icon || "stepfun",
          providerKey: providerId,
          presetCategory: "official",
          settingsConfig: "{}",
          meta: officialMeta,
        });
        return;
      }
      const headers = normalizeRequestHeaders(providerHeaders);
      const normalizedModels = models.map((model) => ({
        ...model.passthrough,
        id: model.id,
        ...(!isEdit || model.hasName ? { name: model.name.trim() } : {}),
        ...(!isEdit || model.hasReasoning
          ? { reasoning: model.reasoning }
          : {}),
        ...(!isEdit || model.hasInput
          ? {
              input: withImageInput(
                model.input,
                supportsImageInput(model.input),
              ),
            }
          : {}),
        ...(!isEdit || model.hasContextWindow
          ? { contextWindow: Number(model.contextWindow) }
          : {}),
        ...(!isEdit || model.hasMaxTokens
          ? { maxTokens: Number(model.maxTokens) }
          : {}),
        ...(!isOmp && model.hasThinkingLevelMap
          ? { thinkingLevelMap: model.thinkingLevelMap }
          : {}),
      }));

      const settingsConfig = buildPiSettingsConfig({
        passthrough: providerPassthrough,
        nativeName: isOmp ? undefined : resolveNativeName(trimmedName),
        baseUrl,
        api,
        includeApi,
        apiKey,
        headers,
        compat: providerCompat,
        includeCompat: includeCompatRef.current,
        models: normalizedModels,
        includeModels: includeModelsRef.current,
      });
      const values: ProviderFormValues = {
        name: trimmedName,
        websiteUrl: identity.websiteUrl?.trim() ?? "",
        notes: identity.notes?.trim() ?? "",
        settingsConfig: JSON.stringify(settingsConfig),
        icon: identity.icon || selectedPreset?.icon || "",
        iconColor: identity.iconColor || selectedPreset?.iconColor || "",
        providerKey: providerKey.trim(),
        presetId: selectedPresetId ?? undefined,
        presetCategory: category,
        // 三层语义融合：omp 不写同步键（32837c678 的 non-live guard）但保留
        // per-provider proxy（upstream #9348）；official 分类不写 proxy；
        // 其余分类同步键与 proxy 都写。
        meta: isOmp
          ? withProviderProxy(initialData?.meta, proxyUrl)
          : category === "official"
            ? buildPiProviderMeta(initialData?.meta, piDefaultModelSync)
            : withProviderProxy(
                buildPiProviderMeta(initialData?.meta, piDefaultModelSync),
                proxyUrl,
              ),
      };
      await onSubmit(values);
      // The save never writes Pi's settings.json: this one follow-up request is
      // the only step of a save that does, and a failed write only becomes a
      // warning toast (the save is kept and nothing retries), so the save is not
      // reported as failed.
      if (!isOmp && piDefaultModelSync && values.providerKey) {
        await syncPiNativeDefaultAfterSave(values.providerKey, t);
        // The provider mutations refreshed the caches before the request above
        // ran, so the cached default provider still describes the old file.
        // Refresh it whether the sync succeeded or Pi reported a conflict: the
        // file changed either way, and the provider list is already fresh.
        await queryClient.invalidateQueries({ queryKey: piKeys.currentState });
      }
    } catch (error) {
      const rawMessage = error instanceof Error ? error.message : String(error);
      setFormError(
        translatePiProviderMutationError(rawMessage, t) || rawMessage,
      );
    } finally {
      onSubmittingChange?.(false);
    }
  };

  const apiFormats = isOmp
    ? PI_API_FORMATS.filter((format) => OMP_API_FORMATS.includes(format.value))
    : isStepCode
      ? PI_API_FORMATS.filter((format) =>
          STEPCODE_API_FORMATS.includes(format.value),
        )
      : PI_API_FORMATS;
  const isKnownApiFormat = apiFormats.some((format) => format.value === api);

  const presetSelector = (
    <ProviderPresetSelector
      selectedPresetId={selectedPresetId}
      presetEntries={presetEntries}
      onPresetChange={selectPreset}
    />
  );

  if (isOfficialAccountAdd) {
    return (
      <OfficialAccountAddForm
        form={form}
        presetSelector={presetSelector}
        showPanel={showOfficialAccountAdd}
        authProvider={STEPCODE_OFFICIAL_AUTH_PROVIDER}
        onManageAuthAccounts={onManageAuthAccounts}
      />
    );
  }

  return (
    <Form {...form}>
      <form
        id="provider-form"
        // 网址格式不对时 zod 先拦下，其余没填的也要一起标出来
        onSubmit={form.handleSubmit(submit, blockSave)}
        noValidate
        onChangeCapture={() => {
          if (formError) setFormError(null);
        }}
        className="space-y-6"
      >
        {!isEdit && presetSelector}

        {formError && (
          <div
            role="alert"
            aria-live="assertive"
            className="rounded-lg border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive"
          >
            {formError}
          </div>
        )}

        {hasConfigurationSelection &&
          !isStepcodeOfficial &&
          !isSettingsConfigValid && (
            <p
              role="status"
              className="rounded-lg border border-transparent bg-warning-soft px-4 py-3 text-sm text-warning-text"
            >
              {t("pi.form.fixJsonFirst")}
            </p>
          )}

        {hasConfigurationSelection && isStepcodeOfficial && (
          <fieldset className="min-w-0 space-y-6 border-0 p-0">
            <BasicFormFields form={form} nameError={errorFor(NAME_FIELD)} />
            <OfficialAccountManagedInfo
              authProvider={STEPCODE_OFFICIAL_AUTH_PROVIDER}
              accountId={officialAccountId}
              onManageAuthAccounts={onManageAuthAccounts}
            />
          </fieldset>
        )}

        {/* The JSON editor below stays outside this fieldset so an unparseable
            draft remains repairable. Disabling everything else is what keeps
            the structured controls and the draft from disagreeing: no field
            can commit while updateSettingsConfig would reject the write. */}
        {hasConfigurationSelection && !isStepcodeOfficial && (
          <fieldset
            disabled={!isSettingsConfigValid || Boolean(ompError)}
            className="min-w-0 space-y-6 border-0 p-0 disabled:opacity-50"
          >
            <BasicFormFields
              form={form}
              nameError={errorFor(NAME_FIELD)}
              beforeNameSlot={
                <ProviderKeyField
                  id="pi-provider-key"
                  value={providerKey}
                  onChange={setProviderKey}
                  normalize={normalizeProviderKey}
                  locked={isProviderKeyLocked || isProviderKeyLockStateLoading}
                  placeholder="my-provider"
                  error={
                    isReservedStepKey
                      ? t("stepcode.errors.reservedStepKey")
                      : errorFor("pi-provider-key")
                  }
                  hint={
                    isProviderKeyLocked
                      ? t("opencode.providerKeyLockedHint")
                      : t("opencode.providerKeyHint")
                  }
                />
              }
            />

            <Field
              label={t("opencode.npmPackage", {
                defaultValue: "接口格式",
              })}
              htmlFor="pi-provider-api-select"
            >
              <Select value={api} onValueChange={handleApiChange}>
                <SelectTrigger
                  id="pi-provider-api-select"
                  className="w-full"
                  {...fieldErrorProps(
                    "pi-provider-api-select",
                    errorFor("pi-provider-api-select"),
                  )}
                >
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {apiFormats.map((format) => (
                    <SelectItem key={format.value} value={format.value}>
                      {format.label}
                    </SelectItem>
                  ))}
                  {!isKnownApiFormat && api && (
                    <SelectItem value={api}>{api}</SelectItem>
                  )}
                </SelectContent>
              </Select>
              <FieldError
                field="pi-provider-api-select"
                message={errorFor("pi-provider-api-select")}
              />
            </Field>

            <ApiKeySection
              id="pi-api-key"
              label={t("pi.form.credential")}
              value={apiKey}
              onChange={handleApiKeyChange}
              required={apiKeyRequired}
              error={errorFor("pi-api-key")}
              shouldShowLink={Boolean(selectedPreset?.apiKeyUrl)}
              websiteUrl={selectedPreset?.apiKeyUrl ?? ""}
              isPartner={selectedPreset?.isPartner}
              partnerPromotionKey={selectedPreset?.partnerPromotionKey}
            />

            <div className="space-y-2">
              <EndpointField
                id="pi-provider-base-url"
                label={t("opencode.baseUrl", { defaultValue: "Base URL" })}
                value={baseUrl}
                onChange={handleBaseUrlChange}
                placeholder="https://api.example.com/v1"
                required={baseUrlRequired}
                error={errorFor("pi-provider-base-url")}
              />
            </div>

            {/* Only the model list is a drag surface; the rest of the form stays outside DndContext.
                omp shares this form but is not part of the drag-reorder design: its rows carry no
                handle and nothing is draggable, so its layout matches a form without it. */}
            <DndContext
              sensors={sensors}
              modifiers={verticalOnly}
              collisionDetection={closestCenter}
              onDragEnd={handleModelDragEnd}
            >
              <div
                id="pi-models-section"
                className="space-y-3 border-l border-border pl-3"
              >
                <div className="flex items-center justify-between gap-3">
                  <FormLabel
                    className={canSkipModels ? undefined : REQUIRED_LABEL}
                  >
                    {t("opencode.models", { defaultValue: "模型配置" })}
                  </FormLabel>
                  <div className="flex gap-1">
                    <FetchedModelPicker
                      models={fetchedModels}
                      configuredModelIds={models.map((model) => model.id)}
                      onApply={handleApplyFetchedModels}
                      onFetch={handleFetchModels}
                      isFetching={isFetchingModels}
                      metadataSource={{
                        baseUrl,
                        presets: piPresetModelSources,
                      }}
                    />
                    <Button
                      id="pi-add-model"
                      type="button"
                      variant="outline"
                      size="sm"
                      onClick={addModel}
                      className="h-7 gap-1"
                    >
                      <Plus className="h-3.5 w-3.5" />
                      {t("pi.form.addModel")}
                    </Button>
                  </div>
                </div>
                {sortableModels && (
                  <div className="flex items-center justify-between gap-4">
                    <div className="flex items-center gap-0.5">
                      <Label
                        htmlFor="pi-default-model-sync"
                        className="cursor-pointer text-sm font-normal text-fg-1"
                      >
                        {t("pi.form.defaultModelSync")}
                      </Label>
                      <HelpTip title={t("pi.form.defaultModelSync")}>
                        {t("pi.form.defaultModelSyncHint")}
                      </HelpTip>
                    </div>
                    <Switch
                      id="pi-default-model-sync"
                      checked={piDefaultModelSync}
                      onCheckedChange={setPiDefaultModelSync}
                    />
                  </div>
                )}
                {models.length === 0 ? (
                  <NoModels
                    addButton="pi-add-model"
                    error={errorFor("pi-add-model")}
                  />
                ) : (
                  <SortableContext
                    items={modelKeys}
                    strategy={verticalListSortingStrategy}
                    disabled={!canDragModels}
                  >
                    <div className="space-y-2">
                      <div className="flex items-center gap-2 px-1 text-xs text-fg-2">
                        <span
                          className={
                            sortableModels ? "w-12 shrink-0" : "w-9 shrink-0"
                          }
                        />
                        <span className={cn("flex-1", REQUIRED_LABEL)}>
                          {t("pi.form.modelId")}
                        </span>
                        <span
                          className={cn(
                            "flex-1",
                            (!isEdit ||
                              models.some((model) => model.hasName)) &&
                              REQUIRED_LABEL,
                          )}
                        >
                          {t("pi.form.modelName")}
                        </span>
                        <span className="w-9" />
                      </div>
                      {models.map((model) => {
                        const isExpanded = expandedModelKeys.has(model.key);
                        const validThinkingLevelMap = isPiThinkingLevelMap(
                          model.thinkingLevelMap,
                        )
                          ? model.thinkingLevelMap
                          : undefined;
                        const editableThinkingLevelMap =
                          validThinkingLevelMap ??
                          (!model.hasThinkingLevelMap ? {} : undefined);
                        const thinkingMapIsExpanded =
                          expandedThinkingMapKeys.has(model.key);
                        const idField = `pi-model-id-${model.key}`;
                        const nameField = `pi-model-name-${model.key}`;
                        const contextField = `pi-model-context-window-${model.key}`;
                        const outputField = `pi-model-max-tokens-${model.key}`;
                        const thinkingField = `pi-model-thinking-levels-${model.key}`;
                        return (
                          <SortablePiModelRow
                            key={model.key}
                            id={model.key}
                            canDrag={canDragModels}
                            className="space-y-2"
                          >
                            {({
                              setActivatorNodeRef,
                              attributes,
                              listeners,
                              isDragging,
                            }) => (
                              <>
                                <div className="flex items-start gap-2">
                                  {sortableModels ? (
                                    <div className="flex shrink-0 items-center">
                                      <button
                                        ref={setActivatorNodeRef}
                                        type="button"
                                        disabled={!canDragModels}
                                        className={cn(
                                          "flex h-9 w-5 shrink-0 cursor-grab items-center justify-center rounded-sm text-fg-3 transition-colors hover:text-fg-1 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring active:cursor-grabbing disabled:invisible",
                                          isDragging &&
                                            "cursor-grabbing text-primary",
                                        )}
                                        aria-label={t("provider.dragHandle")}
                                        {...attributes}
                                        {...listeners}
                                      >
                                        <GripVertical className="h-4 w-4" />
                                      </button>
                                      <Button
                                        type="button"
                                        variant="ghost"
                                        size="icon"
                                        onClick={() =>
                                          toggleModelDetails(model.key)
                                        }
                                        aria-label={t(
                                          "pi.form.toggleModelDetails",
                                          {
                                            defaultValue: "展开或收起模型详情",
                                          },
                                        )}
                                        className="h-9 w-7 shrink-0"
                                      >
                                        <ChevronRight
                                          className={`h-4 w-4 transition-transform motion-reduce:transition-none ${
                                            isExpanded ? "rotate-90" : ""
                                          }`}
                                        />
                                      </Button>
                                    </div>
                                  ) : (
                                    <Button
                                      type="button"
                                      variant="ghost"
                                      size="icon"
                                      onClick={() =>
                                        toggleModelDetails(model.key)
                                      }
                                      aria-label={t(
                                        "pi.form.toggleModelDetails",
                                        {
                                          defaultValue: "展开或收起模型详情",
                                        },
                                      )}
                                      className="h-9 w-9 shrink-0"
                                    >
                                      <ChevronRight
                                        className={`h-4 w-4 transition-transform motion-reduce:transition-none ${
                                          isExpanded ? "rotate-90" : ""
                                        }`}
                                      />
                                    </Button>
                                  )}
                                  <div className="min-w-0 flex-1 space-y-1">
                                    <div className="flex gap-1">
                                      <ImeSafeInput
                                        id={idField}
                                        value={model.id}
                                        onValueChange={(next) => {
                                          editedModelKey.current = model.key;
                                          changeModelId(model.key, next);
                                        }}
                                        onBlur={(event) => {
                                          if (
                                            editedModelKey.current === model.key
                                          ) {
                                            fillModelMetadataFor(
                                              model.key,
                                              event.currentTarget.value,
                                            );
                                          }
                                          editedModelKey.current = null;
                                        }}
                                        placeholder="model-id"
                                        aria-label={t("pi.form.modelId")}
                                        required
                                        className="min-w-0 flex-1"
                                        {...fieldErrorProps(
                                          idField,
                                          errorFor(idField),
                                        )}
                                      />
                                      {fetchedModels.length > 0 && (
                                        <ModelDropdown
                                          models={fetchedModels}
                                          onSelect={(id) =>
                                            selectFetchedModelId(model.key, id)
                                          }
                                        />
                                      )}
                                    </div>
                                    <FieldError
                                      field={idField}
                                      message={errorFor(idField)}
                                    />
                                  </div>
                                  <div className="min-w-0 flex-1 space-y-1">
                                    <ImeSafeInput
                                      id={nameField}
                                      value={model.name}
                                      onValueChange={(next) =>
                                        updateModelOverride(model.key, {
                                          name: next,
                                          hasName: true,
                                        })
                                      }
                                      placeholder={t(
                                        "pi.form.modelNamePlaceholder",
                                      )}
                                      aria-label={t("pi.form.modelName")}
                                      required={!isEdit || model.hasName}
                                      {...fieldErrorProps(
                                        nameField,
                                        errorFor(nameField),
                                      )}
                                    />
                                    <FieldError
                                      field={nameField}
                                      message={errorFor(nameField)}
                                    />
                                  </div>
                                  <HoverTip content={t("pi.form.removeModel")}>
                                    <Button
                                      type="button"
                                      variant="ghost"
                                      size="icon"
                                      onClick={() => removeModel(model.key)}
                                      aria-label={t("pi.form.removeModel")}
                                      className="h-9 w-9 shrink-0 text-fg-2 hover:text-destructive"
                                    >
                                      <Trash2 className="h-4 w-4" />
                                    </Button>
                                  </HoverTip>
                                </div>
                                {isExpanded && (
                                  <div
                                    className={cn(
                                      "grid gap-3 border-l-2 border-muted pl-4 sm:grid-cols-2",
                                      sortableModels ? "ml-12" : "ml-9",
                                    )}
                                  >
                                    <div className="flex min-h-9 flex-wrap items-center gap-x-8 gap-y-2 sm:col-span-2">
                                      <div className="flex items-center gap-2.5">
                                        <Label
                                          htmlFor={`pi-model-reasoning-${model.key}`}
                                          className="cursor-pointer"
                                        >
                                          {t("pi.form.reasoning")}
                                        </Label>
                                        <Switch
                                          id={`pi-model-reasoning-${model.key}`}
                                          checked={model.reasoning === true}
                                          onCheckedChange={(checked) =>
                                            updateModelOverride(model.key, {
                                              reasoning: checked,
                                              hasReasoning: true,
                                            })
                                          }
                                        />
                                      </div>
                                      <div className="flex items-center gap-2.5">
                                        <Label
                                          htmlFor={`pi-model-image-input-${model.key}`}
                                          className="cursor-pointer"
                                        >
                                          {t("pi.form.imageInput")}
                                        </Label>
                                        <Switch
                                          id={`pi-model-image-input-${model.key}`}
                                          checked={supportsImageInput(
                                            model.input,
                                          )}
                                          onCheckedChange={(checked) =>
                                            updateModelOverride(model.key, {
                                              input: withImageInput(
                                                model.input,
                                                checked,
                                              ),
                                              hasInput: true,
                                            })
                                          }
                                        />
                                      </div>
                                    </div>
                                    <Field
                                      label={t(
                                        "providerForm.tokenLimits.contextWindow",
                                      )}
                                      required={
                                        !isEdit || model.hasContextWindow
                                      }
                                      htmlFor={contextField}
                                    >
                                      <TokenLimitInput
                                        kind="context"
                                        id={contextField}
                                        required={
                                          !isEdit || model.hasContextWindow
                                        }
                                        error={errorFor(contextField)}
                                        value={model.contextWindow}
                                        onChange={(contextWindow) =>
                                          updateModelOverride(model.key, {
                                            contextWindow,
                                            hasContextWindow: true,
                                          })
                                        }
                                      />
                                      <GptContextWindowHint
                                        modelId={model.id}
                                        contextWindow={model.contextWindow}
                                      />
                                    </Field>
                                    <Field
                                      label={t(
                                        "providerForm.tokenLimits.maxOutputTokens",
                                      )}
                                      required={!isEdit || model.hasMaxTokens}
                                      htmlFor={outputField}
                                    >
                                      <TokenLimitInput
                                        kind="output"
                                        id={outputField}
                                        required={!isEdit || model.hasMaxTokens}
                                        error={errorFor(outputField)}
                                        value={model.maxTokens}
                                        onChange={(maxTokens) =>
                                          updateModelOverride(model.key, {
                                            maxTokens,
                                            hasMaxTokens: true,
                                          })
                                        }
                                      />
                                    </Field>
                                    {!isOmp && model.reasoning === true && (
                                      <div
                                        id={thinkingField}
                                        className="w-full space-y-2 sm:col-span-2"
                                      >
                                        <div className="flex min-h-9 items-center">
                                          <Button
                                            type="button"
                                            variant="ghost"
                                            size="sm"
                                            onClick={() =>
                                              setExpandedThinkingMapKeys(
                                                (current) => {
                                                  const next = new Set(current);
                                                  if (next.has(model.key)) {
                                                    next.delete(model.key);
                                                    setEditingThinkingLevel(
                                                      (editing) =>
                                                        editing?.modelKey ===
                                                        model.key
                                                          ? null
                                                          : editing,
                                                    );
                                                  } else {
                                                    next.add(model.key);
                                                  }
                                                  return next;
                                                },
                                              )
                                            }
                                            aria-label={
                                              thinkingMapIsExpanded
                                                ? t("common.collapse")
                                                : t(
                                                    "pi.form.customizeThinkingLevels",
                                                  )
                                            }
                                            aria-expanded={
                                              thinkingMapIsExpanded
                                            }
                                            className="-ml-2 h-8 gap-1.5 px-2 text-fg-1"
                                          >
                                            <span>
                                              {t("pi.form.thinkingLevelsLabel")}
                                            </span>
                                            <ChevronDown
                                              className={`h-4 w-4 transition-transform motion-reduce:transition-none ${
                                                thinkingMapIsExpanded
                                                  ? "rotate-180"
                                                  : ""
                                              }`}
                                            />
                                          </Button>
                                        </div>
                                        <FieldError
                                          field={thinkingField}
                                          message={errorFor(thinkingField)}
                                        />

                                        {thinkingMapIsExpanded &&
                                          editableThinkingLevelMap && (
                                            <div className="overflow-hidden rounded-lg border border-border/70 bg-surface">
                                              {PI_THINKING_LEVELS.map(
                                                (level) => {
                                                  const mode =
                                                    thinkingLevelMode(
                                                      editableThinkingLevelMap,
                                                      level,
                                                    );
                                                  const mappedValue =
                                                    editableThinkingLevelMap[
                                                      level
                                                    ];
                                                  const popoverOpen =
                                                    editingThinkingLevel?.modelKey ===
                                                      model.key &&
                                                    editingThinkingLevel.level ===
                                                      level;
                                                  return (
                                                    <Popover
                                                      key={level}
                                                      open={popoverOpen}
                                                      onOpenChange={(open) =>
                                                        setEditingThinkingLevel(
                                                          open
                                                            ? {
                                                                modelKey:
                                                                  model.key,
                                                                level,
                                                              }
                                                            : null,
                                                        )
                                                      }
                                                    >
                                                      <PopoverTrigger asChild>
                                                        <button
                                                          type="button"
                                                          aria-label={t(
                                                            "pi.form.editThinkingLevel",
                                                            {
                                                              level: t(
                                                                `pi.form.thinkingLevels.${level}`,
                                                              ),
                                                            },
                                                          )}
                                                          className="group flex h-[42px] w-full items-center gap-3 border-b border-border/40 px-4 text-left text-sm transition-colors last:border-b-0 hover:bg-subtle"
                                                        >
                                                          <span className="flex-1">
                                                            {t(
                                                              `pi.form.thinkingLevels.${level}`,
                                                            )}
                                                          </span>
                                                          <span
                                                            className={
                                                              mode === "value"
                                                                ? "max-w-[18rem] truncate text-right font-mono text-xs text-fg-1"
                                                                : "text-xs text-fg-2"
                                                            }
                                                          >
                                                            {mode === "default"
                                                              ? t(
                                                                  "pi.form.thinkingLevelDefault",
                                                                )
                                                              : mode ===
                                                                  "unsupported"
                                                                ? t(
                                                                    "pi.form.thinkingLevelUnsupported",
                                                                  )
                                                                : mappedValue}
                                                          </span>
                                                          <PopoverAnchor
                                                            asChild
                                                          >
                                                            <span
                                                              className={`inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-md transition-[color,background-color,transform] duration-200 ${
                                                                popoverOpen
                                                                  ? "translate-x-0.5 bg-primary/10 text-primary"
                                                                  : "text-fg-3 group-hover:translate-x-0.5 group-hover:text-fg-2"
                                                              }`}
                                                            >
                                                              <ChevronRight className="h-3.5 w-3.5" />
                                                            </span>
                                                          </PopoverAnchor>
                                                        </button>
                                                      </PopoverTrigger>
                                                      <PopoverContent
                                                        side="left"
                                                        align="center"
                                                        sideOffset={10}
                                                        collisionPadding={24}
                                                        sticky="always"
                                                        className="pi-thinking-popover z-[1000] w-72 space-y-3 p-4 shadow-xl"
                                                      >
                                                        <p className="text-sm font-medium">
                                                          {t(
                                                            `pi.form.thinkingLevels.${level}`,
                                                          )}
                                                        </p>
                                                        <label className="flex cursor-pointer items-center gap-2.5 text-sm">
                                                          <input
                                                            type="radio"
                                                            name={`pi-thinking-level-mode-${model.key}-${level}`}
                                                            checked={
                                                              mode === "default"
                                                            }
                                                            onChange={() =>
                                                              updateThinkingLevelMode(
                                                                model.key,
                                                                level,
                                                                "default",
                                                              )
                                                            }
                                                            className="ui-radio"
                                                          />
                                                          {t(
                                                            "pi.form.thinkingLevelFollowDefault",
                                                          )}
                                                        </label>
                                                        <div className="flex items-center gap-2.5 text-sm">
                                                          <input
                                                            id={`pi-thinking-level-value-${model.key}-${level}`}
                                                            type="radio"
                                                            name={`pi-thinking-level-mode-${model.key}-${level}`}
                                                            checked={
                                                              mode === "value"
                                                            }
                                                            aria-label={t(
                                                              "pi.form.thinkingLevelMapTo",
                                                            )}
                                                            onChange={() =>
                                                              updateThinkingLevelMode(
                                                                model.key,
                                                                level,
                                                                "value",
                                                              )
                                                            }
                                                            className="ui-radio"
                                                          />
                                                          <label
                                                            htmlFor={`pi-thinking-level-value-${model.key}-${level}`}
                                                            className="shrink-0 cursor-pointer"
                                                          >
                                                            {t(
                                                              "pi.form.thinkingLevelMapTo",
                                                            )}
                                                          </label>
                                                          <ImeSafeInput
                                                            value={
                                                              typeof mappedValue ===
                                                              "string"
                                                                ? mappedValue
                                                                : level
                                                            }
                                                            onValueChange={(
                                                              next,
                                                            ) =>
                                                              updateThinkingLevelMap(
                                                                model.key,
                                                                (map) => ({
                                                                  ...map,
                                                                  [level]: next,
                                                                }),
                                                              )
                                                            }
                                                            onFocus={() =>
                                                              mode !==
                                                                "value" &&
                                                              updateThinkingLevelMode(
                                                                model.key,
                                                                level,
                                                                "value",
                                                              )
                                                            }
                                                            aria-label={t(
                                                              "pi.form.thinkingLevelValue",
                                                              {
                                                                level: t(
                                                                  `pi.form.thinkingLevels.${level}`,
                                                                ),
                                                              },
                                                            )}
                                                            className="h-8 min-w-0 flex-1 font-mono text-xs"
                                                          />
                                                        </div>
                                                        <label className="flex cursor-pointer items-center gap-2.5 text-sm">
                                                          <input
                                                            type="radio"
                                                            name={`pi-thinking-level-mode-${model.key}-${level}`}
                                                            checked={
                                                              mode ===
                                                              "unsupported"
                                                            }
                                                            onChange={() =>
                                                              updateThinkingLevelMode(
                                                                model.key,
                                                                level,
                                                                "unsupported",
                                                              )
                                                            }
                                                            className="ui-radio"
                                                          />
                                                          {t(
                                                            "pi.form.thinkingLevelMarkUnavailable",
                                                          )}
                                                        </label>
                                                      </PopoverContent>
                                                    </Popover>
                                                  );
                                                },
                                              )}
                                            </div>
                                          )}
                                      </div>
                                    )}
                                  </div>
                                )}
                              </>
                            )}
                          </SortablePiModelRow>
                        );
                      })}
                    </div>
                  </SortableContext>
                )}
              </div>
            </DndContext>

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
                  {t("providerForm.advancedOptionsToggle")}
                </Button>
              </CollapsibleTrigger>
              <CollapsibleContent className="space-y-6 pt-3">
                <RequestHeadersEditor
                  headers={providerHeaders}
                  onHeadersChange={handleProviderHeadersChange}
                />

                {isOmp && (
                  <Field
                    label={t("omp.form.discoveryType")}
                    htmlFor="omp-discovery-type"
                    help={t("omp.form.discoveryHint")}
                  >
                    <Select
                      value={ompDiscoveryType || OMP_DISCOVERY_OFF}
                      onValueChange={handleOmpDiscoveryChange}
                    >
                      <SelectTrigger id="omp-discovery-type" className="w-full">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value={OMP_DISCOVERY_OFF}>
                          {t("omp.form.discoveryOff")}
                        </SelectItem>
                        {OMP_DISCOVERY_TYPES.map(({ value, labelKey }) => (
                          <SelectItem key={value} value={value}>
                            {t(`omp.form.discoveryTypes.${labelKey}`)}
                          </SelectItem>
                        ))}
                        {ompDiscoveryType &&
                          !OMP_DISCOVERY_TYPES.some(
                            ({ value }) => value === ompDiscoveryType,
                          ) && (
                            <SelectItem value={ompDiscoveryType}>
                              {ompDiscoveryType}
                            </SelectItem>
                          )}
                      </SelectContent>
                    </Select>
                  </Field>
                )}

                <StructuredOptionsEditor
                  id="pi-provider-compat"
                  title={t("pi.form.compatibility")}
                  hint={t("pi.form.compatibilityHint")}
                  addLabel={t("pi.form.addCompatibilityOption")}
                  emptyLabel={t("pi.form.noCompatibilityOptions")}
                  keyLabel={t("pi.form.optionKey")}
                  valueLabel={t("pi.form.optionValue")}
                  keyPlaceholder="supportsDeveloperRole"
                  valuePlaceholder="false"
                  removeLabel={t("pi.form.removeCompatibilityOption")}
                  options={providerCompat}
                  onOptionsChange={handleProviderCompatChange}
                />
              </CollapsibleContent>
            </Collapsible>
          </fieldset>
        )}

        {hasConfigurationSelection &&
          !isStepcodeOfficial &&
          category !== "official" && (
            <ProviderProxyField
              id="pi-provider-proxy-url"
              value={proxyUrl}
              onChange={setProxyUrl}
              directOnly
            />
          )}

        {hasConfigurationSelection && !isStepcodeOfficial && isOmp && (
          <NativeConfigEditor
            appId="omp"
            file="models.yml"
            id={CONFIG_FIELD}
            value={ompText}
            onChange={handleOmpTextChange}
            error={ompErrorMessage}
          />
        )}
        {hasConfigurationSelection && !isStepcodeOfficial && !isOmp && (
          <FormField
            control={form.control}
            name="settingsConfig"
            render={() => (
              <FormItem className="space-y-2">
                <Label htmlFor={CONFIG_FIELD}>{t("provider.configJson")}</Label>
                <JsonEditor
                  id={CONFIG_FIELD}
                  ariaLabel={t("provider.configJson")}
                  value={settingsConfigText}
                  onChange={handleSettingsConfigChange}
                  height={
                    Math.max(1, settingsConfigText.split("\n").length) * 20 + 20
                  }
                  showValidation={true}
                  language="json"
                  darkMode={isDarkMode}
                />
                <FieldError
                  field={CONFIG_FIELD}
                  message={errorFor(CONFIG_FIELD)}
                />
                <FormMessage />
              </FormItem>
            )}
          />
        )}

        {showButtons && (
          <div className="flex justify-end gap-2">
            <Button type="button" variant="outline" onClick={onCancel}>
              {t("common.cancel")}
            </Button>
            <Button type="submit">{submitLabel}</Button>
          </div>
        )}
      </form>
    </Form>
  );
}

const verticalOnly: Modifier[] = [({ transform }) => ({ ...transform, x: 0 })];

interface PiModelDragHandle {
  setActivatorNodeRef: (element: HTMLElement | null) => void;
  attributes: DraggableAttributes;
  listeners: DraggableSyntheticListeners;
  isDragging: boolean;
}

/**
 * One sortable model row. The row itself only carries the sortable ref/transform;
 * `attributes` and `listeners` are handed to the caller so they end up on the
 * grip handle alone instead of the inputs and switches inside the row.
 */
function SortablePiModelRow({
  id,
  canDrag,
  className,
  children,
}: {
  id: string;
  canDrag: boolean;
  className?: string;
  children: (handle: PiModelDragHandle) => ReactNode;
}) {
  const {
    setNodeRef,
    setActivatorNodeRef,
    attributes,
    listeners,
    transform,
    transition,
    isDragging,
  } = useSortable({ id, disabled: !canDrag });
  const style: CSSProperties = {
    transform: CSS.Translate.toString(transform),
    transition,
  };

  return (
    <div
      ref={setNodeRef}
      style={style}
      className={cn(
        className,
        isDragging && "relative z-10 rounded-control bg-surface shadow-v7-md",
      )}
    >
      {children({ setActivatorNodeRef, attributes, listeners, isDragging })}
    </div>
  );
}

function Field({
  label,
  htmlFor,
  required,
  help,
  children,
}: {
  label: string;
  htmlFor: string;
  required?: boolean;
  /** 填写说明放进字段名后的「?」，不占页面。 */
  help?: string;
  children: React.ReactNode;
}) {
  const labelNode = (
    <Label htmlFor={htmlFor} className={required ? REQUIRED_LABEL : undefined}>
      {label}
    </Label>
  );
  return (
    <div className="space-y-2">
      {help ? (
        <div className="flex items-center gap-1">
          {labelNode}
          <HelpTip title={label}>{help}</HelpTip>
        </div>
      ) : (
        labelNode
      )}
      {children}
    </div>
  );
}
