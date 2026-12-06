import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import { Switch } from "@/components/ui/switch";
import { Label } from "@/components/ui/label";
import { Input } from "@/components/ui/input";
import {
  settingsApi,
  type RectifierConfig,
  type OptimizerConfig,
} from "@/lib/api/settings";

const DEFAULT_IMAGE_CAP_MAX = 20;
const DEFAULT_IMAGE_CAP_DISCARD = 5;
const MAX_IMAGE_CAP_MAX = 1000;

function inRange(raw: string, max: number): boolean {
  const n = Number(raw);
  return raw.trim() !== "" && Number.isInteger(n) && n >= 1 && n <= max;
}

export function RectifierConfigPanel() {
  const { t } = useTranslation();
  const [config, setConfig] = useState<RectifierConfig>({
    enabled: true,
    requestThinkingSignature: true,
    requestThinkingBudget: true,
    requestMediaFallback: true,
    requestMediaHeuristic: true,
    imageCapEnabled: false,
    imageCapMax: DEFAULT_IMAGE_CAP_MAX,
    imageCapDiscard: DEFAULT_IMAGE_CAP_DISCARD,
  });
  // Numeric inputs keep a draft so empty or partial input never gets saved;
  // the value is committed on blur.
  const [imageCapMaxDraft, setImageCapMaxDraft] = useState(
    String(DEFAULT_IMAGE_CAP_MAX),
  );
  const [imageCapDiscardDraft, setImageCapDiscardDraft] = useState(
    String(DEFAULT_IMAGE_CAP_DISCARD),
  );
  const [optimizerConfig, setOptimizerConfig] = useState<OptimizerConfig>({
    enabled: false,
    thinkingOptimizer: true,
    cacheInjection: true,
  });
  const [isLoading, setIsLoading] = useState(true);
  // Latest config, updated synchronously on every change, so two changes in
  // one gesture (an input blur followed by a switch click) never build on the
  // same stale render snapshot.
  const latestConfigRef = useRef(config);
  // Last config the backend accepted; a failed save rolls back to it.
  const savedConfigRef = useRef(config);
  // Saves run one at a time, so an older config cannot land after a newer one.
  const saveQueueRef = useRef<Promise<void>>(Promise.resolve());

  useEffect(() => {
    settingsApi
      .getRectifierConfig()
      .then((stored) => {
        latestConfigRef.current = stored;
        savedConfigRef.current = stored;
        setConfig(stored);
      })
      .catch((e) => console.error("Failed to load rectifier config:", e))
      .finally(() => setIsLoading(false));
    settingsApi
      .getOptimizerConfig()
      .then(setOptimizerConfig)
      .catch((e) => console.error("Failed to load optimizer config:", e));
  }, []);

  // Sync the drafts when the stored config changes, whether from the initial
  // load or a rollback after a failed save.
  useEffect(() => {
    setImageCapMaxDraft(String(config.imageCapMax));
    setImageCapDiscardDraft(String(config.imageCapDiscard));
  }, [config.imageCapMax, config.imageCapDiscard]);

  const handleChange = (updates: Partial<RectifierConfig>) => {
    const newConfig = { ...latestConfigRef.current, ...updates };
    latestConfigRef.current = newConfig;
    setConfig(newConfig);
    saveQueueRef.current = saveQueueRef.current.then(async () => {
      try {
        await settingsApi.setRectifierConfig(newConfig);
        savedConfigRef.current = newConfig;
      } catch (e) {
        console.error("Failed to save rectifier config:", e);
        // A newer change is queued and saves the full config, this change
        // included; only the latest change reports and rolls back.
        if (latestConfigRef.current !== newConfig) return;
        toast.error(String(e));
        latestConfigRef.current = savedConfigRef.current;
        setConfig(savedConfigRef.current);
      }
    });
  };

  // Inputs commit on blur; anything out of range reverts to the stored value.
  const commitImageCapMax = () => {
    const current = latestConfigRef.current;
    if (!inRange(imageCapMaxDraft, MAX_IMAGE_CAP_MAX)) {
      setImageCapMaxDraft(String(current.imageCapMax));
      return;
    }
    const value = Number(imageCapMaxDraft);
    setImageCapMaxDraft(String(value));
    if (value === current.imageCapMax) return;
    // Narrow the step when the cap drops below it, otherwise a single pass
    // would remove far more images than needed.
    handleChange({
      imageCapMax: value,
      imageCapDiscard: Math.min(current.imageCapDiscard, value),
    });
  };

  const commitImageCapDiscard = () => {
    const current = latestConfigRef.current;
    if (!inRange(imageCapDiscardDraft, current.imageCapMax)) {
      setImageCapDiscardDraft(String(current.imageCapDiscard));
      return;
    }
    const value = Number(imageCapDiscardDraft);
    setImageCapDiscardDraft(String(value));
    if (value === current.imageCapDiscard) return;
    handleChange({ imageCapDiscard: value });
  };

  const handleOptimizerChange = async (updates: Partial<OptimizerConfig>) => {
    const newConfig = { ...optimizerConfig, ...updates };
    setOptimizerConfig(newConfig);
    try {
      await settingsApi.setOptimizerConfig(newConfig);
    } catch (e) {
      console.error("Failed to save optimizer config:", e);
      toast.error(String(e));
      setOptimizerConfig(optimizerConfig);
    }
  };

  if (isLoading) return null;

  return (
    <div className="space-y-6">
      <div className="flex items-center justify-between">
        <div className="space-y-0.5">
          <Label>{t("settings.advanced.rectifier.enabled")}</Label>
        </div>
        <Switch
          checked={config.enabled}
          onCheckedChange={(checked) => handleChange({ enabled: checked })}
        />
      </div>

      <div className="space-y-4">
        <h4 className="text-sm font-medium text-fg-2">
          {t("settings.advanced.rectifier.requestGroup")}
        </h4>
        <div className="flex items-center justify-between pl-4">
          <div className="space-y-0.5">
            <Label>{t("settings.advanced.rectifier.thinkingSignature")}</Label>
            <p className="text-xs text-fg-2">
              {t("settings.advanced.rectifier.thinkingSignatureDescription")}
            </p>
          </div>
          <Switch
            checked={config.requestThinkingSignature}
            disabled={!config.enabled}
            onCheckedChange={(checked) =>
              handleChange({ requestThinkingSignature: checked })
            }
          />
        </div>
        <div className="flex items-center justify-between pl-4">
          <div className="space-y-0.5">
            <Label>{t("settings.advanced.rectifier.thinkingBudget")}</Label>
            <p className="text-xs text-fg-2">
              {t("settings.advanced.rectifier.thinkingBudgetDescription")}
            </p>
          </div>
          <Switch
            checked={config.requestThinkingBudget}
            disabled={!config.enabled}
            onCheckedChange={(checked) =>
              handleChange({ requestThinkingBudget: checked })
            }
          />
        </div>
        <div className="flex items-center justify-between pl-4">
          <div className="space-y-0.5">
            <Label>{t("settings.advanced.rectifier.mediaFallback")}</Label>
            <p className="text-xs text-fg-2">
              {t("settings.advanced.rectifier.mediaFallbackDescription")}
            </p>
          </div>
          <Switch
            checked={config.requestMediaFallback}
            disabled={!config.enabled}
            onCheckedChange={(checked) =>
              handleChange({ requestMediaFallback: checked })
            }
          />
        </div>
        <div className="flex items-center justify-between pl-8">
          <div className="space-y-0.5">
            <Label>{t("settings.advanced.rectifier.mediaHeuristic")}</Label>
            <p className="text-xs text-fg-2">
              {t("settings.advanced.rectifier.mediaHeuristicDescription")}
            </p>
          </div>
          <Switch
            checked={config.requestMediaHeuristic}
            disabled={!config.enabled || !config.requestMediaFallback}
            onCheckedChange={(checked) =>
              handleChange({ requestMediaHeuristic: checked })
            }
          />
        </div>
        <div className="flex items-center justify-between gap-4 pl-4">
          <div className="min-w-0 space-y-0.5">
            <Label>{t("settings.advanced.rectifier.imageCap")}</Label>
            <p className="text-xs text-fg-2">
              {t("settings.advanced.rectifier.imageCapDescription")}
            </p>
          </div>
          <Switch
            className="shrink-0"
            checked={config.imageCapEnabled}
            disabled={!config.enabled}
            onCheckedChange={(checked) =>
              handleChange({ imageCapEnabled: checked })
            }
          />
        </div>
        {config.imageCapEnabled && config.enabled && (
          <div className="flex flex-wrap items-center gap-4 pl-8">
            <div className="flex items-center gap-2 text-xs text-fg-2">
              <label htmlFor="rectifier-image-cap-max">
                {t("settings.advanced.rectifier.imageCapMax")}
              </label>
              <Input
                id="rectifier-image-cap-max"
                type="number"
                min={1}
                max={MAX_IMAGE_CAP_MAX}
                step={1}
                value={imageCapMaxDraft}
                aria-invalid={!inRange(imageCapMaxDraft, MAX_IMAGE_CAP_MAX)}
                onChange={(event) => setImageCapMaxDraft(event.target.value)}
                onBlur={commitImageCapMax}
                className="w-20"
              />
            </div>
            <div className="flex items-center gap-2 text-xs text-fg-2">
              <label htmlFor="rectifier-image-cap-discard">
                {t("settings.advanced.rectifier.imageCapDiscard")}
              </label>
              <Input
                id="rectifier-image-cap-discard"
                type="number"
                min={1}
                max={config.imageCapMax}
                step={1}
                value={imageCapDiscardDraft}
                aria-invalid={
                  !inRange(imageCapDiscardDraft, config.imageCapMax)
                }
                onChange={(event) =>
                  setImageCapDiscardDraft(event.target.value)
                }
                onBlur={commitImageCapDiscard}
                className="w-20"
              />
            </div>
          </div>
        )}
      </div>

      <div className="border-t pt-6 mt-6">
        <div className="space-y-1 mb-4">
          <h3 className="text-sm font-medium">
            {t("settings.advanced.optimizer.title")}
          </h3>
          <p className="text-xs text-fg-2">
            {t("settings.advanced.optimizer.description")}
          </p>
        </div>

        <div className="space-y-4">
          <div className="flex items-center justify-between">
            <div className="space-y-0.5">
              <Label>{t("settings.advanced.optimizer.enabled")}</Label>
            </div>
            <Switch
              checked={optimizerConfig.enabled}
              onCheckedChange={(checked) =>
                handleOptimizerChange({ enabled: checked })
              }
            />
          </div>

          <div className="space-y-4 pl-4">
            <div className="flex items-center justify-between">
              <div className="space-y-0.5">
                <Label>
                  {t("settings.advanced.optimizer.thinkingOptimizer")}
                </Label>
                <p className="text-xs text-fg-2">
                  {t(
                    "settings.advanced.optimizer.thinkingOptimizerDescription",
                  )}
                </p>
              </div>
              <Switch
                checked={optimizerConfig.thinkingOptimizer}
                disabled={!optimizerConfig.enabled}
                onCheckedChange={(checked) =>
                  handleOptimizerChange({ thinkingOptimizer: checked })
                }
              />
            </div>

            <div className="flex items-center justify-between">
              <div className="space-y-0.5">
                <Label>{t("settings.advanced.optimizer.cacheInjection")}</Label>
                <p className="text-xs text-fg-2">
                  {t("settings.advanced.optimizer.cacheInjectionDescription")}
                </p>
              </div>
              <Switch
                checked={optimizerConfig.cacheInjection}
                disabled={!optimizerConfig.enabled}
                onCheckedChange={(checked) =>
                  handleOptimizerChange({ cacheInjection: checked })
                }
              />
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
