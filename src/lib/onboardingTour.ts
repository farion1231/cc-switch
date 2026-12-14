import { useEffect, useRef } from "react";
import type { Settings } from "@/types";

const START_EVENT = "cc-switch:onboarding-tour-start";

/** 从任何地方（如关于页）重新打开使用教程；由 App 里常驻的 FirstRunNoticeDialog 接住 */
export function startOnboardingTour() {
  window.dispatchEvent(new Event(START_EVENT));
}

/**
 * 自动弹出的教程结束时，要不要把这一版的更新摘要一并记成已看：
 * - 新装用户、从 3.x 升上来的用户（newLayoutNoticeConfirmed 不是 true）：要。
 *   整个 4.x 界面对他们都是新的，教程就是完整介绍，摘要里相对上一个 4.x 版本的改动没意义。
 * - 已经在用 4.x 的老用户：不要。看完教程后接着弹这一版的更新摘要。
 * 必须在教程写入设置之前判断：教程结束时会把 newLayoutNoticeConfirmed 写成 true。
 */
export function tourReplacesWhatsNew(settings: Settings): boolean {
  return settings.newLayoutNoticeConfirmed !== true;
}

export function useOnboardingTourRequest(onRequest: () => void) {
  const ref = useRef(onRequest);
  ref.current = onRequest;
  useEffect(() => {
    const handler = () => ref.current();
    window.addEventListener(START_EVENT, handler);
    return () => window.removeEventListener(START_EVENT, handler);
  }, []);
}
