// 把各应用预设里手工核实过的模型参数整理成 `PresetModelSource`，作为表单补全
// 模型参数时的第一优先级（见 `resolveModelMetadata`）。每个应用首次用到时才整理。

import {
  positiveInteger,
  stringList,
  type KnownModelMetadata,
  type PresetModelSource,
} from "@/lib/modelMetadata";
import { extractCodexBaseUrl } from "@/utils/codexConfigUtils";
import type { OpenCodeModel } from "@/types";
import { codebuddyProviderPresets } from "./codebuddyProviderPresets";
import { codexProviderPresets } from "./codexProviderPresets";
import {
  commandcodeProviderPresets,
  type CommandCodeProviderModel,
} from "./commandcodeProviderPresets";
import { hermesProviderPresets } from "./hermesProviderPresets";
import { kimiProviderPresets } from "./kimiProviderPresets";
import { mcodeProviderPresets } from "./mcodeProviderPresets";
import { openclawProviderPresets } from "./openclawProviderPresets";
import { opencodeProviderPresets } from "./opencodeProviderPresets";
import { piProviderPresets } from "./piProviderPresets";

function compact(metadata: KnownModelMetadata): KnownModelMetadata | null {
  const entries = Object.entries(metadata).filter(
    ([, value]) => value !== undefined,
  );
  return entries.length > 0
    ? (Object.fromEntries(entries) as KnownModelMetadata)
    : null;
}

function buildSources<M>(
  endpoints: (string | undefined)[],
  models: Iterable<readonly [string, M]>,
  toMetadata: (model: M) => KnownModelMetadata,
): PresetModelSource[] {
  const map = new Map<string, KnownModelMetadata>();
  for (const [id, model] of models) {
    const metadata = id ? compact(toMetadata(model)) : null;
    if (metadata) map.set(id, metadata);
  }
  if (map.size === 0) return [];
  return [...new Set(endpoints.filter((url): url is string => !!url))].map(
    (baseUrl) => ({ baseUrl, models: map }),
  );
}

function lazy<T>(build: () => T): () => T {
  let value: T | undefined;
  return () => (value ??= build());
}

export const codexPresetModelSources = lazy(() =>
  codexProviderPresets.flatMap((preset) =>
    buildSources(
      [
        extractCodexBaseUrl(preset.config),
        ...(preset.endpointCandidates ?? []),
      ],
      (preset.modelCatalog ?? []).map((row) => [row.model, row] as const),
      (row) => ({
        contextWindow: positiveInteger(row.contextWindow),
        reasoningEfforts: stringList(row.reasoningLevels),
        inputModalities: stringList(row.inputModalities),
      }),
    ),
  ),
);

export const openclawPresetModelSources = lazy(() =>
  openclawProviderPresets.flatMap((preset) =>
    buildSources(
      [preset.settingsConfig.baseUrl],
      (preset.settingsConfig.models ?? []).map(
        (model) => [model.id, model] as const,
      ),
      (model) => ({
        contextWindow: positiveInteger(model.contextWindow),
        maxOutputTokens: positiveInteger(model.maxTokens),
        reasoning: model.reasoning,
        inputModalities: stringList(model.input),
        cost: model.cost,
      }),
    ),
  ),
);

export const hermesPresetModelSources = lazy(() =>
  hermesProviderPresets.flatMap((preset) =>
    buildSources(
      [preset.settingsConfig.base_url],
      (preset.settingsConfig.models ?? []).map(
        (model) => [model.id, model] as const,
      ),
      (model) => ({ contextWindow: positiveInteger(model.context_length) }),
    ),
  ),
);

function openCodeModelMetadata(model: OpenCodeModel): KnownModelMetadata {
  const modalities =
    model.modalities && typeof model.modalities === "object"
      ? (model.modalities as { input?: unknown; output?: unknown })
      : undefined;
  return {
    contextWindow: positiveInteger(model.limit?.context),
    maxOutputTokens: positiveInteger(model.limit?.output),
    reasoning:
      typeof model.reasoning === "boolean" ? model.reasoning : undefined,
    inputModalities: stringList(modalities?.input),
    outputModalities: stringList(modalities?.output),
  };
}

export const opencodePresetModelSources = lazy(() =>
  opencodeProviderPresets.flatMap((preset) =>
    buildSources(
      [preset.settingsConfig.options?.baseURL],
      Object.entries(preset.settingsConfig.models ?? {}),
      openCodeModelMetadata,
    ),
  ),
);

export const mcodePresetModelSources = lazy(() =>
  mcodeProviderPresets.flatMap((preset) =>
    buildSources(
      [preset.settingsConfig.options.baseURL],
      Object.entries(preset.settingsConfig.models ?? {}),
      openCodeModelMetadata,
    ),
  ),
);

function commandCodeModelMetadata(
  model: CommandCodeProviderModel,
): KnownModelMetadata {
  const limit =
    model.limit && typeof model.limit === "object"
      ? (model.limit as { context?: unknown; output?: unknown })
      : undefined;
  return {
    contextWindow: positiveInteger(model.contextWindow ?? limit?.context),
    maxOutputTokens: positiveInteger(model.maxOutput ?? limit?.output),
    reasoning:
      typeof model.reasoning === "boolean" ? model.reasoning : undefined,
  };
}

export const commandcodePresetModelSources = lazy(() =>
  commandcodeProviderPresets.flatMap((preset) =>
    buildSources(
      [preset.settingsConfig.baseURL],
      Object.entries(preset.settingsConfig.models ?? {}),
      commandCodeModelMetadata,
    ),
  ),
);

export const piPresetModelSources = lazy(() =>
  piProviderPresets.flatMap((preset) =>
    buildSources(
      [preset.settingsConfig.baseUrl],
      preset.settingsConfig.models.map((model) => [model.id, model] as const),
      (model) => ({
        contextWindow: positiveInteger(model.contextWindow),
        maxOutputTokens: positiveInteger(model.maxTokens),
        reasoning: model.reasoning,
        inputModalities: stringList(model.input),
        piThinking: model.thinkingLevelMap && {
          thinkingLevelMap: model.thinkingLevelMap,
          api: preset.settingsConfig.api,
          baseUrl: preset.settingsConfig.baseUrl,
          compat: model.compat,
        },
      }),
    ),
  ),
);

export const kimiPresetModelSources = lazy(() =>
  kimiProviderPresets.flatMap((preset) =>
    buildSources(
      [preset.settingsConfig.provider.base_url],
      Object.values(preset.settingsConfig.models).map(
        (model) => [model.model, model] as const,
      ),
      (model) => ({
        contextWindow: positiveInteger(model.max_context_size),
        reasoning: model.capabilities?.includes("thinking"),
        inputModalities: model.capabilities?.includes("image_in")
          ? ["text", "image"]
          : undefined,
      }),
    ),
  ),
);

// CodeBuddy 的一张卡片就是一个模型，卡片 key 即模型 ID。
export const codebuddyPresetModelSources = lazy(() =>
  codebuddyProviderPresets
    .filter((preset) => preset.category !== "official")
    .flatMap((preset) =>
      buildSources(
        [preset.settingsConfig.url],
        [[preset.providerKey, preset.settingsConfig] as const],
        (model) => ({
          contextWindow: positiveInteger(model.maxInputTokens),
          maxOutputTokens: positiveInteger(model.maxOutputTokens),
          reasoning: model.supportsReasoning,
          inputModalities: model.supportsImages ? ["text", "image"] : undefined,
        }),
      ),
    ),
);
