import type { ProviderMeta } from "@/types";

/** 后端 `http_client::build_client_from` 接受的代理协议 */
const PROXY_SCHEMES = ["http:", "https:", "socks5:", "socks5h:"];

// 仅 authority 中最后一个 @ 分隔凭据。路径、查询和片段中的 @ 属于地址。
const PROXY_CREDENTIALS = /^([a-z][\w+.-]*:\/\/)?([^/?#]*)@(.*)$/is;

/** 代理地址是否可用：能解析、带主机名、协议是 http/https/socks5/socks5h */
export function isValidProxyUrl(value: string): boolean {
  try {
    const parsed = new URL(value.trim());
    return PROXY_SCHEMES.includes(parsed.protocol) && !!parsed.hostname;
  } catch {
    return false;
  }
}

// 兼容旧配置中没有转义的 %。解码失败也只能保留该字段，不能把认证信息放回地址框。
function decodeProxyCredential(value: string): string {
  try {
    return decodeURIComponent(value.replace(/%(?![\da-f]{2})/gi, "%25"));
  } catch {
    return value;
  }
}

/** 从完整 URL 提取认证信息 */
export function extractProxyAuth(url: string): {
  baseUrl: string;
  username: string;
  password: string;
} {
  if (!url.trim()) return { baseUrl: "", username: "", password: "" };

  try {
    const parsed = new URL(url);
    // 缺少协议时 "user:password@host" 也能被 URL 解析成不带主机的自定义协议。
    if (!parsed.hostname) throw new Error("Missing proxy host");
    const { username, password } = parsed;
    parsed.username = "";
    parsed.password = "";
    return {
      baseUrl: parsed.toString(),
      username: decodeProxyCredential(username),
      password: decodeProxyCredential(password),
    };
  } catch {
    // 地址或端口无效时也不能在明文输入框中回显认证信息，拆到用户名和密码两栏。
    const match = url.trim().match(PROXY_CREDENTIALS);
    if (!match) return { baseUrl: url, username: "", password: "" };
    const [, scheme = "", auth, host] = match;
    const [username, ...rest] = auth.split(":");
    return {
      baseUrl: scheme + host,
      username: decodeProxyCredential(username),
      password: decodeProxyCredential(rest.join(":")),
    };
  }
}

/** 将认证信息合并到 URL */
export function mergeProxyAuth(
  baseUrl: string,
  username: string,
  password: string,
): string {
  if (!baseUrl.trim()) return "";
  // 地址框尚未失焦时，独立字段中可能还是上一个代理的账号密码。
  if (!username.trim() || PROXY_CREDENTIALS.test(baseUrl.trim()))
    return baseUrl;

  try {
    const parsed = new URL(baseUrl);
    // URL setter 会转义 @、: 等字符，但把 % 视为已有的转义序列。
    parsed.username = username.trim().replace(/%/g, "%25");
    parsed.password = password.replace(/%/g, "%25");
    return parsed.toString();
  } catch {
    // URL 解析失败，尝试手动插入（此时需要手动编码）
    const match = baseUrl.match(/^(\w+:\/\/)(.+)$/);
    if (match) {
      const auth = password
        ? `${encodeURIComponent(username.trim())}:${encodeURIComponent(password)}@`
        : `${encodeURIComponent(username.trim())}@`;
      return `${match[1]}${auth}${match[2]}`;
    }
    return baseUrl;
  }
}

/**
 * 地址的 authority 段是否同时包含 `@` 和非空主机部分。
 * 区分输入中的 `http://user:pass@` 与已填写主机（含非法端口）的代理地址。
 */
export function hasProxyCredentialsAndHost(url: string): boolean {
  const match = url.trim().match(PROXY_CREDENTIALS);
  if (!match) return false;
  const host = match[3].split(/[/?#]/, 1)[0].trim();
  if (host.startsWith("[")) return /^\[[^\]]+\]/.test(host);
  return /^[^:\s]+/.test(host);
}

/**
 * 供应商代理表单用的拆分：同 {@link extractProxyAuth}，但用户没写根路径的「/」时不补上，
 * 输入框里看到的就是用户写的样子。
 */
export function splitProxyUrl(url: string): {
  baseUrl: string;
  username: string;
  password: string;
} {
  const parts = extractProxyAuth(url);
  if (!url.trim().endsWith("/") && !parts.baseUrl.endsWith("://")) {
    parts.baseUrl = parts.baseUrl.replace(/\/$/, "");
  }
  return parts;
}

/** {@link splitProxyUrl} 的逆操作：合并账号密码，地址没写结尾「/」时也不补 */
export function joinProxyUrl(
  baseUrl: string,
  username: string,
  password: string,
): string {
  const joined = mergeProxyAuth(baseUrl, username, password);
  return baseUrl.trim().endsWith("/") ? joined : joined.replace(/\/$/, "");
}

/** 把供应商代理写进 meta：空值时去掉字段；meta 原本没有且代理为空时保持 undefined */
export function withProviderProxy(
  meta: ProviderMeta | undefined,
  proxyUrl: string,
): ProviderMeta | undefined {
  const trimmed = proxyUrl.trim();
  if (!meta && !trimmed) return meta;
  const next: ProviderMeta = { ...(meta ?? {}) };
  if (trimmed) next.proxyUrl = trimmed;
  else delete next.proxyUrl;
  return next;
}
