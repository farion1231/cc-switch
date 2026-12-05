import {
  queryOptions,
  useQuery,
  type QueryClient,
} from "@tanstack/react-query";
import {
  subscriptionApi,
  type QuotaPresentation,
} from "@/lib/api/subscription";
import type { AppId } from "@/lib/api/types";
import type { ManagedAuthProvider, ManagedAuthStatus } from "@/lib/api/auth";
import { invalidateProviderCards } from "./quotaSource";
import {
  managedAuthStatusQuery,
  managedAuthStatusQueryKey,
} from "./managedAuth";

export const subscriptionKeys = {
  all: ["subscription"] as const,
  quota: (appId: AppId) => [...subscriptionKeys.all, "quota", appId] as const,
};

/**
 * Antigravity 的登录状态。agy 的登录可能在外部终端被 `/logout`、`/login` 换掉，
 * 窗口重新聚焦时跳过 30s staleTime 重读钥匙串，及时同步「agy 在用」徽标。
 */
export const agyAuthStatusQuery = queryOptions<ManagedAuthStatus>({
  ...managedAuthStatusQuery("agy_oauth"),
  refetchOnWindowFocus: "always",
});

/**
 * 缓存里的这份 Antigravity 额度是不是「没有凭据」：没找到 agy、查的那一刻登录正好变了。
 * agy 当前登着的号查到它时，账号行写成查询失败并留着 ↻（见 `useAgyActiveAccountQuota`）。
 */
export function isAgyQuotaNotFound(
  view: QuotaPresentation | null | undefined,
): boolean {
  return view?.status === "hidden" && view.failure?.kind === "noCredentials";
}

/**
 * 缓存里的这份 Antigravity 额度是不是一换号就过时：上面那种「没有凭据」，加上「这个号现在
 * 查不了、又从没查到过」（后端给 `hidden` + `unavailable`：查的那一刻它不是 agy 登着的号，
 * 或者 Enterprise Gateway 在用）。它成了当前号之后要清掉重查，不能一直留在缓存里把额度列
 * 藏起来。网关在用时重查读回的还是同一份、照旧不显示，不写成查询失败（上游 #10259）。
 */
export function isAgyQuotaOutdatedBySwitch(
  view: QuotaPresentation | null | undefined,
): boolean {
  return (
    view?.status === "hidden" &&
    (view.failure?.kind === "noCredentials" ||
      view.failure?.kind === "unavailable")
  );
}

function resetAgyNotFoundQuotas(queryClient: QueryClient) {
  // 清掉之前作为非当前号缓存的 not_found：使用 resetQueries 而非 removeQueries，
  // 保留 Query 实例与仍在观察的组件（如自动模式下的绑号官方卡）的订阅连接，
  // 同时把 data 重置为 undefined，便于紧接着的 invalidateQueries 正常重查或进入 manualIdle。
  return queryClient.resetQueries({
    queryKey: ["agy_oauth", "quota"],
    predicate: (query) =>
      isAgyQuotaOutdatedBySwitch(
        query.state.data as QuotaPresentation | null | undefined,
      ),
  });
}

export async function invalidateAgyQuotaCaches(
  queryClient: QueryClient,
  currentAccountId?: string | null,
) {
  await resetAgyNotFoundQuotas(queryClient);
  const tasks: Promise<void>[] = [
    queryClient.invalidateQueries({ queryKey: subscriptionKeys.quota("agy") }),
    queryClient.invalidateQueries({ queryKey: ["agy_oauth", "last_quota"] }),
  ];
  if (currentAccountId === undefined) {
    tasks.push(
      queryClient.invalidateQueries({ queryKey: ["agy_oauth", "quota"] }),
    );
  } else {
    // 非当前号只标 stale 不触发活跃重查，避免旧当前号在 React 卸载前多查一次 agy_account_quota 读钥匙串。
    tasks.push(
      queryClient.invalidateQueries({
        queryKey: ["agy_oauth", "quota"],
        predicate: (query) => query.queryKey[2] !== currentAccountId,
        refetchType: "none",
      }),
    );
    if (currentAccountId) {
      tasks.push(
        queryClient.invalidateQueries({
          queryKey: ["agy_oauth", "quota", currentAccountId],
        }),
      );
    }
  }
  await Promise.all(tasks);
}

/**
 * Refresh the actual agy login and every Antigravity quota: only the account agy is
 * signed in with can be queried, so a switch changes which one shows live numbers.
 */
