import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { SlidersHorizontal } from "lucide-react";
import { toast } from "@/lib/toast";
import { settingsApi, type PrivacyFilterConfig } from "@/lib/api/settings";
import { Button } from "@/components/ui/button";
import {
  SettingsCard,
  SettingsRow,
  SettingsSwitchRow,
} from "@/components/settings/SettingsLayout";
import { PrivacyFilterRulesModal } from "@/components/settings/PrivacyFilterRulesModal";

export function PrivacyFilterConfigPanel() {
  const { t } = useTranslation();
  const [config, setConfig] = useState<PrivacyFilterConfig>({
    enabled: false,
    filterToolResults: false,
    replaceWithSpaces: false,
    customRules: [],
    builtinOverrides: {},
  });
  const [isLoading, setIsLoading] = useState(true);
  const [isEditorOpen, setIsEditorOpen] = useState(false);

  useEffect(() => {
    settingsApi
      .getPrivacyFilterConfig()
      .then((loaded) =>
        setConfig({
          enabled: loaded.enabled,
          filterToolResults: loaded.filterToolResults,
          replaceWithSpaces: loaded.replaceWithSpaces ?? false,
          customRules: loaded.customRules ?? [],
          builtinOverrides: loaded.builtinOverrides ?? {},
        }),
      )
      .catch((e) => console.error("Failed to load privacy filter config:", e))
      .finally(() => setIsLoading(false));
  }, []);

  const handleChange = async (updates: Partial<PrivacyFilterConfig>) => {
    const newConfig: PrivacyFilterConfig = {
      ...config,
      ...updates,
      customRules: updates.customRules ?? config.customRules ?? [],
      builtinOverrides:
        updates.builtinOverrides ?? config.builtinOverrides ?? {},
    };
    setConfig(newConfig);
    try {
      await settingsApi.setPrivacyFilterConfig(newConfig);
    } catch (e) {
      console.error("Failed to save privacy filter config:", e);
      toast.error(String(e));
      setConfig(config);
    }
  };

  if (isLoading) return null;

  const totalCustomCount = (config.customRules ?? []).length;
  const activeCustomCount = (config.customRules ?? []).filter(
    (rule) => rule.enabled && rule.pattern.trim().length > 0,
  ).length;
  const modifiedBuiltinCount = Object.keys(
    config.builtinOverrides ?? {},
  ).length;

  const rulesSummary =
    totalCustomCount === 0 && modifiedBuiltinCount === 0
      ? t("settings.advanced.privacyFilter.rulesSummaryDefault")
      : t("settings.advanced.privacyFilter.rulesSummaryCustom", {
          customCount: activeCustomCount,
          builtinCount: modifiedBuiltinCount,
        });

  return (
    <>
      <SettingsCard>
        <SettingsSwitchRow
          label={t("settings.advanced.privacyFilter.enabled")}
          checked={config.enabled}
          onCheckedChange={(checked) => void handleChange({ enabled: checked })}
        />
        <SettingsSwitchRow
          label={t("settings.advanced.privacyFilter.filterToolResults")}
          description={t(
            "settings.advanced.privacyFilter.filterToolResultsDescription",
          )}
          checked={config.filterToolResults}
          disabled={!config.enabled}
          onCheckedChange={(checked) =>
            void handleChange({ filterToolResults: checked })
          }
        />
        <SettingsSwitchRow
          label={t("settings.advanced.privacyFilter.replaceWithSpaces")}
          description={t(
            "settings.advanced.privacyFilter.replaceWithSpacesDescription",
          )}
          checked={config.replaceWithSpaces}
          disabled={!config.enabled}
          onCheckedChange={(checked) =>
            void handleChange({ replaceWithSpaces: checked })
          }
        />
        <SettingsRow
          label={t("settings.advanced.privacyFilter.rulesLabel")}
          description={rulesSummary}
          control={
            <Button
              type="button"
              variant="neutral"
              size="compact"
              onClick={() => setIsEditorOpen(true)}
            >
              <SlidersHorizontal
                aria-hidden="true"
                className="h-3.5 w-3.5"
                strokeWidth={1.75}
              />
              {t("settings.advanced.privacyFilter.manageRules")}
            </Button>
          }
        />
      </SettingsCard>

      {isEditorOpen && (
        <PrivacyFilterRulesModal
          isOpen={isEditorOpen}
          config={config}
          onClose={() => setIsEditorOpen(false)}
          onSaved={setConfig}
        />
      )}
    </>
  );
}
