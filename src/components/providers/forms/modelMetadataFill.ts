// 从拉取列表选中模型后，把查到的已知参数换成各应用的字段格式补进这一行。
// 统一规则：只补空着的字段，用户填过的值一律不动；布尔和模态只往「支持」方向补。

import type { KnownModelMetadata } from "@/lib/modelMetadata";
import type {
  CodexCatalogModel,
  OpenClawModel,
  OpenCodeModel,
  ZCodeModel,
} from "@/types";
import type { HermesModel } from "@/config/hermesProviderPresets";
import {
  workbuddyThinkingFields,
  type WorkBuddyModel,
} from "@/config/workbuddyProviderPresets";
import type { CodebuddyModelConfig } from "@/config/codebuddyProviderPresets";
import type { KimiProviderConfig } from "@/config/kimiProviderPresets";
import type { QoderModel } from "@/lib/api/qoder";
import {
  PI_THINKING_LEVELS,
  type PiThinkingLevelMap,
} from "@/config/piThinkingProfiles";

/** 补全前后是否不同：没补上任何字段时不提示用户。 */
export const metadataFilledAnything = (before: unknown, after: unknown) =>
  JSON.stringify(before) !== JSON.stringify(after);

const isBlank = (value: unknown) =>
  value === undefined || value === null || String(value).trim() === "";

/** 只认文字和图片两种输入（Codex / OpenClaw / Pi 的模态字段只有这两种）。 */
function textImageModalities(
  modalities: string[] | undefined,
): string[] | undefined {
  if (!modalities) return undefined;
  return modalities.includes("image") ? ["text", "image"] : ["text"];
}

export function fillCodexCatalogModel<T extends CodexCatalogModel>(
  row: T,
  metadata: KnownModelMetadata,
  knownLevels: readonly string[],
): T {
  const next = { ...row };
  if (isBlank(row.contextWindow) && metadata.contextWindow) {
    next.contextWindow = String(metadata.contextWindow);
  }
  if (!row.reasoningLevels?.length && metadata.reasoningEfforts) {
    // 按 Codex 的档位顺序排，丢掉它不认识的值。
    const levels = knownLevels.filter((level) =>
      metadata.reasoningEfforts?.includes(level),
    );
    if (levels.length > 0) next.reasoningLevels = levels;
  }
  // 只补「支持图片」：没写时后端按注册表判断、认不出就当支持；查到只收文字就写
  // ["text"] 会关掉 Codex 的图片入口，而编辑界面又没有改回来的地方（#8682）。
  // 查到收音频的一并写上 audio，Codex 才会把音频附件当音频发，而不是发成文件路径。
  if (!row.inputModalities && metadata.inputModalities?.includes("image")) {
    next.inputModalities = metadata.inputModalities.includes("audio")
      ? ["text", "image", "audio"]
      : ["text", "image"];
  }
  return next;
}

export function fillOpenClawModel(
  model: OpenClawModel,
  metadata: KnownModelMetadata,
): OpenClawModel {
  const next = { ...model };
  if (isBlank(model.contextWindow) && metadata.contextWindow) {
    next.contextWindow = metadata.contextWindow;
  }
  if (isBlank(model.maxTokens) && metadata.maxOutputTokens) {
    next.maxTokens = metadata.maxOutputTokens;
  }
  if (model.reasoning === undefined && metadata.reasoning !== undefined) {
    next.reasoning = metadata.reasoning;
  } else if (metadata.reasoning === true) {
    next.reasoning = true;
  }
  if (!model.input?.length) {
    const input = textImageModalities(metadata.inputModalities);
    if (input) next.input = input;
  } else if (
    metadata.inputModalities?.includes("image") &&
    !model.input.includes("image")
  ) {
    // 新建的行默认只有 text，模型支持图片就补上。
    next.input = [...model.input, "image"];
  }
  if (!model.cost && metadata.cost) {
    next.cost = { ...metadata.cost };
  }
  return next;
}

/**
 * WorkBuddy models.json 条目：数字只补空的，推理和图片输入只往「支持」补
 * （新建的行默认 `supportsImages: false`，模型支持图片就改成 true）。
 */
