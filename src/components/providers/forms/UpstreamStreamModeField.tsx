import { useTranslation } from "react-i18next";
import { Label } from "@/components/ui/label";
import { HelpTip } from "@/components/ui/help-tip";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import type { UpstreamStreamMode } from "@/types";

export type UpstreamStreamModeChoice = UpstreamStreamMode | "auto";

const CHOICES: UpstreamStreamModeChoice[] = ["auto", "stream", "nonStream"];

export function toUpstreamStreamModeChoice(
  value: string | undefined,
): UpstreamStreamModeChoice {
  return CHOICES.includes(value as UpstreamStreamModeChoice)
    ? (value as UpstreamStreamModeChoice)
    : "auto";
}

/** 存进 meta 的值：「不改」不存。 */
export function upstreamStreamModeMeta(
  choice: UpstreamStreamModeChoice,
): UpstreamStreamMode | undefined {
  return choice === "auto" ? undefined : choice;
}

interface UpstreamStreamModeFieldProps {
  /** 下拉框的 id（用于 label htmlFor）；各表单传入各自唯一值。 */
  id: string;
  value: UpstreamStreamModeChoice;
  onChange: (value: UpstreamStreamModeChoice) => void;
}

/**
 * 本地路由发给上游时用不用流式（Claude Code / Codex / Grok Build / Claude Desktop
 * 表单共用）。后端见 `proxy/upstream_stream_mode.rs`：只改发给上游的那一项，
 * 返回时还原成客户端要的形态。
 */
export function UpstreamStreamModeField({
  id,
  value,
  onChange,
}: UpstreamStreamModeFieldProps) {
  const { t } = useTranslation();
  const label = t("providerForm.upstreamStreamMode", {
    defaultValue: "上游流式",
  });
  const optionLabels: Record<UpstreamStreamModeChoice, string> = {
    auto: t("providerForm.upstreamStreamModeAuto", {
      defaultValue: "不改（默认）",
    }),
    stream: t("providerForm.upstreamStreamModeStream", {
      defaultValue: "改成流式（上游只接受流式时用）",
    }),
    nonStream: t("providerForm.upstreamStreamModeNonStream", {
      defaultValue: "改成非流式（上游流式出错时用）",
    }),
  };

  return (
    <div className="space-y-2">
      <div className="flex items-center gap-0.5">
        <Label htmlFor={id}>{label}</Label>
        <HelpTip title={label}>
          {t("providerForm.upstreamStreamModeHelp", {
            defaultValue:
              "只改 CC Switch 发给这家供应商的请求，客户端收到的格式不变。改成非流式后，要等整段回答生成完才开始显示，回答很长时可能超时。",
          })}
        </HelpTip>
      </div>
      <Select
        value={value}
        onValueChange={(next) => {
          // 表单里 Radix Select 可能先回报空串，忽略它，免得清掉已有的值。
          if (next) onChange(next as UpstreamStreamModeChoice);
        }}
      >
        <SelectTrigger id={id} className="w-full">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {CHOICES.map((choice) => (
            <SelectItem key={choice} value={choice}>
              {optionLabels[choice]}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </div>
  );
}
