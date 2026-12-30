import {
  useCallback,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
  type Ref,
} from "react";
import { useTranslation } from "react-i18next";
import { ArrowUp, ChevronDown, ChevronRight, Plus, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import { FormLabel } from "@/components/ui/form";
import { HelpTip } from "@/components/ui/help-tip";
import { HoverTip } from "@/components/ui/hover-tip";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  isProtectedLocalProxyHeaderName,
  isValidHttpHeaderName,
  isValidHttpHeaderValue,
} from "@/lib/requestOverrides";
import { toast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { useCommittableRef } from "@/hooks/useLatestRef";
import { useModelMetadataFill } from "@/hooks/useModelMetadataFill";
import {
  fetchModelsForConfig,
  showFetchModelsError,
  type FetchedModel,
} from "@/lib/api/model-fetch";
import {
  FetchedModelPicker,
  type FetchedModelSelection,
} from "./FetchedModelPicker";
import { fillAgyModel, metadataFilledAnything } from "./modelMetadataFill";
import { BillingMultiplierField } from "./BillingMultiplierField";
import { PeakPricingField } from "./PeakPricingField";
import { RequestHeadersEditor } from "./RequestHeadersEditor";
import {
  UpstreamStreamModeField,
  type UpstreamStreamModeChoice,
} from "./UpstreamStreamModeField";
import { normalizeRequestHeaders } from "./helpers/requestHeaders";
import {
  FieldError,
  fieldErrorProps,
  ModelDropdown,
  TokenLimitInput,
} from "./shared";
import { ReasoningLevelsPicker } from "./shared/ReasoningLevelsPicker";

/** 没填地址的 Key 卡走 Google 自己的 Gemini API（同后端 `GOOGLE_GEMINI_API_URL`） */
const GOOGLE_GEMINI_API_URL = "https://generativelanguage.googleapis.com";

/** agy 的上下文至少要是输出上限的这么多倍，否则每次对话都报错（同后端 `agy_direct`） */
const MIN_CONTEXT_TO_OUTPUT_RATIO = 2;

export type AgyWireProtocol = "genai" | "openai";

/** 推理强度变体的档位（同后端 `EFFORT_LEVELS`）；genai 不支持 max */
const EFFORT_LEVELS = ["low", "medium", "high", "xhigh", "max"] as const;
const GENAI_EFFORT_LEVELS = ["low", "medium", "high", "xhigh"] as const;
type EffortLevel = (typeof EFFORT_LEVELS)[number];

const isEffortLevel = (value: unknown): value is EffortLevel =>
  typeof value === "string" &&
  (EFFORT_LEVELS as readonly string[]).includes(value);

/**
 * 模型列表的一行：多一个只在前端用的行 id，删行时输入框不串位。可选项写进行的
 * `gateway.modelOptions[<模型 ID>]`，投影成 agy `models.list[]` 条目上的同名字段。
 */
export interface AgyModelRow {
  rowId: string;
  id: string;
  /** `displayName`：agy 选择器里显示的名字 */
  displayName?: string;
  /** `maxTokens`：上下文总长（输入框的字符串） */
  maxTokens?: string;
  /** `maxOutputTokens`：输出上限；agy 不认识的模型族不填只有 4096 */
  maxOutputTokens?: string;
  /**
   * `effortVariants`：路由模式下发布成 `<模型>@effort-<档位>` 的档位（有档位时不再发布原模型），
   * 代理去掉标记、覆盖强度。直连只有 Gemini 4 生效，后端写成 `<模型>-<档位>`。
   * 换成 genai 后用不到的 max 照旧保留（后端发布时跳过），换回 openai 还在。
   */
  effortVariants?: EffortLevel[];
  /** `defaultEffort`：这个模型是默认模型时，默认选的档位；没选后端按 medium、high、第一个取 */
  defaultEffort?: EffortLevel;
  /**
   * `supportsImages`：agy 才让 ID 里不含 gemini / claude / gpt 的模型读图片（#10219）。
   * 只有 genai 协议真把图片发给上游，openai 协议下后端不投影，这里照存。
   */
  supportsImages?: boolean;
  /**
   * 这个模型选项里表单不管的键，原样写回。`supportsThinking` 也在这里：
   * agy 1.5.20 打开它只是默认发 low、运行中（/effort、桌面版）调不了，
   * 表单不提供开关，手写的值照旧保留；要固定强度用路由模式的 `effortVariants`。
   */
  extra?: Record<string, unknown>;
}

let nextRowId = 0;

function modelRow(
  id = "",
  fields: Omit<AgyModelRow, "rowId" | "id"> = {},
): AgyModelRow {
  nextRowId += 1;
  return { rowId: `agy-model-${nextRowId}`, id, ...fields };
}

/**
 * 供应商行 `gateway` 对象的表单草稿。表单不管的键原样放在 `rest`，保存时写回，
 * 不因为编辑一次就丢掉。
 */
export interface AgyGatewayDraft {
  wireProtocol: AgyWireProtocol;
  /** Only converted gateways set meta.apiFormat. AGY itself uses genai. */
  apiFormat?: "openai_responses" | "anthropic" | "openai_chat";
  /** 模型 ID，第一行是默认模型 */
  models: AgyModelRow[];
  /** `customHeaders`；genai 协议下后端自动补 `x-goog-api-key`，不在这里显示 */
  headers: Record<string, string>;
  caCertPath: string;
  rest: Record<string, unknown>;
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  !!value && typeof value === "object" && !Array.isArray(value);

function rowFields(options: unknown): Omit<AgyModelRow, "rowId" | "id"> {
  if (!isRecord(options)) return {};
  const {
    displayName,
    maxTokens,
    maxOutputTokens,
    effortVariants,
    defaultEffort,
    supportsImages,
    ...extra
  } = options;
  const limit = (value: unknown) =>
    typeof value === "number" && value > 0 ? String(value) : undefined;
  return {
    displayName: typeof displayName === "string" ? displayName : undefined,
    maxTokens: limit(maxTokens),
    maxOutputTokens: limit(maxOutputTokens),
    effortVariants: Array.isArray(effortVariants)
      ? EFFORT_LEVELS.filter((level) => effortVariants.includes(level))
      : undefined,
    defaultEffort: isEffortLevel(defaultEffort) ? defaultEffort : undefined,
    supportsImages: supportsImages === true ? true : undefined,
    extra: Object.keys(extra).length > 0 ? extra : undefined,
  };
}

export function agyGatewayFromSettings(
  settings: unknown,
  apiFormat?: string,
): AgyGatewayDraft {
  const raw = isRecord(settings) ? settings.gateway : undefined;
  const gateway = isRecord(raw) ? raw : {};
  const {
    wireProtocol,
    models,
    defaultModel,
    modelOptions,
    customHeaders,
    caCertPath,
    ...rest
  } = gateway;
  const ids = Array.isArray(models)
    ? models.filter((id): id is string => typeof id === "string" && !!id.trim())
    : [];
  // 默认模型排到第一个，表单里「第一个就是默认」
  if (typeof defaultModel === "string" && ids.includes(defaultModel)) {
    ids.splice(ids.indexOf(defaultModel), 1);
    ids.unshift(defaultModel);
  }
  const options = isRecord(modelOptions) ? modelOptions : {};
  const headers: Record<string, string> = {};
  if (isRecord(customHeaders)) {
    for (const [name, headerValue] of Object.entries(customHeaders)) {
      if (typeof headerValue === "string") headers[name] = headerValue;
    }
  }
  return {
    wireProtocol: wireProtocol === "openai" ? "openai" : "genai",
    ...(apiFormat === "openai_responses" ||
    apiFormat === "anthropic" ||
    apiFormat === "openai_chat"
      ? { apiFormat }
      : {}),
    models: ids.map((id) => modelRow(id, rowFields(options[id.trim()]))),
    headers,
    caCertPath: typeof caCertPath === "string" ? caCertPath : "",
    rest,
  };
}

/** 草稿里的模型 ID：去空、去重，保持顺序（第一个是默认）。 */
export function agyModelIds(draft: AgyGatewayDraft): string[] {
  const ids: string[] = [];
  for (const row of draft.models) {
    const id = row.id.trim();
    if (id && !ids.includes(id)) ids.push(id);
  }
  return ids;
}

/** 输入框里的数字：空串是没填（undefined），不是正整数是 NaN。 */
function parseLimit(text: string | undefined): number | undefined {
  const trimmed = text?.trim() ?? "";
  if (!trimmed) return undefined;
  return /^\d+$/.test(trimmed) && Number(trimmed) > 0
    ? Number(trimmed)
    : Number.NaN;
}

export type AgyModelIssue =
  | "limitInvalid"
  | "outputNeedsContext"
  | "contextTooSmall"
  | "contextRequired";

/** 每种问题的提示文案 */
export const AGY_MODEL_ISSUE_KEYS: Record<AgyModelIssue, string> = {
  limitInvalid: "provider.form.agy.limitInvalid",
  outputNeedsContext: "provider.form.agy.outputNeedsContext",
  contextTooSmall: "provider.form.agy.contextTooSmall",
  contextRequired: "provider.form.agy.contextRequired",
};

/**
 * agy 1.5.20 只按模型 ID 里的这几个词认出模型族、自带上下文长度；
 * 其余模型没写 `maxTokens` 时每次对话都报 `maxMessageTokens must be positive`。
 */
const AGY_KNOWN_FAMILY = /gemini|gpt|claude/i;

/** 一行的上下文 / 输出上限不合 agy 的要求时返回原因（i18n key 的末段）。 */
export function agyModelRowIssue(row: AgyModelRow): AgyModelIssue | null {
  const context = parseLimit(row.maxTokens);
  const output = parseLimit(row.maxOutputTokens);
  if (Number.isNaN(context) || Number.isNaN(output)) return "limitInvalid";
  if (context === undefined) {
    if (output !== undefined) return "outputNeedsContext";
    const id = row.id.trim();
    return !id || AGY_KNOWN_FAMILY.test(id) ? null : "contextRequired";
  }
  if (output === undefined) return null;
  return context < output * MIN_CONTEXT_TO_OUTPUT_RATIO
    ? "contextTooSmall"
    : null;
}

/** 上下文 / 输出上限有问题的模型行（空行保存时会去掉，不算），提交前拦下。 */
export const agyRowsWithIssue = (draft: AgyGatewayDraft): AgyModelRow[] =>
  draft.models.filter((row) => row.id.trim() && agyModelRowIssue(row));

/** 一行的上下文输入框 id */
export const agyContextField = (row: AgyModelRow) => `${row.rowId}-context`;

export interface AgyGatewayFieldsActions {
  /** 展开一行模型的选项：上下文 / 输出上限有问题时先让用户看到 */
  expandModel: (rowId: string) => void;
  expandAdvanced: () => void;
}

function rowOptions(row: AgyModelRow): Record<string, unknown> | undefined {
  const options: Record<string, unknown> = { ...row.extra };
  const displayName = row.displayName?.trim();
  if (displayName) options.displayName = displayName;
  for (const [key, text] of [
    ["maxTokens", row.maxTokens],
    ["maxOutputTokens", row.maxOutputTokens],
  ] as const) {
    const value = parseLimit(text);
    if (value !== undefined && !Number.isNaN(value)) options[key] = value;
  }
  const levels = row.effortVariants?.filter(isEffortLevel) ?? [];
  if (levels.length > 0) options.effortVariants = levels;
  if (row.defaultEffort && levels.includes(row.defaultEffort)) {
    options.defaultEffort = row.defaultEffort;
  }
  if (row.supportsImages) options.supportsImages = true;
  return Object.keys(options).length > 0 ? options : undefined;
}

/** 草稿 → 行的 `gateway` 对象；全是默认值时返回 undefined，不往行里多写一个空对象 */
export function agyGatewayToSettings(
  draft: AgyGatewayDraft,
): Record<string, unknown> | undefined {
  const gateway: Record<string, unknown> = { ...draft.rest };
  if (draft.wireProtocol === "openai") gateway.wireProtocol = "openai";
  const ids = agyModelIds(draft);
  if (ids.length > 0) {
    gateway.models = ids;
    gateway.defaultModel = ids[0];
    const modelOptions: Record<string, unknown> = {};
    for (const id of ids) {
      // 同一 ID 填了两行时取第一行，和 agyModelIds 的去重一致
      const row = draft.models.find((other) => other.id.trim() === id);
      const options = row && rowOptions(row);
      if (options) modelOptions[id] = options;
    }
    if (Object.keys(modelOptions).length > 0) {
      gateway.modelOptions = modelOptions;
    }
  }
  const headers = normalizeRequestHeaders(draft.headers);
  if (Object.keys(headers).length > 0) gateway.customHeaders = headers;
  const caCertPath = draft.caCertPath.trim();
  if (caCertPath) gateway.caCertPath = caCertPath;
  return Object.keys(gateway).length > 0 ? gateway : undefined;
}

// 取模型列表和路由请求（apply_agy_row_headers）用同一套鉴权规则，保留直连配置。
function agyModelFetchHeaders(headers: AgyGatewayDraft["headers"]) {
  const result: Record<string, string> = {};
  for (const [name, raw] of Object.entries(normalizeRequestHeaders(headers))) {
    const key = name.toLowerCase();
    const value = raw.trim();
    if (
      !value ||
      !isValidHttpHeaderName(name) ||
      !isValidHttpHeaderValue(value) ||
      key === "copilot-session-token" ||
      (key !== "x-goog-api-key" && isProtectedLocalProxyHeaderName(key))
    ) {
      continue;
    }
    result[name] = value;
  }
  return result;
}

interface AgyGatewayFieldsProps {
  value: AgyGatewayDraft;
  onChange: (value: AgyGatewayDraft) => void;
  apiKey: string;
  baseUrl: string;
  upstreamStreamMode: UpstreamStreamModeChoice;
  onUpstreamStreamModeChange: (value: UpstreamStreamModeChoice) => void;
  /** 费用倍率：只作用于经本地路由的请求；不传就不显示 */
  billingMultiplier?: string;
  onBillingMultiplierChange?: (value: string) => void;
  /** DeepSeek 峰谷计价；不传 onPeakPricingChange 就不显示 */
  peakPricing?: boolean;
  onPeakPricingChange?: (value: boolean | undefined) => void;
  actionsRef?: Ref<AgyGatewayFieldsActions>;
  errorFor?: (field: string) => string | undefined;
}

/**
 * Antigravity 第三方卡的网关选项：写进 `~/.gemini/config/config.json` 的 `gateway` / `models`
 * / `caCertPath`。网关只认模型 ID，不认 agy 清单里的显示名，所以取模型列表直接问接口。
 */
export function AgyGatewayFields({
  value,
  onChange,
  apiKey,
  baseUrl,
  upstreamStreamMode,
  onUpstreamStreamModeChange,
  billingMultiplier = "",
  onBillingMultiplierChange,
  peakPricing,
  onPeakPricingChange,
  actionsRef,
  errorFor,
}: AgyGatewayFieldsProps) {
  const { t } = useTranslation();
  const [fetchedModels, setFetchedModels] = useState<FetchedModel[]>([]);
  const [isFetching, setIsFetching] = useState(false);
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set());
  // 填过高级选项时直接展开，不自动收起
  const hasAdvancedValue =
    Object.keys(value.headers).length > 0 ||
    value.caCertPath.trim() !== "" ||
    upstreamStreamMode !== "auto" ||
    billingMultiplier.trim() !== "" ||
    peakPricing !== undefined;
  const [advancedExpanded, setAdvancedExpanded] = useState(hasAdvancedValue);
  useEffect(() => {
    if (hasAdvancedValue) setAdvancedExpanded(true);
  }, [hasAdvancedValue]);
  useImperativeHandle(
    actionsRef,
    () => ({
      expandModel: (rowId) => setExpanded((prev) => new Set(prev).add(rowId)),
      expandAdvanced: () => setAdvancedExpanded(true),
    }),
    [],
  );
  // 元数据补全可能晚到，补的时候按最新的草稿改；commit 先写 ref 再通知父组件
  const [valueRef, commit] = useCommittableRef(value, onChange);
  const upstream = value.apiFormat ?? value.wireProtocol;
  const modelBaseUrl =
    baseUrl.trim() || (upstream === "genai" ? GOOGLE_GEMINI_API_URL : "");

  // 切换网关、账号、协议或请求头时只清候选列表，保留已配置的行。旧请求即使晚到也不能
  // 打开选择框、弹错或结束新请求的加载状态（同 ZCodeFormFields）。
  const modelFetchGeneration = useRef(0);
  useEffect(() => {
    setFetchedModels((prev) => (prev.length ? [] : prev));
    setIsFetching(false);
    return () => {
      modelFetchGeneration.current += 1;
    };
  }, [apiKey, modelBaseUrl, upstream, value.headers]);

  const handleFetch = useCallback(() => {
    if (!apiKey.trim() || !modelBaseUrl) {
      showFetchModelsError(null, t, {
        hasApiKey: !!apiKey.trim(),
        hasBaseUrl: !!modelBaseUrl,
      });
      return;
    }
    const generation = ++modelFetchGeneration.current;
    setIsFetching(true);
    fetchModelsForConfig(modelBaseUrl, apiKey, false, undefined, undefined, {
      apiFormat:
        upstream === "genai"
          ? "google-generative-ai"
          : upstream === "anthropic"
            ? "anthropic-messages"
            : undefined,
      requestHeaders: agyModelFetchHeaders(value.headers),
    })
      .then((models) => {
        if (generation !== modelFetchGeneration.current) return;
        setFetchedModels(models);
        // 拉到了就在选择弹窗里列出来，和其他用弹窗的表单一样不再弹成功提示
        if (models.length === 0) {
          toast.info(t("providerForm.fetchModelsEmpty"));
        }
      })
      .catch((err) => {
        if (generation !== modelFetchGeneration.current) return;
        showFetchModelsError(err, t);
      })
      .finally(() => {
        if (generation === modelFetchGeneration.current) setIsFetching(false);
      });
  }, [apiKey, modelBaseUrl, upstream, value.headers, t]);

  const fillModelMetadata = useModelMetadataFill({
    baseUrl: modelBaseUrl,
    presets: () => [],
    prefetch: fetchedModels.length > 0,
  });
  const fillRow = (rowId: string, id: string, silent?: boolean) =>
    fillModelMetadata(
      id,
      (metadata) => {
        const current = valueRef.current;
        const row = current.models.find((other) => other.rowId === rowId);
        // 补全晚到时这一行可能已经删了或改成别的模型
        if (!row || row.id.trim() !== id) return false;
        const filled = fillAgyModel(row, metadata, EFFORT_LEVELS);
        if (!metadataFilledAnything(row, filled)) return false;
        const next = {
          ...current,
          models: current.models.map((other) =>
            other.rowId === rowId ? filled : other,
          ),
        };
        commit(next);
        return true;
      },
      { silent },
    );

  // 按 ref 里最新的草稿改：同一次点击连着改两次（改档位、清默认档位）时后一次不覆盖前一次。
  const setRows = (models: AgyModelRow[]) =>
    commit({ ...valueRef.current, models });
  const updateRow = (rowId: string, patch: Partial<AgyModelRow>) =>
    setRows(
      valueRef.current.models.map((row) =>
        row.rowId === rowId ? { ...row, ...patch } : row,
      ),
    );
  const effortLevels: readonly EffortLevel[] =
    value.wireProtocol === "openai" ? EFFORT_LEVELS : GENAI_EFFORT_LEVELS;
  // 当前协议用不到的档位（genai 下的 max）不在下拉里，改选时照旧保留。
  const setEffortVariants = (
    row: AgyModelRow,
    picked: string[] | undefined,
  ) => {
    const chosen = new Set<string>([
      ...(row.effortVariants ?? []).filter(
        (level) => !effortLevels.includes(level),
      ),
      ...(picked ?? []),
    ]);
    updateRow(row.rowId, {
      effortVariants: EFFORT_LEVELS.filter((level) => chosen.has(level)),
    });
  };
  const toggleExpanded = (rowId: string) =>
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(rowId)) next.delete(rowId);
      else next.add(rowId);
      return next;
    });

  // 和 agyModelIds 保存时一致，跳过空行后第一项才是默认模型。
  const defaultRow = value.models.find((row) => row.id.trim());

  // 弹窗里勾选的增删：新勾的追加到末尾，取消勾选的移除
  const applyFetchedModels = ({ add, remove }: FetchedModelSelection) => {
    const kept = value.models.filter((row) => !remove.includes(row.id.trim()));
    const existing = new Set(kept.map((row) => row.id.trim()));
    const added = add
      .filter((id) => !existing.has(id))
      .map((id) => modelRow(id));
    setRows([...kept, ...added]);
    // 弹窗里已经显示过这些参数，补完不再提示
    for (const row of added) fillRow(row.rowId, row.id, true);
  };

  return (
    <>
      <div className="space-y-2">
        <div className="flex items-center gap-0.5">
          <Label htmlFor="agy-wire-protocol">
            {t("providerForm.apiFormat")}
          </Label>
          <HelpTip title={t("providerForm.apiFormat")}>
            {t("provider.form.agy.protocolHelp")}
          </HelpTip>
        </div>
        <Select
          value={upstream}
          onValueChange={(next) => {
            if (next === "genai" || next === "openai") {
              commit({ ...value, wireProtocol: next, apiFormat: undefined });
            } else if (
              next === "openai_responses" ||
              next === "anthropic" ||
              next === "openai_chat"
            ) {
              commit({ ...value, wireProtocol: "genai", apiFormat: next });
            }
          }}
        >
          <SelectTrigger
            id="agy-wire-protocol"
            {...fieldErrorProps(
              "agy-wire-protocol",
              errorFor?.("agy-wire-protocol"),
            )}
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="genai">
              {t("provider.form.agy.protocolGenai")}
            </SelectItem>
            <SelectItem value="openai">
              {t("provider.form.agy.protocolOpenai")}
            </SelectItem>
            <SelectItem value="openai_responses">
              {t("provider.form.agy.protocolResponses")}
            </SelectItem>
            <SelectItem value="anthropic">
              {t("provider.form.agy.protocolMessages")}
            </SelectItem>
            <SelectItem value="openai_chat">
              {t("provider.form.agy.protocolChat")}
            </SelectItem>
          </SelectContent>
        </Select>
        <FieldError
          field="agy-wire-protocol"
          message={errorFor?.("agy-wire-protocol")}
        />
      </div>

      <div className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-0.5">
            <FormLabel>{t("provider.form.agy.models")}</FormLabel>
            <HelpTip title={t("provider.form.agy.models")}>
              {value.apiFormat
                ? t("provider.form.agy.routedModelsHelp")
                : t("provider.form.agy.modelsHelp")}
            </HelpTip>
          </div>
          <div className="flex flex-wrap gap-2">
            <FetchedModelPicker
              models={fetchedModels}
              configuredModelIds={agyModelIds(value)}
              onApply={applyFetchedModels}
              onFetch={handleFetch}
              isFetching={isFetching}
              metadataSource={{ baseUrl: modelBaseUrl }}
            />
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => setRows([...value.models, modelRow()])}
              className="h-7 gap-1"
            >
              <Plus className="h-3.5 w-3.5" />
              {t("providerForm.addStackModel", { defaultValue: "手动添加" })}
            </Button>
          </div>
        </div>

        {value.models.length === 0 ? (
          <p className="text-xs leading-relaxed text-fg-2">
            {value.apiFormat
              ? t("provider.form.agy.routedModelsEmpty")
              : t("provider.form.agy.modelsEmpty")}
          </p>
        ) : (
          <div className="space-y-2">
            {value.models.map((row) => {
              const isDefault = row === defaultRow;
              const showHeliumHint = row.id.trim() === "gemini-4-helium";
              const idError = errorFor?.(row.rowId);
              const isExpanded = expanded.has(row.rowId);
              const issue = agyModelRowIssue(row);
              return (
                <div key={row.rowId} className="space-y-2">
                  <div className="flex items-center gap-1">
                    <HoverTip content={t("provider.form.agy.modelOptions")}>
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        aria-label={t("provider.form.agy.modelOptions")}
                        aria-expanded={isExpanded}
                        className={cn(issue && "text-destructive")}
                        onClick={() => toggleExpanded(row.rowId)}
                      >
                        <ChevronRight
                          className={cn(
                            "h-4 w-4 transition-transform",
                            isExpanded && "rotate-90",
                          )}
                        />
                      </Button>
                    </HoverTip>
                    <Input
                      id={row.rowId}
                      aria-describedby={
                        [
                          isDefault && `${row.rowId}-default`,
                          showHeliumHint && `${row.rowId}-helium`,
                        ]
                          .filter(Boolean)
                          .join(" ") || undefined
                      }
                      {...fieldErrorProps(row.rowId, idError)}
                      value={row.id}
                      onChange={(event) =>
                        updateRow(row.rowId, { id: event.target.value })
                      }
                      onBlur={(event) => {
                        const id = event.target.value.trim();
                        if (id) fillRow(row.rowId, id);
                      }}
                      placeholder="gemini-3.8-flash"
                      aria-label={t("provider.form.agy.models")}
                      autoComplete="off"
                      className="min-w-0 flex-1"
                    />
                    {fetchedModels.length > 0 && (
                      <ModelDropdown
                        models={fetchedModels}
                        onSelect={(id) => {
                          updateRow(row.rowId, { id });
                          fillRow(row.rowId, id);
                        }}
                      />
                    )}
                    <div className="flex w-20 shrink-0 justify-center">
                      {isDefault ? (
                        <span
                          id={`${row.rowId}-default`}
                          className="rounded-control bg-action-soft px-1.5 py-0.5 text-center text-caption font-medium leading-[14px] text-action-text"
                        >
                          {t("provider.form.agy.defaultModel")}
                        </span>
                      ) : row.id.trim() ? (
                        <HoverTip
                          content={t("provider.form.agy.setDefaultModel")}
                        >
                          <Button
                            type="button"
                            variant="ghost"
                            size="icon"
                            aria-label={t("provider.form.agy.setDefaultModel")}
                            onClick={() =>
                              setRows([
                                row,
                                ...value.models.filter(
                                  (other) => other.rowId !== row.rowId,
                                ),
                              ])
                            }
                          >
                            <ArrowUp className="h-4 w-4" />
                          </Button>
                        </HoverTip>
                      ) : null}
                    </div>
                    <HoverTip content={t("common.delete")}>
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        aria-label={t("common.delete")}
                        onClick={() =>
                          setRows(
                            value.models.filter(
                              (other) => other.rowId !== row.rowId,
                            ),
                          )
                        }
                      >
                        <Trash2 className="h-4 w-4" />
                      </Button>
                    </HoverTip>
                  </div>

                  <FieldError
                    field={row.rowId}
                    message={idError}
                    className="ml-9 [overflow-wrap:anywhere]"
                  />
                  {showHeliumHint && (
                    <p
                      id={`${row.rowId}-helium`}
                      className="ml-10 text-caption text-fg-2"
                    >
                      {t("provider.form.agy.effortHeliumIdHint")}
                    </p>
                  )}
                  {isExpanded && (
                    <div className="ml-10 space-y-2 border-l border-border pl-3">
                      <div className="hidden grid-cols-4 gap-2 px-1 text-xs font-medium text-fg-2 sm:grid">
                        <span>{t("provider.form.agy.displayName")}</span>
                        <span className="flex items-center gap-0.5">
                          {t("providerForm.tokenLimits.contextWindow")}
                          <HelpTip
                            title={t("providerForm.tokenLimits.contextWindow")}
                          >
                            {t("provider.form.agy.limitsHelp")}
                          </HelpTip>
                        </span>
                        <span>
                          {t("providerForm.tokenLimits.maxOutputTokens")}
                        </span>
                        <span className="flex items-center gap-0.5">
                          {t("provider.form.agy.effortVariants")}
                          <HelpTip
                            title={t("provider.form.agy.effortVariants")}
                          >
                            {t("provider.form.agy.effortVariantsHelp")}
                          </HelpTip>
                        </span>
                      </div>
                      <div className="grid grid-cols-1 gap-2 sm:grid-cols-4">
                        <Input
                          value={row.displayName ?? ""}
                          onChange={(event) =>
                            updateRow(row.rowId, {
                              displayName: event.target.value,
                            })
                          }
                          placeholder={t("provider.form.agy.displayName")}
                          aria-label={t("provider.form.agy.displayName")}
                          autoComplete="off"
                        />
                        <TokenLimitInput
                          id={agyContextField(row)}
                          ariaLabel={t(
                            "providerForm.tokenLimits.contextWindow",
                          )}
                          kind="context"
                          value={row.maxTokens}
                          onChange={(maxTokens) =>
                            updateRow(row.rowId, { maxTokens })
                          }
                        />
                        <TokenLimitInput
                          kind="output"
                          value={row.maxOutputTokens}
                          onChange={(maxOutputTokens) =>
                            updateRow(row.rowId, { maxOutputTokens })
                          }
                        />
                        <ReasoningLevelsPicker
                          options={effortLevels}
                          levels={row.effortVariants}
                          defaultLevel={row.defaultEffort}
                          // 默认档位只对默认模型有用
                          onDefaultLevelChange={
                            isDefault
                              ? (level) =>
                                  updateRow(row.rowId, {
                                    defaultEffort: isEffortLevel(level)
                                      ? level
                                      : undefined,
                                  })
                              : undefined
                          }
                          onLevelsChange={(levels) =>
                            setEffortVariants(row, levels)
                          }
                          ariaLabel={t("provider.form.agy.effortVariants")}
                        />
                      </div>
                      <div className="space-y-1 px-1">
                        <div className="flex items-center gap-2.5">
                          <Switch
                            id={`agy-images-${row.rowId}`}
                            checked={
                              value.wireProtocol === "genai" &&
                              row.supportsImages === true
                            }
                            disabled={value.wireProtocol !== "genai"}
                            onCheckedChange={(checked) =>
                              updateRow(row.rowId, {
                                supportsImages: checked ? true : undefined,
                              })
                            }
                          />
                          <Label
                            htmlFor={`agy-images-${row.rowId}`}
                            className="cursor-pointer text-xs font-medium text-fg-2"
                          >
                            {t("provider.form.agy.imageInput")}
                          </Label>
                          <HelpTip title={t("provider.form.agy.imageInput")}>
                            {t("provider.form.agy.imageInputHelp")}
                          </HelpTip>
                        </div>
                        {/* 后果留在页面上：openai 协议下 agy 不把图片发给上游 */}
                        {value.wireProtocol !== "genai" && (
                          <p className="text-caption text-fg-2">
                            {t("provider.form.agy.imageInputGenaiOnly")}
                          </p>
                        )}
                      </div>
                      {issue && (
                        <p className="text-caption text-destructive">
                          {t(AGY_MODEL_ISSUE_KEYS[issue])}
                        </p>
                      )}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>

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
        <CollapsibleContent className="space-y-4 pt-2">
          {onPeakPricingChange && (
            <PeakPricingField
              id="agy-peak-pricing"
              value={peakPricing}
              baseUrl={baseUrl}
              onChange={onPeakPricingChange}
            />
          )}
          {onBillingMultiplierChange && (
            <BillingMultiplierField
              id="agy-billing-multiplier"
              value={billingMultiplier}
              onChange={onBillingMultiplierChange}
            />
          )}
          <RequestHeadersEditor
            headers={value.headers}
            onHeadersChange={(headers) => commit({ ...value, headers })}
          />

          <div className="space-y-2">
            <div className="flex items-center gap-0.5">
              <Label htmlFor="agy-ca-cert">
                {t("provider.form.agy.caCertPath")}
              </Label>
              <HelpTip title={t("provider.form.agy.caCertPath")}>
                {t("provider.form.agy.caCertPathHelp")}
              </HelpTip>
            </div>
            <Input
              id="agy-ca-cert"
              type="text"
              value={value.caCertPath}
              onChange={(e) => commit({ ...value, caCertPath: e.target.value })}
              placeholder="/path/to/ca.pem"
              autoComplete="off"
            />
            {/* 后果留在页面上：代理连上游不带用户的 CA，填了就只能直连 */}
            <p className="text-caption text-fg-2">
              {t("provider.form.agy.caCertDirectOnly")}
            </p>
          </div>
          <div className="space-y-3 border-t border-border pt-3">
            <p className="text-xs leading-relaxed text-fg-2">
              {t("codexConfig.routeOnlySettingsHint")}
            </p>
            <UpstreamStreamModeField
              id="agy-upstream-stream-mode"
              value={upstreamStreamMode}
              onChange={onUpstreamStreamModeChange}
            />
          </div>
        </CollapsibleContent>
      </Collapsible>
    </>
  );
}
