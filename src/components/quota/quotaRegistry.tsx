import { useEffect, useRef, type ReactNode } from "react";
import {
  isCancelledError,
  useQuery,
  useQueryClient,
  type QueryClient,
  type QueryKey,
  type QueryObserverResult,
} from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import type { Provider } from "@/types";
import type { AppId } from "@/lib/api/types";
import type {
  ProviderQuotaSource,
  QuotaAccountService,
  QuotaDisplay as QuotaSourceDisplay,
  QuotaPresentation,
  QuotaSourceKey,
  QuotaSourceView,
} from "@/lib/api/subscription";
import type { ManagedAuthStatus } from "@/lib/api/auth";
import { toast } from "@/lib/toast";
import { useQuotaPlansByKey } from "@/lib/query/accountPlans";
import {
  fetchQuotaManually,
  type QuotaQueryResult,
} from "@/lib/query/quotaPolicy";
import { managedAuthStatusQuery } from "@/lib/query/managedAuth";
import {
  agyAuthStatusQuery,
  isAgyQuotaNotFound,
  isAgyQuotaOutdatedBySwitch,
  subscriptionKeys,
  useAgyAccountLastQuota,
  syncAgyLoginOnWindowFocus,
} from "@/lib/query/subscription";
import {
  ACCOUNT_QUOTA_KEY_PREFIX,
  codebuddyQuotaLang,
  quotaViewQueryKey,
  sourceQuotaViewQuery,
  useCardQuotaView,
  useSourceQuotaView,
  type KeyedQuotaSource,
  type QuotaViewData,
  type UseQuotaViewOptions,
} from "@/lib/query/quotaView";
import { appHas } from "@/config/appSpecs";
import { subscribeWindowFocus } from "@/lib/windowActivity";
import { extractErrorMessage } from "@/utils/errorUtils";
import CopilotCliQuotaFooter from "@/components/CopilotCliQuotaFooter";
import { useKimiOAuthStatus } from "@/components/providers/forms/hooks/useKimiOAuth";
import type {
  QuotaKind,
  QuotaQueryState,
  QuotaView,
  QuotaViewContext,
} from "./quotaView";
import {
  codebuddyPresentationView,
  workbuddyPresentationView,
  workbuddyStaleNote,
} from "./creditsViews";
import {
  copilotPresentationView,
  failureReason,
  isPastShownUntil,
  scriptPresentationView,
  subscriptionPresentationView,
} from "./presentationViews";

/**
 * 前端额度登记表：后端下发的展示种类（`QuotaDisplay.kind`）→ 查哪个来源、后端给的展示模型
 * 怎么排版成额度行。供应商卡片的额度区、授权中心的账号额度列、「全部刷新」、副标题里的
 * 套餐都从这里取，不各自按服务分支。
 *
 * 「原始结果 → 要画什么」是后端算的（`QuotaPresentation`）：查询是通用的那一条
 * （`useSourceQuotaView`，按来源键缓存），条目只说明查哪个账号、用哪个排版函数。数据能归一
 * 成订阅额度的新服务用 {@link subscriptionPresentationView}，不用写展示代码。后端新增了
 * 种类而这里没登记时 typecheck 报错。
 */

type DisplayOf = {
  [D in QuotaSourceDisplay as D["kind"]]: D;
};

/** 卡片额度区交给登记表条目的参数。 */
export interface QuotaCardArgs<K extends QuotaKind = QuotaKind> {
  appId: AppId;
  provider: Provider;
  /** 后端解析好的展示方式；绑定的账号在里面 */
  display: DisplayOf[K];
  /** 后端解析出的来源键：没绑账号、跟授权中心默认账号的卡查的是哪个号在这里；定不出为 null */
  sourceKey: QuotaSourceKey | null;
  /** 是否为当前激活的供应商 */
  isCurrent: boolean;
  /** 后端解析出的定时重查间隔（分钟）；0 表示不定时重查 */
  autoQueryMinutes: number;
}

/** 用量配置弹窗「测试」交给登记表条目的参数。 */
export interface QuotaTestArgs<K extends QuotaKind = QuotaKind> {
  appId: AppId;
  provider: Provider;
  display: DisplayOf[K];
  /** 「测试」查的来源键（同 {@link QuotaCardArgs.sourceKey}） */
  sourceKey: QuotaSourceKey | null;
}

/** 「测试」的结果：查到了给一句摘要，没查到给原因（没有原因时为 null）。 */
export type QuotaTestOutcome =
  | { ok: true; summary: string }
  | { ok: false; reason: string | null };

interface QuotaTestContext {
  t: TFunction;
  queryClient: QueryClient;
  /** 按另一种展示方式去查（`renderAs` 的对应物） */
  testAs(display: QuotaSourceDisplay): Promise<QuotaTestOutcome>;
}

/**
 * 用户在用量配置弹窗里点「测试」：发的是卡片上这条额度查询（同一个键、同一条命令，带
 * `manual`），结果写进卡片读的那条缓存。
 */
type QuotaTest<K extends QuotaKind> = (
  args: QuotaTestArgs<K>,
  ctx: QuotaTestContext,
) => Promise<QuotaTestOutcome>;

type ViewState = QuotaQueryState<QuotaPresentation>;

