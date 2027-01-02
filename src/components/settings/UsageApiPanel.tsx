import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Copy } from "lucide-react";
import { toast } from "@/lib/toast";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { copyText } from "@/lib/clipboard";
import { usageApi, type UsageApiInfo } from "@/lib/api/usage";

/**
 * 用量拉取接口的接入信息。
 *
 * 路由模式下客户端自己的统计拿不到真实用量，外部工具（vibe-usage 等）从这里
 * 拉应用内的汇总数据。接口走本地代理端口，要求 Bearer 令牌。
 */
export function UsageApiPanel() {
  const { t } = useTranslation();
  const [info, setInfo] = useState<UsageApiInfo | null>(null);
  const [isLoading, setIsLoading] = useState(true);

  useEffect(() => {
    usageApi
      .getUsageApiInfo()
      .then(setInfo)
      .catch((error) => console.error("Failed to load usage API info:", error))
      .finally(() => setIsLoading(false));
  }, []);

  const copy = async (value: string, label: string) => {
    try {
      await copyText(value);
      toast.success(t("settings.advanced.usageApi.copied", { label }));
    } catch (error) {
      toast.error(String(error));
    }
  };

  if (isLoading || !info) return null;

  const rows: Array<{ key: string; label: string; value: string }> = [
    {
      key: "snapshot",
      label: t("settings.advanced.usageApi.snapshotUrl"),
      value: info.snapshotUrl,
    },
    {
      key: "logs",
      label: t("settings.advanced.usageApi.logsUrl"),
      value: info.logsUrl,
    },
    {
      key: "token",
      label: t("settings.advanced.usageApi.token"),
      value: info.token,
    },
  ];

  return (
    <div className="space-y-4">
      <p className="text-xs leading-relaxed text-fg-2">
        {t("settings.advanced.usageApi.description")}
      </p>

      {rows.map((row) => (
        <div key={row.key} className="space-y-1.5">
          <Label htmlFor={`usage-api-${row.key}`}>{row.label}</Label>
          <div className="flex gap-1">
            <Input
              id={`usage-api-${row.key}`}
              readOnly
              value={row.value}
              onFocus={(event) => event.currentTarget.select()}
              className="font-mono text-xs"
            />
            <Button
              type="button"
              variant="outline"
              size="icon"
              className="shrink-0"
              aria-label={t("settings.advanced.usageApi.copy")}
              onClick={() => void copy(row.value, row.label)}
            >
              <Copy className="h-4 w-4" />
            </Button>
          </div>
        </div>
      ))}

      <p className="text-xs leading-relaxed text-fg-3">
        {t("settings.advanced.usageApi.authHint")}
      </p>
    </div>
  );
}
