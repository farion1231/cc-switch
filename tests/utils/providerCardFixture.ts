import type {
  CardIdentity,
  ProviderCardEntry,
  ProviderCardInfo,
} from "@/lib/api/providers";
import type { AppId } from "@/lib/api/types";
import type { Provider } from "@/types";
import fixture from "../config/quotaSources.json";

// 这个文件只读夹具，不引应用代码（类型除外）：msw 的默认处理也用它，那时 Tauri 的 mock
// 还没装上。

/** 没有专门画法的第三方卡的身份：夹具里没有的卡、只关心额度区的测试用它。 */
export const PLAIN_IDENTITY: CardIdentity = {
  official: false,
  kind: "plain",
  account: null,
  subtitleFallback: null,
  usage: { configurable: true, defaultEnabled: false, templates: "script" },
};

/** 夹具里的授权中心状态：都没登录，或每家都有默认账号；`NoAgySwitch` 是不能切 agy 登录的平台。 */
export type QuotaFixtureRuntime = keyof typeof fixture.runtimes;

/**
 * 身份和来源解析读的那部分卡片数据：两张卡这部分一样，后端算出的结果就一样。
 * 名字、图标、备注之类不影响结果的字段不比。
 */
export function identityRelevant(provider: Provider) {
  const usage = provider.meta?.usage_script;
  return {
    id: provider.id,
    category: provider.category ?? null,
    settingsConfig: provider.settingsConfig,
    providerType: provider.meta?.providerType ?? null,
    authBinding: provider.meta?.authBinding ?? null,
    githubAccountId: provider.meta?.githubAccountId ?? null,
    usage: usage
      ? {
          enabled: usage.enabled,
          templateType: usage.templateType ?? null,
          autoQueryInterval: usage.autoQueryInterval ?? null,
        }
      : null,
  };
}

/** 键排序后的 JSON：比两份数据是否相同，不看键的先后。 */
export function canonical(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (value && typeof value === "object") {
    return `{${Object.entries(value)
      .filter(([, item]) => item !== undefined)
      .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
      .map(([key, item]) => `${JSON.stringify(key)}:${canonical(item)}`)
      .join(",")}}`;
  }
  return JSON.stringify(value ?? null);
}

const fixtureCards = new Map(
  fixture.cards.map((card) => [
    canonical(identityRelevant(card.provider as unknown as Provider)),
    card,
  ]),
);

export function fixtureCard(
  appId: AppId,
  provider: Provider,
  runtime: QuotaFixtureRuntime,
): ProviderCardInfo | undefined {
  const card = fixtureCards.get(canonical(identityRelevant(provider)));
  const byRuntime = (
    card?.resolved as
      | Record<string, Record<string, ProviderCardInfo>>
      | undefined
  )?.[appId];
  return byRuntime?.[runtime];
}

/**
 * 模拟后端的 `get_provider_cards`：夹具里有的卡带上后端算好的身份和来源，没有的照普通
 * 第三方卡、不查额度（列表类测试里的卡大多只关心增删改，不关心是谁的）。
 */
export function providerCardEntries(
  appId: AppId,
  providers: Record<string, Provider>,
  runtime: QuotaFixtureRuntime = "signedOut",
): Record<string, ProviderCardEntry> {
  return Object.fromEntries(
    Object.entries(providers).map(([id, provider]) => [
      id,
      {
        provider,
        ...(fixtureCard(appId, provider, runtime) ?? {
          identity: PLAIN_IDENTITY,
          quotaSource: null,
          quotaTestSource: null,
        }),
      },
    ]),
  );
}

/** 列表类测试自己给一份供应商列表时用：每张卡都照普通第三方卡下发。 */
export function plainProviderCards(
  providers: Record<string, Provider>,
): Record<string, ProviderCardEntry> {
  return Object.fromEntries(
    Object.entries(providers).map(([id, provider]) => [
      id,
      {
        provider,
        identity: PLAIN_IDENTITY,
        quotaSource: null,
        quotaTestSource: null,
      },
    ]),
  );
}
