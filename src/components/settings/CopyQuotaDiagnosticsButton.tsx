import { useState } from "react";
import { ClipboardList } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { subscriptionApi } from "@/lib/api/subscription";
import { copyText } from "@/lib/clipboard";
import { formatQuotaDiagnostics } from "@/lib/quotaDiagnostics";
import { toast } from "@/lib/toast";

/**
 * 复制额度诊断信息：「只手动查询额度」开没开、后端额度仓库的快照清单（键、形状、成功
 * 与否、还展不展示、时间戳、失败类别）、各卡解析到的额度来源和现在的展示模型（画成什么、
 * 各行是什么，不含数值）；id 打码。托盘和主窗口显示的额度对不上、某张卡不查额度时，贴给
 * 开发者看两边读的是不是同一份快照、来源解析成了什么。
 */
export function CopyQuotaDiagnosticsButton() {
  const { t } = useTranslation();
  const [copying, setCopying] = useState(false);

  const copy = async () => {
    setCopying(true);
    try {
      const diagnostics = await subscriptionApi.getQuotaStoreSnapshot();
      // 每张卡现在的展示模型：只读后端仓库里现有的快照，复制诊断信息不因此多发额度请求
      const views = await Promise.all(
        diagnostics.sources.map((source) =>
          subscriptionApi
            .getQuotaView(source.app, source.providerId, "auto", true)
            .catch(() => null),
        ),
      );
      await copyText(formatQuotaDiagnostics({ ...diagnostics, views }));
      toast.success(
        t("settings.advanced.logConfig.quotaDiagnosticsCopied", {
          count: diagnostics.entries.length,
        }),
      );
    } catch (error) {
      console.error("[Settings] Failed to copy quota diagnostics", error);
      toast.error(
        t("settings.advanced.logConfig.quotaDiagnosticsFailed", {
          error: String(error),
        }),
      );
    } finally {
      setCopying(false);
    }
  };

  return (
    <Button
      variant="quiet"
      size="compact"
      disabled={copying}
      title={t("settings.advanced.logConfig.quotaDiagnosticsHint")}
      onClick={() => void copy()}
    >
      <ClipboardList className="h-3.5 w-3.5" />
      {t("settings.advanced.logConfig.copyQuotaDiagnostics")}
    </Button>
  );
}
