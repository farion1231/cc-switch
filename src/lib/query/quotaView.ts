import type { Query, QueryClient, QueryKey } from "@tanstack/react-query";
import {
  subscriptionApi,
  type QuotaAccountService,
  type QuotaPresentation,
  type QuotaSourceKey,
  type QuotaSourceView,
} from "@/lib/api/subscription";
import type { AppId } from "@/lib/api/types";
import {
  quotaQuerySpec,
  useBackendGatedQuotaQuery,
  useQuotaQuery,
  type QuotaQueryResult,
  type QuotaQuerySpec,
} from "./quotaPolicy";
import { subscriptionKeys } from "./subscription";
import { usageKeys } from "./usage";

/**
 * 额度展示模型的查询：主窗口的额度区从这里拿「要画什么」（后端 `QuotaPresentation`），
 * 不再按服务各调一条命令、各自把原始结果转成额度行。
 *
 * 缓存按来源键存（{@link quotaViewQueryKey}）：共用一个账号 / 一份客户端登录的卡片和授权
 * 中心的账号行读的是同一条。请求照旧经 `quotaPolicy` 发（`useQuotaQuery` /
 * `fetchQuotaManually`），带着是谁发起的。
 */

/** 查询缓存里的值；`null`：后端仓库里还没有这个来源的快照（被「只手动查询额度」拦下、还没查过） */
export type QuotaViewData = QuotaPresentation | null;

/** 经来源键读展示模型的来源：授权中心的账号、客户端自己的登录。 */
export type KeyedQuotaSource = Exclude<QuotaSourceKey, { kind: "provider" }>;

/**
 * 授权中心各账号服务的额度在查询缓存里的键前缀，账号 id 紧跟其后。按账号查的卡片、授权
 * 中心的账号行、「全部刷新」、切换 / 登录 / 移除账号后的失效都认这些前缀。
 */
export const ACCOUNT_QUOTA_KEY_PREFIX = {
  codex: ["codex_oauth", "quota"],
  claude: ["claude_official", "quota"],
  xai: ["xai_oauth", "quota"],
  agy: ["agy_oauth", "quota"],
  copilot: ["copilot", "quota"],
  kimi: ["kimi_oauth", "quota"],
  codebuddy: ["codebuddy_oauth", "quota"],
  workbuddy: ["workbuddy-account-quota"],
} as const satisfies Record<QuotaAccountService, readonly string[]>;

/** CodeBuddy 额度查询的语言：后端按它给套餐名，只分中文 / 英文 */
export function codebuddyQuotaLang(language: string | undefined): "zh" | "en" {
  return language?.toLowerCase().startsWith("zh") ? "zh" : "en";
}

/**
 * 一个来源键的展示模型在查询缓存里的键。沿用迁移前各额度查询的键，别处按这些键做的失效
 * （切换、登录、移除账号）不用跟着改。绑了同一个账号的卡片和授权中心的账号行是同一条。
 *
 * CodeBuddy 的套餐名分语言，键里账号 id 后面还带着语言：不给 `lang` 时为 null（后端事件
 * 不知道界面的语言，不往这条缓存写）。按供应商存的键（第三方余额 / 套餐 / 自定义脚本）
 * 是那张卡的额度缓存。
 */
export function quotaViewQueryKey(
  key: QuotaSourceKey,
  { lang }: { lang?: string } = {},
): QueryKey | null {
  switch (key.kind) {
    case "clientLogin":
      return subscriptionKeys.quota(key.app as AppId);
    case "account": {
      const prefix: readonly string[] | undefined =
        ACCOUNT_QUOTA_KEY_PREFIX[key.service];
      // 没登记的账号服务（前后端版本对不上）、定不出的账号都没有键
      if (!prefix || !key.accountId) return null;
      if (key.service === "codebuddy") {
        return lang ? [...prefix, key.accountId, lang] : null;
      }
      return [...prefix, key.accountId];
    }
    case "provider":
      return usageKeys.script(key.providerId, key.app as AppId);
    default:
      return null;
  }
}

/** 浏览器定时器能等的最长时间（毫秒，32 位有符号整数）：再长会溢出成立刻触发 */
const MAX_TIMER_MS = 2 ** 31 - 1;

/**
 * 后端给的间隔（分钟）换成毫秒。后端已经把间隔收在一天以内；这里再防一手——不是正的有限数
 * 当没有（0），再大也不超过定时器等得了的上限，免得溢出成连着重取。
 */
