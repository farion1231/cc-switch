import type React from "react";
import { vi } from "vitest";
import type { ProviderQuotaSource } from "@/lib/api/subscription";

/** 额度区替身被渲染时记一笔：(来源种类, 收到的 props)。 */
export const footerProps = vi.fn();

/**
 * 通用额度区（`ProviderQuotaFooter`）的替身：只把卡片交给它的来源种类写出来。
 * 各种类怎么查、怎么画由登记表的测试覆盖。
 */
export function ProviderQuotaFooterMock(
  props: { source: ProviderQuotaSource } & Record<string, unknown>,
) {
  const kind = props.source.display.kind;
  footerProps(kind, props);
  return <div data-testid="quota-footer">{kind}</div>;
}

/** 卡片交给额度区的东西，摊平成各测试关心的几项。 */
export interface QuotaFooterCall {
  appId: string;
  /** 来源里带的账号；这种来源不按账号查时为 undefined */
  accountId?: string | null;
  isCurrent: boolean;
  /** 后端解析出的自动查询间隔；没给时为 undefined（额度查询用自己的默认） */
  autoQueryInterval?: number;
  /** 画的是卡片展开后的额度条 */
  expanded: boolean;
}

type QuotaFooterStubs = Partial<
  Record<
    ProviderQuotaSource["display"]["kind"],
    (call: QuotaFooterCall) => React.ReactNode
  >
>;

/** 通用额度区的替身：按来源种类各给一个占位，没列出的种类不画。 */
export const quotaFooterByKind = (stubs: QuotaFooterStubs) =>
  function ProviderQuotaFooterByKind(props: {
    appId: string;
    source: ProviderQuotaSource;
    isCurrent?: boolean;
    expanded?: boolean;
  }) {
    const display = props.source.display;
    return (
      <>
        {stubs[display.kind]?.({
          appId: props.appId,
          accountId: "accountId" in display ? display.accountId : undefined,
          isCurrent: props.isCurrent ?? false,
          autoQueryInterval: props.source.autoQueryMinutes ?? undefined,
          expanded: props.expanded ?? false,
        }) ?? null}
      </>
    );
  };
