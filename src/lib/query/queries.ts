import { useRef } from "react";
import {
  hashKey,
  useQuery,
  useQueryClient,
  type Query,
  type QueryClient,
  type UseQueryResult,
} from "@tanstack/react-query";
import { providersApi } from "@/lib/api/providers";
import { usageApi } from "@/lib/api/usage";
import { sessionsApi } from "@/lib/api/sessions";
import type { AppId } from "@/lib/api/types";
import { APP_IDS } from "@/config/appSpecs";
import type { Provider, UsageResult, SessionMeta } from "@/types";
import { usageKeys } from "@/lib/query/usage";
import { extractErrorMessage } from "@/utils/errorUtils";
export { useSettingsQuery } from "./settings";

const sortProviders = (
  providers: Record<string, Provider>,
): Record<string, Provider> => {
  const sortedEntries = Object.values(providers)
    .sort((a, b) => {
      const indexA = a.sortIndex ?? Number.MAX_SAFE_INTEGER;
      const indexB = b.sortIndex ?? Number.MAX_SAFE_INTEGER;
      if (indexA !== indexB) {
        return indexA - indexB;
      }

      const timeA = a.createdAt ?? 0;
      const timeB = b.createdAt ?? 0;
      if (timeA === timeB) {
        return a.name.localeCompare(b.name, "zh-CN");
      }
      return timeA - timeB;
    })
    .map((provider) => [provider.id, provider] as const);

  return Object.fromEntries(sortedEntries);
};

export const CLAUDE_DESKTOP_STATUS_QUERY_KEY = ["claudeDesktopStatus"] as const;

export interface ProvidersQueryData {
  providers: Record<string, Provider>;
  currentProviderId: string;
}

export interface UseProvidersQueryOptions {
  isProxyRunning?: boolean; // 代理服务是否运行中
}

/**
 * 供应商列表的查询键与读取函数。App 启动后用它把其他应用的列表预取进缓存，
 * 第一次切过去时直接有数据，不用先画骨架。
 */
export const providersQueryOptions = (appId: AppId) => ({
  queryKey: ["providers", appId] as const,
  // 列表很小：没人订阅时也一直留在缓存里，过了默认的 5 分钟再切过去也不画骨架
  gcTime: Infinity,
  // 不设 staleTime：Pi、Kimi、Copilot CLI 等应用的列表现读客户端自己的文件，终端里改完
  // 切回窗口要立刻重读。只想复用缓存的地方（如授权中心）在自己的订阅上加 staleTime。
  queryFn: async (): Promise<ProvidersQueryData> => {
    let providers: Record<string, Provider> = {};
    let currentProviderId = "";

    try {
      providers = await providersApi.getAll(appId);
    } catch (error) {
      console.error("获取供应商列表失败:", error);
    }

    try {
      currentProviderId = await providersApi.getCurrent(appId);
    } catch (error) {
      console.error("获取当前供应商失败:", error);
    }

    return {
      providers: sortProviders(providers),
      currentProviderId,
    };
  },
});

export const useProvidersQuery = (
  appId: AppId,
  options?: UseProvidersQueryOptions,
): UseQueryResult<ProvidersQueryData> => {
  const { isProxyRunning = false } = options || {};

  // 不设 keepPreviousData：键只随应用变化，占位数据就是上一个应用的列表，
  // 切应用时会先闪一下别家的卡片
  return useQuery({
    ...providersQueryOptions(appId),
    // 当代理服务运行时，每 10 秒刷新一次供应商列表
    // 这样可以自动反映后端熔断器自动禁用代理目标的变更
    refetchInterval: isProxyRunning ? 10000 : false,
  });
};

export interface UseUsageQueryOptions {
  enabled?: boolean;
  autoQueryInterval?: number; // 自动查询间隔（分钟），0 表示禁用
}

/** keep-last-good 判定所需的最小结果形状（UsageResult / SubscriptionQuota 都满足）。 */
export interface UsageLikeResult {
  success: boolean;
  error?: string | null;
}

/** 最近一次成功的结果快照（keep-last-good 用）。 */
export interface LastGoodSnapshot<T> {
  data: T;
  at: number; // 该成功结果的获取时刻（ms）
}

/** 脚本路径 UsageResult 的快照类型（历史别名）。 */
export type LastGoodUsage = LastGoodSnapshot<UsageResult>;