function intervalMs(minutes: number | null | undefined): number {
  if (
    typeof minutes !== "number" ||
    !Number.isFinite(minutes) ||
    minutes <= 0
  ) {
    return 0;
  }
  return Math.min(minutes * 60_000, MAX_TIMER_MS);
}

/**
 * 这份模型什么时候该再问一次后端（毫秒时间戳）：上一次尝试加这个来源的间隔。间隔是后端随
 * 模型下发的（`refreshMinutes`：卡上存的 / 设置里的全局默认 / 来源默认，同一来源几张卡
 * 取最短），前端没有自己的间隔。null：还没有模型，或模型没带间隔。
 */
export function nextRefreshAt(view: QuotaViewData | undefined): number | null {
  const interval = intervalMs(view?.refreshMinutes);
  return view && interval ? view.lastAttemptAt + interval : null;
}

/** 到点之后多等这一下再问：后端按同一个时刻判新不新，卡着点问会被当成还新。 */
const ASK_AFTER_DUE_MS = 1000;

type QuotaViewQuery = Query<QuotaViewData, Error, QuotaViewData, QueryKey>;

export interface QuotaScheduleOptions {
  /** 这个展示面自己定时来问（正在用的卡）；不定时的（授权中心的账号行）只在挂载时看新旧 */
  poll?: boolean;
  /**
   * 还没有模型时按什么间隔来问（分钟）：后端随额度来源下发的这张卡的间隔
   * （`autoQueryMinutes`）；0 / 不给就等有了模型再排
   */
  fallbackMinutes?: number;
  /** 只按间隔来问：窗口在后台时不问，回到窗口时也不另外重取（WorkBuddy） */
  intervalOnly?: boolean;
  /** 缓存里这份模型不论多新都算旧（挂载时重查） */
  alwaysStale?: (view: QuotaViewData | undefined) => boolean;
}

/**
 * 额度查询的调度，各展示面（卡片、授权中心的账号行）共用这一个函数：什么时候算旧、多久
 * 来问一次，都只按后端随模型下发的间隔排（{@link nextRefreshAt}）。前端只负责到点去问，
 * 真的查不查上游由后端的统一刷新入口按同一个间隔裁决——问早了拿回来的就是仓库里那份。
 *
 * - 算旧：到了该再问的时刻（还没有模型时一律算旧）；瞬时失败留下的模型（刷新报错之后读回来的失败占位、还在保留
 *   窗口里的上一次结果）不是一份查到的数据，一律算旧——否则离线时缓存下的「查询失败」在
 *   网络恢复后要等一整个间隔才重查。短时间内连着问由后端的失败复用窗口挡着。
 * - 定时：等到该再问的时刻；已经过了（后端这次没取数：被「只手动查询额度」拦下、别处
 *   刚问过）就等一整个间隔，不连着问。别的展示面查到了新结果、经事件写进缓存之后，下一次
 *   什么时候问跟着新模型重排。
 */
export function quotaSchedule({
  poll = false,
  fallbackMinutes = 0,
  intervalOnly = false,
  alwaysStale,
}: QuotaScheduleOptions = {}) {
  return {
    staleTime: (query: QuotaViewQuery) => {
      const view = query.state.data;
      if (view?.failure?.kind === "transient" || alwaysStale?.(view)) return 0;
      const due = nextRefreshAt(view);
      if (due !== null) return Math.max(due - query.state.dataUpdatedAt, 0);
      // 模型没带间隔（不是额度命令 / 事件给的：用量配置弹窗「测试」写进来的那份）：按这张
      // 卡的间隔从写进缓存算起；没有就算旧
      return view ? intervalMs(fallbackMinutes) : 0;
    },
    refetchInterval: poll
      ? (query: QuotaViewQuery) => {
          const view = query.state.data;
          const interval =
            intervalMs(view?.refreshMinutes) || intervalMs(fallbackMinutes);
          if (!interval) return false;
          const due = nextRefreshAt(view);
          const wait = due === null ? 0 : due - Date.now();
          return wait > 0
            ? Math.min(wait + ASK_AFTER_DUE_MS, MAX_TIMER_MS)
            : interval;
        }
      : (false as const),
    refetchIntervalInBackground: poll && !intervalOnly,
    refetchOnWindowFocus: poll && !intervalOnly,
  };
}

/** 缓存里这份数据是不是一份额度展示模型（额度查询的键各式各样，按内容认） */
function isQuotaView(data: unknown): data is QuotaPresentation {
  return (
    typeof data === "object" &&
    data !== null &&
    "lastAttemptAt" in data &&
    "shape" in data &&
    "status" in data
  );
}

