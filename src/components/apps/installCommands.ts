import installers from "@/config/appInstallers.json";
import type { InstallMethod } from "@/lib/api/settings";
import type { ToolName } from "./useToolManagement";

export type DesktopInstallApp = "workbuddy" | "claude-desktop" | "zcode";
export type InstallApp = ToolName | DesktopInstallApp;

export const isDesktopInstallApp = (
  app: InstallApp,
): app is DesktopInstallApp =>
  app === "workbuddy" || app === "claude-desktop" || app === "zcode";

export type InstallPlatform = "macos" | "linux" | "windows";

type InstallChannelLabelKey =
  keyof typeof import("@/i18n/locales/en.json").appsPage.installChannelLabels;

type GuideOptions = {
  labelKey?: InstallChannelLabelKey;
  destination?: "download" | "release";
};

type InstallChannel = { name: string; labelKey?: InstallChannelLabelKey } & (
  | { command: string; method?: InstallMethod; guide?: never }
  | ({ guide: string; command?: never; method?: never } & GuideOptions)
);

type PlatformChannels = {
  all?: InstallChannel[];
  unix?: InstallChannel[];
} & Partial<Record<InstallPlatform, InstallChannel[]>>;

const command = (
  name: string,
  command: string,
  labelKey?: InstallChannelLabelKey,
): InstallChannel => ({
  name,
  labelKey,
  command,
});

const guide = (
  name: string,
  url: string,
  options?: GuideOptions,
): InstallChannel => ({
  name,
  ...options,
  guide: url,
});

const installersByApp: Partial<
  Record<
    InstallApp,
    Partial<Record<InstallMethod, { command: string; platforms: string[] }>>
  >
> = installers;

const packageChannel = (
  app: InstallApp,
  method: InstallMethod,
  name: string,
  labelKey?: InstallChannelLabelKey,
): InstallChannel => ({
  name,
  labelKey,
  method,
  command: installersByApp[app]![method]!.command,
});

const isNpmInstallChannel = (channel: InstallChannel) =>
  channel.method === "npm" ||
  channel.method === "npm-legacy" ||
  channel.method === "npm-modern" ||
  /^npm\b/.test(channel.name);

const isPnpmInstallChannel = (channel: InstallChannel) =>
  channel.method === "pnpm" ||
  channel.method === "pnpm-build" ||
  /^pnpm\b/.test(channel.name);

export const OPENCODE_V2_MIGRATION_URL = "https://opencode.ai/docs/migrate-v1/";

type InstallPage = {
  url: string;
  destination: "official" | "docs" | "download" | "release";
};

const page = (
  url: string,
  destination: InstallPage["destination"],
): InstallPage => ({
  url,
  destination,
});

const OFFICIAL_INSTALL_PAGES: Record<
  InstallApp,
  | InstallPage
  | { destination: "regional" | "edition"; china: string; global: string }
> = {
  claude: page("https://claude.com/product/claude-code", "official"),
  codex: page("https://github.com/openai/codex/releases/latest", "release"),
  gemini: page("https://geminicli.com/docs/get-started/installation/", "docs"),
  grok: page("https://x.ai/build", "official"),
  opencode: page("https://opencode.ai/docs/#cli", "docs"),
  openclaw: page("https://docs.openclaw.ai/install", "docs"),
  hermes: page("https://hermes-agent.nousresearch.com/desktop", "official"),
  pi: page("https://pi.dev/", "official"),
  mcode: {
    destination: "regional",
    china: "https://code.minimax.cn/about",
    global: "https://code.minimax.io/about",
  },
  kimi: page("https://www.kimi.com/products/download", "download"),
  dsh: page("https://www.deepseek.com/en/harness/", "download"),
  agy: page("https://antigravity.google/download#antigravity-cli", "official"),
  omp: page("https://github.com/can1357/oh-my-pi/releases/latest", "release"),
  codebuddy: {
    destination: "regional",
    china: "https://www.codebuddy.cn/",
    global: "https://www.codebuddy.ai/",
  },
  workbuddy: {
    destination: "edition",
    china: "https://www.workbuddy.cn/",
    global: "https://www.workbuddy.ai/",
  },
  "claude-desktop": page("https://claude.com/download", "download"),
  zcode: page("https://zcode.z.ai/#all-downloads", "download"),
  step: page("https://github.com/stepfun-ai/Step-Code", "official"),
  qoder: page("https://qoder.com/", "official"),
  qodercn: page("https://qoder.com.cn/", "official"),
  copilot: page(
    "https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/install-copilot-cli",
    "docs",
  ),
};

