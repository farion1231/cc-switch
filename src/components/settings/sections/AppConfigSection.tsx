import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, Info } from "lucide-react";
import type {
  ResolvedDirectories,
  SettingsFormState,
} from "@/hooks/useSettings";
import type { Settings } from "@/types";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import { DirectoryInput } from "@/components/settings/DirectorySettings";
import {
  DIRECTORY_APP,
  DIRECTORY_APPS,
  type DirectoryAppId,
} from "@/config/directoryApps";
import { CodexAuthSettings } from "@/components/settings/CodexAuthSettings";
import { CopilotVscodeSettings } from "@/components/settings/CopilotVscodeSettings";
import { APP_DISPLAY_NAME, AppGlyph } from "@/components/shell/AppGlyph";
import {
  SettingsBlock,
  SettingsCard,
  SettingsRow,
  SettingsSwitchRow,
} from "@/components/settings/SettingsLayout";
import { cn } from "@/lib/utils";

interface AppConfigSectionProps {
  settings: SettingsFormState;
  savedSettings?: Settings;
  resolvedDirs: ResolvedDirectories;
  isSaving: boolean;
  onAutoSave: (updates: Partial<SettingsFormState>) => Promise<boolean>;
  onDirectoryChange: (app: DirectoryAppId, value?: string) => void;
  onBrowseDirectory: (app: DirectoryAppId) => Promise<void>;
  onResetDirectory: (app: DirectoryAppId) => Promise<void>;
}

const FEATURED_APPS: readonly DirectoryAppId[] = ["claude", "codex"];
const DIRECTORY_ONLY_APPS = DIRECTORY_APPS.filter(
  ({ app }) => !FEATURED_APPS.includes(app),
);

/**
 * 设置 → 应用配置：
 * 1. 顶部收口一份可折叠 WSL/自定义目录通用说明，避免逐条重复。
 * 2. Claude Code / Codex 保留独立分节（含专属开关 + 配置目录）。
 * 3. 其余只改目录的应用合并为紧凑列表，底部由统一提示条处理「放弃 / 保存」。
 */
export function AppConfigSection({
  settings,
  savedSettings,
  resolvedDirs,
  isSaving,
  onAutoSave,
  onDirectoryChange,
  onBrowseDirectory,
  onResetDirectory,
}: AppConfigSectionProps) {
  const { t } = useTranslation();
  const [guideOpen, setGuideOpen] = useState(false);

  const directoryInput = (app: DirectoryAppId, inputId?: string) => (
    <DirectoryInput
      inputId={inputId}
      ariaLabel={`${APP_DISPLAY_NAME[app]} ${t("settings.appConfig.configDir")}`}
      label=""
      value={settings[DIRECTORY_APP[app].field]}
      resolvedValue={resolvedDirs[app]}
      placeholder={t(DIRECTORY_APP[app].placeholderKey)}
      onChange={(value) => onDirectoryChange(app, value)}
      onBrowse={() => onBrowseDirectory(app)}
      onReset={() => onResetDirectory(app)}
    />
  );

  const blockTitle = (app: DirectoryAppId) => (
    <span className="flex items-center gap-2">
      <AppGlyph app={app} size={16} badgeClassName="bg-app" />
      {APP_DISPLAY_NAME[app]}
    </span>
  );

  return (
    <>
      <Collapsible
        open={guideOpen}
        onOpenChange={setGuideOpen}
        className="rounded-panel border border-border bg-subtle/60 px-4 py-2.5"
      >
        <CollapsibleTrigger asChild>
          <button
            type="button"
            className="flex w-full items-center gap-2 text-left text-body font-medium text-fg-1 transition-colors hover:text-fg-1"
          >
            <Info
              aria-hidden="true"
              className="h-4 w-4 shrink-0 text-fg-2"
              strokeWidth={1.5}
            />
            <span className="min-w-0 flex-1">
              {t("settings.appConfig.directoryGuideTitle")}
            </span>
            <ChevronDown
              aria-hidden="true"
              className={cn(
                "h-4 w-4 shrink-0 text-fg-3 transition-transform duration-150",
                guideOpen && "rotate-180",
              )}
              strokeWidth={1.5}
            />
          </button>
        </CollapsibleTrigger>
        <CollapsibleContent>
          <p className="mt-2 ps-6 text-caption text-fg-2">
            {t("settings.configDirectoryDescription")}
          </p>
        </CollapsibleContent>
      </Collapsible>

      {FEATURED_APPS.map((app) => (
        <SettingsBlock
          key={app}
          id={`app-config-${app}`}
          className="rounded-panel"
          title={blockTitle(app)}
        >
          <SettingsCard>
            {app === "claude" && (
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
            {app === "codex" && (
              <CodexAuthSettings
                settings={settings}
                onChange={onAutoSave}
                codexConfigDir={savedSettings?.codexConfigDir}
              />
            )}
            <SettingsRow label={t("settings.appConfig.configDir")}>
              {directoryInput(app)}
            </SettingsRow>
          </SettingsCard>
        </SettingsBlock>
      ))}

      <SettingsBlock title={t("settings.appConfig.otherAppsTitle")}>
        <SettingsCard>
          {DIRECTORY_ONLY_APPS.map(({ app }) => {
            const inputId = `app-config-dir-${app}`;
            return (
              <section
                key={app}
                id={`app-config-${app}`}
                className="flex flex-col gap-2 px-4 py-2.5 sm:flex-row sm:items-center sm:gap-4"
              >
                <label
                  htmlFor={inputId}
                  className="flex w-[156px] shrink-0 items-center gap-2 text-body font-medium text-fg-1"
                >
                  <AppGlyph app={app} size={16} badgeClassName="bg-app" />
                  <span className="truncate">{APP_DISPLAY_NAME[app]}</span>
                </label>
                <div className="min-w-0 flex-1">
                  {directoryInput(app, inputId)}
                </div>
              </section>
            );
          })}
        </SettingsCard>
      </SettingsBlock>

      <CopilotVscodeSettings
        settings={settings}
        isSaving={isSaving}
        onAutoSave={onAutoSave}
      />
    </>
  );
}