/**
 * 间隔改了（设置里的全局默认、某张卡自己的间隔）：缓存着的模型里带的还是旧间隔，按它排的
 * 「什么时候再问」就不对了。让这些查询重新问一次后端——还在新间隔内的只拿回仓库里那份和
 * 新的间隔，不打上游；已经过了新间隔的这就重查。「只手动查询额度」下官方账号的查询不自己
 * 发，照旧。
 */
export function invalidateQuotaViews(queryClient: QueryClient) {
  return queryClient.invalidateQueries({
    predicate: (query) => isQuotaView(query.state.data),
  });
}

/** 瞬时失败后隔多久再试一次（同 react-query 默认的第一次重试间隔） */
const RETRY_DELAY_MS = 1000;

/**
 * 刷新并读回展示模型；刷新以报错告终（只有瞬时的传输层失败）时，重试 `retries` 次，仍不行
 * 就只读一次后端仓库里现有的那份——仓库里记着这次失败、留着上一次的结果，「上一次的结果
 * 还展不展示」由后端算在模型里（`stale` / `shownUntil`），界面不另记一份上次成功的快照。
 *
 * 连只读也拿不到（仓库里什么都没有）、或 `surfaces` 说这份留着的结果不该盖住这次的报错，
 * 才把报错抛给查询。
 */
async function refreshThenRead(
  refresh: () => Promise<QuotaViewData>,
  read: () => Promise<QuotaViewData>,
  retries: number,
  surfaces: (kept: QuotaPresentation) => boolean = () => false,
  retryDelayMs = RETRY_DELAY_MS,
): Promise<QuotaViewData> {
  let failure: unknown;
  for (let attempt = 0; attempt <= retries; attempt += 1) {
    if (attempt > 0) {
      await new Promise((resolve) => setTimeout(resolve, retryDelayMs));
    }
    try {
      return await refresh();
    } catch (error) {
      failure = error;
    }
  }
  const kept = await read().catch(() => null);
  if (!kept || surfaces(kept)) throw failure;
  return kept;
}

interface QuotaViewQueryOptions {
  /** 瞬时失败后自动再试几次；每次都要起客户端的慢查询（Antigravity、WorkBuddy）给 0 */
  retries?: number;
  /** 套餐名的语言（CodeBuddy） */
  lang?: string;
  /**
   * 刷新报错后，后端留着的这份结果是不是不该盖住这次的报错（Antigravity：留着的是这个号
   * 还不是当前登录时记下的「没有凭据」，换了号之后它已经过时）。是的话照常把报错抛给查询
   */
  surfacesErrorOver?: (kept: QuotaPresentation) => boolean;
  /** 每次刷新拿到结果后调一次：结果里除了模型还顺带着别的（Claude 账号的套餐） */
  onResult?: (result: QuotaSourceView) => void;
  /**
   * 刷新以报错告终（瞬时的传输层失败）时原样抛出，不重试、不读后端留着的那份：用量配置
   * 弹窗的「测试」报的是这一次查询的结果
   */
  strict?: boolean;
}

/**
 * 一个来源键（授权中心的账号、客户端登录）的展示模型是哪条查询。用量配置弹窗的「测试」和
 * 查询 hook 用同一份声明，结果写进同一条缓存。
 */
export function sourceQuotaViewQuery(
  key: KeyedQuotaSource,
  {
    retries = 1,
    lang,
    onResult,
    strict = false,
    surfacesErrorOver = () => false,
  }: QuotaViewQueryOptions = {},
): QuotaQuerySpec<QuotaViewData> | null {
  const queryKey = quotaViewQueryKey(key, { lang });
  if (!queryKey) return null;
  return quotaQuerySpec<QuotaViewData>({
    queryKey,
    queryFn: (trigger) => {
      const refresh = async () => {
        const result = await subscriptionApi.getSourceQuotaView(key, trigger, {
          lang,
        });
        onResult?.(result);
        return result.view;
      };
      if (strict) return refresh();
      return refreshThenRead(
        refresh,
        async () =>
          (
            await subscriptionApi.getSourceQuotaView(key, trigger, {
              readOnly: true,
              lang,
            })
          ).view,
        retries,
        surfacesErrorOver,
      );
    },
  });
}