/** 这种额度在授权中心按账号怎么查。 */
interface QuotaAccountBinding {
  /** 账号额度查询的缓存键前缀，账号 id 紧跟其后（{@link ACCOUNT_QUOTA_KEY_PREFIX}） */
  keyPrefix: readonly string[];
  /** 键里账号 id 后面还带的部分（CodeBuddy 的套餐名分语言） */
  keySuffix?(language: string): readonly unknown[];
  /** 账号行的查询：打开页面时查一次，不轮询 */
  useQuota(accountId: string): ViewState;
  /** 明确不是当前登录的账号时改用的只读查询（Antigravity 只能查 agy 登着的号） */
  useInactiveQuota?(accountId: string): ViewState;
  /** 「全部刷新」要不要重查这个号；不给就都查 */
  refreshable?(queryClient: QueryClient, accountId: string): boolean;
}

/** 走通用额度区的条目：查询 hook + 排版函数。 */
interface StandardQuota<K extends QuotaKind> {
  /** 卡片上的查询 */
  useCardQuota(args: QuotaCardArgs<K>): ViewState;
  /** 展示模型排成要画的额度行 */
  toView(
    ctx: QuotaViewContext,
    view: QuotaPresentation,
    /** 卡片上的展示方式（授权中心的账号行不给） */
    display?: DisplayOf[K],
  ): QuotaView;
  /** 卡片副标题末尾跟套餐时，读哪个查询的缓存（和 `useCardQuota` 用的键一致）；不跟套餐就不给 */
  cardPlanKey?(
    args: Pick<QuotaCardArgs<K>, "appId" | "display" | "sourceKey">,
  ): QueryKey | null;
  /** 用量配置弹窗的「测试」；入口不对这种卡开放的不给 */
  test?(
    args: QuotaTestArgs<K>,
    ctx: QuotaTestContext,
  ): Promise<QuotaTestOutcome>;
  account?: QuotaAccountBinding;
}

type AccountQuota<K extends QuotaKind> = StandardQuota<K> & {
  account: QuotaAccountBinding;
};

/**
 * 自定义渲染的条目：交互和通用额度区差得远、硬并只会让通用组件多出分支的才用。
 * `renderAs` 按另一种展示方式画通用额度区（Copilot CLI 定下账号后按 Copilot 账号画）。
 */
interface CustomQuota<K extends QuotaKind> {
  renderCard(
    args: QuotaCardArgs<K>,
    renderAs: (display: QuotaSourceDisplay) => ReactNode,
  ): ReactNode;
  /** 用量配置弹窗的「测试」 */
  test?(
    args: QuotaTestArgs<K>,
    ctx: QuotaTestContext,
  ): Promise<QuotaTestOutcome>;
}

export type QuotaRegistration<K extends QuotaKind = QuotaKind> =
  | StandardQuota<K>
  | CustomQuota<K>;

const standard = <K extends QuotaKind>(
  _kind: K,
  entry: StandardQuota<K>,
): StandardQuota<K> => entry;

const withAccount = <K extends QuotaKind>(
  _kind: K,
  entry: AccountQuota<K>,
): AccountQuota<K> => entry;

const custom = <K extends QuotaKind>(
  _kind: K,
  entry: CustomQuota<K>,
): CustomQuota<K> => entry;

/**
 * 展示模型的查询 → 归一后的结果。没有可画的模型、请求本身又报了错（瞬时失败，后端仓库里
 * 也没有这个来源的记录）时写报错原文，没有原文写 `fallback`。
 */
function useViewState(
  query: QuotaQueryResult<QuotaViewData>,
  fallback = "subscription.queryFailed",
): ViewState {
  const { t } = useTranslation();
  const view = query.data ?? undefined;
  return {
    data: view,
    loading: query.isFetching,
    refetch: query.refetch,
    // 后端被「只手动查询额度」拦下、还没有快照时给的是 null
    manualIdle: query.manualIdle || query.data === null,
    // 没查到时模型里是那份失败结果自己记的查询时间（传输层报错没有结果，不写时间）
    queriedAt: view?.queriedAt ?? null,
    failure:
      view === undefined && query.isError
        ? extractErrorMessage(query.error) || t(fallback)
        : undefined,
  };
}

type AccountSourceKey = Extract<KeyedQuotaSource, { kind: "account" }>;

/**
 * 按账号查的卡查哪个号：以后端解析出的来源键为准（`sourceKey`：卡上绑的那个，没绑、跟
 * 授权中心默认账号走的卡是默认账号）；来源键不是这个服务的账号键时才看展示信息里的账号。
 * 定不出（卡上没绑或绑的是空白、授权中心里也没有账号）为 null：不查、不显示。
 */
export function cardAccountKey(
  service: QuotaAccountService,
  accountId: string | null,
  sourceKey: QuotaSourceKey | null,
): AccountSourceKey | null {
  const resolved =
    sourceKey?.kind === "account" && sourceKey.service === service
      ? sourceKey.accountId.trim()
      : (accountId?.trim() ?? "");
  return resolved ? { kind: "account", service, accountId: resolved } : null;
}

/** 卡片上按账号查的额度：正在用的那张卡按后端给的间隔定时重查。 */
function useAccountCardView(
  service: QuotaAccountService,
  args: Pick<QuotaCardArgs, "isCurrent" | "autoQueryMinutes" | "sourceKey"> & {
    display: { accountId: string | null };
  },
  options: UseQuotaViewOptions = {},
): ViewState {
  const key = cardAccountKey(service, args.display.accountId, args.sourceKey);
  const state = useViewState(
    useSourceQuotaView(key, { ...autoQueryOptions(args), ...options }),
  );
  // 定不出账号：不查，也不写「点刷新查询额度」
  return key ? state : { ...state, data: undefined, manualIdle: false };
}