export async function invalidateAgyLoginCaches(
  queryClient: QueryClient,
  options?: { awaitQuota?: boolean },
) {
  const awaitQuota = options?.awaitQuota ?? true;
  if (awaitQuota) {
    await resetAgyNotFoundQuotas(queryClient);
  }
  // 先刷新当前登录号，再按最新的当前号失效额度缓存。
  await queryClient.invalidateQueries({
    queryKey: agyAuthStatusQuery.queryKey,
  });
  const statusState = queryClient.getQueryState<ManagedAuthStatus>(
    agyAuthStatusQuery.queryKey,
  );
  const currentAccountId =
    statusState && !statusState.isInvalidated
      ? (statusState.data?.default_account_id ?? null)
      : undefined;
  const quotaInvalidation = invalidateAgyQuotaCaches(
    queryClient,
    currentAccountId,
  );
  if (awaitQuota) {
    await quotaInvalidation;
  } else {
    void quotaInvalidation.catch(() => undefined);
  }
}

const inFlightAgyFocusStatusSync = new WeakMap<QueryClient, Promise<void>>();

/**
 * 窗口重新聚焦时同步 Antigravity 登录状态；同一 QueryClient 并发聚焦（如多张绑号卡各自订阅）
 * 共享本次状态检查并在检查完成后立即释放锁，避免卡在后续 7–30 秒额度重查期间而吞掉下一次聚焦切换。
 * 若用户在外部终端换了号，同步清理旧的 not_found 并失效额度缓存。
 */
export async function syncAgyLoginOnWindowFocus(queryClient: QueryClient) {
  const inFlight = inFlightAgyFocusStatusSync.get(queryClient);
  if (inFlight) {
    await inFlight;
    return;
  }

  let shouldInvalidateQuotas = false;
  let nextAccountId: string | null = null;
  const statusSync = (async () => {
    const previous = queryClient.getQueryData<ManagedAuthStatus>(
      agyAuthStatusQuery.queryKey,
    );
    await queryClient.invalidateQueries({
      queryKey: agyAuthStatusQuery.queryKey,
    });
    const nextState = queryClient.getQueryState<ManagedAuthStatus>(
      agyAuthStatusQuery.queryKey,
    );
    if (
      previous !== undefined &&
      nextState &&
      !nextState.isInvalidated &&
      nextState.data !== undefined &&
      previous.default_account_id !== nextState.data.default_account_id
    ) {
      shouldInvalidateQuotas = true;
      nextAccountId = nextState.data.default_account_id ?? null;
    }
  })().finally(() => {
    if (inFlightAgyFocusStatusSync.get(queryClient) === statusSync) {
      inFlightAgyFocusStatusSync.delete(queryClient);
    }
  });

  inFlightAgyFocusStatusSync.set(queryClient, statusSync);
  await statusSync;

  if (shouldInvalidateQuotas) {
    await invalidateAgyQuotaCaches(queryClient, nextAccountId);
  }
}

/** Refresh Claude official auth accounts, default plan, and Claude quota caches. */
export async function invalidateClaudeOfficialLoginCaches(
  queryClient: QueryClient,
) {
  void queryClient
    .invalidateQueries({
      queryKey: subscriptionKeys.quota("claude"),
    })
    .catch(() => undefined);
  await Promise.all([
    queryClient.invalidateQueries({
      queryKey: managedAuthStatusQueryKey("claude_official"),
    }),
    queryClient.invalidateQueries({
      queryKey: ["claude_official", "default_plan"],
    }),
  ]);
}

/**
 * Refresh shared quota / default-plan caches when an Auth Center account is
 * removed, logged out, or switched as default.
 */