export interface UseQuotaViewOptions
  extends Omit<QuotaViewQueryOptions, "strict">,
    Pick<QuotaScheduleOptions, "intervalOnly" | "alwaysStale"> {
  enabled?: boolean;
  /** 这个展示面自己定时来问（见 {@link quotaSchedule}） */
  autoQuery?: boolean;
  /**
   * 后端随额度来源下发的这张卡的间隔（`autoQueryMinutes`，分钟）：还没有模型时按它来问；
   * 0 表示这张卡不定时来问。授权中心的账号行不给。
   */
  autoQueryIntervalMinutes?: number;
}

/**
 * 一个来源键的额度展示模型。和其它官方账号额度一样经 `useQuotaQuery` 发请求：开了「只手动
 * 查询额度」时不自己发，`refetch()` 是用户点的刷新。`key` 为 null（定不出查哪个账号）时
 * 不查。
 */
export function useSourceQuotaView(
  key: KeyedQuotaSource | null,
  options: UseQuotaViewOptions = {},
): QuotaQueryResult<QuotaViewData> {
  const {
    enabled = true,
    autoQuery = false,
    autoQueryIntervalMinutes = 0,
    intervalOnly,
    alwaysStale,
    ...queryOptions
  } = options;
  const spec = key ? sourceQuotaViewQuery(key, queryOptions) : null;
  return useQuotaQuery<QuotaViewData>({
    queryKey: spec?.queryKey ?? ["quota-view", "unresolved", key?.kind ?? null],
    queryFn: spec?.queryFn ?? (() => Promise.resolve(null)),
    enabled: enabled && spec !== null,
    ...quotaSchedule({
      poll: autoQuery && autoQueryIntervalMinutes > 0,
      fallbackMinutes: autoQueryIntervalMinutes,
      intervalOnly,
      alwaysStale,
    }),
    // 重试在取数函数里做（见 refreshThenRead），这里不再叠一层
    retry: false,
  });
}

/**
 * 一张卡按用量配置查的额度（第三方余额 / Coding Plan 套餐 / 自定义脚本，以及卡上存着的
 * 官方模板）的展示模型是哪条查询：后端按卡片解析来源、经统一刷新入口取数。这条缓存的键
 * 就是这张卡按供应商存的来源键对应的那条（{@link quotaViewQueryKey}）。
 *
 * 用量查询面向跨境 / 第三方端点，单次网络抖动不直接判失败：命令以报错告终（瞬时的传输层
 * 失败）时隔 1.5 秒再试一次，仍不行就读后端仓库里留着的那份。
 */
export const cardQuotaViewQuery = (appId: AppId, providerId: string) =>
  quotaQuerySpec<QuotaViewData>({
    queryKey: usageKeys.script(providerId, appId),
    queryFn: (trigger) =>
      refreshThenRead(
        async () =>
          (await subscriptionApi.getQuotaView(appId, providerId, trigger))
            ?.view ?? null,
        async () =>
          (await subscriptionApi.getQuotaView(appId, providerId, trigger, true))
            ?.view ?? null,
        1,
        undefined,
        1500,
      ),
  });

/**
 * 一张卡按用量配置查的额度。这条查询不被前端的「只手动查询额度」拦：第三方余额 / 脚本不受
 * 它约束，卡上存着官方模板时由后端按 `trigger` 决定取不取数——被拦下又没有快照时模型为
 * null（`manualIdle`：还没查过，界面放一句「点刷新查询额度」）。`autoQueryIntervalMinutes`
 * 是后端随额度来源下发的这张卡的间隔，0 表示不定时来问；后台也照常问。
 */
export function useCardQuotaView(
  appId: AppId,
  providerId: string,
  options: { enabled?: boolean; autoQueryIntervalMinutes?: number } = {},
): QuotaQueryResult<QuotaViewData> {
  const { enabled = true, autoQueryIntervalMinutes = 0 } = options;
  const query = useBackendGatedQuotaQuery<QuotaViewData>({
    ...cardQuotaViewQuery(appId, providerId),
    enabled: enabled && !!providerId,
    // 和别的额度查询同一套调度；卡上间隔为 0（关了自动查询）就不定时来问。后台也照常问，
    // 回到窗口时不另外重取
    ...quotaSchedule({
      poll: autoQueryIntervalMinutes > 0,
      fallbackMinutes: autoQueryIntervalMinutes,
    }),
    refetchIntervalInBackground: autoQueryIntervalMinutes > 0,
    refetchOnWindowFocus: false,
    // 重试在取数函数里做（见 refreshThenRead）
    retry: false,
    gcTime: 10 * 60 * 1000,
  });
  return { ...query, manualIdle: query.data === null && !query.isError };
}
