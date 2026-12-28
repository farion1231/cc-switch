import type { TFunction } from "i18next";
import type { ExternalToast } from "sonner";
import { desktopAppApi } from "@/lib/api/desktopApp";
import { providersApi } from "@/lib/api/providers";
import type { AppId } from "@/lib/api/types";
import { toast } from "@/lib/toast";
import { requestDesktopAppRestart } from "@/utils/desktopRestartToast";
import { extractErrorMessage } from "@/utils/errorUtils";

/** 后端 `grokbuild-desktop-sync` 事件：Grok Build 切换 / 保存后，桌面端没跟上或要重启 */
export interface GrokDesktopSyncNotice {
  code: string;
  detail?: string | null;
}

/**
 * 同时只留最新一条。每条用新 id：沿用旧 id 时 sonner 会把上一条的「重试」按钮带过来，
 * 点了「重试」之后弹的那条还会跟着旧的一起关掉。
 */
let shown = 0;
/** 「重启后生效」那条提示的显示时长，也是能并进操作结果提示的期限 */
const RESTART_DURATION_MS = 8000;
/** 刚弹出、还没并进操作结果的「重启后生效」 */
let pendingRestart: { id: string; until: number } | null = null;

function nextToastId() {
  toast.dismiss(`grokbuild-desktop-sync-${shown}`);
  shown += 1;
  return `grokbuild-desktop-sync-${shown}`;
}

export function showGrokDesktopSyncNotice(
  notice: GrokDesktopSyncNotice,
  t: TFunction,
) {
  const message = grokDesktopSyncMessage(notice, t);
  const id = nextToastId();
  pendingRestart = null;
  if (notice.code === "restart_required") {
    pendingRestart = { id, until: Date.now() + RESTART_DURATION_MS };
    toast.info(message, {
      id,
      duration: RESTART_DURATION_MS,
      closeButton: true,
      action: restartAction(t),
    });
    return;
  }
  // 卡片本身用不了，要先改卡片，重试没有用
  if (notice.code === "unsupported_card") {
    toast.warning(message, { id, duration: 10000 });
    return;
  }
  // 要先去桌面端处理，提示一直留到用户回来
  toast.warning(message, {
    id,
    duration: Infinity,
    closeButton: true,
    action: { label: t("common.retry"), onClick: () => void retry(t) },
  });
}

/**
 * 切换、保存、进出路由的成功提示。Grok Build 的事件在命令返回之前发出，桌面端要重启时那条
 * 提示已经在屏幕上了：就地换成这一条，把「重启后生效」和按钮并进来，不叠成两条。
 */
export function showSuccessWithDesktopRestart(
  app: AppId,
  message: string,
  t: TFunction,
  options?: ExternalToast,
) {
  const pending = app === "grokbuild" ? pendingRestart : null;
  if (!pending || pending.until < Date.now()) {
    toast.success(message, options);
    return;
  }
  pendingRestart = null;
  toast.success(message, {
    ...options,
    id: pending.id,
    description: grokDesktopSyncMessage({ code: "restart_required" }, t),
    duration: RESTART_DURATION_MS,
    closeButton: true,
    action: restartAction(t),
  });
}

function restartAction(t: TFunction) {
  return {
    label: t("appPage.desktopApp.restartApp"),
    onClick: () => void restartDesktop(t),
  };
}

/** 正在运行时先弹确认框；找不到安装位置之类的问题由后端报出来 */
async function restartDesktop(t: TFunction) {
  const status = await desktopAppApi
    .getStatus("grokbuild", false)
    .catch(() => null);
  requestDesktopAppRestart({
    app: "grokbuild",
    displayName: status?.displayName || "Grok Build Desktop",
    running: status?.running ?? true,
    t,
  });
}

/** 还是没同步上时后端会再发一次事件，这里只报成功和调用本身的失败 */
async function retry(t: TFunction) {
  try {
    if (await providersApi.retryGrokDesktopSync()) {
      toast.success(t("notifications.grokBuildDesktop.synced"));
    }
  } catch (error) {
    toast.error(
      t("notifications.grokBuildDesktop.failed", {
        error: extractErrorMessage(error) || t("common.unknown"),
      }),
    );
  }
}

function grokDesktopSyncMessage(
  { code, detail }: GrokDesktopSyncNotice,
  t: TFunction,
): string {
  switch (code) {
    case "restart_required":
      return t("notifications.grokBuildDesktop.restartRequired", {
        defaultValue: "Grok Build Desktop 的配置已更新，重启桌面端后生效。",
      });
    case "running":
      return t("notifications.grokBuildDesktop.running", {
        defaultValue:
          "Grok Build Desktop 正在运行，它的登录账号没有切换。请先关闭桌面端，再点「重试」。",
      });
    case "not_initialized":
      return t("notifications.grokBuildDesktop.notInitialized", {
        defaultValue:
          "Grok Build Desktop 还没有新版 Agents Window 的数据，这次没有同步。请先在桌面端打开一次 Agents Window，再点「重试」。打开后仍然这样，说明你的账号还没有开放新版窗口。",
      });
    case "has_own_keys":
      return t("notifications.grokBuildDesktop.hasOwnKeys", {
        defaultValue:
          "Grok Build Desktop 里已有你自己设置的 API Key，没有改动。要用这张卡，请先在桌面端里清空它们。",
      });
    case "unsupported_card":
      return t("notifications.grokBuildDesktop.unsupportedCard", {
        defaultValue:
          "这张卡不能同步到 Grok Build Desktop：需要公网可访问的 OpenAI 格式接口和 API Key，不能填完整请求地址，模型名不能以 claude- 或 gemini- 开头。",
      });
    default:
      return t("notifications.grokBuildDesktop.failed", {
        error: detail || t("common.unknown"),
        defaultValue: "Grok Build Desktop 没有同步成功：{{error}}",
      });
  }
}