/** 授权中心的账号行：打开页面时查一次，不轮询。 */
function useAccountRowView(
  service: QuotaAccountService,
  accountId: string,
  options: UseQuotaViewOptions = {},
  fallback?: string,
): ViewState {
  return useViewState(
    useSourceQuotaView(
      { kind: "account", service, accountId },
      { ...ACCOUNT_QUERY, ...options },
    ),
    fallback,
  );
}

/** 这次查询没查成（画着上一次的结果也算）：「测试」报的是这一次。 */
const testFailed = (view: QuotaPresentation) =>
  view.failure !== null || isPastShownUntil(view);

/**
 * 订阅额度的「测试」摘要：服务方给的各档已用百分比（不认识的档名也报）。没查到给后端的
 * 报错原文；查到了但一档都没有是没有原因的失败。
 */
function subscriptionTestOutcome(view: QuotaViewData): QuotaTestOutcome {
  if (!view) return { ok: false, reason: null };
  if (testFailed(view) || view.reportedTiers.length === 0) {
    return { ok: false, reason: view.failure?.message ?? null };
  }
  return {
    ok: true,
    summary: view.reportedTiers
      .map(({ tier, usedPercent }) => `${tier}: ${Math.round(usedPercent)}%`)
      .join(","),
  };
}

/** Copilot 额度的「测试」摘要：套餐、Credits 剩余次数、重置日期。 */
function copilotTestOutcome(
  view: QuotaViewData,
  t: TFunction,
): QuotaTestOutcome {
  if (!view) return { ok: false, reason: t("copilot.loginRequired") };
  if (testFailed(view)) {
    // 没有账号可查：卡片上不显示，这里说明原因
    const reason =
      view.failure?.kind === "noCredentials"
        ? t("copilot.loginRequired")
        : view.failure?.kind === "loginExpired"
          ? t("quota.reason.loginExpired")
          : view.failure?.message;
    return { ok: false, reason: reason ?? null };
  }
  const items = view.lines
    .filter((line) => !line.compactOnly && line.subject.kind === "copilot")
    .sort((a, b) => a.position - b.position);
  const shown =
    items.find(
      (line) =>
        line.subject.kind === "copilot" && line.subject.item === "premium",
    ) ?? items[0];
  const counts =
    shown?.value.kind === "percent" || shown?.value.kind === "notIncluded"
      ? `${shown.value.remaining ?? 0}/${shown.value.total ?? 0}`
      : null;
  const parts = [
    view.planName ? `[${view.planName}]` : null,
    counts ? `${t("usage.remaining")} ${counts}` : null,
    view.resetDate
      ? `(${t("usageScript.resetDate")}: ${view.resetDate})`
      : null,
  ];
  return { ok: true, summary: parts.filter(Boolean).join(" ") };
}

/**
 * 「测试」发卡片上的那条查询（同一个键、同一条命令，带 `manual`），`outcome` 把结果说成
 * 一句话。取数报错（瞬时的传输层失败）原样抛出，不拿后端留着的上一次结果顶替。
 */
const sourceTest = async (
  key: KeyedQuotaSource | null,
  { queryClient, t }: QuotaTestContext,
  outcome: (view: QuotaViewData, t: TFunction) => QuotaTestOutcome,
  options: { lang?: string; onResult?: (result: QuotaSourceView) => void } = {},
): Promise<QuotaTestOutcome> => {
  const spec = key && sourceQuotaViewQuery(key, { ...options, strict: true });
  return outcome(spec ? await fetchQuotaManually(queryClient, spec) : null, t);
};

/** 正在用的那张卡按后端给的间隔定时重查；间隔为 0 就不定时重查。 */
function autoQueryOptions({
  isCurrent,
  autoQueryMinutes,
}: Pick<QuotaCardArgs, "isCurrent" | "autoQueryMinutes">) {
  return {
    enabled: true,
    autoQuery: isCurrent && autoQueryMinutes > 0,
    autoQueryIntervalMinutes: autoQueryMinutes,
  };
}

/** 授权中心的账号行：打开页面时查一次，不轮询。 */
const ACCOUNT_QUERY = { enabled: true, autoQuery: false } as const;

/**
 * Antigravity 的查询：每次查都要冷启动一次 agy（~7–10s，超时 30s），失败 / 超时不自动重试
 * 以免翻倍耗时；缓存里如果是之前作为非当前号拿到的「没有凭据」，成为当前号重新挂载时立刻
 * 重查，不等到间隔；那份「没有凭据」也不盖住之后一次查询的报错。「这个号现在查不了、又从没
 * 查到过」的那份（后端给 `hidden` + `unavailable`）同样处理。
 */
const AGY_QUERY: UseQuotaViewOptions = {
  retries: 0,
  surfacesErrorOver: isAgyQuotaOutdatedBySwitch,
  alwaysStale: isAgyQuotaOutdatedBySwitch,
};

/**
 * 绑了授权中心账号的 Antigravity 官方卡：这个号不是 agy 现在登着的号时，显示切走前最后一次
 * 查到的（没有就不显示）；这时点刷新只会读回同一份旧结果，另外提示只能查 agy 当前登着的号。
 */
