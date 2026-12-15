import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";

/**
 * 「仍要保存」确认：存得下、但多半用不了的问题（比如没填 API Key）不拦，问一句。
 * `confirmSave` 没有问题时直接返回 true；`dialog` 渲染在 `<form>` 外面。
 */
export function useSoftSaveConfirm() {
  const { t } = useTranslation();
  const [pending, setPending] = useState<{
    issues: string[];
    resolve: (save: boolean) => void;
  } | null>(null);

  const confirmSave = (issues: string[]) =>
    issues.length === 0
      ? Promise.resolve(true)
      : new Promise<boolean>((resolve) => setPending({ issues, resolve }));
  const answer = (save: boolean) => {
    pending?.resolve(save);
    setPending(null);
  };

  const dialog = (
    <ConfirmDialog
      isOpen={pending !== null}
      variant="info"
      title={t("providerForm.softValidation.title")}
      message={[
        ...(pending?.issues ?? []).map((issue) => `• ${issue}`),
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
