import { useState } from "react";
import { useTranslation } from "react-i18next";
import { V7ConfirmDialog, RADIO_CLASS } from "@/components/mcp/formBits";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { skillsApi } from "@/lib/api/skills";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import type { CopyConflict } from "./useSkillsResync";

export function SkillCopyRecoveryDialog({
  conflicts,
  onChange,
}: {
  conflicts: CopyConflict[];
  onChange: (remaining: CopyConflict[]) => void;
}) {
  const { t } = useTranslation();
  const [selection, setSelection] = useState<CopyConflict>();
  const [pending, setPending] = useState(false);
  if (!conflicts.length) return null;
  const current =
    selection && conflicts.includes(selection) ? selection : conflicts[0];

  const recover = async () => {
    if (pending) return;
    setPending(true);
    try {
      const backup = await skillsApi.recoverLocalCopy(
        current.app,
        current.recovery,
      );
      toast.success(t("skills.storageSheet.copyRecovered"), {
        description: backup,
        duration: 12000,
        closeButton: true,
      });
    } catch (error) {
      toast.error(t("common.error"), {
        description: extractErrorMessage(error),
        closeButton: true,
      });
    } finally {
      setPending(false);
      setSelection(undefined);
      onChange(conflicts.filter((item) => item !== current));
    }
  };

  return (
    <V7ConfirmDialog
      open
      title={t("skills.storageSheet.copyConflictTitle")}
      body={t("skills.storageSheet.copyConflictBody")}
      details={
        <div className="flex max-h-[40vh] flex-col gap-3 overflow-y-auto">
          {conflicts.map((item) => (
            <label
              key={item.app + "/" + item.directory}
              className="flex items-start gap-2"
            >
              <input
                type="radio"
                className={RADIO_CLASS}
                name="skill-copy"
                checked={item === current}
                onChange={() => setSelection(item)}
                disabled={pending}
              />
              <span className="min-w-0 text-body [overflow-wrap:anywhere]">
                {APP_DISPLAY_NAME[item.app]} · {item.directory}
                <span className="block select-text text-caption text-fg-2">
                  {item.recovery.destination}
                </span>
              </span>
            </label>
          ))}
        </div>
      }
      confirmLabel={t("skills.storageSheet.recoverCopy")}
      pending={pending}
      onConfirm={() => void recover()}
      onCancel={() => {
        setSelection(undefined);
        onChange([]);
      }}
    />
  );
}
