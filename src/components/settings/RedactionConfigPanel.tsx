import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import { Switch } from "@/components/ui/switch";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { settingsApi, type RedactionConfig } from "@/lib/api/settings";

const DEFAULT_CONFIG: RedactionConfig = {
  enabled: false,
  idCard: true,
  phone: true,
  bankCard: true,
  passport: true,
  apiKey: true,
  privateKey: true,
  jwt: true,
  secretAssignment: true,
  connectionString: true,
  customPatterns: [],
};

type ToggleField = Exclude<keyof RedactionConfig, "enabled" | "customPatterns">;

const TOGGLES: Array<{ field: ToggleField; labelKey: string }> = [
  { field: "idCard", labelKey: "idCard" },
  { field: "phone", labelKey: "phone" },
  { field: "bankCard", labelKey: "bankCard" },
  { field: "passport", labelKey: "passport" },
  { field: "apiKey", labelKey: "apiKey" },
  { field: "privateKey", labelKey: "privateKey" },
  { field: "jwt", labelKey: "jwt" },
  { field: "secretAssignment", labelKey: "secretAssignment" },
  { field: "connectionString", labelKey: "connectionString" },
];

export function RedactionConfigPanel() {
  const { t } = useTranslation();
  const [config, setConfig] = useState<RedactionConfig>(DEFAULT_CONFIG);
  const [patternsText, setPatternsText] = useState("");
  const [isLoading, setIsLoading] = useState(true);

  useEffect(() => {
    settingsApi
      .getRedactionConfig()
      .then((loaded) => {
        setConfig(loaded);
        setPatternsText(loaded.customPatterns.join("\n"));
      })
      .catch((e) => console.error("Failed to load redaction config:", e))
      .finally(() => setIsLoading(false));
  }, []);

  const handleChange = async (updates: Partial<RedactionConfig>) => {
    const previous = config;
    const next = { ...config, ...updates };
    setConfig(next);
    try {
      await settingsApi.setRedactionConfig(next);
    } catch (e) {
      console.error("Failed to save redaction config:", e);
      toast.error(String(e));
      setConfig(previous);
    }
  };

  const handlePatternsBlur = () => {
    const patterns = patternsText
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean);
    const current = config.customPatterns.join("\n");
    if (patterns.join("\n") === current) return;
    void handleChange({ customPatterns: patterns });
  };

  if (isLoading) return null;

  return (
    <div className="space-y-4">
      <div className="flex items-center justify-between">
        <div className="space-y-0.5">
          <Label>{t("settings.advanced.redaction.enabled")}</Label>
          <p className="text-xs text-fg-2">
            {t("settings.advanced.redaction.enabledDescription")}
          </p>
        </div>
        <Switch
          checked={config.enabled}
          onCheckedChange={(checked) => handleChange({ enabled: checked })}
        />
      </div>

      {TOGGLES.map(({ field, labelKey }) => (
        <div key={field} className="flex items-center justify-between pl-4">
          <div className="space-y-0.5">
            <Label>{t(`settings.advanced.redaction.${labelKey}`)}</Label>
            <p className="text-xs text-fg-2">
              {t(`settings.advanced.redaction.${labelKey}Description`)}
            </p>
          </div>
          <Switch
            checked={config[field]}
            disabled={!config.enabled}
            onCheckedChange={(checked) =>
              handleChange({ [field]: checked } as Partial<RedactionConfig>)
            }
          />
        </div>
      ))}

      <div className="space-y-1.5 border-t border-border pt-4">
        <Label htmlFor="redaction-custom-patterns">
          {t("settings.advanced.redaction.customPatterns")}
        </Label>
        <p className="text-xs text-fg-2">
          {t("settings.advanced.redaction.customPatternsDescription")}
        </p>
        <Textarea
          id="redaction-custom-patterns"
          value={patternsText}
          disabled={!config.enabled}
          onChange={(event) => setPatternsText(event.target.value)}
          onBlur={handlePatternsBlur}
          placeholder={t(
            "settings.advanced.redaction.customPatternsPlaceholder",
          )}
          rows={4}
          className="font-mono text-xs"
        />
      </div>
    </div>
  );
}