function useAgyCardQuota(args: QuotaCardArgs<"agyAccount">): ViewState {
  const { t } = useTranslation();
  const accountId = args.display.accountId;
  const queryClient = useQueryClient();
  // 和授权中心共用同一份账号状态缓存：default_account_id 就是 agy 现在登着的号
  const { data: authStatus } = useQuery(agyAuthStatusQuery);
  // agy 的登录可能在外部终端被换掉：回到窗口时重读，换了号就清掉旧的 not_found 并重查
  useEffect(
    () =>
      subscribeWindowFocus(() => void syncAgyLoginOnWindowFocus(queryClient)),
    [queryClient],
  );
  const notCurrent =
    authStatus != null && authStatus.default_account_id !== accountId;
  const state = useAccountCardView("agy", args, AGY_QUERY);
  return {
    ...state,
    refetch: () => {
      // 手动查询模式下第一次点仍要读回切走前的结果，所以照常查、原样返回（额度列靠它判断成败），只是另外说明
      const result = state.refetch();
      if (notCurrent) {
        toast.info(
          t("authCenter.agy.quotaRefreshNotCurrent", {
            defaultValue:
              "agy 只能查当前登着的号的额度，这里显示的是切走前最后一次查到的。切到这个号后再刷新。",
          }),
        );
      }
      return result;
    },
  };
}

/** 当前登着的 Antigravity 账号点了刷新却没查成的原因；查成了、或网关在用本来就查不了为 null。 */
function agyRefreshFailureReason(
  t: TFunction,
  result: QueryObserverResult<QuotaViewData>,
): string | null {
  if (result.isError) {
    // 被取消的（换号时清缓存）不是这次刷新的结果
    if (isCancelledError(result.error)) return null;
    return extractErrorMessage(result.error) || t("subscription.queryFailed");
  }
  const view = result.data;
  if (isAgyQuotaNotFound(view)) {
    return t("authCenter.agy.quotaNotFound", {
      defaultValue: "未检测到 agy 或登录状态已变化，请重试。",
    });
  }
  if (!view?.failure || view.failure.kind === "unavailable") return null;
  return failureReason(t, view.failure);
}

/**
 * 授权中心里 agy 当前登着的 Antigravity 账号（上游 #10316）。
 *
 * 这次没有查到额度行时（只手动查询还没点刷新、正在查、没查成），显示这个号最近一次查到的
 * （只读仓库，不起 agy），↻ 照常可点。这时点刷新没查成，画着的还是旧数据，原因用提示条
 * 说；从没查到过才在这一列里写原因：查到「没有凭据」（没找到 agy、查的那一刻登录变了）
 * 时这一列不能整块隐藏，否则 ↻ 也跟着没了，写成查询失败并留着重试，重试期间按加载中显示，
 * 不闪一下失败。
 */
function useAgyActiveAccountQuota(accountId: string): ViewState {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const state = useAccountRowView("agy", accountId, AGY_QUERY);
  const { data: last, isPending: lastPending } =
    useAgyAccountLastQuota(accountId);
  const live = state.data?.status === "lines" ? state.data : undefined;
  const snapshot = last?.status === "lines" ? last : undefined;

  // 实时查到了新的：仓库里「最近一次查到的」也跟着变了，重读，之后没查成时回落到的才是它
  const liveQueriedAt = live?.queriedAt ?? null;
  useEffect(() => {
    if (liveQueriedAt === null) return;
    void queryClient.invalidateQueries({
      queryKey: ["agy_oauth", "last_quota", accountId],
    });
  }, [queryClient, accountId, liveQueriedAt]);

  // 这一行卸载、换成别的号之后才回来的刷新结果不再提示
  const generation = useRef(0);
  useEffect(() => {
    generation.current += 1;
    return () => {
      generation.current += 1;
    };
  }, [accountId]);

  const refetch = async () => {
    const mine = ++generation.current;
    const result =
      (await state.refetch()) as QueryObserverResult<QuotaViewData>;
    if (generation.current !== mine) return result;
    const reason = agyRefreshFailureReason(t, result);
    if (!reason) return result;
    // 这一列还画着额度行（保留着的上一次结果，或仓库里最近一次查到的）时原因没处写
    const stored = queryClient.getQueryData<QuotaPresentation | null>([
      "agy_oauth",
      "last_quota",
      accountId,
    ]);
    if (result.data?.status === "lines" || stored?.status === "lines") {
      toast.error(t("quota.failed", { defaultValue: "额度查询失败" }), {
        description: reason,
      });
    }
    return result;
  };

  if (live) return { ...state, refetch };
  if (snapshot) {
    return {
      ...state,
      data: snapshot,
      queriedAt: snapshot.queriedAt ?? null,
      failure: undefined,
      manualIdle: false,
      refetch,
    };
  }
  // 还没读回最近一次查到的：先不写「点刷新查询额度」，免得闪一下
  if (lastPending) {
    return {
      ...state,
      data: undefined,
      queriedAt: null,
      failure: undefined,
      manualIdle: false,
      refetch,
    };
  }
  if (!isAgyQuotaNotFound(state.data)) return { ...state, refetch };
  return {
    ...state,
    refetch,
    data: undefined,
    queriedAt: null,
    failure: state.loading
      ? undefined
      : t("authCenter.agy.quotaNotFound", {
          defaultValue: "未检测到 agy 或登录状态已变化，请重试。",
        }),
  };
}

