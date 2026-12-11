import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown } from "lucide-react";
import { Checkbox } from "@/components/ui/checkbox";
import { APP_DISPLAY_NAME, AppGlyph } from "@/components/shell/AppGlyph";
import { orderAppIds } from "@/config/appConfig";
import { FEATURE_IDS, featureLabel, type FeatureId } from "@/config/features";
import { useAppDisplayOrder } from "@/hooks/useAppDisplayOrder";
import type { AppId } from "@/lib/api";
import { cn } from "@/lib/utils";
import type { Settings } from "@/types";

/** 探测迟迟没结果（比如 WSL 里的命令）时不再等，没探到的一律当作没装 */
const DETECT_TIMEOUT_MS = 8000;

export interface InitialSetupDraft {
  /** 勾上的应用，按默认顺序 */
  apps: AppId[];
  disabledFeatures: FeatureId[];
  /** 应用页的默认顺序（检测到的排前面由界面自己处理） */
  allApps: AppId[];
  installed: Partial<Record<AppId, boolean>>;
  /** 探测有结果了（或等够了）；之前没探到的应用还不知道装没装 */
  detectionDone: boolean;
  setAppChecked: (app: AppId, checked: boolean) => void;
  setFeatureChecked: (feature: FeatureId, checked: boolean) => void;
  setAllFeatures: (enabled: boolean) => void;
}

/**
 * 首启「初始设置」的草稿：应用默认勾上本机检测到的（一个都没检测到就全勾，和不选一样），
 * 功能默认全开。用户动过应用勾选之后，后到的检测结果不再改他的选择。
 */
export function useInitialSetupDraft(
  settings: Settings | null | undefined,
  active: boolean,
): InitialSetupDraft {
  const { i18n } = useTranslation();
  const { installedStatus, hasInstalledGrouping } = useAppDisplayOrder(
    settings,
    i18n.language,
  );
  const [timedOut, setTimedOut] = useState(false);
  useEffect(() => {
    if (!active) return;
    const timer = setTimeout(() => setTimedOut(true), DETECT_TIMEOUT_MS);
    return () => clearTimeout(timer);
  }, [active]);

  const allApps = orderAppIds(settings?.appOrder);
  const detectionDone = hasInstalledGrouping || timedOut;
  const detected = allApps.filter((app) => installedStatus[app] === true);
  const defaultApps =
    detected.length > 0 ? detected : detectionDone ? allApps : [];

  const [picked, setPicked] = useState<AppId[] | null>(null);
  const [disabledFeatures, setDisabledFeatures] = useState<FeatureId[]>([]);
  const apps = picked ?? defaultApps;

  return {
    apps,
    disabledFeatures,
    allApps,
    installed: installedStatus,
    detectionDone,
    setAppChecked: (app, checked) =>
      setPicked(
        allApps.filter((candidate) =>
          candidate === app ? checked : apps.includes(candidate),
        ),
      ),
    setFeatureChecked: (feature, checked) =>
      setDisabledFeatures((current) =>
        FEATURE_IDS.filter((candidate) =>
          candidate === feature ? !checked : current.includes(candidate),
        ),
      ),
    setAllFeatures: (enabled) =>
      setDisabledFeatures(enabled ? [] : [...FEATURE_IDS]),
  };
}

interface ChoiceRowProps {
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
  children: React.ReactNode;
  description?: string;
}

function ChoiceRow({
  checked,
  disabled,
  onChange,
  children,
  description,
}: ChoiceRowProps) {
  return (
    <label
      className={cn(
        "flex cursor-pointer items-start gap-2.5 px-3 py-1.5 hover:bg-muted/60",
        disabled && "cursor-default opacity-60",
      )}
    >
      <Checkbox
        checked={checked}
        disabled={disabled}
        onCheckedChange={onChange}
        className="mt-0.5"
      />
      <span className="min-w-0 flex-1">
        <span className="flex items-center gap-1.5 text-body text-fg-1">
          {children}
        </span>
        {description && (
          <span className="block text-caption leading-relaxed text-fg-2">
            {description}
          </span>
        )}
      </span>
    </label>
  );
}

