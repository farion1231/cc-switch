import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";
import type {
  ResolvedDirectories,
  SettingsFormState,
} from "@/hooks/useSettings";
import type { Settings } from "@/types";
import { Button } from "@/components/ui/button";
import { DirectoryInput } from "@/components/settings/DirectorySettings";
import {
  DIRECTORY_APP,
  DIRECTORY_APPS,
  directoryFieldForApp,
  type DirectoryAppId,
  sanitizeDir,
} from "@/config/directoryApps";
import { isAppManaged } from "@/config/appConfig";
import { qoderEdition } from "@/config/qoder";
import { workbuddyEdition } from "@/config/workbuddy";
import { CodexAuthSettings } from "@/components/settings/CodexAuthSettings";
import { CodexUsageDirectories } from "@/components/settings/CodexUsageDirectories";
import { CopilotVscodeSettings } from "@/components/settings/CopilotVscodeSettings";
import { APP_DISPLAY_NAME, AppGlyph } from "@/components/shell/AppGlyph";
import {
  SettingsBlock,
  SettingsCard,
  SettingsRow,
  SettingsSwitchRow,
} from "@/components/settings/SettingsLayout";

interface AppConfigSectionProps {
  settings: SettingsFormState;
  savedSettings?: Settings;
  resolvedDirs: ResolvedDirectories;
  dirtyApps?: ReadonlySet<DirectoryAppId>;
  orderedApps?: readonly DirectoryAppId[];
  isSaving: boolean;
  onAutoSave: (updates: Partial<SettingsFormState>) => Promise<boolean>;
  onDirectoryChange: (app: DirectoryAppId, value?: string) => void;
  onBrowseDirectory: (app: DirectoryAppId) => Promise<void>;
  onResetDirectory: (app: DirectoryAppId) => Promise<void>;
  onSaveDirectories: () => Promise<void>;
}

/** 计算当前存在未保存目录修改的应用集合。 */
export function getDirtyDirectoryApps(
  settings: SettingsFormState,
  savedSettings?: Settings,
  language?: string,
): Set<DirectoryAppId> {
  const dirty = new Set<DirectoryAppId>();
  for (const { app } of DIRECTORY_APPS) {
    const field = directoryFieldForApp(app, settings, language);
    if (sanitizeDir(settings[field]) !== sanitizeDir(savedSettings?.[field])) {
      dirty.add(app);
    }
  }
  return dirty;
}

/**
 * 设置 → 应用配置：每个应用一节，放只属于它的开关和配置目录。
 * 停用的应用只留配置目录：它的开关要改客户端文件才生效，停用着时不会写。
 * 目录改动要点「保存」才写入（各节自己的保存按钮，保存时一并写入所有改过的目录）。
 */
export function AppConfigSection({
  settings,
  savedSettings,
  resolvedDirs,
  dirtyApps,
  orderedApps,
  isSaving,
  onAutoSave,
  onDirectoryChange,
  onBrowseDirectory,
  onResetDirectory,
  onSaveDirectories,
}: AppConfigSectionProps) {
  const { t, i18n } = useTranslation();

  const appList = orderedApps ?? DIRECTORY_APPS.map(({ app }) => app);

  const fieldForApp = (app: DirectoryAppId) =>
    directoryFieldForApp(app, settings, i18n?.language);

  const resolvedDirtyApps =
    dirtyApps ?? getDirtyDirectoryApps(settings, savedSettings, i18n?.language);

  const isManaged = (app: DirectoryAppId) => isAppManaged(savedSettings, app);

  const isDirty = (app: DirectoryAppId) => resolvedDirtyApps.has(app);

  const placeholderForApp = (app: DirectoryAppId) => {
    const text = t(DIRECTORY_APP[app].placeholderKey);
    if (app === "qoder" && qoderEdition(settings, i18n?.language) === "cn") {
      return text.replace(/\.qoder\b/, ".qoder-cn");
    }
    if (
      app === "workbuddy" &&
      workbuddyEdition(settings, i18n?.language) === "global"
    ) {
      return text.replace(/\.workbuddy\b/, ".workbuddy-ai");
    }
    return text;
  };

  const directoryRow = (app: DirectoryAppId) => (
    <SettingsRow
      label={t("settings.appConfig.configDir")}
      help={{
        title: t("settings.appConfig.configDir"),
        body: t("settings.configDirectoryDescription"),
      }}
    >
      <DirectoryInput
        label=""
        value={settings[fieldForApp(app)]}
        resolvedValue={resolvedDirs[app]}
        placeholder={placeholderForApp(app)}
        onChange={(value) => onDirectoryChange(app, value)}
        onBrowse={() => onBrowseDirectory(app)}
        onReset={() => onResetDirectory(app)}
      />
    </SettingsRow>
  );

  const saveButton = (app: DirectoryAppId) =>
    isDirty(app) ? (
      <Button
        variant="solid"
        size="compact"
        disabled={isSaving}
        onClick={() => void onSaveDirectories()}
      >
        {isSaving && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
        {t("common.save")}
      </Button>
    ) : null;

  const blockTitle = (app: DirectoryAppId) => (
    <span className="flex items-center gap-2">
      <AppGlyph app={app} size={16} badgeClassName="bg-app" />
      {APP_DISPLAY_NAME[app]}
    </span>
  );

  return (
    <>
      {appList.map((app) => (
        <SettingsBlock
          key={app}
          id={`app-config-${app}`}
          className="scroll-mt-6 rounded-panel"
          title={blockTitle(app)}
          actions={saveButton(app)}
        >
          <SettingsCard>
            {app === "claude" && isManaged(app) && (
              <>
                <SettingsSwitchRow
                  label={t("settings.enableClaudePluginIntegration")}
                  help={{
                    title: t("settings.enableClaudePluginIntegration"),
                    body: t(
                      "settings.enableClaudePluginIntegrationDescription",
                    ),
                  }}
                  checked={!!settings.enableClaudePluginIntegration}
                  onCheckedChange={(value) =>
                    void onAutoSave({ enableClaudePluginIntegration: value })
                  }
                />
                <SettingsSwitchRow
                  label={t("settings.skipClaudeOnboarding")}
                  help={{
                    title: t("settings.skipClaudeOnboarding"),
                    body: t("settings.skipClaudeOnboardingDescription"),
                  }}
                  checked={!!settings.skipClaudeOnboarding}
                  onCheckedChange={(value) =>
                    void onAutoSave({ skipClaudeOnboarding: value })
                  }
                />
              </>
            )}
            {app === "codex" && isManaged(app) && (
              <CodexAuthSettings
                settings={settings}
                onChange={onAutoSave}
                codexConfigDir={savedSettings?.codexConfigDir}
              />
            )}
            {app === "copilot" && isManaged(app) && (
              <CopilotVscodeSettings
                settings={settings}
                isSaving={isSaving}
                onAutoSave={onAutoSave}
              />
            )}
            {directoryRow(app)}
            {app === "codex" && (
              <CodexUsageDirectories
                dirs={settings.codexExtraUsageDirs}
                disabled={isSaving}
                onChange={(dirs) => onAutoSave({ codexExtraUsageDirs: dirs })}
              />
            )}
          </SettingsCard>
        </SettingsBlock>
      ))}
    </>
  );
}
