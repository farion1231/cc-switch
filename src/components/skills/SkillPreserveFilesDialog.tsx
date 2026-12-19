/** 编辑仓库 Skill「更新时保留」本地文件白名单的对话框。 */
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { V7Dialog } from "@/components/mcp/formBits";
import type { InstalledSkill } from "@/lib/api/skills";

interface SkillPreserveFilesDialogProps {
  skill: InstalledSkill;
  isSaving: boolean;
  onSave: (files: string[]) => void;
  onClose: () => void;
}

/**
 * 编辑仓库 Skill 的「更新时保留」本地文件白名单。
 * @param skill 要编辑的已安装 Skill
 * @param isSaving 是否正在保存
 * @param onSave 保存相对文件路径列表
 * @param onClose 关闭对话框
 */
export function SkillPreserveFilesDialog({
  skill,
  isSaving,
  onSave,
  onClose,
}: SkillPreserveFilesDialogProps) {
  const { t } = useTranslation();
  const [text, setText] = useState((skill.preserveFiles ?? []).join("\n"));
  const files = text
    .split(/\r?\n/)
    .map((value) => value.trim())
    .filter(Boolean);

  return (
    <V7Dialog
      open
      width={520}
      onOpenChange={(open) => {
        if (!open && !isSaving) onClose();
      }}
    >
      <div className="flex shrink-0 flex-col gap-1">
        <DialogTitle className="text-section">
          {t("skillsPage.preserveDialog.title", { name: skill.name })}
        </DialogTitle>
        <DialogDescription className="text-caption text-fg-2">
          {t("skillsPage.preserveDialog.lead")}
        </DialogDescription>
      </div>

      <label className="flex flex-col gap-1.5 text-body font-medium">
        {t("skillsPage.preserveDialog.label")}
        <textarea
          className="min-h-[120px] w-full resize-y rounded-panel border border-border bg-surface p-3 font-mono text-caption text-fg-1 outline-none focus-visible:ring-2 focus-visible:ring-ring"
          value={text}
          onChange={(event) => setText(event.target.value)}
          placeholder={t("skillsPage.preserveDialog.placeholder")}
          spellCheck={false}
          disabled={isSaving}
        />
      </label>
      <p className="m-0 text-caption text-fg-2">
        {t("skillsPage.preserveDialog.hint")}
      </p>

      <div className="flex shrink-0 justify-end gap-2 pt-1">
        <Button
          type="button"
          variant="neutral"
          size="regular"
          disabled={isSaving}
          onClick={onClose}
        >
          {t("common.cancel")}
        </Button>
        <Button
          type="button"
          variant="solid"
          size="regular"
          disabled={isSaving}
          onClick={() => onSave(files)}
        >
          {t("common.save")}
        </Button>
      </div>
    </V7Dialog>
  );
}