// Card and footer share the same query. Clear their fallback synchronously,
// even if React batches a reset and the next account's first network error.
const scriptResets = new WeakMap<Query, symbol>();
interface ScriptState {
  generation: number;
  cards: Map<string, { sequence?: number; reset?: symbol }>;
  listeners: Set<(hash?: string) => void>;
}
const scriptStates = new WeakMap<QueryClient, ScriptState>();
function scriptState(client: QueryClient): ScriptState {
  let state = scriptStates.get(client);
  if (!state) {
    state = { generation: 0, cards: new Map(), listeners: new Set() };
    scriptStates.set(client, state);
  }
  return state;
}

export function onScriptReset(
  client: QueryClient,
  providerId: string,
  app: AppId,
  refresh: () => void,
) {
  const hash = hashKey(usageKeys.script(providerId, app));
  const { listeners } = scriptState(client);
  const listener = (changed?: string) => {
    if (!changed || changed === hash) refresh();
  };
  listeners.add(listener);
  return () => listeners.delete(listener);
}

// Either the restore event or the first result from the restored DB may
// arrive first. Advance exactly once, and ignore older queued events.
export function acceptScriptGeneration(
  client: QueryClient,
  generation = 0,
  card?: {
    providerId: string;
    appType: AppId;
    sequence: number;
    resetSequence?: number;
  },
) {
  const state = scriptState(client);
  if (generation < state.generation) return false;
  const restored = generation > state.generation;
  if (restored) {
    state.generation = generation;
    state.cards.clear();
    for (const entry of client
      .getQueryCache()
      .findAll({ queryKey: usageKeys.all })) {
      const key = entry.queryKey;
      if (key.length === 3 && APP_IDS.includes(key[2] as AppId)) {
        resetScriptEntry(client, entry);
      }
    }
    state.listeners.forEach((notify) => notify());
  }
  // Delivery can lag a credential rotation within the same database.
  // Compare event order only for the affected app and provider.
  if (card?.sequence != null) {
    const hash = hashKey(usageKeys.script(card.providerId, card.appType));
    const previous = state.cards.get(hash);
    if (card.sequence <= (previous?.sequence ?? 0)) return false;
    state.cards.set(hash, { ...previous, sequence: card.sequence });
    // A new result can overtake the reset. Cancel the old invoke before
    // applying this result, even if its IPC reply is already in the queue.
    if (!restored && (card.resetSequence ?? 0) > (previous?.sequence ?? 0)) {
      resetScriptUsage(client, card.providerId, card.appType);
    }
  }
  return true;
}

export function scriptUsageScope(
  client: QueryClient,
  key: ReturnType<typeof usageKeys.script>,
) {
  const hash = hashKey(key);
  const entry = client.getQueryCache().get(hash);
  // A dialog can start a preview before a query for this card exists.
  if (entry) return scriptResets.get(entry) ?? entry;
  const state = scriptState(client);
  return state.cards.get(hash)?.reset ?? state.generation;
}

export function resetScriptUsage(
  client: QueryClient,
  providerId: string,
  appId: AppId,
) {
  const hash = hashKey(usageKeys.script(providerId, appId));
  const entry = client.getQueryCache().get(hash);
  if (entry) resetScriptEntry(client, entry);
  const { cards, listeners } = scriptState(client);
  cards.set(hash, { ...cards.get(hash), reset: Symbol() });
  listeners.forEach((notify) => notify(hash));
}

// A login supplies its own preview. Drop the old read and last-good fallback
// without starting a second request or restarting the dialog that signed in.
export function clearScriptSnapshot(entry: Query) {
  const reset = Symbol();
  scriptResets.set(entry, reset);
  entry.reset();
  return reset;
}

function resetScriptEntry(client: QueryClient, entry: Query) {
  const reset = clearScriptSnapshot(entry);
  refetchClearedScript(client, entry, reset);
}

export function refetchClearedScript(
  client: QueryClient,
  entry: Query,
  reset: symbol,
) {
  if (!entry.isActive()) return;

  // Native list sync has no save handler to refetch a mounted card. Let the
  // event bridge apply any accompanying result before starting a new read.
  queueMicrotask(() => {
    if (
      scriptResets.get(entry) !== reset ||
      entry.state.status !== "pending" ||
      entry.state.fetchStatus !== "idle"
    )
      return;
    void client.refetchQueries(
      { type: "active", predicate: (query) => query === entry },
      { cancelRefetch: false },
    );
  });
}

/** 在最近一次成功后多久内，失败仍继续展示该成功值。 */
export const KEEP_LAST_GOOD_MS = 10 * 60 * 1000; // 10 分钟

