import { useTranslation } from "react-i18next";
import { FieldError } from "./FieldError";

interface NoModelsProps {
  /** 「添加模型」按钮的元素 id，保存校验会聚焦到它 */
  addButton: string;
  error?: string;
}

/** 模型列表为空时的占位；保存时要求至少一个模型，没过就换成红字。 */
export function NoModels({ addButton, error }: NoModelsProps) {
  const { t } = useTranslation();
  return error ? (
    <FieldError field={addButton} message={error} className="py-2" />
  ) : (
    <p className="py-2 text-sm text-fg-2">{t("opencode.noModels")}</p>
  );
}
