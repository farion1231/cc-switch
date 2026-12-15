import { useTranslation } from "react-i18next";

import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";

const SUFFIX_MULTIPLIER: Record<string, number> = { k: 1_000, m: 1_000_000 };

/**
 * 把输入框里的文字整理成正整数串或空串：`128k`、`1.5M` 这类写法展开成整数，
 * 小数部分舍掉（不能只删小数点，否则 128000.5 会变成 1280005），千分位、空格等其余字符去掉，
 * 开头的 0 也去掉（0 不是能用的值），所以框里永远不会有非法值。
 */
export function normalizeTokenLimitInput(raw: string): string {
  const shorthand = /^\s*(\d+(?:\.\d+)?)\s*([kKmM])\s*$/.exec(raw);
  const digits = shorthand
    ? String(
        Math.round(
          Number(shorthand[1]) * SUFFIX_MULTIPLIER[shorthand[2].toLowerCase()],
        ),
      )
    : raw.split(".")[0].replace(/\D/g, "");
  return digits.replace(/^0+/, "");
}

interface TokenLimitInputProps {
  /** 决定默认的提示文字和读屏名称 */
  kind: "context" | "output";
  value: string | number | undefined;
  /** 只会收到数字串或空串；要存数字的调用方自己用 positiveInteger 转 */
  onChange: (value: string) => void;
  id?: string;
  /** 留空有具体含义（比如客户端默认值）时写那个值，否则用通用的「例如」 */
  placeholder?: string;
  /** 读屏名称；不传时有 id 的跟着关联的 <Label>，没有 id 的（表格行）用通用叫法 */
  ariaLabel?: string;
  /** 调用方自己的校验结果（必填、上下限等），显示在框下 */
  error?: string;
  required?: boolean;
  disabled?: boolean;
  className?: string;
}

/**
 * 上下文窗口 / 最大输出 Token 的输入框，各应用表单共用：只收正整数，支持 `128k` 这样的写法，
 * 清空就是不填。是否必填、默认值、上下限由各应用按客户端规则自己判断，结果经 error 显示。
 */
export function TokenLimitInput({
  kind,
  value,
  onChange,
  id,
  placeholder,
  ariaLabel,
  error,
  required,
  disabled,
  className,
}: TokenLimitInputProps) {
  const { t } = useTranslation();
  const text = value === undefined || value === null ? "" : String(value);
  const label =
    ariaLabel ??
    (id
      ? undefined
      : kind === "context"
        ? t("providerForm.tokenLimits.contextWindow", {
            defaultValue: "上下文窗口",
          })
        : t("providerForm.tokenLimits.maxOutputTokens", {
            defaultValue: "最大输出 Token",
          }));
  const input = (
    <Input
      id={id}
      type="text"
      inputMode="numeric"
      autoComplete="off"
      spellCheck={false}
      value={text}
      onChange={(event) =>
        onChange(normalizeTokenLimitInput(event.target.value))
      }
      placeholder={
        placeholder ??
        (kind === "context"
          ? t("providerForm.tokenLimits.contextPlaceholder", {
              defaultValue: "例如 128000",
            })
          : t("providerForm.tokenLimits.outputPlaceholder", {
              defaultValue: "例如 32000",
            }))
      }
      aria-label={label}
      aria-invalid={error ? true : undefined}
      aria-describedby={error && id ? `${id}-error` : undefined}
      // 不用原生 required：浏览器自己的提示会抢在表单校验之前把保存拦下
      aria-required={required}
      disabled={disabled}
    />
  );
  // 有没有提示都包一层，免得提示出现时输入框被重新挂载、丢了焦点
  return (
    <div className={cn("space-y-1", className)}>
      {input}
      {error && (
        <p id={id && `${id}-error`} className="text-xs text-danger-text">
          {error}
        </p>
      )}
    </div>
  );
}