/**
 * 授权中心里不是 agy 当前登着的 Antigravity 账号：纯本地只读切走前保存的快照（不读钥匙串、
 * 不起 agy），↻ 置灰禁用，从没查到过时提示切过去才能查。
 */
function useAgyInactiveAccountQuota(accountId: string): ViewState {
  const { t } = useTranslation();
  const { data: view, isPending } = useAgyAccountLastQuota(accountId);
  const snapshot = view?.status === "lines" ? view : undefined;
  return {
    data: snapshot,
    loading: false,
    refetch: () => {},
    manualIdle: false,
    queriedAt: snapshot?.queriedAt ?? null,
    emptyNote: isPending
      ? undefined
      : t("authCenter.agy.quotaNotCurrent", {
          defaultValue: "切到这个号后才能查额度",
        }),
    refreshDisabled: true,
    refreshHint: t("authCenter.agy.quotaRefreshDisabledHint", {
      defaultValue: "切到这个号后才能查最新额度",
    }),
  };
}

/**
 * Kimi 官方账号卡：每张卡就是一个账号。卡片名里的昵称来自账号身份缓存，而缓存要查过账号
 * 状态才有；没进过授权中心时这里顺带查一次，查到昵称后重新拉供应商列表，卡片就能显示是哪个号。
 */
function useKimiCardQuota(args: QuotaCardArgs<"kimi">): ViewState {
  const { display, provider } = args;
  const queryClient = useQueryClient();
  const accountId = display.accountId;
  const state = useAccountCardView("kimi", args);
  // 昵称要联网问 Kimi：只手动查询时不问，只列本机保存的账号
  const { data: status } = useKimiOAuthStatus({ staleTime: 5 * 60_000 });
  const nickname = status?.accounts.find(
    (account) => account.id === accountId,
  )?.nickname;
  const name = provider.name;
  useEffect(() => {
    if (nickname && name && !name.includes(nickname)) {
      void queryClient.invalidateQueries({ queryKey: ["providers", "kimi"] });
    }
  }, [nickname, name, queryClient]);
  return state;
}

/**
 * 查额度时后端顺手把凭据里的套餐记进了账号；和账号列表里的不一样（升级 / 降级过）时重新拉
 * 列表，卡片副标题和授权中心显示的套餐就跟着变。
 */
function useClaudeAccountQuery(accountId: string): UseQuotaViewOptions {
  const queryClient = useQueryClient();
  return {
    onResult: ({ plan }) =>
      refreshClaudeAccountsOnPlanChange(queryClient, plan, accountId),
  };
}

function refreshClaudeAccountsOnPlanChange(
  queryClient: QueryClient,
  plan: QuotaSourceView["plan"],
  accountId?: string,
) {
  if (!plan?.subscriptionType || !accountId) return;
  const statusKey = managedAuthStatusQuery("claude_official").queryKey;
  const account = queryClient
    .getQueryData<ManagedAuthStatus>(statusKey)
    ?.accounts.find((item) => item.id === accountId);
  if (!account) return;
  if (
    (account.plan ?? null) !== plan.subscriptionType ||
    (account.rate_limit_tier ?? null) !== (plan.rateLimitTier ?? null)
  ) {
    void queryClient.invalidateQueries({ queryKey: statusKey });
  }
}

/** CodeBuddy 的查询：套餐名按界面语言查；回到窗口时不另外重取。 */
function useCodebuddyQuery(): UseQuotaViewOptions {
  const { i18n } = useTranslation();
  return { lang: codebuddyQuotaLang(i18n.language) };
}

/**
 * CodeBuddy 官方登录卡：查卡片绑定的那个号（不用先切号）。号已不在授权中心、或要重新登录时
 * 不查也不显示。
 */
function useCodebuddyCardQuota({
  display,
}: QuotaCardArgs<"codebuddy">): ViewState {
  const { data: status } = useQuery(managedAuthStatusQuery("codebuddy_oauth"));
  const account = display.accountId
    ? status?.accounts.find((item) => item.id === display.accountId)
    : undefined;
  const usable = account && !account.requires_reauth ? account.id : null;
  const state = useViewState(
    useSourceQuotaView(
      usable
        ? { kind: "account", service: "codebuddy", accountId: usable }
        : null,
      { ...ACCOUNT_QUERY, ...useCodebuddyQuery() },
    ),
  );
  return usable ? state : { ...state, data: undefined, manualIdle: false };
}

/**
 * WorkBuddy 的查询：只有 WorkBuddy 正在运行时当前账号才查得到新的；查不到新的（没运行、
 * 不是当前号…）时后端立刻回上次结果，界面看着像没反应，所以用户点刷新后弹一句原因。
 */
function useWorkbuddyRefreshNote(state: ViewState): ViewState {
  const { t } = useTranslation();
  return {
    ...state,
    refetch: async () => {
      const result = (await state.refetch()) as
        | { data?: QuotaViewData }
        | undefined;
      const view = result?.data;
      const note =
        view?.status === "lines" ? workbuddyStaleNote(t, view) : undefined;
      if (note) toast.info(note);
      return result;
    },
  };
}

/** 展开时登录过期提示里的 CLI 命令名：Grok 的命令是 `grok` 而非 appId */
const cliCommand = (appId: AppId | undefined) =>
  appId === "grokbuild" ? "grok" : appId;

