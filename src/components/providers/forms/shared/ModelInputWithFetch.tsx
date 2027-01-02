import type { ChangeEvent, FocusEvent } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import { Input } from "@/components/ui/input";
import { Download, Loader2 } from "lucide-react";
import type { FetchedModel } from "@/lib/api/model-fetch";
import { ModelDropdown } from "./ModelDropdown";

interface ModelInputWithFetchProps {
  id: string;
  value: string;
  onChange: (value: string) => void;
  /** 失焦或从下拉里选定模型时触发，用于提交表单/保存设置 */
  onCommit?: (value: string) => void;
  placeholder?: string;
  fetchedModels: FetchedModel[];
  isLoading: boolean;
  disabled?: boolean;
  /** 传入时显示获取按钮；不传时只在有数据后显示下拉 */
  onFetch?: () => void;
}

export function ModelInputWithFetch({
  id,
  value,
  onChange,
  onCommit,
  placeholder,
  fetchedModels,
  isLoading,
  disabled = false,
  onFetch,
}: ModelInputWithFetchProps) {
  const { t } = useTranslation();
  const inputProps = {
    id,
    type: "text",
    value,
    onChange: (e: ChangeEvent<HTMLInputElement>) => onChange(e.target.value),
    onBlur: (e: FocusEvent<HTMLInputElement>) => onCommit?.(e.target.value),
    placeholder,
    autoComplete: "off",
    disabled,
  };

  // Models available: Input + searchable dropdown
  if (fetchedModels.length > 0) {
    return (
      <div className="flex gap-1">
        <Input {...inputProps} className="flex-1" />
        <ModelDropdown
          models={fetchedModels}
          disabled={disabled}
          onSelect={(model) => {
            onChange(model);
            onCommit?.(model);
          }}
        />
      </div>
    );
  }

  // 加载中: Input + Spinner
  if (isLoading) {
    return (
      <div className="flex gap-1">
        <Input {...inputProps} className="flex-1" />
        <Button variant="outline" size="icon" className="shrink-0" disabled>
          <Loader2 className="h-4 w-4 animate-spin" />
        </Button>
      </div>
    );
  }

  // 有 onFetch: Input + 获取按钮
  if (onFetch) {
    return (
      <div className="flex gap-1">
        <Input {...inputProps} className="flex-1" />
        <HoverTip content={t("providerForm.fetchModels")}>
          <Button
            aria-label={t("providerForm.fetchModels")}
            variant="outline"
            size="icon"
            className="shrink-0"
            type="button"
            disabled={disabled}
            onClick={onFetch}
          >
            <Download className="h-4 w-4" />
          </Button>
        </HoverTip>
      </div>
    );
  }

  // 无 onFetch: 纯 Input
  return <Input {...inputProps} />;
}
