import type { TFunction } from "i18next";

/** 后端 `grokbuild-desktop-sync` 事件：Grok Build 切换 / 保存后，桌面端没跟上或要重启 */
export interface GrokDesktopSyncNotice {
  code: string;
  detail?: string | null;
}

export function grokDesktopSyncMessage(
  { code, detail }: GrokDesktopSyncNotice,
  t: TFunction,
): string {
  switch (code) {
    case "restart_required":
      return t("notifications.grokBuildDesktop.restartRequired", {
        defaultValue: "Grok Build 桌面端的配置已更新，重启桌面端后生效。",
      });
    case "running":
      return t("notifications.grokBuildDesktop.running", {
        defaultValue:
          "Grok Build 桌面端正在运行，它的登录账号没有切换。请先关闭桌面端，再重新切换。",
      });
    case "not_initialized":
      return t("notifications.grokBuildDesktop.notInitialized", {
        defaultValue:
          "Grok Build 桌面端还没有启动过，这次没有同步。请先打开一次桌面端，再重新切换。",
      });
    case "has_own_keys":
      return t("notifications.grokBuildDesktop.hasOwnKeys", {
        defaultValue:
          "Grok Build 桌面端里已有你自己设置的 API Key，没有改动。要用这张卡，请先在桌面端里清空它们。",
      });
    case "unsupported_card":
      return t("notifications.grokBuildDesktop.unsupportedCard", {
        defaultValue:
          "这张卡不能同步到 Grok Build 桌面端：需要公网可访问的 OpenAI 格式接口和 API Key，模型名不能以 claude- 或 gemini- 开头。",
      });
    default:
      return t("notifications.grokBuildDesktop.failed", {
        error: detail || t("common.unknown"),
        defaultValue: "Grok Build 桌面端没有同步成功：{{error}}",
      });
  }
}
