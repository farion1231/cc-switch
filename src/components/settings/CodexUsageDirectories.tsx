import { useState } from "react";
import { FolderPlus, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { settingsApi } from "@/lib/api";
import { toast } from "@/lib/toast";
import { Button } from "@/components/ui/button";
import { SettingsRow } from "./SettingsLayout";

export function CodexUsageDirectories({
  dirs = [],
  disabled,
  onChange,
}: {
  dirs?: string[];
  disabled: boolean;
  onChange: (dirs: string[]) => Promise<boolean>;
}) {
  const { t } = useTranslation();
  const [picking, setPicking] = useState(false);

  async function addDirectory() {
    setPicking(true);
    try {
      const path = await settingsApi.pickDirectory();
      if (!path) return;
      const status = await settingsApi.checkCodexUsageDir(path);
      if (status === "invalid") {
        toast.error(t("settings.appConfig.codexUsageInvalid"));
        return;
      }
      if (status === "duplicate" || dirs.includes(path)) {
        toast.info(t("settings.appConfig.codexUsageDuplicate"));
        return;
      }
      await onChange([...dirs, path]);
    } catch (error) {
      toast.error(t("settings.appConfig.codexUsageInvalid"), {
        description: String(error),
      });
    } finally {
      setPicking(false);
    }
  }

  const label = t("settings.appConfig.codexUsageDirs");
  return (
    <SettingsRow
      label={label}
      help={{ title: label, body: t("settings.appConfig.codexUsageHelp") }}
      control={
        <Button
          type="button"
          variant="neutral"
          size="compact"
          disabled={disabled || picking}
          onClick={() => void addDirectory()}
        >
          <FolderPlus className="size-4" />
          {t("common.add")}
        </Button>
      }
    >
      {dirs.length > 0 && (
        <ul className="space-y-1">
          {dirs.map((dir) => (
            <li key={dir} className="flex items-center gap-2">
              <span className="min-w-0 flex-1 break-all font-mono text-caption text-fg-2">
                {dir}
              </span>
              <Button
                type="button"
                variant="ghost"
                size="icon-compact"
                disabled={disabled || picking}
                aria-label={t("settings.appConfig.codexUsageRemove", {
                  path: dir,
                })}
                onClick={() =>
                  void onChange(dirs.filter((path) => path !== dir))
                }
              >
                <X className="size-4" />
              </Button>
            </li>
          ))}
        </ul>
      )}
    </SettingsRow>
  );
}
