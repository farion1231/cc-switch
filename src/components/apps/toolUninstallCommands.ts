import type { ToolName } from "./useToolManagement";

// Audited against official installation docs, 2026-10-12.
// An npm package does not imply support for every other package manager.
export const UNINSTALL_METHODS = {
  npm: "npm",
  pnpm: "pnpm",
  yarn: "Yarn",
  vite: "Vite+",
  bun: "bun",
  "brew-formula": "Homebrew (formula)",
  "brew-cask": "Homebrew (cask)",
  hermes: "Hermes",
};

export type UninstallMethod = keyof typeof UNINSTALL_METHODS;
export type UninstallEnvironment = "windows" | "macos" | "linux";

export type ToolUninstallCommand = {
  method: UninstallMethod;
  tool: ToolName;
  command: string;
  variant?: string;
};

type UninstallCommand = {
  tool: ToolName;
  command: string;
  environments?: UninstallEnvironment[];
  variant?: string;
};

const COMMANDS: Record<UninstallMethod, UninstallCommand[]> = {
  npm: [
    { tool: "dsh", command: "npm uninstall -g @deepseek-ai/dsh" },
    { tool: "claude", command: "npm uninstall -g @anthropic-ai/claude-code" },
    { tool: "codex", command: "npm uninstall -g @openai/codex" },
    { tool: "gemini", command: "npm uninstall -g @google/gemini-cli" },
    { tool: "grok", command: "npm uninstall -g @xai-official/grok" },
    {
      tool: "opencode",
      command: "npm uninstall -g opencode-ai",
      variant: "opencode-ai",
    },
    {
      tool: "opencode",
      command: "npm uninstall -g @opencode/cli",
      variant: "@opencode/cli",
    },
    { tool: "openclaw", command: "npm uninstall -g openclaw" },
    { tool: "pi", command: "npm uninstall -g @earendil-works/pi-coding-agent" },
    { tool: "mcode", command: "npm uninstall -g @minimax-ai/code" },
    { tool: "kimi", command: "npm uninstall -g @moonshot-ai/kimi-code" },
    { tool: "copilot", command: "npm uninstall -g @github/copilot" },
    {
      tool: "codebuddy",
      command: "npm uninstall -g @tencent-ai/codebuddy-code",
    },
    { tool: "qoder", command: "npm uninstall -g @qoder-ai/qodercli" },
    { tool: "qodercn", command: "npm uninstall -g @qodercn-ai/qoderclicn" },
  ],
  pnpm: [
    { tool: "codebuddy", command: "pnpm remove -g @tencent-ai/codebuddy-code" },
    {
      tool: "opencode",
      command: "pnpm remove -g opencode-ai",
      variant: "opencode-ai",
    },
    {
      tool: "opencode",
      command: "pnpm remove -g @opencode/cli",
      variant: "@opencode/cli",
    },
    { tool: "openclaw", command: "pnpm remove -g openclaw" },
  ],
  yarn: [
    {
      tool: "opencode",
      command: "yarn global remove @opencode/cli",
    },
    {
      tool: "codebuddy",
      command: "yarn global remove @tencent-ai/codebuddy-code",
    },
  ],
  vite: [
    {
      tool: "opencode",
      command: "vp remove -g @opencode/cli",
      environments: ["macos", "linux"],
    },
  ],
  bun: [
    { tool: "codebuddy", command: "bun remove -g @tencent-ai/codebuddy-code" },
    {
      tool: "opencode",
      command: "bun remove -g opencode-ai",
      environments: ["macos", "linux"],
      variant: "opencode-ai",
    },
    {
      tool: "opencode",
      command: "bun remove -g @opencode/cli",
      environments: ["macos", "linux"],
      variant: "@opencode/cli",
    },
    { tool: "openclaw", command: "bun remove -g openclaw" },
    { tool: "omp", command: "bun remove -g @oh-my-pi/pi-coding-agent" },
  ],
  "brew-formula": [
    {
      tool: "codebuddy",
      command: "brew uninstall --formula Tencent-CodeBuddy/tap/codebuddy-code",
      environments: ["macos", "linux"],
    },
    {
      tool: "gemini",
      command: "brew uninstall --formula gemini-cli",
      environments: ["macos", "linux"],
    },
    {
      tool: "opencode",
      command: "brew uninstall --formula anomalyco/tap/opencode-v2",
      environments: ["macos", "linux"],
      variant: "opencode-v2",
    },
    {
      tool: "opencode",
      command: "brew uninstall --formula anomalyco/tap/opencode",
      environments: ["macos", "linux"],
      variant: "anomalyco/tap",
    },
    {
      tool: "opencode",
      command: "brew uninstall --formula opencode",
      environments: ["macos", "linux"],
      variant: "homebrew/core",
    },
  ],
  "brew-cask": [
    {
      tool: "qoder",
      command: "brew uninstall --cask qoderai/qoder/qodercli",
      environments: ["macos", "linux"],
    },
    {
      tool: "claude",
      command: "brew uninstall --cask claude-code",
      environments: ["macos"],
      variant: "claude-code",
    },
    {
      tool: "claude",
      command: "brew uninstall --cask claude-code@latest",
      environments: ["macos"],
      variant: "claude-code@latest",
    },
    {
      tool: "codex",
      command: "brew uninstall --cask codex",
      environments: ["macos"],
    },
    {
      tool: "agy",
      command: "brew uninstall --cask antigravity-cli",
      environments: ["macos"],
    },
    {
      tool: "copilot",
      command: "brew uninstall --cask copilot-cli",
      environments: ["macos"],
    },
  ],
  hermes: [{ tool: "hermes", command: "hermes uninstall --yes" }],
};

export function uninstallCommandsFor(
  method: UninstallMethod,
  environmentForTool: (tool: ToolName) => UninstallEnvironment | undefined,
  // 只列设置里选的那个 Qoder 版本
  qoderTool: "qoder" | "qodercn" = "qoder",
) {
  return COMMANDS[method].filter(({ tool, environments }) => {
    if ((tool === "qoder" || tool === "qodercn") && tool !== qoderTool)
      return false;
    const environment = environmentForTool(tool);
    return (
      !environments ||
      (environment !== undefined && environments.includes(environment))
    );
  });
}

export function uninstallCommandsForTool(
  tool: ToolName,
  environment: UninstallEnvironment | undefined,
): ToolUninstallCommand[] {
  return (Object.keys(UNINSTALL_METHODS) as UninstallMethod[]).flatMap(
    (method) =>
      COMMANDS[method]
        .filter(
          (entry) =>
            entry.tool === tool &&
            (!entry.environments ||
              (environment !== undefined &&
                entry.environments.includes(environment))),
        )
        .map(({ command, variant }) => ({
          method,
          tool,
          command,
          variant,
        })),
  );
}
