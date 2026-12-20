import type { PiThinkingProfileId } from "./piThinkingProfiles";

export type PiModelInput = "text" | "image";

export interface PiModelCapabilities {
  name: string;
  reasoning: boolean;
  input: PiModelInput[];
  contextWindow: number;
  maxTokens: number;
}

export interface PiModelCatalogEntry {
  capabilities: PiModelCapabilities;
}

/**
 * Reviewed model values used only to build Pi provider presets.
 */
export const piModelCatalog = {
  "deepseek/deepseek-v4.1-flash-1017": {
    capabilities: {
      name: "DeepSeek V4.1 Flash 1017",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1048576,
      maxTokens: 131072,
    },
  },
  "amazon/nova-pro": {
    capabilities: {
      name: "Amazon Nova Pro",
      reasoning: false,
      input: ["text", "image"],
      contextWindow: 300_000,
      maxTokens: 8_192,
    },
  },
  "anthropic/claude-fable-5": {
    capabilities: {
      name: "Claude Fable 5",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 128_000,
    },
  },
  "anthropic/claude-haiku-4.5": {
    capabilities: {
      name: "Claude Haiku 4.5 (latest)",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 200_000,
      maxTokens: 64_000,
    },
  },
  "anthropic/claude-haiku-4.5-20251001": {
    capabilities: {
      name: "Claude Haiku 4.5",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 200_000,
      maxTokens: 64_000,
    },
  },
  "anthropic/claude-opus-4.6": {
    capabilities: {
      name: "Claude Opus 4.6",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 128_000,
    },
  },
  "anthropic/claude-opus-4.7": {
    capabilities: {
      name: "Claude Opus 4.7",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 128_000,
    },
  },
  "anthropic/claude-opus-4.8": {
    capabilities: {
      name: "Claude Opus 4.8",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 128_000,
    },
  },
  "anthropic/claude-opus-5": {
    capabilities: {
      name: "Claude Opus 5",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 128_000,
    },
  },
  "anthropic/claude-sonnet-4.6": {
    capabilities: {
      name: "Claude Sonnet 4.6",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 128_000,
    },
  },
  "anthropic/claude-sonnet-5": {
    capabilities: {
      name: "Claude Sonnet 5",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 128_000,
    },
  },
  "deepseek/deepseek-r1": {
    capabilities: {
      name: "DeepSeek R1",
      reasoning: true,
      input: ["text"],
      contextWindow: 128_000,
      maxTokens: 32_768,
    },
  },
  "deepseek/deepseek-v4-flash": {
    capabilities: {
      name: "DeepSeek V4 Flash",
      reasoning: true,
      input: ["text"],
      contextWindow: 1_000_000,
      maxTokens: 384_000,
    },
  },
  "deepseek/deepseek-v4-pro": {
    capabilities: {
      name: "DeepSeek V4 Pro",
      reasoning: true,
      input: ["text"],
      contextWindow: 1_000_000,
      maxTokens: 384_000,
    },
  },
  "deepseek/deepseek-v3.2": {
    capabilities: {
      name: "DeepSeek V3.2",
      reasoning: true,
      input: ["text"],
      contextWindow: 131_072,
      maxTokens: 32_768,
    },
  },
  "deepseek/deepseek-v4-flash-vision-exp": {
    capabilities: {
      name: "DeepSeek V4 Flash Vision Exp",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 384_000,
    },
  },
  "google/gemini-2.5-flash": {
    capabilities: {
      name: "Gemini 2.5 Flash",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_048_576,
      maxTokens: 65_536,
    },
  },
  "google/gemini-2.5-pro": {
    capabilities: {
      name: "Gemini 2.5 Pro",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_048_576,
      maxTokens: 65_536,
    },
  },
  "google/gemini-3.1-pro-preview": {
    capabilities: {
      name: "Gemini 3.1 Pro Preview",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_048_576,
      maxTokens: 65_536,
    },
  },
  "google/gemini-3.5-flash": {
    capabilities: {
      name: "Gemini 3.5 Flash",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_048_576,
      maxTokens: 65_536,
    },
  },
  "google/gemini-3.6-flash": {
    capabilities: {
      name: "Gemini 3.6 Flash",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_048_576,
      maxTokens: 65_536,
    },
  },
  "inclusionai/ling-2.6-1t": {
    capabilities: {
      name: "Ling 2.6-1T",
      reasoning: false,
      input: ["text"],
      contextWindow: 262_144,
      maxTokens: 32_768,
    },
  },
  "longcat/longcat-2.5": {
    capabilities: {
      name: "LongCat 2.5",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_048_576,
      maxTokens: 262_144,
    },
  },
  "meta/llama-4-maverick": {
    capabilities: {
      name: "Meta Llama 4 Maverick",
      reasoning: false,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 16_384,
    },
  },
  // 2026-10-14 按 dev.meta.ai/docs/models.md 核对：窗口 1048576、常开思考；
  // 平台还收 video/audio/pdf，Pi 只取 text+image。最大输出取官方 OpenCode
  // 配置的 limit.output（dev.meta.ai/docs/coding-agents.md）
  "meta/muse-wonder-1.0": {
    capabilities: {
      name: "Muse Wonder 1.0",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_048_576,
      maxTokens: 131_072,
    },
  },
  "meta/muse-spark-1.3": {
    capabilities: {
      name: "Muse Spark 1.3",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_048_576,
      maxTokens: 131_072,
    },
  },
  "minimax/minimax-m2.7": {
    capabilities: {
      name: "MiniMax-M2.7",
      reasoning: true,
      input: ["text"],
      contextWindow: 204_800,
      maxTokens: 131_072,
    },
  },
  "minimax/minimax-m3": {
    capabilities: {
      name: "MiniMax-M3",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 128_000,
    },
  },
  "minimax/minimax-m3.1-flash": {
    capabilities: {
      name: "MiniMax-M3.1-Flash",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 128_000,
    },
  },
  "minimax/minimax-m4": {
    capabilities: {
      name: "MiniMax-M4",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 131_072,
    },
  },
  "minimax/deepseek-flash": {
    capabilities: {
      name: "DeepSeek Flash",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 393_216,
    },
  },
  // 2026-11-08 按 Pi 1.5.0 内置 mistral 目录（@earendil-works/pi-ai
  // providers/data/mistral.json）核对窗口与最大输出
  "mistral/mistral-large-4": {
    capabilities: {
      name: "Mistral Large 4",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1048576,
      maxTokens: 262144,
    },
  },
  "mistral/mistral-small-2603": {
    capabilities: {
      name: "Mistral Small 4",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 262144,
      maxTokens: 256000,
    },
  },
  "moonshotai/kimi-k2.5": {
    capabilities: {
      name: "Kimi K2.5",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 262_144,
      maxTokens: 262_144,
    },
  },
  "moonshotai/kimi-k2.6": {
    capabilities: {
      name: "Kimi K2.6",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 262_144,
      maxTokens: 262_144,
    },
  },
  "moonshotai/kimi-k2.7-code": {
    capabilities: {
      name: "Kimi K2.7 Code",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 262_144,
      maxTokens: 262_144,
    },
  },
  "moonshotai/kimi-k2.7-code-highspeed": {
    capabilities: {
      name: "Kimi K2.7 Code HighSpeed",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 262_144,
      maxTokens: 262_144,
    },
  },
  "moonshotai/kimi-k3": {
    capabilities: {
      name: "Kimi K3",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_048_576,
      maxTokens: 131_072,
    },
  },
  "moonshotai/kimi-k3.1-pro": {
    capabilities: {
      name: "Kimi K3.1 Pro",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_048_576,
      maxTokens: 131_072,
    },
  },
  "moonshotai/kimi-k3.1-pro-highspeed": {
    capabilities: {
      name: "Kimi K3.1 Pro HighSpeed",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_048_576,
      maxTokens: 131_072,
    },
  },
  "openai/gpt-5": {
    capabilities: {
      name: "GPT-5",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272_000,
      maxTokens: 128_000,
    },
  },
  "openai/gpt-5-mini": {
    capabilities: {
      name: "GPT-5 Mini",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272_000,
      maxTokens: 128_000,
    },
  },
  "openai/gpt-5.1": {
    capabilities: {
      name: "GPT-5.1",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272_000,
      maxTokens: 128_000,
    },
  },
  "openai/gpt-5.2": {
    capabilities: {
      name: "GPT-5.2",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272_000,
      maxTokens: 128_000,
    },
  },
  "openai/gpt-5.2-codex": {
    capabilities: {
      name: "GPT-5.2 Codex",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272_000,
      maxTokens: 128_000,
    },
  },
  "openai/gpt-5.3-codex": {
    capabilities: {
      name: "GPT-5.3 Codex",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272_000,
      maxTokens: 128_000,
    },
  },
  "openai/gpt-5.3-codex-spark": {
    capabilities: {
      name: "GPT-5.3 Codex Spark",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 128_000,
      maxTokens: 32_000,
    },
  },
  "openai/gpt-5.4": {
    capabilities: {
      name: "GPT-5.4",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272_000,
      maxTokens: 128_000,
    },
  },
  "openai/gpt-5.4-mini": {
    capabilities: {
      name: "GPT-5.4 mini",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272_000,
      maxTokens: 128_000,
    },
  },
  "openai/gpt-5.5": {
    capabilities: {
      name: "GPT-5.5",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272_000,
      maxTokens: 128_000,
    },
  },
  "openai/gpt-5.6-luna": {
    capabilities: {
      name: "GPT-5.6 Luna",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272_000,
      maxTokens: 128_000,
    },
  },
  "openai/gpt-5.6-sol": {
    capabilities: {
      name: "GPT-5.6 Sol",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272_000,
      maxTokens: 128_000,
    },
  },
  "openai/gpt-5.6-terra": {
    capabilities: {
      name: "GPT-5.6 Terra",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272_000,
      maxTokens: 128_000,
    },
  },
  // 开源权重模型，窗口与最大输出取 console.groq.com/docs/models（2026-10-14）
  "openai/gpt-oss-120b": {
    capabilities: {
      name: "GPT-OSS 120B",
      reasoning: true,
      input: ["text"],
      contextWindow: 131_072,
      maxTokens: 65_536,
    },
  },
  "openai/gpt-oss-20b": {
    capabilities: {
      name: "GPT-OSS 20B",
      reasoning: true,
      input: ["text"],
      contextWindow: 131_072,
      maxTokens: 65_536,
    },
  },
  "openai/o3": {
    capabilities: {
      name: "o3",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 200_000,
      maxTokens: 100_000,
    },
  },
  "openai/o4-mini": {
    capabilities: {
      name: "o4-mini",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 200_000,
      maxTokens: 100_000,
    },
  },
  "qwen/qwen3-coder-plus": {
    capabilities: {
      name: "Qwen3 Coder Plus",
      reasoning: false,
      input: ["text"],
      contextWindow: 1_000_000,
      maxTokens: 65_536,
    },
  },
  "qwen/qwen3-coder-480b": {
    capabilities: {
      name: "Qwen3 Coder 480B",
      reasoning: false,
      input: ["text"],
      contextWindow: 262_144,
      maxTokens: 65_536,
    },
  },
  // 开源权重模型，窗口与建议输出取 huggingface.co/Qwen/Qwen3.5-9B（2026-10-14）
  "qwen/qwen3.5": {
    capabilities: {
      name: "Qwen3.5",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 262_144,
      maxTokens: 32_768,
    },
  },
  // 开源权重模型，窗口与建议输出取 huggingface.co/Qwen/Qwen3.6-27B（2026-10-14）
  "qwen/qwen3.6-27b": {
    capabilities: {
      name: "Qwen3.6 27B",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 262_144,
      maxTokens: 32_768,
    },
  },
  "qwen/qwen3.6-plus": {
    capabilities: {
      name: "Qwen3.6 Plus",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 65_536,
    },
  },
  "qwen/qwen3.7-max": {
    capabilities: {
      name: "Qwen3.7 Max",
      reasoning: true,
      input: ["text"],
      contextWindow: 1_000_000,
      maxTokens: 131_072,
    },
  },
  "qwen/qwen3.7-plus": {
    capabilities: {
      name: "Qwen3.7 Plus",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 65_536,
    },
  },
  "qwen/qwen4-max": {
    capabilities: {
      name: "Qwen4 Max",
      reasoning: true,
      input: ["text", "image"],
      // 官方 Codex 目录的输入上限；模型页总窗口是 1M（2026-12-18）
      contextWindow: 983_616,
      maxTokens: 131_072,
    },
  },
  "qwen/qwen3.8-max": {
    capabilities: {
      name: "Qwen3.8 Max",
      reasoning: true,
      input: ["text", "image"],
      // 983_616 而非 1M：QwenCloud 官方 Codex catalog 与 OpenClaw 配置同值
      contextWindow: 983_616,
      maxTokens: 131_072,
    },
  },
  "qwen/qwen3.8-flash": {
    capabilities: {
      name: "Qwen3.8 Flash",
      reasoning: true,
      // 官方 Codex catalog 未单列 flash 的输入模态，按同族 3.8-max 处理
      input: ["text", "image"],
      contextWindow: 983_616,
      maxTokens: 131_072,
    },
  },
  "qwen/qwen3.8-max-preview": {
    capabilities: {
      name: "Qwen3.8 Max Preview",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 131_072,
    },
  },
  "stepfun/step-3.5-flash": {
    capabilities: {
      name: "Step 3.5 Flash",
      reasoning: true,
      input: ["text"],
      contextWindow: 256_000,
      maxTokens: 256_000,
    },
  },
  "streamlake/kat-coder-pro-v2.5": {
    capabilities: {
      name: "KAT-Coder Pro V2.5",
      reasoning: true,
      input: ["text"],
      contextWindow: 256_000,
      maxTokens: 80_000,
    },
  },
  "volcengine/ark-code-latest": {
    capabilities: {
      name: "Ark Code Latest",
      reasoning: false,
      input: ["text"],
      contextWindow: 128_000,
      maxTokens: 16_384,
    },
  },
  "volcengine/doubao-seed-2.1-pro": {
    capabilities: {
      name: "Doubao Seed 2.1 Pro",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 128_000,
      maxTokens: 16_384,
    },
  },
  "xingchenagi/xing4.1-preview": {
    capabilities: {
      name: "Xing4.1-Preview",
      reasoning: true,
      input: ["text"],
      contextWindow: 1_024_000,
      maxTokens: 128_000,
    },
  },
  "xai/grok-4.3": {
    capabilities: {
      name: "Grok 4.3",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_000_000,
      maxTokens: 30_000,
    },
  },
  "xai/grok-4.5": {
    capabilities: {
      name: "Grok 4.5",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 500_000,
      maxTokens: 500_000,
    },
  },
  "xiaomi/mimo-v2.5": {
    capabilities: {
      name: "MiMo-V2.5",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_048_576,
      maxTokens: 131_072,
    },
  },
  "xiaomi/mimo-v2.5-pro": {
    capabilities: {
      name: "MiMo-V2.5-Pro",
      reasoning: true,
      input: ["text"],
      contextWindow: 1_048_576,
      maxTokens: 131_072,
    },
  },
  "zai/glm-5": {
    capabilities: {
      name: "GLM-5",
      reasoning: true,
      input: ["text"],
      contextWindow: 200_000,
      maxTokens: 131_072,
    },
  },
  "zai/glm-5.1": {
    capabilities: {
      name: "GLM-5.1",
      reasoning: true,
      input: ["text"],
      contextWindow: 200_000,
      maxTokens: 131_072,
    },
  },
  "zai/glm-5.2": {
    capabilities: {
      name: "GLM-5.2",
      reasoning: true,
      input: ["text"],
      contextWindow: 1_000_000,
      maxTokens: 131_072,
    },
  },
  "zai/glm-5.4": {
    capabilities: {
      name: "GLM-5.4",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_048_576,
      maxTokens: 131_072,
    },
  },
  "zai/glm-5.3": {
    capabilities: {
      name: "GLM-5.3",
      reasoning: true,
      input: ["text"],
      contextWindow: 1_048_576,
      maxTokens: 131_072,
    },
  },
  "zai/glm-5.3-flash": {
    capabilities: {
      name: "GLM-5.3 Flash",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1_048_576,
      maxTokens: 131_072,
    },
  },
  "zai/glm-5-turbo": {
    capabilities: {
      name: "GLM-5 Turbo",
      reasoning: true,
      input: ["text"],
      contextWindow: 200_000,
      maxTokens: 131_072,
    },
  },
  "zai/glm-5v-turbo": {
    capabilities: {
      name: "GLM-5V Turbo",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 200_000,
      maxTokens: 131_072,
    },
  },
  "tencent/hy4-preview": {
    capabilities: {
      name: "Hy4 Preview",
      reasoning: true,
      input: ["text"],
      contextWindow: 1_048_576,
      maxTokens: 65_536,
    },
  },
  "tencent/hy3": {
    capabilities: {
      name: "Hy3",
      reasoning: true,
      input: ["text"],
      contextWindow: 256_000,
      maxTokens: 128_000,
    },
  },
  "tencent/hy3-preview": {
    capabilities: {
      name: "Hy3 Preview",
      reasoning: true,
      input: ["text"],
      contextWindow: 256_000,
      maxTokens: 128_000,
    },
  },
  "tencent/tokenplan-auto": {
    capabilities: {
      name: "Auto",
      reasoning: false,
      input: ["text"],
      contextWindow: 196_608,
      maxTokens: 32_768,
    },
  },
  "deepseek/deepseek-flash": {
    capabilities: {
      name: "DeepSeek V4.1 Flash",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1000000,
      maxTokens: 384000,
    },
  },
  "stepfun/step-5": {
    capabilities: {
      name: "Step 5",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1000000,
      maxTokens: 64000,
    },
  },
  "stepfun/step-5-preview": {
    capabilities: {
      name: "Step 5 Preview",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1000000,
      maxTokens: 64000,
    },
  },
  "stepfun/step-3.7-flash": {
    capabilities: {
      name: "Step 3.7 Flash",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 256000,
      maxTokens: 256000,
    },
  },
  "anthropic/claude-opus-5.5": {
    capabilities: {
      name: "Claude Opus 5.5",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1000000,
      maxTokens: 128000,
    },
  },
  "anthropic/claude-sonnet-5.5": {
    capabilities: {
      name: "Claude Sonnet 5.5",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1000000,
      maxTokens: 128000,
    },
  },
  "anthropic/claude-haiku-5.5": {
    capabilities: {
      name: "Claude Haiku 5.5",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1000000,
      maxTokens: 128000,
    },
  },
  "anthropic/claude-fable-5.1": {
    capabilities: {
      name: "Claude Fable 5.1",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1000000,
      maxTokens: 128000,
    },
  },
  "openai/gpt-6.2-sol": {
    capabilities: {
      name: "GPT-6.2 Sol",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272000,
      maxTokens: 128000,
    },
  },
  "openai/gpt-6.1-sol": {
    capabilities: {
      name: "GPT-6.1 Sol",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272000,
      maxTokens: 128000,
    },
  },
  "openai/gpt-6-sol": {
    capabilities: {
      name: "GPT-6 Sol",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272000,
      maxTokens: 128000,
    },
  },
  "openai/gpt-6-luna": {
    capabilities: {
      name: "GPT-6 Luna",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272000,
      maxTokens: 128000,
    },
  },
  "openai/gpt-6-astra": {
    capabilities: {
      name: "GPT-6 Astra",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272000,
      maxTokens: 128000,
    },
  },
  // 2026-12-11。API 窗口 1,050,000、最大输出 128,000，输入含音频；Codex 默认
  // 窗口 272K。这里跟其它 openai/* 行一样按订阅封顶记，不把 API 容量写进目录。
  "openai/gpt-6.3-astra": {
    capabilities: {
      name: "GPT-6.3 Astra",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272000,
      maxTokens: 128000,
    },
  },
  "google/gemini-3.8-flash": {
    capabilities: {
      name: "Gemini 3.8 Flash",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1048576,
      maxTokens: 65536,
    },
  },
  "xiaomi/mimo-v2.6-pro": {
    capabilities: {
      name: "MiMo V2.6 Pro",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1048576,
      maxTokens: 131072,
    },
  },
  "xiaomi/mimo-v2.6-flash": {
    capabilities: {
      name: "MiMo V2.6 Flash",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1048576,
      maxTokens: 131072,
    },
  },
  "xiaomi/mimo-v2.6-pro-ultraspeed": {
    capabilities: {
      name: "MiMo V2.6 Pro UltraSpeed",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1048576,
      maxTokens: 131072,
    },
  },
  "anthropic/claude-fable-5.2": {
    capabilities: {
      name: "Claude Fable 5.2",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 1000000,
      maxTokens: 128000,
    },
  },
  "openai/gpt-6.2-astra": {
    capabilities: {
      name: "GPT-6.2 Astra",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272000,
      maxTokens: 128000,
    },
  },
  "openai/gpt-6.1-terra": {
    capabilities: {
      name: "GPT-6.1 Terra",
      reasoning: true,
      input: ["text", "image"],
      contextWindow: 272000,
      maxTokens: 128000,
    },
  },
} as const satisfies Record<string, PiModelCatalogEntry>;