/**
 * 判断一次用量/额度查询失败是否属于"瞬时"（可被 keep-last-good 短暂掩盖）。
 *
 * 仅瞬时失败才允许继续展示上一次成功；**确定性失败**（鉴权失败、空 API Key、
 * 未知供应商、4xx、脚本/解析错误等）必须立即透出——用户改/删凭据后要马上看到，
 * 否则会一直显示过期额度直到窗口结束。
 *
 * 注：后端已把纯传输层失败（send 失败/超时/读体中断）转成 Err → invoke reject，
 * 不再折叠进 `Ok(success:false)`，到不了这里——那类失败由 [`resolveDisplayUsage`]
 * 的 `rejected` 分支按同一窗口处理。本白名单主要兜仍以 `success:false` 返回的
 * **HTTP 5xx/429**，网络类文案匹配仅作兼容冗余。
 *
 * 采用**白名单**，失败安全——任何未识别的错误一律按"非瞬时"立即透出，绝不误掩盖
 * 确定性失败。需与后端错误文案保持同步：
 * - 原生 balance/coding_plan/subscription：上游非 2xx → `"API error (HTTP <code>…)"`
 * - JS 脚本 usage_script：上游非 2xx → `"HTTP <code> …"`
 *
 * HTTP 状态：**5xx**（服务端错误，通常瞬时）与 **429**（限流，稍后重试即可）归为
 * transient；其余 **4xx**（鉴权/客户端错误，如 401/403/404）保持确定性，立即透出。
 */
export function isTransientUsageError(result: UsageLikeResult): boolean {
  if (result.success) return false;
  const e = result.error?.toLowerCase() ?? "";
  if (!e) return false;

  // 网络类（send 失败/超时/读取响应失败）
  if (
    e.includes("network error") || // 原生路径
    e.includes("request failed") || // JS 脚本 (en)
    e.includes("请求失败") || // JS 脚本 (zh)
    e.includes("failed to read response") || // JS 脚本 (en)
    e.includes("读取响应失败") // JS 脚本 (zh)
  ) {
    return true;
  }

  // HTTP 状态码：5xx 与 429（限流）视为瞬时，其余 4xx 视为确定性。错误文案里第一处
  // "HTTP <code>" 即为上游状态码（原生 "API error (HTTP 500…)"、JS 脚本 "HTTP 500 …"）。
  const httpMatch = e.match(/http\s+(\d{3})/);
  if (httpMatch) {
    const status = Number(httpMatch[1]);
    return (status >= 500 && status <= 599) || status === 429;
  }

  return false;
}

/**
 * Keep-last-good 的纯决策函数（无 ref、无时钟，`now` 注入以便测试）。
 * 对 `UsageResult`（脚本路径）与 `SubscriptionQuota`（订阅系 hooks）通用。
 *
 * 策略：当失败是**瞬时**（见 [`isTransientUsageError`]，即 5xx/429 等）且最近一次
 * 成功在 `keepMs` 内时，不抹掉它，继续展示该成功值，并把 `lastQueriedAt` 指向该
 * 成功的时刻（相对时间自然走到"10 分钟前"后过期翻红）；超出窗口、或从无成功记录
 * 时照常展示失败。
 *
 * **确定性失败**（鉴权/空 key/未知供应商/4xx 等）不仅立即透出，还会**清空 `lastGood`**：
 * 旧成功快照已不可信，否则随后一次网络抖动会把"配置/鉴权已失效"的旧额度重新复活。
 *
 * 会 reject 的传输层失败（网络/超时/读体中断，后端已转 Err）由 `rejected` 标志
 * 处理：react-query 保留的上次成功 `data` 是**陈旧**的，不能当新鲜成功无限期展示
 * ——同样只在 `keepMs` 窗口内（锚定上次真实成功时刻）继续展示，超窗后 `data`
 * 置空，由调用方合成失败占位透出。否则「彻底断网」反而比「单次 5xx」掩盖更久。
 */
export interface ResolveDisplayUsageOptions {
  /** 本次查询是否以 reject 告终（invoke Err；react-query 会保留上次成功 data）。 */
  rejected?: boolean;
  keepMs?: number;
}

