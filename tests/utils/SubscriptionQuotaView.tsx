import { useTranslation } from "react-i18next";
import { QuotaFooterView } from "@/components/quota/QuotaFooter";
import type { QuotaDisplay } from "@/components/quota/quotaRules";
import { subscriptionPresentationView } from "@/components/quota/presentationViews";
import type { SubscriptionQuota } from "@/types/subscription";
import { quotaViewOfRaw } from "./quotaRawCases";

interface SubscriptionQuotaViewProps {
  /** 服务方给的原始结果；界面拿到的模型是后端替它算的（见 `quotaViewOfRaw`） */
  quota: SubscriptionQuota | undefined;
  loading: boolean;
  refetch: () => unknown;
  /** 登录过期提示里的 CLI 命令名；不传＝账号由 CC Switch 自管 */
  appIdForExpiredHint?: string;
  inline?: boolean;
  display?: QuotaDisplay;
  emptyText?: string;
  /** 只手动查询、还没查过（hook 的 manualIdle） */
  idle?: boolean;
}

/**
 * 一份订阅额度在通用额度区里的样子：登记表里订阅额度的条目都是后端的展示模型经
 * `subscriptionPresentationView` 排版 + `QuotaFooterView` 画，这里照同样的接法接起来。
 */
export function SubscriptionQuotaView({
  quota,
  loading,
  refetch,
  appIdForExpiredHint,
  inline = false,
  display = "left",
  emptyText,
  idle = false,
}: SubscriptionQuotaViewProps) {
  const { t, i18n } = useTranslation();
  const model = quota ? quotaViewOfRaw("subscription", quota) : undefined;
  const view = model
    ? subscriptionPresentationView(
        {
          t,
          locale: i18n.language,
          display,
          surface: inline ? "card" : "expanded",
        },
        model,
        { expiredHintTool: appIdForExpiredHint, emptyText },
      )
    : null;
  return (
    <QuotaFooterView
      view={view}
      queriedAt={model?.queriedAt}
      loading={loading}
      refetch={refetch}
      idle={!quota && idle}
      inline={inline}
    />
  );
}