export type PiModelCatalogKey = keyof typeof piModelCatalog;

export const PI_MODEL_CATALOG_REFERENCE: unique symbol = Symbol(
  "piModelCatalogReference",
);

export interface PiModelCatalogReference {
  catalogKey: PiModelCatalogKey;
  presetThinkingProfileId?: PiThinkingProfileId;
}

export interface PiCatalogModel extends PiModelCapabilities {
  id: string;
  [PI_MODEL_CATALOG_REFERENCE]: PiModelCatalogReference;
}

type PiModelOptions = Partial<PiModelCapabilities> & {
  id: string;
  thinkingProfile?: PiThinkingProfileId;
};

export function piModel(
  catalogKey: PiModelCatalogKey,
  options: PiModelOptions,
): PiCatalogModel {
  const profile = piModelCatalog[catalogKey].capabilities;
  const { id, thinkingProfile, ...overrides } = options;
  const input = overrides.input ?? profile.input;
  return {
    ...profile,
    ...overrides,
    id,
    input: [...input],
    [PI_MODEL_CATALOG_REFERENCE]: {
      catalogKey,
      ...(thinkingProfile ? { presetThinkingProfileId: thinkingProfile } : {}),
    },
  };
}

export function getPiModelCatalogReference(
  model: unknown,
): PiModelCatalogReference | undefined {
  if (!model || typeof model !== "object") return undefined;
  return (model as Partial<PiCatalogModel>)[PI_MODEL_CATALOG_REFERENCE];
}
