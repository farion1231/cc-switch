import type {
  QuotaCardView,
  QuotaShape,
  QuotaSourceKey,
  QuotaSourceView,
} from "@/lib/api/subscription";
import { quotaViewOfRaw } from "./quotaRawCases";

type KeyedSource = Exclude<QuotaSourceKey, { kind: "provider" }>;
type AccountKey = Extract<QuotaSourceKey, { kind: "account" }>;

/**
 * 测试里站在后端取数处的 mock（给的是服务方 / 取数处的原始结果）接到界面调的额度命令
 * `get_source_quota_view` 上：界面拿到的是后端替那份原始结果算出的展示模型（取自后端生成的
 * 夹具，见 `quotaViewOfRaw`）。用法：
 *
 * ```ts
 * vi.mock("@/lib/api/subscription", async () => ({
 *   subscriptionApi: {
 *     getSourceQuotaView: (await import("../utils/quotaBackend")).sourceViewFromRaw(
 *       "codebuddy",
 *       (key, trigger, lang) => mocks.quota(key.accountId, lang, trigger),
 *     ),
 *   },
 * }));
 * ```
 *
 * 取数报错（瞬时失败）后界面会只读后端仓库里留着的那份：这里仓库是空的（给 null）。
 */
export function sourceViewFromRaw(
  shape: Exclude<QuotaShape, "script">,
  fetchRaw: (
    key: AccountKey,
    trigger: "auto" | "manual",
    lang: string | undefined,
  ) => unknown,
) {
  return async (
    key: KeyedSource,
    trigger: "auto" | "manual",
    options: { readOnly?: boolean; lang?: string } = {},
  ): Promise<QuotaSourceView> => {
    if (options.readOnly) return { view: null, plan: null };
    const raw = await fetchRaw(key as AccountKey, trigger, options.lang);
    return { view: quotaViewOfRaw(shape, raw), plan: null };
  };
}

/**
 * 同上，接到按卡片查的 `get_quota_view` 上（第三方余额 / 套餐 / 自定义脚本）：`fetchRaw` 给
 * 脚本形状的原始结果；给 null 表示后端没查、仓库里也没有这张卡的快照（被「只手动查询额度」
 * 拦下）。用 `vi.spyOn(subscriptionApi, "getQuotaView").mockImplementation(...)` 接上。
 */
export function cardViewFromRaw(
  fetchRaw: (
    providerId: string,
    appId: string,
    trigger: "auto" | "manual",
  ) => unknown,
) {
  return async (
    appId: string,
    providerId: string,
    trigger: "auto" | "manual",
    readOnly = false,
  ): Promise<QuotaCardView | null> => {
    const source = {
      app: appId,
      providerId,
      key: { kind: "provider", app: appId, providerId } as const,
      displayKind: "script",
      officialApi: false,
    };
    if (readOnly) return { source, view: null };
    const raw = await fetchRaw(providerId, appId, trigger);
    return { source, view: raw == null ? null : quotaViewOfRaw("script", raw) };
  };
}
