import { useTranslation } from "react-i18next";
import { HelpTip } from "@/components/ui/help-tip";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";

const MAX_IMAGE_CAP = 100_000;

/** 失焦和提交时再截去小数，避免逐键输入 3.5 时把它拼成 35。 */
export function imageCapMeta(raw: string): number | undefined {
  const value = Number(/^(\d+)(?:\.\d*)?$/.exec(raw.trim())?.[1]);
  return value > 0 ? Math.min(value, MAX_IMAGE_CAP) : undefined;
}

interface ImageCapFieldProps {
  id: string;
  value: string;
  onChange: (value: string) => void;
}

export function ImageCapField({ id, value, onChange }: ImageCapFieldProps) {
  const { t } = useTranslation();
  const label = t("providerForm.imageCap", {
    defaultValue: "单请求图片上限",
  });

  return (
    <div className="space-y-2">
      <div className="flex items-center gap-0.5">
        <Label htmlFor={id}>{label}</Label>
        <HelpTip title={label}>
          {t("providerForm.imageCapHelp", {
            defaultValue:
              "超限时，本地代理会从请求中分批移除最旧的图片。本地会话记录不变。",
          })}
        </HelpTip>
      </div>
      <Input
        id={id}
        type="text"
        inputMode="numeric"
        placeholder={t("providerForm.imageCapPlaceholder", {
          defaultValue: "留空表示不限制",
        })}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        onBlur={(event) =>
          onChange(imageCapMeta(event.target.value)?.toString() ?? "")
        }
      />
    </div>
  );
}
