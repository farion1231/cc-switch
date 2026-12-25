import { describe, expect, it, vi } from "vitest";
import {
  extractErrorMessage,
  translateMcpBackendError,
  translateKimiProviderMutationError,
  translatePiProviderMutationError,
  translateToolUninstallError,
} from "@/utils/errorUtils";

describe("error utilities", () => {
  it("extracts Tauri string errors", () => {
    expect(extractErrorMessage("backend failed")).toBe("backend failed");
  });

  it("maps a simultaneous models.json write to a concise error", () => {
    const t = vi.fn((key: string) => key);

    expect(
      translatePiProviderMutationError(
        "Pi models.json changed outside CC Switch",
        t,
      ),
    ).toBe("pi.provider.writeConflict");
  });

  it("maps a duplicate Pi provider key to validation feedback", () => {
    const t = vi.fn((key: string) => key);

    expect(
      translatePiProviderMutationError(
        "无效输入: Pi provider key 'duplicate' already exists in models.json",
        t,
      ),
    ).toBe("opencode.providerKeyDuplicate");
  });

  it("maps the MCP servers Pi refuses to localized messages", () => {
    const t = vi.fn(
      (key: string, opts?: Record<string, unknown>) =>
        `${key}${opts ? JSON.stringify(opts) : ""}`,
    );

    expect(
      translateMcpBackendError(
        "MCP 校验失败: Pi 不支持 SSE 连接方式的 MCP 服务器，请改用 HTTP（streamable HTTP）",
        t,
      ),
    ).toBe("mcp.error.piSseUnsupported");
    expect(
      translateMcpBackendError(
        "MCP 校验失败: Pi 的 MCP 服务器名只能包含字母、数字、_ 和 -：bad name",
        t,
      ),
    ).toBe('mcp.error.piInvalidName{"id":"bad name"}');
    expect(
      translateMcpBackendError(
        "MCP 校验失败: Pi 把只差 - 和 _ 的服务器名视为同一个：dev_tools 与已有的 dev-tools 冲突",
        t,
      ),
    ).toBe('mcp.error.piNameConflict{"id":"dev_tools","other":"dev-tools"}');
  });

  it("maps the MCP servers Antigravity refuses to localized messages", () => {
    const t = vi.fn(
      (key: string, opts?: Record<string, unknown>) =>
        `${key}${opts ? JSON.stringify(opts) : ""}`,
    );

    expect(
      translateMcpBackendError(
        "配置错误: Antigravity supports stdio and streamable HTTP, not SSE",
        t,
      ),
    ).toBe("mcp.error.agySseUnsupported");
    expect(
      translateMcpBackendError(
        "配置错误: Antigravity uses camelCase authProviderType, not auth_provider_type",
        t,
      ),
    ).toBe("mcp.error.agyAuthProviderTypeCase");
    expect(
      translateMcpBackendError(
        "配置错误: Antigravity does not support dynamic HTTP auth fields (http_headers_helper, env_http_headers); configure static headers or authProviderType instead",
        t,
      ),
    ).toBe(
      'mcp.error.agyDynamicAuthUnsupported{"fields":"http_headers_helper, env_http_headers"}',
    );
  });

  it("explains Kimi removals refused because Kimi Code still uses the model", () => {
    const t = vi.fn((key: string) => key);

    expect(
      translateKimiProviderMutationError(
        "无效输入: Select another default model in Kimi Code before removing this model or provider",
        t,
      ),
    ).toBe("kimi.error.defaultModelInUse");
    expect(
      translateKimiProviderMutationError(
        "无效输入: Update the secondary model selection in Kimi Code before removing this model or provider",
        t,
      ),
    ).toBe("kimi.error.secondaryModelInUse");
    expect(translateKimiProviderMutationError("other failure", t)).toBe("");
  });

  it("translates backend tool uninstall preparation and execution errors including Windows paths", () => {
    const t = vi.fn(
      (key: string, opts?: Record<string, unknown>) =>
        `${key}${opts ? JSON.stringify(opts) : ""}`,
    );

    expect(
      translateToolUninstallError(
        "Cannot automatically uninstall Claude Code at C:\\Tools\\claude.exe. Use the original installer or package manager to uninstall it.",
        t,
      ),
    ).toBe(
      'settings.toolUninstallError.cannotAutoUninstall{"tool":"Claude Code","path":"C:\\\\Tools\\\\claude.exe"}',
    );
    expect(
      translateToolUninstallError(
        "Claude Code is still installed at C:\\Users\\me\\.local\\bin\\claude.exe. Use the original installer or package manager to uninstall it.",
        t,
      ),
    ).toBe(
      'settings.toolUninstallError.stillInstalledAt{"tool":"Claude Code","path":"C:\\\\Users\\\\me\\\\.local\\\\bin\\\\claude.exe"}',
    );
    expect(
      translateToolUninstallError(
        "Cannot remove C:\\Users\\me\\.local\\bin\\claude.exe: Access is denied",
        t,
      ),
    ).toBe(
      'settings.toolUninstallError.cannotRemoveFile{"path":"C:\\\\Users\\\\me\\\\.local\\\\bin\\\\claude.exe","detail":"Access is denied"}',
    );
    expect(
      translateToolUninstallError(
        "Cannot verify removal of C:\\Users\\me\\bin\\codex.cmd: permission denied",
        t,
      ),
    ).toBe(
      'settings.toolUninstallError.cannotVerifyRemoval{"path":"C:\\\\Users\\\\me\\\\bin\\\\codex.cmd","detail":"permission denied"}',
    );
    expect(
      translateToolUninstallError(
        "This CLI is managed by the desktop application.",
        t,
      ),
    ).toBe("settings.toolUninstallError.desktopManaged");
    expect(
      translateToolUninstallError(
        "Cannot automatically uninstall Codex: Homebrew package my-codex is not a verified owner. Use the original installer or package manager.",
        t,
      ),
    ).toBe(
      'settings.toolUninstallError.unverifiedHomebrewOwner{"tool":"Codex","package":"my-codex"}',
    );
    expect(
      translateToolUninstallError(
        "Cannot find the Homebrew executable at /opt/homebrew/bin/brew. Use the original package manager to uninstall this application.",
        t,
      ),
    ).toBe(
      'settings.toolUninstallError.homebrewExecutableNotFound{"path":"/opt/homebrew/bin/brew"}',
    );
    expect(
      translateToolUninstallError(
        "Installation changed since the uninstall preview. Check installations and confirm again.",
        t,
      ),
    ).toBe("settings.toolUninstallError.changedSincePreview");
    expect(
      translateToolUninstallError(
        "Installation changed during uninstall. Check installations and try again.",
        t,
      ),
    ).toBe("settings.toolUninstallError.changedDuringUninstall");
    expect(
      translateToolUninstallError(
        "Refusing to remove directory /usr/local/bin",
        t,
      ),
    ).toBe(
      'settings.toolUninstallError.refusingRemoveDirectory{"path":"/usr/local/bin"}',
    );
    expect(
      translateToolUninstallError(
        "Cannot inspect WSL installation: wsl failed",
        t,
      ),
    ).toBe(
      'settings.toolUninstallError.cannotInspectWsl{"detail":"wsl failed"}',
    );
    expect(
      translateToolUninstallError(
        "Cannot identify the WSL installation paths. Use the original installer to uninstall it.",
        t,
      ),
    ).toBe("settings.toolUninstallError.cannotIdentifyWsl");
    expect(
      translateToolUninstallError("Application is still installed", t),
    ).toBe("settings.toolUninstallError.stillInstalled");
    expect(
      translateToolUninstallError(
        "The uninstall plan does not match the selected tool.",
        t,
      ),
    ).toBe("settings.toolUninstallError.invalidPlan");
    expect(translateToolUninstallError("unrelated error", t)).toBe("");
  });
});
