import type { Settings } from "@/types";

/** WorkBuddy 的版本：国内版（workbuddy）和国际版（workbuddy-ai / WorkBuddy AI），设置里二选一。 */
export type WorkBuddyEdition = "global" | "cn";

/** 和后端 `workbuddy_config::edition_for` 一致：没选版本时中文界面默认国内版，其余默认国际版。 */
export function workbuddyEdition(
  settings?: Pick<Settings, "workbuddyEdition" | "language"> | null,
  language = "en",
): WorkBuddyEdition {
  return (
    settings?.workbuddyEdition ??
    ((settings?.language ?? language).toLowerCase().startsWith("zh")
      ? "cn"
      : "global")
  );
}

/** 版本对应的桌面端展示名称。 */
export function workbuddyAppName(edition?: WorkBuddyEdition): string {
  return edition === "global" ? "WorkBuddy AI" : "WorkBuddy";
}

/** 从账号的 `github_domain` 字段反推所属版本。 */
export function workbuddyEditionFromDomain(
  domain?: string | null,
): WorkBuddyEdition {
  return domain === "workbuddy-ai" ? "global" : "cn";
}