export function fillWorkBuddyModel(
  model: WorkBuddyModel,
  metadata: KnownModelMetadata,
  baseUrl: string,
): WorkBuddyModel {
  let next = { ...model };
  if (isBlank(model.maxInputTokens) && metadata.contextWindow) {
    next.maxInputTokens = metadata.contextWindow;
  }
  if (isBlank(model.maxOutputTokens) && metadata.maxOutputTokens) {
    next.maxOutputTokens = metadata.maxOutputTokens;
  }
  if (metadata.reasoning === true) next.supportsReasoning = true;
  if (metadata.inputModalities?.includes("image")) next.supportsImages = true;
  // 思考强度：WorkBuddy CLI 内置 pi-ai，档位映射与 Pi 同规则补，只是不往条目里补
  // compat（预设映射要靠 compat 才成立时跳过）。用户已有映射或强度的不动。
  if (next.supportsReasoning && !model.reasoning && !model.thinkingLevelMap) {
    const effective: PiProviderProtocol = {
      api: "openai-completions",
      baseUrl,
      providerId: "",
      compat: {},
    };
    const preset = piPresetThinkingFor(metadata.piThinking, effective);
    const map =
      preset && Object.keys(preset.missingCompat).length === 0
        ? preset.map
        : piSendsReasoningEffort(effective)
          ? piThinkingLevelMapFromEfforts(metadata.reasoningEfforts)
          : undefined;
    if (map) next = { ...next, ...workbuddyThinkingFields(map) };
  }
  return next;
}

export function fillHermesModel(
  model: HermesModel,
  metadata: KnownModelMetadata,
): HermesModel {
  const next = { ...model };
  if (isBlank(model.context_length) && metadata.contextWindow) {
    next.context_length = metadata.contextWindow;
  }
  // 只补 true：没写时 Hermes 自己查目录，用户明确写的 false 也不动。
  if (
    model.supports_vision === undefined &&
    metadata.inputModalities?.includes("image")
  ) {
    next.supports_vision = true;
  }
  return next;
}

export function fillOpenCodeModel(
  model: OpenCodeModel,
  metadata: KnownModelMetadata,
): OpenCodeModel {
  const next = { ...model };
  const limit = { ...(model.limit ?? {}) };
  if (isBlank(limit.context) && metadata.contextWindow) {
    limit.context = metadata.contextWindow;
  }
  if (isBlank(limit.output) && metadata.maxOutputTokens) {
    limit.output = metadata.maxOutputTokens;
  }
  if (Object.keys(limit).length > 0) next.limit = limit;
  if (model.modalities === undefined && metadata.inputModalities) {
    next.modalities = {
      input: metadata.inputModalities,
      output: metadata.outputModalities ?? ["text"],
    };
  }
  // OpenCode 只给 reasoning 为真的模型生成思考档位（ctrl+t）。只补 true：
  // 写 false 会盖住 models.dev 同名条目，用户明确写的 false 也不动。
  if (model.reasoning === undefined && metadata.reasoning === true) {
    next.reasoning = true;
  }
  return next;
}

/**
 * ZCode 的模型结构与 OpenCode 同形（limit/modalities），reasoning 是带
 * `enabled` 的对象。规则同全局：只补空字段；reasoning 只往「支持」方向补，
 * 用户明确写的 false 不动。
 */
export function fillZCodeModel(
  model: ZCodeModel,
  metadata: KnownModelMetadata,
): ZCodeModel {
  const next = { ...model };
  const limit = { ...(model.limit ?? {}) };
  if (isBlank(limit.context) && metadata.contextWindow) {
    limit.context = metadata.contextWindow;
  }
  if (isBlank(limit.output) && metadata.maxOutputTokens) {
    limit.output = metadata.maxOutputTokens;
  }
  if (Object.keys(limit).length > 0) next.limit = limit;
  if (model.modalities === undefined && metadata.inputModalities) {
    next.modalities = {
      input: metadata.inputModalities,
      output: metadata.outputModalities ?? ["text"],
    };
  }
  if (model.reasoning === undefined && metadata.reasoning === true) {
    next.reasoning = { enabled: true };
  }
  return next;
}

type KimiModel = KimiProviderConfig["models"][string];

/**
 * Kimi 的 `max_context_size` 是必填项，新加的行先带一个占位值；`replaceContext`
 * 为真表示这一行的窗口还是占位值、可以换成查到的值。能力只往「支持」方向补，
 * 和 Kimi 按目录导入模型时的取法一致（`image_in` 看输入模态，`thinking` 看
 * reasoning）。
 */
export function fillKimiModel(
  model: KimiModel,
  metadata: KnownModelMetadata,
  { replaceContext }: { replaceContext: boolean },
): KimiModel {
  const next = { ...model };
  if (replaceContext && metadata.contextWindow) {
    next.max_context_size = metadata.contextWindow;
  }
  const capabilities = new Set(model.capabilities ?? []);
  if (metadata.inputModalities?.includes("image")) capabilities.add("image_in");
  if (metadata.reasoning === true) capabilities.add("thinking");
  if (capabilities.size > (model.capabilities?.length ?? 0)) {
    next.capabilities = [...capabilities];
  }
  return next;
}

/**
 * Qoder settings.json 里的一条模型：空着的上下文窗口和最大输出才补；图片输入只往
 * 「支持」方向补。思考模式要按协议选（预算 / 自适应），不自动开。
 */
