import { describe, expect, it } from "vitest";
import { getToolInstallSourceLabel } from "@/components/settings/ToolInstallRow";
import {
  UNINSTALL_METHODS,
  uninstallCommandsFor,
  uninstallCommandsForTool,
} from "@/components/apps/toolUninstallCommands";

describe("global package sources", () => {
  it("keeps manual uninstall rows unique across platform changes", () => {
    for (const environment of ["macos", "windows", "linux"] as const) {
      for (const method of Object.keys(UNINSTALL_METHODS) as Array<
        keyof typeof UNINSTALL_METHODS
      >) {
        const rows = uninstallCommandsFor(method, () => environment);
        expect(new Set(rows.map((row) => row.command)).size).toBe(rows.length);
      }
    }
  });
  it("offers removal guidance for every CodeBuddy package manager", () => {
    for (const [method, command] of [
      ["pnpm", "pnpm remove -g @tencent-ai/codebuddy-code"],
      ["bun", "bun remove -g @tencent-ai/codebuddy-code"],
      [
        "brew-formula",
        "brew uninstall --formula Tencent-CodeBuddy/tap/codebuddy-code",
      ],
    ] as const) {
      expect(uninstallCommandsFor(method, () => "macos")).toContainEqual(
        expect.objectContaining({ tool: "codebuddy", command }),
      );
    }
  });
  it("keeps Yarn and Vite+ distinct from npm and Homebrew", () => {
    for (const [source, label] of [
      ["npm", "npm"],
      ["homebrew", "Homebrew"],
      ["yarn", "Yarn"],
      ["vite", "Vite+"],
      ["winget", "WinGet"],
    ]) {
      expect(getToolInstallSourceLabel(source)).toBe(label);
    }
    expect(getToolInstallSourceLabel("unknown")).toBeUndefined();
  });
  it("offers the matching documented manual removal commands", () => {
    expect(uninstallCommandsFor("yarn", () => "macos")).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          tool: "opencode",
          command: "yarn global remove @opencode/cli",
        }),
        expect.objectContaining({
          tool: "codebuddy",
          command: "yarn global remove @tencent-ai/codebuddy-code",
        }),
        expect.objectContaining({
          tool: "claude",
          command: "yarn global remove @anthropic-ai/claude-code",
        }),
      ]),
    );
    expect(uninstallCommandsFor("vite", () => "linux")).toEqual([
      expect.objectContaining({
        tool: "opencode",
        command: "vp remove -g @opencode/cli",
      }),
    ]);
    expect(uninstallCommandsFor("vite", () => "windows")).toEqual([]);
    expect(uninstallCommandsFor("winget", () => "windows")).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          tool: "claude",
          command: "winget uninstall --id Anthropic.ClaudeCode --exact",
        }),
        expect.objectContaining({
          tool: "codex",
          command: "winget uninstall --id OpenAI.Codex --exact",
        }),
        expect.objectContaining({
          tool: "opencode",
          command: "winget uninstall --id Anomaly.OpenCode --exact",
        }),
      ]),
    );
    expect(uninstallCommandsFor("winget", () => "macos")).toEqual([]);
    expect(uninstallCommandsFor("scoop", () => "windows")).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          tool: "claude",
          command: "scoop uninstall claude-code",
        }),
        expect.objectContaining({
          tool: "codex",
          command: "scoop uninstall codex",
        }),
      ]),
    );
    expect(uninstallCommandsFor("choco", () => "windows")).toEqual([
      expect.objectContaining({
        tool: "opencode",
        command: "choco uninstall opencode",
      }),
    ]);
    expect(uninstallCommandsFor("macports", () => "macos")).toEqual([
      expect.objectContaining({
        tool: "gemini",
        command: "sudo port uninstall gemini-cli",
      }),
    ]);
  });

  it("queries per-tool uninstall commands across environments", () => {
    expect(uninstallCommandsForTool("opencode", "windows")).toEqual([
      expect.objectContaining({
        method: "npm",
        command: "npm uninstall -g opencode-ai",
        variant: "opencode-ai",
      }),
      expect.objectContaining({
        method: "npm",
        command: "npm uninstall -g @opencode/cli",
        variant: "@opencode/cli",
      }),
      expect.objectContaining({
        method: "pnpm",
        command: "pnpm remove -g opencode-ai",
        variant: "opencode-ai",
      }),
      expect.objectContaining({
        method: "pnpm",
        command: "pnpm remove -g @opencode/cli",
        variant: "@opencode/cli",
      }),
      expect.objectContaining({
        method: "yarn",
        command: "yarn global remove @opencode/cli",
      }),
      expect.objectContaining({
        method: "bun",
        command: "bun remove -g @opencode/cli",
      }),
      expect.objectContaining({
        method: "winget",
        command: "winget uninstall --id Anomaly.OpenCode --exact",
      }),
      expect.objectContaining({
        method: "scoop",
        command: "scoop uninstall opencode",
      }),
      expect.objectContaining({
        method: "choco",
        command: "choco uninstall opencode",
      }),
      expect.objectContaining({
        method: "mise",
        command: "mise uninstall opencode",
      }),
    ]);
    expect(uninstallCommandsForTool("opencode", "linux")).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          method: "vite",
          command: "vp remove -g @opencode/cli",
        }),
        expect.objectContaining({
          method: "bun",
          command: "bun remove -g @opencode/cli",
        }),
        expect.objectContaining({
          method: "brew-formula",
          command: "brew uninstall --formula anomalyco/tap/opencode-v2",
        }),
      ]),
    );
    expect(uninstallCommandsForTool("agy", "macos")).toEqual([
      expect.objectContaining({
        method: "brew-cask",
        command: "brew uninstall --cask antigravity-cli",
      }),
    ]);
    expect(uninstallCommandsForTool("agy", "windows")).toEqual([]);
    expect(uninstallCommandsForTool("qoder", "macos")).toEqual([
      expect.objectContaining({
        method: "npm",
        command: "npm uninstall -g @qoder-ai/qodercli",
      }),
      expect.objectContaining({
        method: "pnpm",
        command: "pnpm remove -g @qoder-ai/qodercli",
      }),
      expect.objectContaining({
        method: "yarn",
        command: "yarn global remove @qoder-ai/qodercli",
      }),
      expect.objectContaining({
        method: "bun",
        command: "bun remove -g @qoder-ai/qodercli",
      }),
      expect.objectContaining({
        method: "brew-cask",
        command: "brew uninstall --cask qoderai/qoder/qodercli",
      }),
    ]);
    expect(uninstallCommandsForTool("qodercn", "macos")).toEqual([
      expect.objectContaining({
        method: "npm",
        command: "npm uninstall -g @qodercn-ai/qoderclicn",
      }),
      expect.objectContaining({
        method: "pnpm",
        command: "pnpm remove -g @qodercn-ai/qoderclicn",
      }),
      expect.objectContaining({
        method: "yarn",
        command: "yarn global remove @qodercn-ai/qoderclicn",
      }),
      expect.objectContaining({
        method: "bun",
        command: "bun remove -g @qodercn-ai/qoderclicn",
      }),
    ]);
    expect(uninstallCommandsForTool("omp", "macos")).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          method: "brew-formula",
          command: "brew uninstall --formula can1357/tap/omp",
        }),
        expect.objectContaining({
          method: "nix",
          command: "nix profile remove oh-my-pi",
        }),
        expect.objectContaining({
          method: "curl",
          command: "curl -fsSL https://omp.sh/install | sh -s -- --uninstall",
        }),
      ]),
    );
    expect(uninstallCommandsForTool("omp", "windows")).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          method: "bun",
          command: "bun remove -g @oh-my-pi/pi-coding-agent",
        }),
        expect.objectContaining({
          method: "powershell",
          command:
            "& ([scriptblock]::Create((irm https://omp.sh/install.ps1))) -Uninstall",
        }),
      ]),
    );
  });
});
