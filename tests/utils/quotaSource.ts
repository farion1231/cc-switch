import type { QueryClient } from "@tanstack/react-query";
import type { ProviderCardInfo } from "@/lib/api/providers";
import type {
  ProviderQuotaSource,
  QuotaDisplay,
  QuotaSourceKey,
} from "@/lib/api/subscription";
import type { AppId } from "@/lib/api/types";
import {
  providersQueryOptions,
  type ProvidersQueryData,
} from "@/lib/query/queries";
import type { Provider } from "@/types";
import {
  canonical,
  fixtureCard,
  identityRelevant,
  PLAIN_IDENTITY,
  type QuotaFixtureRuntime,
} from "./providerCardFixture";

export { PLAIN_IDENTITY, type QuotaFixtureRuntime };

/**
 * 后端解析出的额度来源；测试只关心卡片怎么画，仓库键留空。`autoQueryMinutes` 是后端给的
 * 定时重查间隔，不传就是 0（不定时重查）。
 */
/**
 * 手拼一份额度来源。`key` 是后端解析出的来源键：没绑账号、跟授权中心默认账号的卡查的是
 * 哪个号在这里（不给＝定不出账号）。
 */
export const quotaSource = (
  display: QuotaDisplay,
  autoQueryMinutes = 0,
  key: QuotaSourceKey | null = null,
): ProviderQuotaSource => ({ key, display, autoQueryMinutes });

/**
 * 把后端对一张卡的判断放进供应商列表的查询缓存，相当于 `get_provider_cards` 已经返回。
 * 卡片从这条缓存读身份和额度来源。
 */
export function seedProviderCard(
  queryClient: QueryClient,
  appId: AppId,
  providerId: string,
  card: ProviderCardInfo,
) {
  const { queryKey } = providersQueryOptions(appId);
  queryClient.setQueryData<ProvidersQueryData>(queryKey, (current) => ({
    providers: current?.providers ?? {},
    currentProviderId: current?.currentProviderId ?? "",
    cards: { ...current?.cards, [providerId]: card },
  }));
}

/**
 * 只关心额度区的测试：按普通第三方卡的身份，放进这份额度来源。`source` 为 null 表示后端说
 * 这张卡不查额度。
 */
export function seedQuotaSource(
  queryClient: QueryClient,
  appId: AppId,
  providerId: string,
  source: ProviderQuotaSource | null,
) {
  seedProviderCard(queryClient, appId, providerId, {
    identity: PLAIN_IDENTITY,
    quotaSource: source,
    quotaTestSource: null,
  });
}

/**
 * 后端对这张卡算出的身份和额度来源：取自 `tests/config/quotaSources.json`，那是后端测试
 * （`frontend_parity_tests.rs` 的 `quota_sources_match_shared_fixture`）拿同样的卡跑真实的
 * `provider_identity::identify` / `quota::resolve` 生成的。测试里用到的卡要先加进后端的
 * 夹具卡片表（`quota_sources::cards()`），这里不模仿后端的规则。
 */
export function resolvedCard(
  appId: AppId,
  provider: Provider,
  runtime: QuotaFixtureRuntime = "signedOut",
): ProviderCardInfo {
  const card = fixtureCard(appId, provider, runtime);
  if (!card) {
    throw new Error(
      `No resolved card for this provider under ${appId} (${runtime}) in tests/config/quotaSources.json. ` +
        `Add it to quota_sources::cards() in src-tauri/src/frontend_parity_tests.rs and regenerate with ` +
        `CC_SWITCH_UPDATE_GOLDEN=1 cargo test quota_sources_match_shared_fixture.\n${canonical(identityRelevant(provider))}`,
    );
  }
  return card;
}

/** 后端对这张卡解析出的额度来源（见 {@link resolvedCard}）。 */
export function resolvedQuotaSource(
  appId: AppId,
  provider: Provider,
  runtime: QuotaFixtureRuntime = "signedOut",
): ProviderQuotaSource | null {
  return resolvedCard(appId, provider, runtime).quotaSource;
}

/** 把夹具里这张卡的身份和来源放进查询缓存（见 {@link resolvedCard}）。 */
export function seedResolvedCard(
  queryClient: QueryClient,
  appId: AppId,
  provider: Provider,
  runtime: QuotaFixtureRuntime = "signedOut",
) {
  seedProviderCard(
    queryClient,
    appId,
    provider.id,
    resolvedCard(appId, provider, runtime),
  );
}
