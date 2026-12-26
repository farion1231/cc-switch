import type {
  SystemPromptConfig,
  SystemPromptOverrideMode,
} from "@/lib/api/settings";

export const SUPPORTED_APPS = ["claude", "claude-desktop"] as const;

/** Claude Desktop 3P 宿主提示词里拒答规则的段落标签 */
export const REFUSAL_SECTION_TAG = "refusal_handling";
export const MAX_SECTION_TAG_LENGTH = 64;

export const MODE_LABEL_KEY: Record<SystemPromptOverrideMode, string> = {
  append: "systemPrompt.modeAppend",
  prepend: "systemPrompt.modePrepend",
  replace: "systemPrompt.modeReplace",
  replaceSection: "systemPrompt.modeReplaceSection",
};

export const EMPTY_CONFIG: SystemPromptConfig = {
  enabled: false,
  captureEnabled: false,
  rules: [],
};