/** 按账号查的卡片额度在查询缓存里的键（副标题里的套餐读它）；定不出账号为 null */
const accountPlanKey =
  (service: QuotaAccountService) =>
  ({
    display,
    sourceKey,
  }: {
    display: { accountId: string | null };
    sourceKey: QuotaSourceKey | null;
  }): QueryKey | null => {
    const key = cardAccountKey(service, display.accountId, sourceKey);
    return key && quotaViewQueryKey(key);
  };

export const QUOTA_REGISTRY = {
  // GitHub Copilot CLI 官方卡：查哪个号由后端定（卡上绑的，或 CLI 当前登录的）。定不下来时
  // 说明原因、↻ 重读的是 CLI 登录而不是额度，所以自己画；定下来后按 Copilot 账号画
  copilotCli: custom("copilotCli", {
    renderCard: ({ appId, display }, renderAs) => (
      <CopilotCliQuotaFooter
        appId={appId}
        display={display}
        renderAccount={(accountId) => renderAs({ kind: "copilot", accountId })}
      />
    ),
    test: async ({ display }, { t, testAs }) => {
      if (display.accountId) {
        return testAs({ kind: "copilot", accountId: display.accountId });
      }
      return {
        ok: false,
        reason: display.cliLogin
          ? t("copilot.quota.accountNotInAuthCenter", {
              login: display.cliLogin,
            })
          : t("copilot.quota.notSignedIn"),
      };
    },
  }),

  // GitHub Copilot 账号：三项额度各带次数。定不出账号（卡上没绑、授权中心里也没有 GitHub
  // 账号）时不查、不显示
  copilot: withAccount("copilot", {
    useCardQuota: (args) => useAccountCardView("copilot", args),
    toView: (ctx, view) => copilotPresentationView(ctx, view),
    cardPlanKey: accountPlanKey("copilot"),
    test: ({ display, sourceKey }, ctx) =>
      sourceTest(
        cardAccountKey("copilot", display.accountId, sourceKey),
        ctx,
        copilotTestOutcome,
      ),
    account: {
      keyPrefix: ACCOUNT_QUOTA_KEY_PREFIX.copilot,
      useQuota: (accountId) => useAccountRowView("copilot", accountId),
    },
  }),

  // Codex OAuth（ChatGPT Plus/Pro 反代）：CC Switch 自管的 OAuth token，不是 Codex CLI 的登录
  codexAccount: withAccount("codexAccount", {
    useCardQuota: (args) => useAccountCardView("codex", args),
    toView: (ctx, view) => subscriptionPresentationView(ctx, view),
    cardPlanKey: accountPlanKey("codex"),
    test: ({ display, sourceKey }, ctx) =>
      sourceTest(
        cardAccountKey("codex", display.accountId, sourceKey),
        ctx,
        subscriptionTestOutcome,
      ),
    account: {
      keyPrefix: ACCOUNT_QUOTA_KEY_PREFIX.codex,
      useQuota: (accountId) => useAccountRowView("codex", accountId),
    },
  }),

  // xAI OAuth（SuperGrok 反代）：和 Grok Build 的官方订阅查同一个账单端点
  xaiAccount: withAccount("xaiAccount", {
    useCardQuota: (args) => useAccountCardView("xai", args),
    toView: (ctx, view) => subscriptionPresentationView(ctx, view),
    cardPlanKey: accountPlanKey("xai"),
    test: ({ display, sourceKey }, ctx) =>
      sourceTest(
        cardAccountKey("xai", display.accountId, sourceKey),
        ctx,
        subscriptionTestOutcome,
      ),
    account: {
      keyPrefix: ACCOUNT_QUOTA_KEY_PREFIX.xai,
      useQuota: (accountId) => useAccountRowView("xai", accountId),
    },
  }),

  // WorkBuddy 官方登录卡：按卡上绑定的账号查（只有 WorkBuddy 运行时当前账号能刷新），
  // 没在运行或不是当前账号时显示上次结果和更新时间。卡片按后端给的间隔重查，不看是不是
  // 正在用的那张
  workbuddy: withAccount("workbuddy", {
    useCardQuota: (args) =>
      useWorkbuddyRefreshNote(
        useAccountCardView(
          "workbuddy",
          { ...args, isCurrent: true },
          { retries: 0, intervalOnly: true },
        ),
      ),
    toView: (ctx, view) => workbuddyPresentationView(ctx, view),
    account: {
      keyPrefix: ACCOUNT_QUOTA_KEY_PREFIX.workbuddy,
      useQuota: (accountId) =>
        useWorkbuddyRefreshNote(
          useAccountRowView(
            "workbuddy",
            accountId,
            { retries: 0 },
            "workbuddy.quota.unavailable",
          ),
        ),
    },
  }),

  codebuddy: withAccount("codebuddy", {
    useCardQuota: useCodebuddyCardQuota,
    toView: (ctx, view) => codebuddyPresentationView(ctx, view),
    account: {
      keyPrefix: ACCOUNT_QUOTA_KEY_PREFIX.codebuddy,
      keySuffix: (language) => [codebuddyQuotaLang(language)],
      useQuota: (accountId) =>
        useAccountRowView("codebuddy", accountId, useCodebuddyQuery()),
    },
  }),

  kimi: withAccount("kimi", {
    useCardQuota: useKimiCardQuota,
    // 没订阅 Kimi Code 的号，额度接口返回空对象：查成功但一档都没有，写一句说明
    toView: (ctx, view) =>
      subscriptionPresentationView(ctx, view, {
        expiredHintTool: "kimi",
        emptyText: ctx.t("kimi.oauth.noSubscription"),
      }),
    cardPlanKey: accountPlanKey("kimi"),
    test: ({ display, sourceKey }, ctx) =>
      sourceTest(
        cardAccountKey("kimi", display.accountId, sourceKey),
        ctx,
        subscriptionTestOutcome,
      ),
    account: {
      keyPrefix: ACCOUNT_QUOTA_KEY_PREFIX.kimi,
      useQuota: (accountId) => useAccountRowView("kimi", accountId),
    },
  }),

  // 绑了账号的 Claude 官方卡：每张卡按自己的号查，不只是正在用的那张。
  // 套餐由副标题的账号行自己写，这里不给 cardPlanKey
  claudeAccount: withAccount("claudeAccount", {
    useCardQuota: (args) =>
      useAccountCardView(
        "claude",
        args,
        useClaudeAccountQuery(args.display.accountId),
      ),
    toView: (ctx, view) =>
      subscriptionPresentationView(ctx, view, { expiredHintTool: "claude" }),
    test: ({ display, sourceKey }, ctx) =>
      sourceTest(
        cardAccountKey("claude", display.accountId, sourceKey),
        ctx,
        subscriptionTestOutcome,
        {
          onResult: ({ plan }) =>
            refreshClaudeAccountsOnPlanChange(
              ctx.queryClient,
              plan,
              display.accountId,
            ),
        },
      ),
    account: {
      keyPrefix: ACCOUNT_QUOTA_KEY_PREFIX.claude,
      useQuota: (accountId) =>
        useAccountRowView(
          "claude",
          accountId,
          useClaudeAccountQuery(accountId),
        ),
    },
  }),

  agyAccount: withAccount("agyAccount", {
    useCardQuota: useAgyCardQuota,
    toView: (ctx, view) =>
      subscriptionPresentationView(ctx, view, { expiredHintTool: "agy" }),
    cardPlanKey: accountPlanKey("agy"),
    test: ({ display, sourceKey }, ctx) =>
      sourceTest(
        cardAccountKey("agy", display.accountId, sourceKey),
        ctx,
        subscriptionTestOutcome,
      ),
    account: {
      keyPrefix: ACCOUNT_QUOTA_KEY_PREFIX.agy,
      useQuota: useAgyActiveAccountQuota,
      useInactiveQuota: useAgyInactiveAccountQuota,
      // 登录状态已知时，非当前号直接跳过，免得多读钥匙串
      refreshable: (queryClient, accountId) => {
        const status = queryClient.getQueryData<ManagedAuthStatus>(
          agyAuthStatusQuery.queryKey,
        );
        return !status || status.default_account_id === accountId;
      },
    },
  }),

  // 客户端自己的登录（CLI 凭据）：只有正在用的那张卡显示
  clientLogin: standard("clientLogin", {
    useCardQuota: ({ appId, isCurrent, autoQueryMinutes }) => {
      const state = useViewState(
        useSourceQuotaView(
          { kind: "clientLogin", app: appId },
          {
            enabled: isCurrent && appHas(appId, "officialSubscription"),
            autoQuery: isCurrent && autoQueryMinutes > 0,
            autoQueryIntervalMinutes: autoQueryMinutes,
          },
        ),
      );
      return isCurrent
        ? state
        : { ...state, data: undefined, manualIdle: false };
    },
    toView: (ctx, view) =>
      subscriptionPresentationView(ctx, view, {
        expiredHintTool: cliCommand(ctx.appId),
      }),
    // Claude 默认登录的套餐另有来源（凭据里的订阅类型），不读额度缓存
    cardPlanKey: ({ appId }) =>
      appId === "claude" ? null : subscriptionKeys.quota(appId),
    test: ({ appId }, ctx) =>
      sourceTest(
        { kind: "clientLogin", app: appId },
        ctx,
        subscriptionTestOutcome,
      ),
  }),

  // 第三方余额 / Coding Plan 套餐 / 自定义脚本（以及卡上存着的官方模板）：按卡片查，后端
  // 解析这张卡的来源。按卡上存的间隔定时重查，不看是不是正在用的那张；开着「只手动查询
  // 额度」时拦不拦由后端定。结果有多个套餐时卡片可以展开逐条列出（见 ProviderCard）
  script: standard("script", {
    useCardQuota: ({ appId, provider, autoQueryMinutes }) => ({
      ...useViewState(
        useCardQuotaView(appId, provider.id, {
          autoQueryIntervalMinutes: autoQueryMinutes,
        }),
        "usage.queryFailed",
      ),
      failureTitle: useTranslation().t("usage.planUsage"),
    }),
    toView: (ctx, view, display) =>
      scriptPresentationView(ctx, view, { tiered: display?.tiered }),
  }),
} satisfies { [K in QuotaKind]: QuotaRegistration<K> };