interface InitialSetupChoicesProps {
  draft: InitialSetupDraft;
  disabled?: boolean;
}

/**
 * 教程里「初始设置」一步的正文：上面选管哪些应用，下面选开哪些功能。
 * 没检测到的应用收在折叠里，展开后可以手动勾。
 */
export function InitialSetupChoices({
  draft,
  disabled,
}: InitialSetupChoicesProps) {
  const { t } = useTranslation();
  const [showOthers, setShowOthers] = useState(false);
  const detected = draft.allApps.filter((app) => draft.installed[app] === true);
  // 检测到的之外，勾上的也一直显示，免得勾完一收起就看不见
  const others = draft.allApps.filter((app) => !detected.includes(app));
  const shownOthers = showOthers
    ? others
    : others.filter((app) => draft.apps.includes(app));
  const hiddenCount = others.length - shownOthers.length;
  const allFeaturesOn = draft.disabledFeatures.length === 0;
  const allFeaturesOff = draft.disabledFeatures.length === FEATURE_IDS.length;

  const appRow = (app: AppId, tag?: string) => (
    <ChoiceRow
      key={app}
      checked={draft.apps.includes(app)}
      disabled={disabled}
      onChange={(checked) => draft.setAppChecked(app, checked)}
    >
      <AppGlyph app={app} size={14} badgeClassName="bg-surface" />
      <span className="truncate">{APP_DISPLAY_NAME[app]}</span>
      {tag && <span className="shrink-0 text-caption text-fg-3">· {tag}</span>}
    </ChoiceRow>
  );

  return (
    <div className="space-y-3" data-testid="initial-setup">
      <section>
        <h3 className="m-0 mb-1 text-caption font-semibold text-fg-1">
          {t("tutorial.setup.appsTitle")}
        </h3>
        <div className="max-h-40 overflow-y-auto rounded-panel border border-border py-1">
          {detected.map((app) => appRow(app, t("tutorial.setup.detected")))}
          {!draft.detectionDone && (
            <p className="m-0 px-3 py-1.5 text-caption text-fg-3">
              {t("tutorial.setup.detecting")}
            </p>
          )}
          {draft.detectionDone && detected.length === 0 && (
            <p className="m-0 px-3 py-1.5 text-caption text-fg-2">
              {t("tutorial.setup.noneDetected")}
            </p>
          )}
          {shownOthers.map((app) => appRow(app))}
          {hiddenCount > 0 && (
            <button
              type="button"
              disabled={disabled}
              onClick={() => setShowOthers(true)}
              className="flex w-full items-center gap-1 px-3 py-1.5 text-start text-caption text-action-text hover:underline focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
            >
              <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
              {t("tutorial.setup.showOthers", { count: hiddenCount })}
            </button>
          )}
        </div>
      </section>

      <section>
        <div className="mb-1 flex items-baseline justify-between gap-2">
          <h3 className="m-0 text-caption font-semibold text-fg-1">
            {t("tutorial.setup.featuresTitle")}
          </h3>
          <span className="flex shrink-0 gap-2 text-caption">
            <button
              type="button"
              disabled={disabled || allFeaturesOn}
              onClick={() => draft.setAllFeatures(true)}
              className="text-action-text hover:underline disabled:text-fg-3 disabled:no-underline focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
            >
              {t("tutorial.setup.allFeatures")}
            </button>
            <button
              type="button"
              disabled={disabled || allFeaturesOff}
              onClick={() => draft.setAllFeatures(false)}
              className="text-action-text hover:underline disabled:text-fg-3 disabled:no-underline focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
            >
              {t("tutorial.setup.providersOnly")}
            </button>
          </span>
        </div>
        <div className="rounded-panel border border-border py-1">
          {FEATURE_IDS.map((feature) => (
            <ChoiceRow
              key={feature}
              checked={!draft.disabledFeatures.includes(feature)}
              disabled={disabled}
              onChange={(checked) => draft.setFeatureChecked(feature, checked)}
              description={t(`tutorial.setup.featureDesc.${feature}`)}
            >
              {featureLabel(t, feature)}
            </ChoiceRow>
          ))}
        </div>
      </section>
    </div>
  );
}
