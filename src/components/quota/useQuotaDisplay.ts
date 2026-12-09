import { useTranslation } from "react-i18next";
import { useSettingsQuery } from "@/lib/query/queries";
import type { QuotaDisplay } from "./quotaRules";
import type { QuotaSurface, QuotaViewContext } from "./quotaView";

/** 设置里「额度显示」选的是剩余还是已用；设置还没读到时按剩余 */
export function useQuotaDisplay(): QuotaDisplay {
  const { data } = useSettingsQuery();
  return data?.quotaDisplay === "used" ? "used" : "left";
}

/** 转行函数的环境：语言和「写剩余还是已用」的设置在这里读，转行函数保持纯函数。 */
export function useQuotaViewContext(
  surface: QuotaSurface,
  extra: Pick<QuotaViewContext, "appId" | "planInLabel"> = {},
): QuotaViewContext {
  const { t, i18n } = useTranslation();
  const display = useQuotaDisplay();
  return { t, locale: i18n.language, display, surface, ...extra };
}
