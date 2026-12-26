/**
 * Muse Code 的供应商卡片就是 `~/.config/muse/settings.json` 里供应商拥有的那几个顶层成员
 * （后端 `muse_config::MANAGED_KEYS`）：`provider`、`model`、`model_catalog`、`endpoint_transport`。
 * 表单的快捷字段（Key、地址、模型）和 JSON 编辑器改的是同一份配置。
 *
 * Key 写成 `bearer_command: ["printf", "%s", <Key>]`。`auth: "bearer"`（用 `muse auth` 存的
 * 凭据）或自己写的取 Key 命令只在导入、手改 JSON 时出现，没填 Key 就原样保留。
 */
interface MuseEndpointTransport {
  base_url?: string;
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

export interface MuseFields {
  apiKey: string;
  baseUrl: string;
  model: string;
}

const PRINTF = "printf";

const isPrintfCommand = (command: unknown): command is string[] =>
  Array.isArray(command) &&
  typeof command[0] === "string" &&
  /(^|[\\/])printf(\.exe)?$/i.test(command[0]);

/** 「自定义配置」的起点 */
export const MUSE_CUSTOM_CONFIG: MuseSettingsConfig = {
  provider: "meta",
  endpoint_transport: {
    base_url: "",
    auth: "command",
    bearer_command: [PRINTF, "%s", ""],
  },
};

export function museApiKey(config: MuseSettingsConfig): string {
  const command = config.endpoint_transport?.bearer_command;
  return isPrintfCommand(command) &&
    command.length === 3 &&
    command[1] === "%s" &&
    typeof command[2] === "string"
    ? command[2]
    : "";
}

/** 端点的凭据不在卡片里（Muse 存的，或自定义命令取的），Key 可以留空 */
export function museKeyOptional(config: MuseSettingsConfig): boolean {
  const transport = config.endpoint_transport;
  return transport !== undefined && !isPrintfCommand(transport.bearer_command);
}

export function parseMuseFields(config: MuseSettingsConfig): MuseFields {
  const baseUrl = config.endpoint_transport?.base_url;
  return {
    apiKey: museApiKey(config),
    baseUrl: typeof baseUrl === "string" ? baseUrl : "",
    model: typeof config.model === "string" ? config.model : "",
  };
}

/**
 * 把快捷字段写回 `base`（加载、选预设或手改 JSON 得到的那份），其余成员原样保留。
 * 本来就没有端点的官方卡，不填地址和 Key 时不造端点。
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
  const apiKey = fields.apiKey.trim();
  if (!base.endpoint_transport && !baseUrl && !apiKey) return next;

  const {
    base_url: _baseUrl,
    auth,
    bearer_command: command,
    ...extra
  } = base.endpoint_transport ?? {};
  const keep = !apiKey && museKeyOptional(base);
  next.endpoint_transport = {
    base_url: baseUrl,
    ...(keep
      ? {
          ...(auth === undefined ? {} : { auth }),
          ...(command === undefined ? {} : { bearer_command: command }),
        }
      : { auth: "command", bearer_command: [PRINTF, "%s", apiKey] }),
    ...extra,
  };
  return next;
}

/**
 * 让 `model_catalog` 跟着默认模型走：选中的那条标 `is_default`，目录里没有就补一条。
 * 从改模型之前的目录推，逐字输入不会攒出一串半截 ID。没有目录时不造目录。
 */
export function syncMuseCatalog(
  catalog: unknown[] | undefined,
  model: string,
): unknown[] | undefined {
  const id = model.trim();
  if (!catalog || !id) return catalog;
  const entries = catalog as Array<Record<string, unknown>>;
  const next = entries.map((entry) => ({
    ...entry,
    is_default: entry?.model_id === id,
  }));
  return next.some((entry) => entry.is_default)
    ? next
    : [
        ...next,
        {
          provider_id: "meta",
          profile_id: "muse",
          model_id: id,
          display_label: id,
          is_default: true,
        },
      ];
}