export function fillQoderModel(
  model: QoderModel,
  metadata: KnownModelMetadata,
): QoderModel {
  const next = { ...model };
  if (isBlank(model.contextWindow) && metadata.contextWindow) {
    next.contextWindow = metadata.contextWindow;
  }
  if (isBlank(model.maxOutputTokens) && metadata.maxOutputTokens) {
    next.maxOutputTokens = metadata.maxOutputTokens;
  }
  if (
    metadata.inputModalities?.includes("image") &&
    !model.capabilities?.vision
  ) {
    next.capabilities = { ...model.capabilities, vision: true };
  }
  return next;
}

/**
 * CodeBuddy models.json 的一条模型：上下文窗口当作最大输入，空着的 token 上限才补；
 * 图片输入和推理只往「支持」方向补。
 */
export function fillCodebuddyModel(
  model: CodebuddyModelConfig,
  metadata: KnownModelMetadata,
): CodebuddyModelConfig {
  const next = { ...model };
  if (isBlank(model.maxInputTokens) && metadata.contextWindow) {
    next.maxInputTokens = metadata.contextWindow;
  }
  if (isBlank(model.maxOutputTokens) && metadata.maxOutputTokens) {
    next.maxOutputTokens = metadata.maxOutputTokens;
  }
  if (metadata.inputModalities?.includes("image")) next.supportsImages = true;
  if (metadata.reasoning === true) next.supportsReasoning = true;
  return next;
}

const PI_EFFORT_LEVELS = PI_THINKING_LEVELS.filter((level) => level !== "off");

/**
 * 把 effort 档位转成 Pi 的 thinkingLevelMap，规则照搬 Pi 官方从 models.dev 生成
 * 内置模型目录的 `getEffortThinkingLevelMap`：列出的档位发同名值，没列出的写
 * `null` 隐藏；`off` 在列出 `none` 时发 `"none"`，否则同样隐藏。一个 Pi 档位都
 * 对不上时不生成。
 */
export function piThinkingLevelMapFromEfforts(
  efforts: readonly string[] | undefined,
): PiThinkingLevelMap | undefined {
  const supported = new Set(efforts);
  if (
    !PI_EFFORT_LEVELS.some((level) => supported.has(level)) &&
    !supported.has("none")
  ) {
    return undefined;
  }
  const map: PiThinkingLevelMap = {
    off: supported.has("none") ? "none" : null,
  };
  for (const level of PI_EFFORT_LEVELS) {
    map[level] = supported.has(level) ? level : null;
  }
  return map;
}

export interface PiProviderProtocol {
  api: string;
  baseUrl: string;
  providerId: string;
  compat: Record<string, unknown>;
}

/**
 * Pi 运行时对 Chat Completions 的思考行为探测（`detectCompat`）：按供应商 ID 和
 * 地址认出思考格式、是否发送 `reasoning_effort`，compat 里写明的值优先。
 */
function piCompletionsThinking({
  baseUrl,
  providerId,
  compat,
}: Omit<PiProviderProtocol, "api">): { format: string; effort: boolean } {
  const url = baseUrl.toLowerCase();
  const is = (ids: string[], hosts: string[]) =>
    ids.includes(providerId) || hosts.some((host) => url.includes(host));
  const isDeepSeek = is(["deepseek"], ["deepseek.com"]);
  const isZai = is(["zai", "zai-coding-cn"], ["api.z.ai", "open.bigmodel.cn"]);
  const isTogether = is(["together"], ["api.together.ai", "api.together.xyz"]);
  const isAntLing = is(["ant-ling"], ["api.ant-ling.com"]);
  const isOpenRouter = is(["openrouter"], ["openrouter.ai"]);
  const detectedFormat = isDeepSeek
    ? "deepseek"
    : isZai
      ? "zai"
      : isTogether
        ? "together"
        : isAntLing
          ? "ant-ling"
          : isOpenRouter
            ? "openrouter"
            : "openai";
  const detectedEffort =
    !is(["xai"], ["api.x.ai"]) &&
    !isZai &&
    !is(["moonshotai", "moonshotai-cn"], ["api.moonshot."]) &&
    !isTogether &&
    !is(["cloudflare-ai-gateway"], ["gateway.ai.cloudflare.com"]) &&
    !is(["nvidia"], ["integrate.api.nvidia.com"]) &&
    !isAntLing;
  return {
    format:
      typeof compat.thinkingFormat === "string"
        ? compat.thinkingFormat
        : detectedFormat,
    effort:
      typeof compat.supportsReasoningEffort === "boolean"
        ? compat.supportsReasoningEffort
        : detectedEffort,
  };
}

/**
 * Pi 会不会把档位原样作为 `reasoning_effort` 发给上游。Pi 官方只在这种协议下用
 * effort 档位生成映射（`supportsDirectReasoningEffort`）：Responses 和 Mistral
 * 总是；Chat Completions 看 `piCompletionsThinking`。Anthropic 等协议还需要额外的 compat，
 * 不生成。
 */