export function resolveDisplayUsage<T extends UsageLikeResult>(
  raw: T | undefined,
  dataUpdatedAt: number,
  prevLastGood: LastGoodSnapshot<T> | null,
  now: number,
  options: ResolveDisplayUsageOptions = {},
): {
  data: T | undefined;
  lastQueriedAt: number | null;
  lastGood: LastGoodSnapshot<T> | null;
} {
  const { rejected = false, keepMs = KEEP_LAST_GOOD_MS } = options;

  if (rejected && raw?.success) {
    // reject 时看到的"成功"是 react-query 保留的旧值。用它补种 lastGood——锚定
    // 上次真实成功时刻（dataUpdatedAt），且从 query 缓存派生，组件重挂丢失 ref
    // 后窗口判定依然成立。
    const lastGood = { data: raw, at: dataUpdatedAt || now };
    if (now - lastGood.at < keepMs) {
      return { data: raw, lastQueriedAt: lastGood.at, lastGood };
    }
    // 超窗：陈旧成功不再展示（调用方合成失败占位）。快照保留而非清空——reject
    // 属瞬时、不代表旧值失信（与 5xx 的"不清空"一致）；窗口锚定成功时刻，
    // 超窗后自然保持失效，直到下次成功刷新。
    return { data: undefined, lastQueriedAt: lastGood.at, lastGood };
  }

  let lastGood = prevLastGood;
  if (raw?.success) {
    // 成功：刷新快照
    lastGood = { data: raw, at: dataUpdatedAt || now };
  } else if (raw && !isTransientUsageError(raw)) {
    // 确定性失败（鉴权/空 key/未知供应商/4xx 等）：旧成功快照已不可信，丢弃它，
    // 避免后续一次网络抖动把"配置/鉴权已失效"的旧额度重新复活。
    lastGood = null;
  }

  let data = raw;
  let lastQueriedAt = dataUpdatedAt || null;
  if (
    raw &&
    !raw.success &&
    isTransientUsageError(raw) && // 仅瞬时/网络类失败才掩盖；确定性失败立即透出
    lastGood &&
    now - lastGood.at < keepMs
  ) {
    data = lastGood.data;
    lastQueriedAt = lastGood.at;
  }

  return { data, lastQueriedAt, lastGood };
}

export const useUsageQuery = (
  providerId: string,
  appId: AppId,
  options?: UseUsageQueryOptions,
) => {
  const { enabled = true, autoQueryInterval = 0 } = options || {};

  // 计算 staleTime：如果有自动刷新间隔，使用该间隔；否则默认 5 分钟
  // 这样可以避免切换 app 页面时重复触发查询
  const staleTime =
    autoQueryInterval > 0
      ? autoQueryInterval * 60 * 1000 // 与刷新间隔保持一致
      : 5 * 60 * 1000; // 默认 5 分钟

  const client = useQueryClient();
  const queryKey = usageKeys.script(providerId, appId);
  const query = useQuery<UsageResult>({
    queryKey,
    queryFn: async () => usageApi.query(providerId, appId),
    enabled: enabled && !!providerId,
    refetchInterval:
      autoQueryInterval > 0
        ? Math.max(autoQueryInterval, 1) * 60 * 1000 // 最小1分钟
        : false,
    refetchIntervalInBackground: true, // 后台也继续定时查询
    refetchOnWindowFocus: false,
    // 用量查询面向跨境/第三方端点，单次网络抖动或瞬时 5xx 不应直接判失败。
    // 后端已把瞬时传输失败（网络/超时/读体中断）转成 Err → invoke reject，
    // retry 在此真正生效；reject 保留的旧 data 与 Ok(success:false) 的 5xx/429
    // 一样，只在 resolveDisplayUsage 的 keep-last-good 窗口内继续展示。
    retry: 1,
    retryDelay: 1500,
    staleTime, // 使用动态计算的缓存时间
    gcTime: 10 * 60 * 1000, // 缓存保留 10 分钟（组件卸载后）
  });

  // Keep-last-good：失败时在 10 分钟窗口内继续展示上一次成功值（见 resolveDisplayUsage）。
  const scope = scriptUsageScope(client, queryKey);
  const previous = useRef<{
    scope: typeof scope;
    snapshot: LastGoodUsage | null;
  }>({ scope, snapshot: null });
  const { data, lastQueriedAt, lastGood } = resolveDisplayUsage(
    query.data,
    query.dataUpdatedAt,
    previous.current.scope === scope ? previous.current.snapshot : null,
    Date.now(),
    { rejected: query.isError },
  );
  previous.current = { scope, snapshot: lastGood };

  return {
    ...query,
    // reject 且无可展示值（首次查询即失败，或保留的旧成功已超窗）：合成失败占位，
    // 让 footer/卡片渲染失败态 + 重试入口，并透出 reject 的错误文案。
    data:
      data ??
      (query.isError
        ? {
            success: false,
            error: extractErrorMessage(query.error) || undefined,
          }
        : undefined),
    lastQueriedAt,
  };
};

export const useSessionsQuery = () => {
  return useQuery<SessionMeta[]>({
    queryKey: ["sessions"],
    queryFn: async () => sessionsApi.list(),
    staleTime: 30 * 1000,
  });
};

// 会话消息查询已迁到 ./sessions（阅读页数据层），这里保留转发给旧调用方