export function getOfficialInstallPage(
  tool: InstallApp,
  platform: InstallPlatform,
) {
  if (tool === "claude-desktop" && platform === "linux") {
    return page(
      "https://code.claude.com/docs/en/desktop-linux#install",
      "docs",
    );
  }
  return OFFICIAL_INSTALL_PAGES[tool];
}

const opencodeV2Channels: InstallChannel[] = [
  packageChannel("opencode", "npm-legacy", "npm ≤ 11.15"),
  packageChannel("opencode", "npm-modern", "npm 11.16+"),
  packageChannel("opencode", "bun", "Bun"),
  packageChannel("opencode", "pnpm-build", "pnpm"),
  packageChannel("opencode", "yarn", "Yarn Classic"),
  command("Vite+", "vp install -g @opencode/cli"),
  command("mise ≥ 2026.10.9", "mise use -g opencode"),
];

const stepDesktop = guide(
  "Step Code Desktop",
  "https://platform.stepfun.com/step-code",
  {
    destination: "download",
  },
);

const channels: Record<InstallApp, PlatformChannels> = {
  step: {
    macos: [stepDesktop],
    windows: [packageChannel("step", "powershell", "PowerShell"), stepDesktop],
    all: [
      guide(
        "From source",
        "https://github.com/stepfun-ai/Step-Code#build-from-source",
        {
          labelKey: "runFromSource",
        },
      ),
    ],
  },
  qoder: {
    all: [
      packageChannel("qoder", "npm", "npm"),
      packageChannel("qoder", "pnpm", "pnpm"),
      packageChannel("qoder", "yarn", "Yarn"),
      packageChannel("qoder", "bun", "Bun"),
    ],
    windows: [
      packageChannel("qoder", "powershell", "PowerShell"),
      packageChannel("qoder", "cmd", "Command Prompt (CMD)", "commandPrompt"),
    ],
  },
  qodercn: {
    all: [
      packageChannel("qodercn", "npm", "npm"),
      packageChannel("qodercn", "pnpm", "pnpm"),
      packageChannel("qodercn", "yarn", "Yarn"),
      packageChannel("qodercn", "bun", "Bun"),
    ],
    windows: [
      packageChannel("qodercn", "powershell", "PowerShell"),
      packageChannel("qodercn", "cmd", "Command Prompt (CMD)", "commandPrompt"),
    ],
  },
  codebuddy: {
    all: [
      packageChannel("codebuddy", "npm", "npm"),
      packageChannel("codebuddy", "pnpm", "pnpm"),
      packageChannel("codebuddy", "yarn", "Yarn"),
      packageChannel("codebuddy", "bun", "Bun"),
    ],
    windows: [packageChannel("codebuddy", "powershell", "PowerShell")],
  },
  workbuddy: {},
  "claude-desktop": {
    windows: [
      command("WinGet", "winget install --id Anthropic.Claude --exact"),
    ],
  },
  zcode: {
    all: [
      guide("Desktop downloads", "https://zcode.z.ai/docs/install", {
        labelKey: "desktopDownloads",
      }),
    ],
  },
  claude: {
    all: [
      packageChannel("claude", "npm", "npm"),
      packageChannel("claude", "pnpm-build", "pnpm"),
      packageChannel("claude", "yarn", "Yarn"),
      packageChannel("claude", "bun", "Bun"),
    ],
    linux: [
      guide(
        "APT / DNF / APK",
        "https://code.claude.com/docs/en/setup#install-with-linux-package-managers",
      ),
    ],
    windows: [
      packageChannel("claude", "powershell", "PowerShell"),
      packageChannel("claude", "cmd", "Command Prompt (CMD)", "commandPrompt"),
      command("WinGet", "winget install --id Anthropic.ClaudeCode --exact"),
      command("Scoop", "scoop install claude-code"),
    ],
  },
  codex: {
    all: [
      packageChannel("codex", "npm", "npm"),
      packageChannel("codex", "pnpm", "pnpm"),
      packageChannel("codex", "yarn", "Yarn"),
      packageChannel("codex", "bun", "Bun"),
      guide("ChatGPT Desktop", "https://chatgpt.com/download/", {
        destination: "download",
      }),
    ],
    windows: [
      packageChannel("codex", "powershell", "PowerShell"),
      command("WinGet", "winget install --id OpenAI.Codex --exact"),
      command("Scoop", "scoop install codex"),
    ],
  },
  gemini: {
    all: [
      packageChannel("gemini", "npm", "npm"),
      packageChannel("gemini", "pnpm", "pnpm"),
      packageChannel("gemini", "yarn", "Yarn"),
      packageChannel("gemini", "bun", "Bun"),
      command("npx", "npx @google/gemini-cli"),
      guide(
        "Anaconda",
        "https://geminicli.com/docs/get-started/installation/#install-gemini-cli",
      ),
    ],
    macos: [command("MacPorts", "sudo port install gemini-cli")],
  },
  grok: {
    all: [
      packageChannel("grok", "npm", "npm"),
      packageChannel("grok", "pnpm-build", "pnpm"),
      packageChannel("grok", "yarn", "Yarn"),
      packageChannel("grok", "bun", "Bun"),
    ],
    windows: [
      packageChannel("grok", "powershell", "PowerShell"),
      command("WinGet", "winget install --id xAI.GrokBuild --exact"),
    ],
  },
  // OpenCode 2 uses a different npm package and Homebrew formula from OpenCode 1.
  opencode: {
    all: [
      guide("CLI binaries", "https://opencode.ai/docs/#cli", {
        labelKey: "cliBinaries",
      }),
      guide("Desktop downloads", "https://opencode.ai/docs/#desktop", {
        labelKey: "desktopDownloads",
      }),
      guide("Docker", "https://opencode.ai/docs/#docker"),
    ],
    windows: [
      ...opencodeV2Channels,
      command("WinGet", "winget install --id Anomaly.OpenCode --exact"),
      command("Scoop", "scoop install opencode"),
      command("Chocolatey", "choco install opencode"),
    ],
    unix: opencodeV2Channels,
    linux: [
      command("AUR (Arch Linux)", "paru -S opencode-beta"),
      command("AUR (yay)", "yay -S opencode-beta"),
    ],
  },
  openclaw: {
    all: [
      packageChannel("openclaw", "npm-legacy", "npm ≤ 11.15"),
      packageChannel("openclaw", "npm-modern", "npm 11.16+"),
      packageChannel("openclaw", "pnpm-build", "pnpm"),
      packageChannel("openclaw", "yarn", "Yarn"),
      guide("Docker", "https://docs.openclaw.ai/install/docker"),
      guide("From source", "https://docs.openclaw.ai/install#from-source", {
        labelKey: "installFromSource",
      }),
    ],
    unix: [
      packageChannel("openclaw", "bun", "Bun"),
      guide("Nix", "https://docs.openclaw.ai/install/nix"),
    ],
    linux: [
      guide("Podman", "https://docs.openclaw.ai/install/podman"),
      guide("Ansible", "https://docs.openclaw.ai/install/ansible"),
    ],
    windows: [packageChannel("openclaw", "powershell", "PowerShell")],
  },
  hermes: {
    all: [
      guide(
        "Docker",
        "https://hermes-agent.nousresearch.com/docs/getting-started/platform-support",
      ),
    ],
    unix: [
      guide(
        "Nix",
        "https://hermes-agent.nousresearch.com/docs/getting-started/nix-setup",
      ),
    ],
    windows: [
      guide(
        "Desktop (MSIX)",
        "https://hermesagent.com/docs/getting-started/installation#desktop-packages-on-macos-windows-and-linux",
        { labelKey: "desktopMsix" },
      ),
      packageChannel("hermes", "powershell", "PowerShell"),
    ],
  },
  pi: {
    all: [
      packageChannel("pi", "npm", "npm"),
      packageChannel("pi", "pnpm", "pnpm"),
      packageChannel("pi", "yarn", "Yarn"),
      packageChannel("pi", "bun", "Bun"),
    ],
    windows: [packageChannel("pi", "powershell", "PowerShell")],
  },
  mcode: {
    all: [packageChannel("mcode", "npm", "npm")],
    windows: [packageChannel("mcode", "powershell", "PowerShell")],
  },
  kimi: {
    all: [
      packageChannel("kimi", "npm", "npm"),
      packageChannel("kimi", "pnpm", "pnpm"),
      packageChannel("kimi", "yarn", "Yarn"),
      packageChannel("kimi", "bun", "Bun"),
    ],
    windows: [packageChannel("kimi", "powershell", "PowerShell")],
  },
  dsh: {
    all: [
      packageChannel("dsh", "npm", "npm"),
      packageChannel("dsh", "pnpm", "pnpm"),
      packageChannel("dsh", "bun", "Bun"),
      command("npx (Web UI)", "npx @deepseek-ai/dsh web", "npxWebUi"),
      guide(
        "DeepSeek Harness Desktop",
        "https://www.deepseek.com/en/harness/",
        {
          destination: "download",
        },
      ),
      guide(
        "From source",
        "https://github.com/deepseek-ai/deepseek-harness#run-from-source",
        { labelKey: "runFromSource" },
      ),
    ],
  },
  agy: {
    all: [
      guide("Antigravity Desktop", "https://antigravity.google/download", {
        destination: "download",
      }),
    ],
    windows: [packageChannel("agy", "powershell", "PowerShell")],
  },
  omp: {
    windows: [packageChannel("omp", "powershell", "PowerShell")],
    all: [packageChannel("omp", "bun", "Bun")],
    unix: [
      command("Nix", "nix profile add github:can1357/oh-my-pi"),
      command("mise", "mise use -g github:can1357/oh-my-pi"),
    ],
  },
  copilot: {
    all: [
      packageChannel("copilot", "npm", "npm"),
      packageChannel("copilot", "pnpm", "pnpm"),
      packageChannel("copilot", "yarn", "Yarn"),
      packageChannel("copilot", "bun", "Bun"),
      guide(
        "GitHub Releases",
        "https://github.com/github/copilot-cli/releases",
        { destination: "release" },
      ),
    ],
    linux: [command("Homebrew", "brew install --cask copilot-cli")],
    windows: [
      command("WinGet", "winget install --id GitHub.Copilot --exact"),
      command(
        "WinGet (Prerelease)",
        "winget install --id GitHub.Copilot.Prerelease --exact",
      ),
    ],
  },
};

