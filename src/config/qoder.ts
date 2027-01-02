import type { Settings } from "@/types";

/** Qoder CLI 的版本：国际版（qoder.com）和国内版（qoder.com.cn）是同一个应用，设置里二选一。 */
export type QoderEdition = "global" | "cn";

/** 和后端 `qoder_config::edition_for` 一致：没选版本时中文界面默认国内版，其余默认国际版。 */
export function qoderEdition(
  settings?: Pick<Settings, "qoderEdition" | "language"> | null,
  language = "en",
): QoderEdition {
  return (
    settings?.qoderEdition ??
    ((settings?.language ?? language).toLowerCase().startsWith("zh")
      ? "cn"
      : "global")
  );
}

/** 版本对应的工具 ID（应用页的安装 / 更新 / 卸载）：国际版 qodercli，国内版 qoderclicn。 */
export function qoderToolId(edition: QoderEdition): "qoder" | "qodercn" {
  return edition === "cn" ? "qodercn" : "qoder";
}
