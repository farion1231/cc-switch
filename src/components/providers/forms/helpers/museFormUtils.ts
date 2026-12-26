/**
 * Muse Code 的供应商卡片就是 `~/.config/muse/settings.json` 里供应商拥有的那几个顶层成员
 * （后端 `muse_config::MANAGED_KEYS`）：`provider`、`model`、`model_catalog`、`endpoint_transport`。
 * 表单的快捷字段（地址、Key、模型）和 JSON 编辑器改的是同一份配置。
 */
interface MuseEndpointTransport {
  base_url?: string;
  /** `"bearer"`：用 `muse auth` / `muse login` 存的凭据；`"command"`：运行 `bearer_command` 取 Key */
  auth?: string;
  bearer_command?: string[];
  [key: string]: unknown;
}

export interface MuseSettingsConfig {
  provider?: string;
  model?: string;
  model_catalog?: unknown[];
  endpoint_transport?: MuseEndpointTransport;
}

export type MuseAuthMode = "stored" | "apiKey";

export interface MuseFields {
  baseUrl: string;
  authMode: MuseAuthMode;
  apiKey: string;
  model: string;
}

/** 卡片自带 Key 时写进 `bearer_command` 的程序名 */
const PRINTF = "printf";

const isPrintfProgram = (program: unknown) =>
  typeof program === "string" && /(^|[\\/])printf(\.exe)?$/i.test(program);

export const MUSE_EMPTY_CONFIG: MuseSettingsConfig = { provider: "meta" };

export function museApiKey(config: MuseSettingsConfig): string {
  const command = config.endpoint_transport?.bearer_command;
  if (
    Array.isArray(command) &&
    command.length === 3 &&
    isPrintfProgram(command[0]) &&
    command[1] === "%s" &&
    typeof command[2] === "string"
  ) {
    return command[2];
  }
  return "";
}

export function parseMuseFields(config: MuseSettingsConfig): MuseFields {
  const transport = config.endpoint_transport;
  return {
    baseUrl: typeof transport?.base_url === "string" ? transport.base_url : "",
    authMode: transport?.auth === "command" ? "apiKey" : "stored",
    apiKey: museApiKey(config),
    model: typeof config.model === "string" ? config.model : "",
  };
}

/**
 * 把快捷字段写回配置，其余成员（`provider`、`model_catalog`、端点上的额外键）原样保留。
 * 地址为空表示不改端点，用 Muse 自己的登录：整个 `endpoint_transport` 不写。
 */
export function composeMuseConfig(
  base: MuseSettingsConfig,
  fields: MuseFields,
): MuseSettingsConfig {
  const next: MuseSettingsConfig = { ...base };
  const model = fields.model.trim();
  if (model) next.model = model;
  else delete next.model;

  const baseUrl = fields.baseUrl.trim();
  if (!baseUrl) {
    delete next.endpoint_transport;
    return next;
  }
  const {
    base_url: _baseUrl,
    auth: _auth,
    bearer_command: _command,
    ...extra
  } = base.endpoint_transport ?? {};
  next.endpoint_transport = {
    base_url: baseUrl,
    ...(fields.authMode === "apiKey"
      ? {
          auth: "command",
          bearer_command: [PRINTF, "%s", fields.apiKey.trim()],
        }
      : { auth: "bearer" }),
    ...extra,
  };
  return next;
}