export function getInstallChannels(
  tool: InstallApp,
  platform: InstallPlatform,
) {
  if (
    (tool === "qoder" || tool === "qodercn") &&
    platform === "windows" &&
    import.meta.env.TAURI_ENV_ARCH === "aarch64"
  ) {
    return [
      guide(
        "Windows ARM64",
        tool === "qoder"
          ? "https://docs.qoder.com/cli/installation"
          : "https://docs.qoder.cn/cli/installation",
      ),
    ];
  }
  const entry = channels[tool];
  const direct = installersByApp[tool];
  const nativeChannels = (["curl", "homebrew"] as const).flatMap(
    (method): InstallChannel[] => {
      const selected = direct?.[method];
      if (!selected?.platforms.includes(platform)) return [];
      return [
        {
          name: method === "curl" ? "curl" : "Homebrew",
          command: selected.command,
          method,
        },
      ];
    },
  );
  const ordered = [
    ...nativeChannels,
    ...(platform === "windows" ? [] : (entry.unix ?? [])),
    ...(entry[platform] ?? []),
    ...(entry.all ?? []),
  ].filter(
    (channel) =>
      !channel.method || direct?.[channel.method]?.platforms.includes(platform),
  );
  return [
    ...ordered.filter(isNpmInstallChannel),
    ...ordered.filter(isPnpmInstallChannel),
    ...ordered.filter(
      (channel) =>
        !isNpmInstallChannel(channel) && !isPnpmInstallChannel(channel),
    ),
  ];
}
