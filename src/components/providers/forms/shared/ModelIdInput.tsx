import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ImeSafeInput } from "@/components/ui/ime-safe-input";
import { FieldError, fieldErrorProps } from "./FieldError";

interface ModelIdInputProps {
  id: string;
  modelId: string;
  onChange: (newId: string) => void;
  /** 列表里别的模型已经用了这个 ID */
  isTaken: (id: string) => boolean;
  placeholder?: string;
}

/**
 * 模型按 ID 存成对象（OpenCode、ZCode 等）时的 ID 输入框。ID 就是这一行的 React key，
 * 边打字边提交会让输入框重挂、丢焦点，所以先存本地，离开时才提交。
 * 空的或和别的模型重复的不提交，换回原来的 ID：提交重复的会盖掉那个模型。
 */
export function ModelIdInput({
  id,
  modelId,
  onChange,
  isTaken,
  placeholder,
}: ModelIdInputProps) {
  const { t } = useTranslation();
  const [draft, setDraft] = useState(modelId);
  useEffect(() => setDraft(modelId), [modelId]);

  const error =
    draft !== modelId && isTaken(draft)
      ? t("providerForm.validation.modelIdDuplicate", { model: draft })
      : undefined;

  return (
    <div className="min-w-0 flex-1 space-y-1">
      <ImeSafeInput
        id={id}
        value={draft}
        onValueChange={setDraft}
        onBlur={(event) => {
          const next = event.currentTarget.value;
          if (next === modelId) return;
          if (next.trim() && !isTaken(next)) onChange(next);
          else setDraft(modelId);
        }}
        placeholder={placeholder}
        {...fieldErrorProps(id, error)}
      />
      <FieldError field={id} message={error} />
    </div>
  );
}
