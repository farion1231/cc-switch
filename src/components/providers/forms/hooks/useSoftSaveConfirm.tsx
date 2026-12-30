import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";

/**
 * 「仍要保存」确认：存得下、但多半用不了的问题（比如没填 API Key）不拦，问一句。
 * `confirmSave` 没有问题时直接返回 true；`dialog` 渲染在 `<form>` 外面。
 */
export function useSoftSaveConfirm() {
  const { t } = useTranslation();
  // 关闭后留着上一次的内容，淡出时列表才不会先空掉
  const [asked, setAsked] = useState<{
    issues: string[];
    resolve: (save: boolean) => void;
  }>();
  const [isOpen, setIsOpen] = useState(false);

  const confirmSave = (issues: string[]) =>
    issues.length === 0
      ? Promise.resolve(true)
      : new Promise<boolean>((resolve) => {
          setAsked({ issues, resolve });
          setIsOpen(true);
        });
  const answer = (save: boolean) => {
    asked?.resolve(save);
    setIsOpen(false);
  };

  const dialog = (
    <ConfirmDialog
      isOpen={isOpen}
      variant="info"
      title={t("providerForm.softValidation.title")}
      message={[
        ...(asked?.issues ?? []).map((issue) => `• ${issue}`),
        "",
        t("providerForm.softValidation.hint"),
      ].join("\n")}
      confirmText={t("providerForm.softValidation.saveAnyway")}
      cancelText={t("common.cancel")}
      onConfirm={() => answer(true)}
      onCancel={() => answer(false)}
    />
  );
  return { confirmSave, dialog };
}
