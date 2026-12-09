import {
  VIBE_API_STYLE,
  VIBE_BACKEND,
  VIBE_NATIVE_API_KEY_ENV_VAR,
  VIBE_OFFICIAL_DEFAULT_MODEL,
  VIBE_OFFICIAL_PROVIDER_ID,
  emptyVibeProviderSettings,
  type NormalizedVibeSettings,
  type VibeModel,
  type VibeProviderSettings,
} from "@/config/vibeProviderPresets";

/**
 * Vibe 供应商的身份就是 `settings.provider.name`，会被写进 `models[].provider` 和默认模型里，
 * 所以只收一段「安全」的名字：不空、不带空白和控制字符。
 */
export const VIBE_PROVIDER_KEY_PATTERN = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;

/** 输入框里边打边规整：空格换 `-`，别的非法字符直接丢掉（和 MCode 的标识框同一套手感） */
export function normalizeVibeProviderKey(raw: string): string {
  return raw
    .trim()
    .replace(/\s+/g, "-")
    .replace(/[^A-Za-z0-9._-]/g, "");
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const text = (value: unknown): string =>
  typeof value === "string" ? value : "";

/** 官方卡由后端给出，稳定 id 是 `mistral` */
export function isVibeOfficialProviderId(id: string | undefined): boolean {
  return (id ?? "").trim() === VIBE_OFFICIAL_PROVIDER_ID;
}

/**
 * 把库里存的那份配置读成 Vibe 的形状：官方卡没有 `provider` 节点（走 Vibe 自己的登录），
 * 认不出来的字段原样留着。
 */
export function vibeSettingsOf(settings: unknown): NormalizedVibeSettings {
  if (!isRecord(settings)) return emptyVibeProviderSettings();
  const provider = isRecord(settings.provider)
    ? {
        ...settings.provider,
        name: text(settings.provider.name).trim(),
        api_base: text(settings.provider.api_base).trim(),
        api_style: text(settings.provider.api_style) || VIBE_API_STYLE,
        backend: text(settings.provider.backend) || VIBE_BACKEND,
      }
    : undefined;
  const models = Array.isArray(settings.models)
    ? settings.models.filter(isRecord).map(
        (model): VibeModel => ({
          ...model,
          name: text(model.name).trim(),
          alias: text(model.alias).trim(),
          provider: text(model.provider).trim(),
        }),
      )
    : [];
  return {
    ...settings,
    ...(provider ? { provider } : {}),
    models,
    defaultModel: text(settings.defaultModel).trim(),
    ...(typeof settings.apiKey === "string" ? { apiKey: settings.apiKey } : {}),
  };
}

function vibeModelsOf(settings: unknown): VibeModel[] {
  return vibeSettingsOf(settings).models;
}

/** 模型的显示名：有别名用别名，没有就用发给上游的名字 */
export function vibeModelLabel(model: VibeModel): string {
  return model.alias.trim() || model.name.trim();
}

/** 默认模型的下拉项（别名是默认模型的写法） */
export function vibeModelOptions(
  settings: unknown,
): { id: string; name?: string }[] {
  const seen = new Set<string>();
  const options: { id: string; name?: string }[] = [];
  for (const model of vibeModelsOf(settings)) {
    const alias = vibeModelLabel(model);
    if (!alias || seen.has(alias)) continue;
    seen.add(alias);
    options.push(
      model.name.trim() && model.name !== model.alias
        ? { id: alias, name: model.name.trim() }
        : { id: alias },
    );
  }
  return options;
}

/** 改已知字段、其余字段（各家自己的高级项）原样保留 */
export function withVibeProvider(
  settings: unknown,
  patch: Partial<NonNullable<VibeProviderSettings["provider"]>>,
): NormalizedVibeSettings {
  const parsed = vibeSettingsOf(settings);
  return {
    ...parsed,
    provider: {
      name: "",
      api_base: "",
      api_style: VIBE_API_STYLE,
      backend: VIBE_BACKEND,
      ...parsed.provider,
      ...patch,
    },
  };
}

function withVibeModels(
  settings: unknown,
  models: VibeModel[],
): NormalizedVibeSettings {
  return { ...vibeSettingsOf(settings), models };
}

/** 默认模型写的是模型别名 */
export function withVibeDefaultModel(
  settings: unknown,
  defaultModel: string,
): NormalizedVibeSettings {
  return { ...vibeSettingsOf(settings), defaultModel: defaultModel.trim() };
}

/** 加一个空模型行：别名先按发给上游的名字填，省一次输入 */
export function addVibeModelRow(settings: unknown): NormalizedVibeSettings {
  const parsed = vibeSettingsOf(settings);
  return withVibeModels(parsed, [
    ...parsed.models,
    { name: "", alias: "", provider: parsed.provider?.name ?? "" },
  ]);
}

export function updateVibeModelRow(
  settings: unknown,
  index: number,
  patch: Partial<VibeModel>,
): NormalizedVibeSettings {
  const parsed = vibeSettingsOf(settings);
  const previous = parsed.models[index];
  if (!previous) return parsed;
  const next = { ...previous, ...patch };
  // 别名跟着名字走：名字改了、别名还是旧名字时一起改，用户手改过的别名不动
  if (
    patch.name !== undefined &&
    patch.alias === undefined &&
    (previous.alias === "" || previous.alias === previous.name)
  ) {
    next.alias = patch.name.trim();
  }
  const models = parsed.models.map((model, i) => (i === index ? next : model));
  const defaultModel =
    parsed.defaultModel === vibeModelLabel(previous)
      ? vibeModelLabel(next)
      : parsed.defaultModel;
  return { ...withVibeModels(parsed, models), defaultModel };
}

export function removeVibeModelRow(
  settings: unknown,
  index: number,
): NormalizedVibeSettings {
  const parsed = vibeSettingsOf(settings);
  const removed = parsed.models[index];
  if (!removed) return parsed;
  const models = parsed.models.filter((_, i) => i !== index);
  const next = { ...withVibeModels(parsed, models) };
  if (parsed.defaultModel === vibeModelLabel(removed)) {
    // 默认那行没了：落到第一个模型上，一个都没有就清空
    next.defaultModel = models[0] ? vibeModelLabel(models[0]) : "";
  }
  return next;
}

/**
 * 保存前的整理：
 * - 官方卡只留 `defaultModel`：登录交给 Vibe，后端 `vibe_config` 的官方卡校验会拒绝
 *   `provider` / `models` 等自定义字段；
 * - 自定义卡的 id 就是 `provider.name`，`models[].provider` 跟着 id 走；
 * - 空 Key 去掉，不留一个空字符串盖住环境变量。
 */
export function buildVibeSettingsConfig({
  settings,
  providerKey,
  official,
  apiKey,
}: {
  settings: unknown;
  providerKey: string;
  official: boolean;
  apiKey?: string;
}): VibeProviderSettings {
  const parsed = vibeSettingsOf(settings);
  const id = providerKey.trim();
  if (official) {
    return {
      defaultModel: parsed.defaultModel.trim() || VIBE_OFFICIAL_DEFAULT_MODEL,
    };
  }
  const models = parsed.models
    .filter((model) => model.name.trim() || model.alias.trim())
    .map((model) => ({ ...model, provider: id }));
  const key = (apiKey ?? parsed.apiKey ?? "").trim();
  const next: VibeProviderSettings = {
    ...parsed,
    models,
    defaultModel:
      parsed.defaultModel.trim() ||
      (models[0] ? vibeModelLabel(models[0]) : ""),
  };
  next.provider = {
    api_base: "",
    api_style: VIBE_API_STYLE,
    backend: VIBE_BACKEND,
    ...parsed.provider,
    // 标识最后写：改名时旧名字不能盖回来（`models[].provider` 跟着它走）
    name: id,
  };
  if (key) next.apiKey = key;
  else delete next.apiKey;
  return next;
}

/**
 * `api_key_env_var` 里不能写 `MISTRAL_API_KEY`：那是 Vibe 原生登录用的变量，后端会拒绝写入。
 */
export function isReservedVibeKeyEnvVar(name: string | undefined): boolean {
  return (name ?? "").trim().toUpperCase() === VIBE_NATIVE_API_KEY_ENV_VAR;
}

/** 默认模型必须是这张卡里某个模型的别名（后端同样校验） */
function isVibeDefaultModelValid(settings: unknown): boolean {
  const parsed = vibeSettingsOf(settings);
  const alias = parsed.defaultModel.trim();
  return (
    Boolean(alias) &&
    parsed.models.some((model) => vibeModelLabel(model) === alias)
  );
}

/**
 * 提交按钮能不能点：
 * - 官方卡：只要一个默认模型别名；
 * - 自定义卡：标识合法且没被占用（`!isEdit` 时）、有地址、至少一个模型，默认模型指向其中一个。
 */
export function isVibeSettingsReady(
  settings: unknown,
  { official }: { official: boolean },
): boolean {
  const parsed = vibeSettingsOf(settings);
  if (official) return Boolean(parsed.defaultModel.trim());
  const aliases = parsed.models.map((model) => model.alias.trim());
  if (
    aliases.length === 0 ||
    new Set(aliases).size !== aliases.length ||
    parsed.models.some((model) => !model.name.trim() || !model.alias.trim())
  )
    return false;
  if (isReservedVibeKeyEnvVar(parsed.provider?.api_key_env_var)) return false;
  const id = parsed.provider?.name.trim() ?? "";
  return Boolean(
    id &&
      VIBE_PROVIDER_KEY_PATTERN.test(id) &&
      parsed.provider?.api_base.trim() &&
      isVibeDefaultModelValid(parsed),
  );
}

/** Vibe resolves aliases globally, including across providers. */
export function copyVibeSettings(
  source: unknown,
  providerKey: string,
  copyAlias: (alias: string) => string,
): VibeProviderSettings {
  const next = buildVibeSettingsConfig({
    settings: source,
    providerKey,
    official: false,
  });
  if (next.apiKey && next.provider) delete next.provider.api_key_env_var;
  const originalDefault = next.defaultModel;
  next.models = (next.models ?? []).map((model) => {
    const alias = copyAlias(model.alias);
    if (model.alias === originalDefault) next.defaultModel = alias;
    return { ...model, alias };
  });
  return next;
}
