/**
 * 从各种错误对象中提取错误信息
 * @param error 错误对象
 * @returns 提取的错误信息字符串
 */
export const extractErrorMessage = (error: unknown): string => {
  if (!error) return "";
  if (typeof error === "string") {
    return error;
  }
  if (error instanceof Error && error.message.trim()) {
    return error.message;
  }

  if (typeof error === "object") {
    const errObject = error as Record<string, unknown>;

    const candidate = errObject.message ?? errObject.error ?? errObject.detail;
    if (typeof candidate === "string" && candidate.trim()) {
      return candidate;
    }

    const payload = errObject.payload;
    if (typeof payload === "string" && payload.trim()) {
      return payload;
    }
    if (payload && typeof payload === "object") {
      const payloadObj = payload as Record<string, unknown>;
      const payloadCandidate =
        payloadObj.message ?? payloadObj.error ?? payloadObj.detail;
      if (typeof payloadCandidate === "string" && payloadCandidate.trim()) {
        return payloadCandidate;
      }
    }
  }

  return "";
};

export const translatePiProviderMutationError = (
  message: string,
  t: (key: string, options?: Record<string, unknown>) => string,
): string => {
  if (!message) return "";
  // Oh My Pi / Step Code 的后端错误本身就是 i18n key（`omp.errors.*` / `stepcode.errors.*`）。
  const familyKey = message.match(/(?:omp|stepcode)\.errors\.[A-Za-z]+/)?.[0];
  if (familyKey) return t(familyKey);

  if (
    message.includes("models.json changed") ||
    message.includes("changed outside CC Switch") ||
    message.includes("no longer present in models.json") ||
    message.includes("another value now owns the key")
  ) {
    return t("pi.provider.writeConflict");
  }

  if (message.includes("Pi provider") && message.includes("already exists")) {
    return t("opencode.providerKeyDuplicate");
  }

  return "";
};

/**
 * Kimi 的默认模型可能在 Kimi Code 里被改过、页面上还是旧的，
 * 后端按 config.toml 现读拒绝后，把这两条英文原因换成说明。
 */
export const translateKimiProviderMutationError = (
  message: string,
  t: (key: string, options?: Record<string, unknown>) => string,
): string => {
  if (!message) return "";
  if (message.includes("Select another default model in Kimi Code")) {
    return t("kimi.error.defaultModelInUse");
  }
  if (message.includes("Update the secondary model selection in Kimi Code")) {
    return t("kimi.error.secondaryModelInUse");
  }
  return "";
};

/**
 * 将已知的 MCP 相关后端错误（通常为中文硬编码）映射为 i18n 文案
 * 采用包含式匹配，尽量稳健地覆盖不同上下文的相似消息。
 * 若无法识别，返回空字符串以便调用方回退到原始 detail 或默认 i18n。
 */
