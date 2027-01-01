/**
 * MiniMax Code 的供应商可以在 `options.apiKeys` 里放多个 Key（`{ id, name?, key, enabled }`）。
 * 这个列表里有 Key 时它优先，`options.apiKey` 只是客户端顺手写的一份副本，单改它不生效。
 * 和后端 `mcode_config::effective_api_key` 一致。
 */
interface McodeApiKeyEntry {
  id?: string;
  key: string;
  enabled?: boolean;
  [field: string]: unknown;
}

type Options = Record<string, unknown>;

const isEntry = (value: unknown): value is McodeApiKeyEntry =>
  typeof value === "object" &&
  value !== null &&
  typeof (value as McodeApiKeyEntry).key === "string";

/** 客户端先用的那一项：第一个启用的，都停用时是第一个。清空输入框时仍指向同一项。 */
function activeIndex(options: Options | undefined): number {
  const list = options?.apiKeys;
  if (!Array.isArray(list)) return -1;
  const enabled = list.findIndex(
    (entry) => isEntry(entry) && entry.enabled !== false,
  );
  return enabled >= 0 ? enabled : list.findIndex(isEntry);
}

/** 正在用的 Key。 */
export function getMcodeApiKey(options: Options | undefined): string {
  const index = activeIndex(options);
  const key =
    index >= 0
      ? (options!.apiKeys as McodeApiKeyEntry[])[index].key
      : options?.apiKey;
  return typeof key === "string" ? key : "";
}

/** 换掉正在用的 Key，其余 Key 原样保留。 */
export function setMcodeApiKey<T extends Options>(
  options: T,
  apiKey: string,
): T {
  const index = activeIndex(options);
  if (index < 0) return { ...options, apiKey };
  const apiKeys = (options.apiKeys as unknown[]).map((entry, i) => {
    if (i !== index) return entry;
    // `id` 是客户端按 Key 算的，换了 Key 就不对了；客户端读取时会重新算。
    const { id: _id, ...rest } = entry as McodeApiKeyEntry;
    return { ...rest, key: apiKey, enabled: true };
  });
  return { ...options, apiKey, apiKeys };
}
