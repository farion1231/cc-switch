import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ImeSafeInput } from "@/components/ui/ime-safe-input";
import type { FormIssue } from "../helpers/formIssues";
import { FieldError, fieldErrorProps } from "./FieldError";

interface ModelIdInputProps {
  id: string;
  modelId: string;
  onChange: (newId: string) => void;
  /** 列表里别的模型已经用了这个 ID */
  isTaken: (id: string) => boolean;
  /** 填的内容不能提交时上报，表单据此拦保存（见 `useModelIdIssues`） */
  onIssue?: (field: string, issue: FormIssue | null) => void;
  error?: string;
  placeholder?: string;
}

/**
 * 模型按 ID 存成对象（OpenCode、ZCode 等）时的 ID 输入框。ID 就是这一行的 React key，
 * 边打字边提交会让输入框重挂、丢焦点，所以先存本地，离开时才提交。
 * 空的或和别的模型重复的不提交（提交重复的会盖掉那个模型），原样留着并上报：
 * 悄悄换回原来的 ID，用户会以为改好了。
 */
export function ModelIdInput({
  id,
  modelId,
  onChange,
  isTaken,
  onIssue,
  error,
  placeholder,
}: ModelIdInputProps) {
  const { t } = useTranslation();
  const [draft, setDraft] = useState(modelId);
  /** 离开时没法提交，内容先留着 */
  const [held, setHeld] = useState(false);
  useEffect(() => setDraft(modelId), [modelId]);

  const isEmpty = !draft.trim();
  const isDuplicate = draft !== modelId && isTaken(draft);
  const message = isEmpty
    ? t("providerForm.validation.modelIdRequired")
    : isDuplicate
      ? t("providerForm.validation.modelIdDuplicate", { model: draft })
      : "";

  useEffect(() => {
    if (!message) return;
    onIssue?.(id, { field: id, message, live: isDuplicate });
    return () => onIssue?.(id, null);
  }, [id, message, isDuplicate, onIssue]);

  // 占着这个 ID 的模型后来被删掉或改名了：留着的内容现在能用，补交
  const canCommitLate = held && !message && draft !== modelId;
  useEffect(() => {
    if (canCommitLate) onChange(draft);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [canCommitLate]);

  return (
    <div className="min-w-0 flex-1 space-y-1">
      <ImeSafeInput
        id={id}
        value={draft}
        onValueChange={setDraft}
        onFocus={() => setHeld(false)}
        onBlur={(event) => {
          const next = event.currentTarget.value;
          if (next === modelId) return;
          if (next.trim() && !isTaken(next)) onChange(next);
          else setHeld(true);
        }}
        onKeyDown={(event) => {
          // 回车会直接提交表单，这时改好的 ID 还没交上去
          if (event.key !== "Enter" || event.nativeEvent.isComposing) return;
          event.preventDefault();
          event.currentTarget.blur();
        }}
        placeholder={placeholder}
        {...fieldErrorProps(id, error)}
      />
      <FieldError field={id} message={error} />
    </div>
  );
}
