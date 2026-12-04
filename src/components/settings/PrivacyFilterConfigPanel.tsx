import { useEffect, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { Plus, Trash2 } from "lucide-react";
import { toast } from "@/lib/toast";
import { settingsApi, type PrivacyFilterConfig } from "@/lib/api/settings";
import {
  SettingsCard,
  SettingsRow,
  SettingsSwitchRow,
} from "@/components/settings/SettingsLayout";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";

export function PrivacyFilterConfigPanel() {
  const { t } = useTranslation();
  const [config, setConfig] = useState<PrivacyFilterConfig>({
    enabled: false,
    filterToolResults: false,
    allowlist: [],
  });
  const [allowlistInput, setAllowlistInput] = useState("");
  const [isLoading, setIsLoading] = useState(true);

  useEffect(() => {
    settingsApi
      .getPrivacyFilterConfig()
      .then(setConfig)
      .catch((e) => console.error("Failed to load privacy filter config:", e))
      .finally(() => setIsLoading(false));
  }, []);

  const handleChange = async (updates: Partial<PrivacyFilterConfig>) => {
    const newConfig = { ...config, ...updates };
    setConfig(newConfig);
    try {
      await settingsApi.setPrivacyFilterConfig(newConfig);
    } catch (e) {
      console.error("Failed to save privacy filter config:", e);
      toast.error(String(e));
      setConfig(config);
    }
  };

  const saveAllowlist = async (allowlist: string[]) => {
    const previous = config;
    const next = { ...config, allowlist };
    setConfig(next);
    try {
      await settingsApi.setPrivacyFilterConfig(next);
      return true;
    } catch (e) {
      console.error("Failed to save privacy filter allowlist:", e);
      toast.error(String(e));
      setConfig(previous);
      return false;
    }
  };

  const addAllowlistValue = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const value = allowlistInput.trim();
    if (!value || config.allowlist.includes(value)) return;
    if (await saveAllowlist([...config.allowlist, value]))
      setAllowlistInput("");
  };

  if (isLoading) return null;

  return (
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
      <SettingsRow
        label={t("settings.advanced.privacyFilter.allowlist")}
        description={t("settings.advanced.privacyFilter.allowlistDescription")}
      >
        <form
          className="flex gap-2"
          onSubmit={(event) => void addAllowlistValue(event)}
        >
          <Input
            type="password"
            value={allowlistInput}
            onChange={(event) => setAllowlistInput(event.target.value)}
            placeholder={t(
              "settings.advanced.privacyFilter.allowlistPlaceholder",
            )}
            aria-label={t("settings.advanced.privacyFilter.allowlist")}
            disabled={!config.enabled}
          />
          <Button
            type="submit"
            variant="neutral"
            size="icon-compact"
            aria-label={t("settings.advanced.privacyFilter.addAllowlistValue")}
            title={t("settings.advanced.privacyFilter.addAllowlistValue")}
            disabled={!config.enabled || !allowlistInput.trim()}
          >
            <Plus className="h-4 w-4" />
          </Button>
        </form>
        {config.allowlist.length > 0 && (
          <ul className="mt-2 space-y-1">
            {config.allowlist.map((_, index) => (
              <li
                key={index}
                className="flex items-center gap-2 rounded-control bg-subtle px-2 py-1"
              >
                <span className="min-w-0 flex-1 truncate text-caption text-fg-2">
                  {t("settings.advanced.privacyFilter.allowlistEntry", {
                    number: index + 1,
                  })}
                </span>
                <span aria-hidden="true" className="text-caption text-fg-3">
                  ••••••••
                </span>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-compact"
                  aria-label={t(
                    "settings.advanced.privacyFilter.removeAllowlistValue",
                    {
                      number: index + 1,
                    },
                  )}
                  title={t(
                    "settings.advanced.privacyFilter.removeAllowlistValue",
                    {
                      number: index + 1,
                    },
                  )}
                  disabled={!config.enabled}
                  onClick={() =>
                    void saveAllowlist(
                      config.allowlist.filter((_, i) => i !== index),
                    )
                  }
                >
                  <Trash2 className="h-4 w-4" />
                </Button>
              </li>
            ))}
          </ul>
        )}
      </SettingsRow>
    </SettingsCard>
  );
}
