import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ImeSafeInput } from "@/components/ui/ime-safe-input";
import { Label } from "@/components/ui/label";
import { REQUIRED_LABEL } from "../BasicFormFields";
import { FieldError, fieldErrorProps } from "./FieldError";

interface ProviderKeyFieldProps {
  id: string;
  value: string;
  onChange: (value: string) => void;
  normalize: (value: string) => string;
  /** 供应商建好以后标识不能再改 */
  locked: boolean;
  hint: ReactNode;
  error?: string;
  placeholder?: string;
}

/** 「供应商标识」输入框：平时下面是说明，有错时换成红字。 */
export function ProviderKeyField({
  id,
  value,
  onChange,
  normalize,
  locked,
  hint,
  error,
  placeholder,
}: ProviderKeyFieldProps) {
  const { t } = useTranslation();
  return (
    <div className="space-y-2">
      <Label htmlFor={id} className={REQUIRED_LABEL}>
        {t("opencode.providerKey")}
      </Label>
      <ImeSafeInput
        id={id}
        value={value}
        disabled={locked}
        normalize={normalize}
        onValueChange={onChange}
        placeholder={placeholder ?? t("opencode.providerKeyPlaceholder")}
        autoComplete="off"
        aria-required
        {...fieldErrorProps(id, error)}
      />
      {error ? (
        <FieldError field={id} message={error} />
      ) : (
        <p className="text-xs text-fg-2">{hint}</p>
      )}
    </div>
  );
}