export async function invalidateManagedAuthQuotaCaches(
  queryClient: QueryClient,
  authProvider: ManagedAuthProvider,
  options?: { accountId?: string; allAccounts?: boolean },
) {
  const statusKeys: Array<readonly unknown[]> = [];
  const quotaKeys: Array<readonly unknown[]> = [];
  const accountId = options?.accountId?.trim();
  const allAccounts = options?.allAccounts === true;

  // 没绑号的卡跟的是默认账号 / 剩下的账号：卡片的身份和额度来源要重新解析，之后它读的
  // 就是新账号那条缓存。平时由 `useQuotaSourceSync` 盯着账号状态的变化来做；这里不等它
  // （状态重读失败、还没读回来时也照样重新解析）。只标旧并重取正在显示的列表。
  void invalidateProviderCards(queryClient).catch(() => undefined);

  if (authProvider === "agy_oauth") {
    const resetKeys: Array<readonly unknown[]> = [
      subscriptionKeys.quota("agy"),
    ];
    if (allAccounts) {
      resetKeys.push(["agy_oauth", "quota"], ["agy_oauth", "last_quota"]);
    } else if (accountId) {
      resetKeys.push(
        ["agy_oauth", "quota", accountId],
        ["agy_oauth", "last_quota", accountId],
      );
    }
    void Promise.all(
      resetKeys.map((queryKey) =>
        queryClient.resetQueries({ queryKey }).catch(() => undefined),
      ),
    );
    if (allAccounts) {
      await queryClient.invalidateQueries({
        queryKey: agyAuthStatusQuery.queryKey,
      });
    } else {
      await invalidateAgyLoginCaches(queryClient);
    }
    return;
  }

  if (authProvider === "codex_oauth") {
    if (allAccounts) {
      quotaKeys.push(["codex_oauth", "quota"]);
    } else if (accountId) {
      quotaKeys.push(["codex_oauth", "quota", accountId]);
    }
  } else if (authProvider === "github_copilot") {
    if (allAccounts) {
      quotaKeys.push(["copilot", "quota"]);
    } else if (accountId) {
      quotaKeys.push(["copilot", "quota", accountId]);
    }
  } else if (authProvider === "xai_oauth") {
    if (allAccounts) {
      quotaKeys.push(["xai_oauth", "quota"]);
    } else if (accountId) {
      quotaKeys.push(["xai_oauth", "quota", accountId]);
    }
  } else if (authProvider === "claude_official") {
    statusKeys.push(["claude_official", "default_plan"]);
    quotaKeys.push(subscriptionKeys.quota("claude"));
    if (allAccounts) {
      quotaKeys.push(["claude_official", "quota"]);
    } else if (accountId) {
      quotaKeys.push(["claude_official", "quota", accountId]);
    }
  } else if (authProvider === "codebuddy_oauth") {
    if (allAccounts) {
      quotaKeys.push(["codebuddy_oauth", "quota"]);
    } else if (accountId) {
      quotaKeys.push(["codebuddy_oauth", "quota", accountId]);
    }
  }

  void Promise.all(
    quotaKeys.map((queryKey) =>
      queryClient.resetQueries({ queryKey }).catch(() => undefined),
    ),
  );
  await Promise.all(
    statusKeys.map((queryKey) => queryClient.invalidateQueries({ queryKey })),
  );
}

/**
 * Grok 的 CLI 登录（~/.grok/auth.json）可能被后端改写之后要重读的缓存：
 * 切到/保存绑了 xAI 账号的 Grok 官方卡会把原登录收进授权中心再换号，
 * 移除/登出 xAI 账号也可能把 CLI 登录换掉。授权中心的 xAI 列表和
 * 没绑号的 Grok 官方卡（查 CLI 当前登录的号）都要重读。
 */
export async function invalidateGrokCliLoginCaches(queryClient: QueryClient) {
  await queryClient.invalidateQueries({
    queryKey: managedAuthStatusQueryKey("xai_oauth"),
  });
  await queryClient.invalidateQueries({
    queryKey: subscriptionKeys.quota("grokbuild"),
  });
}

/**
 * 只读 Antigravity 账号最近一次查到的额度（展示模型；不读钥匙串、不启动 `agy`），
 * 供授权中心非当前账号展示切走前的历史额度，不受手动查询开关限制。
 */
export function useAgyAccountLastQuota(accountId: string, enabled = true) {
  return useQuery({
    queryKey: ["agy_oauth", "last_quota", accountId],
    queryFn: () => subscriptionApi.getAgyAccountLastQuota(accountId),
    enabled: Boolean(accountId) && enabled,
    staleTime: 0,
    refetchOnWindowFocus: false,
    retry: false,
  });
}

/**
 * Claude Code 默认登录的套餐（没绑账号的官方卡显示）。默认登录会随切卡、在 Claude Code 里
 * 重新登录而变，所以不久存，回到窗口时重读。
 */
export function useClaudeDefaultPlan(enabled: boolean) {
  return useQuery({
    queryKey: ["claude_official", "default_plan"],
    queryFn: () => subscriptionApi.getClaudeDefaultPlan(),
    enabled,
    staleTime: 60 * 1000,
    refetchOnWindowFocus: true,
    retry: false,
  });
}
