/**
 * 升级弹窗里的年度报告入口要不要收起：看过报告，或者点了入口旁的叉。
 * 记在本机（纯界面偏好，不进 settings.json、不随云同步）。关于页的入口不受影响。
 */
const SHORTCUT_HIDDEN_KEY = "ccswitch:annualReport:shortcutHidden";

export function isAnnualReportShortcutHidden(): boolean {
  try {
    return localStorage.getItem(SHORTCUT_HIDDEN_KEY) === "1";
  } catch {
    return false;
  }
}

export function hideAnnualReportShortcut(): void {
  try {
    localStorage.setItem(SHORTCUT_HIDDEN_KEY, "1");
  } catch {
    // 存不下就只在本次弹窗里收起
  }
}