export const translateMcpBackendError = (
  message: string,
  t: (key: string, opts?: any) => string,
): string => {
  if (!message) return "";
  // Oh My Pi / Step Code 的后端错误本身就是 i18n key（`omp.errors.*` / `stepcode.errors.*`）。
  const familyKey = message.match(/(?:omp|stepcode)\.errors\.[A-Za-z]+/)?.[0];
  if (familyKey) return t(familyKey);
  const msg = String(message).trim();

  // Pi 的 MCP 规则（src-tauri/src/mcp/pi.rs）
  if (msg.includes("Pi 不支持 SSE")) {
    return t("mcp.error.piSseUnsupported");
  }
  const piName = msg.match(
    /Pi 的 MCP 服务器名只能包含字母、数字、_ 和 -：(.*)$/,
  );
  if (piName) {
    return t("mcp.error.piInvalidName", { id: piName[1] });
  }
  const piConflict = msg.match(
    /Pi 把只差 - 和 _ 的服务器名视为同一个：(.+) 与已有的 (.+) 冲突/,
  );
  if (piConflict) {
    return t("mcp.error.piNameConflict", {
      id: piConflict[1],
      other: piConflict[2],
    });
  }

  // Antigravity 的 MCP 规则（src-tauri/src/mcp/agy.rs）
  if (msg.includes("Antigravity supports stdio and streamable HTTP, not SSE")) {
    return t("mcp.error.agySseUnsupported");
  }
  if (
    msg.includes(
      "Antigravity uses camelCase authProviderType, not auth_provider_type",
    )
  ) {
    return t("mcp.error.agyAuthProviderTypeCase");
  }
  const agyDynamicAuth = msg.match(
    /Antigravity does not support dynamic HTTP auth fields \(([^)]+)\)/,
  );
  if (agyDynamicAuth) {
    return t("mcp.error.agyDynamicAuthUnsupported", {
      fields: agyDynamicAuth[1],
    });
  }

  // 基础字段与结构校验相关
  if (msg.includes("MCP 服务器 ID 不能为空")) {
    return t("mcp.error.idRequired");
  }
  if (
    msg.includes("MCP 服务器定义必须为 JSON 对象") ||
    msg.includes("MCP 服务器条目必须为 JSON 对象") ||
    msg.includes("MCP 服务器条目缺少 server 字段") ||
    msg.includes("MCP 服务器 server 字段必须为 JSON 对象") ||
    msg.includes("MCP 服务器连接定义必须为 JSON 对象") ||
    msg.includes("MCP 服务器 '" /* 不是对象 */) ||
    msg.includes("不是对象") ||
    msg.includes("服务器配置必须是对象") ||
    msg.includes("MCP 服务器 name 必须为字符串") ||
    msg.includes("MCP 服务器 description 必须为字符串") ||
    msg.includes("MCP 服务器 homepage 必须为字符串") ||
    msg.includes("MCP 服务器 docs 必须为字符串") ||
    msg.includes("MCP 服务器 tags 必须为字符串数组") ||
    msg.includes("MCP 服务器 enabled 必须为布尔值")
  ) {
    return t("mcp.error.jsonInvalid");
  }
  if (msg.includes("MCP 服务器 type 必须是")) {
    return t("mcp.error.jsonInvalid");
  }

  // 必填字段
  if (
    msg.includes("stdio 类型的 MCP 服务器缺少 command 字段") ||
    msg.includes("必须包含 command 字段")
  ) {
    return t("mcp.error.commandRequired");
  }
  if (
    msg.includes("http 类型的 MCP 服务器缺少 url 字段") ||
    msg.includes("sse 类型的 MCP 服务器缺少 url 字段") ||
    msg.includes("必须包含 url 字段") ||
    msg === "URL 不能为空"
  ) {
    return t("mcp.wizard.urlRequired");
  }

  // 文件解析/序列化
  if (
    msg.includes("解析 ~/.claude.json 失败") ||
    msg.includes("解析 config.toml 失败") ||
    msg.includes("无法识别的 TOML 格式") ||
    msg.includes("TOML 内容不能为空")
  ) {
    return t("mcp.error.tomlInvalid");
  }
  if (msg.includes("序列化 config.toml 失败")) {
    return t("mcp.error.tomlInvalid");
  }

  return "";
};

