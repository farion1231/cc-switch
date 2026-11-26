import { useTranslation } from "react-i18next";
import { Network } from "lucide-react";
import { Button } from "@/components/ui/button";

interface Props {
  onOpenGateway: () => void;
}

/**
 * 应用页的「网关」页签：网关不是这个应用自己的供应商列表，模型、账号和两级路由都在全局
 * 网关页管理。这里只解释当前状态并给出入口，避免用户在应用页重复配置同一供应商。
 */
export function GatewayModePanel({ onOpenGateway }: Props) {
  const { t } = useTranslation();
  return (
    <div className="rounded-card border border-border bg-surface px-5 py-5">
      <div className="flex items-start gap-3">
        <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-control bg-gateway-soft text-gateway-text">
          <Network className="h-4 w-4" strokeWidth={1.75} />
        </span>
        <div className="min-w-0 space-y-1.5">
          <h2 className="text-title">
            {t("gatewayMode.title", {
              defaultValue: "这个应用的模型由统一网关提供",
            })}
          </h2>
          <p className="text-body text-fg-2">
            {t("gatewayMode.description", {
              defaultValue:
                "供应商、账号、模型和路由组都在全局网关页配置；在这里新增供应商不会进入网关目录。接入后可在客户端里直接切换模型，不需要再重启客户端。",
            })}
          </p>
          <Button
            size="regular"
            variant="neutral"
            className="mt-2"
            onClick={onOpenGateway}
          >
            {t("gatewayMode.open", { defaultValue: "打开网关页" })}
          </Button>
        </div>
      </div>
    </div>
  );
}