const warnedUnknown = new Set<string>();

/** 后端下发了登记表里没有的种类（前后端版本对不上）：只在控制台说一次，界面不为它崩。 */
function warnUnknown(what: string, value: string) {
  const mark = `${what}:${value}`;
  if (warnedUnknown.has(mark)) return;
  warnedUnknown.add(mark);
  console.warn(`[Quota] unknown ${what} "${value}": its quota is not shown`);
}

const hasOwn = (table: object, key: string) =>
  Object.prototype.hasOwnProperty.call(table, key);

/**
 * 一种展示方式登记的条目。`kind` 来自后端；登记表里没有时返回 undefined，调用方不显示
 * 这份额度，卡片和列表照常渲染。
 */
export function quotaRegistration(kind: string): QuotaRegistration | undefined {
  if (!hasOwn(QUOTA_REGISTRY, kind)) {
    warnUnknown("display kind", kind);
    return undefined;
  }
  return QUOTA_REGISTRY[kind as QuotaKind];
}

/** 授权中心的账号服务（后端 `QuotaAccountService`）各自登记在哪种展示方式下。 */
const ACCOUNT_QUOTA_KIND = {
  codex: "codexAccount",
  claude: "claudeAccount",
  xai: "xaiAccount",
  agy: "agyAccount",
  copilot: "copilot",
  kimi: "kimi",
  codebuddy: "codebuddy",
  workbuddy: "workbuddy",
} as const satisfies Record<QuotaAccountService, QuotaKind>;