export function piSendsReasoningEffort(protocol: PiProviderProtocol): boolean {
  if (protocol.api === "openai-responses") return true;
  // Pi 的 Mistral 协议把映射值原样作为 reasoning_effort 发出
  if (protocol.api === "mistral-conversations") return true;
  if (protocol.api !== "openai-completions") return false;
  const { format, effort } = piCompletionsThinking(protocol);
  return format === "openai" && effort;
}

/**
 * 预设映射能否用在这一行：协议必须相同，预设显式写的 compat 不能与用户已写的值
 * 冲突；Chat Completions 还要求补上缺的 compat 之后，Pi 探测出的思考格式和是否
 * 发送 `reasoning_effort` 与预设一致（预设可能依赖 Pi 按地址探测的默认值）。
 * 能用时返回映射和需要补进模型的 compat。
 */
export function piPresetThinkingFor(
  piThinking: KnownModelMetadata["piThinking"],
  effective: PiProviderProtocol,
): { map: PiThinkingLevelMap; missingCompat: Record<string, unknown> } | null {
  if (!piThinking || piThinking.api !== effective.api) {
    return null;
  }
  const missingCompat: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(piThinking.compat ?? {})) {
    if (effective.compat[key] === undefined) missingCompat[key] = value;
    else if (JSON.stringify(effective.compat[key]) !== JSON.stringify(value)) {
      return null;
    }
  }
  if (piThinking.api === "openai-completions") {
    const preset = piCompletionsThinking({
      baseUrl: piThinking.baseUrl,
      providerId: "",
      compat: piThinking.compat ?? {},
    });
    const actual = piCompletionsThinking({
      ...effective,
      compat: { ...effective.compat, ...missingCompat },
    });
    if (preset.format !== actual.format || preset.effort !== actual.effort) {
      return null;
    }
  }
  return { map: { ...piThinking.thinkingLevelMap }, missingCompat };
}

interface LiveAgentModelFields {
  contextWindow?: number | null;
  maxTokens?: number | null;
  reasoning?: boolean | null;
  input?: string[] | null;
}

/**
 * LiveAgent（K-brain 的 Pi 风格模型）：补窗口、输出上限；推理只补 true；输入模态
 * 只在支持图片时写 `["text","image"]`，不写只收文字的值以免关掉图片入口。
 */
export function fillLiveAgentModel<T extends LiveAgentModelFields>(
  model: T,
  metadata: KnownModelMetadata,
): T {
  const next = { ...model };
  if (isBlank(model.contextWindow) && metadata.contextWindow) {
    next.contextWindow = metadata.contextWindow;
  }
  if (isBlank(model.maxTokens) && metadata.maxOutputTokens) {
    next.maxTokens = metadata.maxOutputTokens;
  }
  if (model.reasoning == null && metadata.reasoning === true) {
    next.reasoning = true;
  }
  if (!model.input?.length && metadata.inputModalities?.includes("image")) {
    next.input = ["text", "image"];
  }
  return next;
}

/** Antigravity 网关模型行里能补的字段（表单里数字是输入框的字符串）。 */
interface AgyFillableModel {
  maxTokens?: string;
  maxOutputTokens?: string;
  effortVariants?: string[];
  supportsImages?: boolean;
}

/**
 * agy 的上下文至少要是输出上限的 2 倍（否则每次对话都报错，见后端 `agy_direct`），
 * 查到的输出上限超过一半时按一半补。思考等级和 Codex 一样按 `knownLevels` 的顺序补、
 * 丢掉 agy 不认的档位（minimal、none）；当前协议用不到的档位照存，后端发布时跳过。
 */
export function fillAgyModel<T extends AgyFillableModel>(
  row: T,
  metadata: KnownModelMetadata,
  knownLevels: readonly string[],
): T {
  const next = { ...row };
  if (!row.effortVariants?.length && metadata.reasoningEfforts) {
    const levels = knownLevels.filter((level) =>
      metadata.reasoningEfforts?.includes(level),
    );
    if (levels.length > 0) next.effortVariants = levels;
  }
  const context = isBlank(row.maxTokens)
    ? metadata.contextWindow
    : Number(row.maxTokens);
  if (isBlank(row.maxTokens) && metadata.contextWindow) {
    next.maxTokens = String(metadata.contextWindow);
  }
  if (isBlank(row.maxOutputTokens) && metadata.maxOutputTokens && context) {
    next.maxOutputTokens = String(
      Math.min(metadata.maxOutputTokens, Math.floor(context / 2)),
    );
  }
  // 图片输入只往「支持」补；openai 协议下后端不投影，照存不影响
  if (metadata.inputModalities?.includes("image")) next.supportsImages = true;
  return next;
}