const TOOL_UNINSTALL_ERROR_PATTERNS: Array<{
  pattern: RegExp;
  key: string;
  params?: (match: RegExpMatchArray) => Record<string, string>;
}> = [
  {
    pattern:
      /^Cannot identify the installation of (.+?) to uninstall\. Check installations and try again\.$/,
    key: "settings.toolUninstallError.cannotIdentify",
    params: (match) => ({ tool: match[1] }),
  },
  {
    pattern: /^This CLI is managed by the desktop application\.$/,
    key: "settings.toolUninstallError.desktopManaged",
  },
  {
    pattern:
      /^Cannot automatically uninstall (.+?) at (.+)\. Use the original installer or package manager to uninstall it\.$/,
    key: "settings.toolUninstallError.cannotAutoUninstall",
    params: (match) => ({ tool: match[1], path: match[2] }),
  },
  {
    pattern:
      /^Cannot automatically uninstall (.+?): Homebrew package (.+?) is not a verified owner\. Use the original installer or package manager\.$/,
    key: "settings.toolUninstallError.unverifiedHomebrewOwner",
    params: (match) => ({ tool: match[1], package: match[2] }),
  },
  {
    pattern:
      /^Cannot find the Homebrew executable at (.+)\. Use the original package manager to uninstall this application\.$/,
    key: "settings.toolUninstallError.homebrewExecutableNotFound",
    params: (match) => ({ path: match[1] }),
  },
  {
    pattern:
      /^Installation changed since the uninstall preview\. Check installations and confirm again\.$/,
    key: "settings.toolUninstallError.changedSincePreview",
  },
  {
    pattern:
      /^Installation changed during uninstall\. Check installations and try again\.$/,
    key: "settings.toolUninstallError.changedDuringUninstall",
  },
  {
    pattern: /^Cannot verify removal of (.+?): ([\s\S]+)$/,
    key: "settings.toolUninstallError.cannotVerifyRemoval",
    params: (match) => ({ path: match[1], detail: match[2] }),
  },
  {
    pattern:
      /^(.+?) is still installed at (.+)\. Use the original installer or package manager to uninstall it\.$/,
    key: "settings.toolUninstallError.stillInstalledAt",
    params: (match) => ({ tool: match[1], path: match[2] }),
  },
  {
    pattern: /^Cannot remove (.+?): ([\s\S]+)$/,
    key: "settings.toolUninstallError.cannotRemoveFile",
    params: (match) => ({ path: match[1], detail: match[2] }),
  },
  {
    pattern: /^Refusing to remove directory (.+)$/,
    key: "settings.toolUninstallError.refusingRemoveDirectory",
    params: (match) => ({ path: match[1] }),
  },
  {
    pattern: /^Cannot start WSL uninstall: ([\s\S]+)$/,
    key: "settings.toolUninstallError.cannotStartWsl",
    params: (match) => ({ detail: match[1] }),
  },
  {
    pattern: /^Cannot inspect WSL installation: ([\s\S]+)$/,
    key: "settings.toolUninstallError.cannotInspectWsl",
    params: (match) => ({ detail: match[1] }),
  },
  {
    pattern:
      /^Cannot identify the WSL shell\. Use the original installer to uninstall it\.$/,
    key: "settings.toolUninstallError.cannotIdentifyWslShell",
  },
  {
    pattern: /^Invalid WSL shell: (.+)$/,
    key: "settings.toolUninstallError.invalidWslShell",
    params: (match) => ({ value: match[1] }),
  },
  {
    pattern: /^Invalid WSL shell flag: (.+)$/,
    key: "settings.toolUninstallError.invalidWslShellFlag",
    params: (match) => ({ value: match[1] }),
  },
  {
    pattern: /^Invalid WSL distro name: (.+)$/,
    key: "settings.toolUninstallError.invalidWslDistro",
    params: (match) => ({ value: match[1] }),
  },
  {
    pattern:
      /^Cannot identify the WSL installation(?: paths)?\. Use the original installer to uninstall it\.$/,
    key: "settings.toolUninstallError.cannotIdentifyWsl",
  },
  {
    pattern: /^Use Homebrew to uninstall this WSL application\.$/,
    key: "settings.toolUninstallError.wslUseHomebrew",
  },
  {
    pattern:
      /^Use the original installer or package manager to uninstall this WSL application\.$/,
    key: "settings.toolUninstallError.wslUseOriginalInstaller",
  },
  {
    pattern: /^Application is still installed$/,
    key: "settings.toolUninstallError.stillInstalled",
  },
  {
    pattern:
      /^(?:Uninstall requires only an uninstall plan\.|Preview the uninstall plan before confirming\.|The uninstall plan does not match the selected tool\.)$/,
    key: "settings.toolUninstallError.invalidPlan",
  },
];

export const translateToolUninstallError = (
  message: string,
  t: (key: string, options?: Record<string, unknown>) => string,
): string => {
  const msg = message.trim();
  if (!msg) return "";
  for (const { pattern, key, params } of TOOL_UNINSTALL_ERROR_PATTERNS) {
    const match = msg.match(pattern);
    if (match) {
      return params ? t(key, params(match)) : t(key);
    }
  }
  return "";
};