/**
 * 一个账号服务登记的条目（查询、转行、取套餐）。`service` 也会来自后端的事件；没登记的
 * 返回 undefined，调用方不显示、不同步这份额度。
 */
export function accountQuotaRegistration(
  service: string,
): AccountQuota<QuotaKind> | undefined {
  if (!hasOwn(ACCOUNT_QUOTA_KIND, service)) {
    warnUnknown("account service", service);
    return undefined;
  }
  return QUOTA_REGISTRY[ACCOUNT_QUOTA_KIND[service as QuotaAccountService]];
}

const ACCOUNT_BINDINGS: QuotaAccountBinding[] = (
  Object.keys(ACCOUNT_QUOTA_KIND) as QuotaAccountService[]
).map((service) => QUOTA_REGISTRY[ACCOUNT_QUOTA_KIND[service]].account);

function accountBindingOf(queryKey: QueryKey): QuotaAccountBinding | undefined {
  return ACCOUNT_BINDINGS.find(({ keyPrefix }) =>
    keyPrefix.every((part, index) => queryKey[index] === part),
  );
}

/** 这个查询是不是某个授权中心账号的额度（「全部刷新」按它找要重查的）。 */
export function isAccountQuotaQueryKey(queryKey: QueryKey): boolean {
  return accountBindingOf(queryKey) !== undefined;
}

/** 「全部刷新」要不要重查这条账号额度：没定下账号的不查，各服务另有限制的照它的。 */
export function isRefreshableAccountQuota(
  queryKey: QueryKey,
  queryClient: QueryClient,
): boolean {
  const binding = accountBindingOf(queryKey);
  if (!binding) return false;
  const accountId = queryKey[binding.keyPrefix.length];
  if (typeof accountId !== "string" || !accountId) return false;
  return binding.refreshable?.(queryClient, accountId) ?? true;
}

/**
 * 用量配置弹窗的「测试」：按后端下发的来源，发卡片上那条额度查询。`source` 为 null（这张
 * 卡没有可测的来源）或这种额度没登记「测试」时，结果是没有原因的失败。取数报错原样抛出。
 */
export async function runCardQuotaTest(
  queryClient: QueryClient,
  t: TFunction,
  args: {
    appId: AppId;
    provider: Provider;
    source: ProviderQuotaSource | null;
  },
): Promise<QuotaTestOutcome> {
  const testAs = async (
    display: QuotaSourceDisplay,
  ): Promise<QuotaTestOutcome> => {
    const entry: { test?: QuotaTest<QuotaKind> } | undefined =
      quotaRegistration(display.kind);
    if (!entry?.test) return { ok: false, reason: null };
    return entry.test(
      {
        appId: args.appId,
        provider: args.provider,
        display,
        sourceKey: args.source?.key ?? null,
      },
      { t, queryClient, testAs },
    );
  };
  return args.source
    ? testAs(args.source.display)
    : { ok: false, reason: null };
}

/**
 * 供应商卡片副标题末尾的套餐读哪个额度查询的缓存；这种额度不在副标题跟套餐时为 null。
 */
export function quotaCardPlanQuery(
  appId: AppId,
  source: ProviderQuotaSource | null,
): { queryKey: QueryKey } | null {
  if (!source) return null;
  const entry = quotaRegistration(source.display.kind);
  if (!entry || !("toView" in entry) || !entry.cardPlanKey) return null;
  const queryKey = entry.cardPlanKey({
    appId,
    display: source.display,
    sourceKey: source.key,
  });
  return queryKey ? { queryKey } : null;
}

/**
 * 授权中心账号行第二行的套餐：各服务的账号额度查询顺带带回，额度查到才有。
 * 返回「账号 id → 套餐名」。
 */
export function useAccountQuotaPlans(
  service: QuotaAccountService,
  accountIds: string[],
): Record<string, string> {
  const { i18n } = useTranslation();
  const entry = accountQuotaRegistration(service);
  const suffix = entry?.account.keySuffix?.(i18n.language) ?? [];
  return useQuotaPlansByKey(
    entry
      ? accountIds.map((id) => [
          id,
          [...entry.account.keyPrefix, id, ...suffix],
        ])
      : [],
  );
}
