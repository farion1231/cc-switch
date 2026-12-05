import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { Loader2 } from "lucide-react";
import { toast } from "@/lib/toast";
import { AppTargetsEditor } from "@/components/settings/AppTargetsEditor";
import {
  APP_TARGETS_QUERY_KEY,
  useAppTargetsOverview,
} from "@/hooks/useAppTargets";
import {
  appTargetsApi,
  isAppTargetApp,
  isTargetRunning,
  wslCandidates,
} from "@/lib/api/appTargets";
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
import { qoderEdition } from "@/config/qoder";
import { workbuddyEdition } from "@/config/workbuddy";
import { CodexAuthSettings } from "@/components/settings/CodexAuthSettings";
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
  const queryClient = useQueryClient();
  const targets = useAppTargetsOverview(true, { watchRunning: true });
  const [detecting, setDetecting] = useState(false);
  // 多环境界面只展示运行中的 WSL；缓存和保存的目标不会使停止的环境继续显示。
  const multiEnv = targets.data?.multiEnv ?? false;

  const detect = async () => {
    setDetecting(true);
    try {
      const overview = await appTargetsApi.overview(false);
      queryClient.setQueryData(APP_TARGETS_QUERY_KEY, overview);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setDetecting(false);
    }
  };

  const appList = orderedApps ?? DIRECTORY_APPS.map(({ app }) => app);

  const fieldForApp = (app: DirectoryAppId) =>
    directoryFieldForApp(app, settings, i18n?.language);

  const resolvedDirtyApps =
    dirtyApps ?? getDirtyDirectoryApps(settings, savedSettings, i18n?.language);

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

  const appRows = (app: DirectoryAppId) => (
    <>
      {app === "claude" && (
        <>
          <SettingsSwitchRow
            label={t("settings.enableClaudePluginIntegration")}
            help={{
              title: t("settings.enableClaudePluginIntegration"),
              body: t("settings.enableClaudePluginIntegrationDescription"),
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
      {app === "codex" && (
        <CodexAuthSettings
          settings={settings}
          onChange={onAutoSave}
          codexConfigDir={savedSettings?.codexConfigDir}
        />
      )}
      {app === "copilot" && (
        <CopilotVscodeSettings
          settings={settings}
          isSaving={isSaving}
          onAutoSave={onAutoSave}
        />
      )}
    </>
  );

  return (
    <>
      {appList.map((app) => {
        const configured = targets.data?.apps.find((item) => item.app === app);
        const primaryRunning =
          !configured ||
          isTargetRunning(configured.config.primary, targets.data?.inventory);
        // 某个 WSL 里装了这个客户端（或已经保存过 WSL 目标）才显示多环境表单，否则单目录。
        const found =
          multiEnv && isAppTargetApp(app)
            ? targets.data?.apps.find((item) => item.app === app)
            : undefined;
        const view =
          // 已保存目标配置由专用接口管理；WSL 停止只隐藏行，不切回旧保存入口。
          configured?.source === "saved"
            ? configured
            : found && wslCandidates(found.config, targets.data, app).length > 0
              ? found
              : undefined;
        if (view && targets.data && isAppTargetApp(app)) {
          return (
            <AppTargetsEditor
              key={app}
              app={app}
              appName={APP_DISPLAY_NAME[app]}
              view={view}
              inventory={targets.data.inventory}
              detecting={detecting}
              onDetect={() => void detect()}
              renderBlock={(actions, body) => (
                <SettingsBlock
                  id={`app-config-${app}`}
                  className="scroll-mt-6 rounded-panel"
                  title={blockTitle(app)}
                  actions={actions}
                >
                  <SettingsCard>
                    {appRows(app)}
                    {body}
                  </SettingsCard>
                </SettingsBlock>
              )}
            />
          );
        }
        return (
          <SettingsBlock
            key={app}
            id={`app-config-${app}`}
            className="scroll-mt-6 rounded-panel"
            title={blockTitle(app)}
            actions={primaryRunning ? saveButton(app) : undefined}
          >
            <SettingsCard>
              {appRows(app)}
              {primaryRunning && directoryRow(app)}
            </SettingsCard>
          </SettingsBlock>
        );
      })}
    </>
  );
}
