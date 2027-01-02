import { useQoderEdition } from "@/hooks/useQoderEdition";
import { QoderAccountLogin } from "./QoderAccountLogin";

/** 授权中心里的 Qoder 一组：跟着设置里选的版本，换版本时重新挂载、丢掉进行中的登录。 */
export function QoderAuthSection({
  helpSide,
}: {
  helpSide?: "top" | "bottom";
}) {
  const edition = useQoderEdition();
  return edition ? (
    <QoderAccountLogin key={edition} edition={edition} helpSide={helpSide} />
  ) : null;
}
