import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown } from "lucide-react";
import { Checkbox } from "@/components/ui/checkbox";
import { APP_DISPLAY_NAME, AppGlyph } from "@/components/shell/AppGlyph";
import { isAppManaged, orderAppIds } from "@/config/appConfig";
import {
  FEATURE_IDS,
  MODE_FEATURE_IDS,
  featureLabel,
  isModeFeature,
  isFeatureSwitchedOn,
  type FeatureId,
} from "@/config/features";
import { useAppDisplayOrder } from "@/hooks/useAppDisplayOrder";
import type { AppId } from "@/lib/api";
import { appsLeavingMode, useAppModes } from "@/lib/query/proxy";
import { cn } from "@/lib/utils";
import type { Settings } from "@/types";

/** 探测迟迟没结果（比如 WSL 里的命令）时不再等，没探到的一律当作没装 */
const DETECT_TIMEOUT_MS = 8000;

/** 「只切换供应商」关掉的功能。授权中心留着：官方账号也是供应商，要在那里登录。 */
const PROVIDERS_ONLY_DISABLED = FEATURE_IDS.filter((id) => id !== "auth");

/** 在「共用功能」一步选的：侧栏里的那些 */
const PAGE_FEATURES = FEATURE_IDS.filter((id) => !isModeFeature(id));

export interface InitialSetupDraft {
  /** 勾上的应用，按默认顺序 */
  apps: AppId[];
  disabledFeatures: FeatureId[];
  /** 应用页的默认顺序（检测到的排前面由界面自己处理） */
  allApps: AppId[];
  installed: Partial<Record<AppId, boolean>>;
  /** 探测有结果了（或等够了）；之前没探到的应用还不知道装没装 */
  detectionDone: boolean;
  /** 有东西可以给侧栏预览了：探到了应用，或者用户已经动过勾选 */
  ready: boolean;
  setAppChecked: (app: AppId, checked: boolean) => void;
  /** 选好应用往下走了：后到的检测结果不再改动 */
  confirmApps: () => void;
  setFeatureChecked: (feature: FeatureId, checked: boolean) => void;
  enableAllFeatures: () => void;
  keepProvidersOnly: () => void;
}

/**
 * 首启「初始设置」的草稿：应用默认勾上本机检测到的（一个都没检测到就全勾，和不选一样），
 * 功能默认全开；已经有名单的（上次选完、没看完教程就退出了）从名单开始。
 * 用户动过应用勾选之后，后到的检测结果不再改他的选择。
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
    (settings?.managedApps ?? settings?.disabledFeatures)
      ? allApps.filter((app) => isAppManaged(settings, app))
      : detected.length > 0
        ? detected
        : detectionDone
          ? allApps
          : [];

  const [picked, setPicked] = useState<AppId[] | null>(null);
  const [pickedDisabled, setPickedDisabled] = useState<FeatureId[] | null>(
    null,
  );
  const apps = picked ?? defaultApps;
  const disabledFeatures =
    pickedDisabled ??
    FEATURE_IDS.filter((id) => !isFeatureSwitchedOn(settings, id));

  return {
    apps,
    disabledFeatures,
    allApps,
    installed: installedStatus,
    detectionDone,
    ready: picked !== null || defaultApps.length > 0,
    setAppChecked: (app, checked) =>
      setPicked(
        allApps.filter((candidate) =>
          candidate === app ? checked : apps.includes(candidate),
        ),
      ),
    confirmApps: () => setPicked(apps),
    setFeatureChecked: (feature, checked) =>
      setPickedDisabled(
        FEATURE_IDS.filter((candidate) =>
          candidate === feature
            ? !checked
            : disabledFeatures.includes(candidate),
        ),
      ),
    enableAllFeatures: () => setPickedDisabled([]),
    keepProvidersOnly: () => setPickedDisabled(PROVIDERS_ONLY_DISABLED),
  };
}

interface ChoiceRowProps {
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
  children: React.ReactNode;
  description?: string;
  /** 关掉会马上影响正在用的应用：写明影响谁 */
  warning?: string;
  /** 说明写在名字下面，不和名字并排 */
  stacked?: boolean;
}

function ChoiceRow({
  checked,
  disabled,
  onChange,
  children,
  description,
  warning,
  stacked,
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
      <span className={cn("flex min-w-0 flex-1", stacked && "flex-col")}>
        <span
          className={cn(
            "flex min-w-0 items-center gap-1.5 text-body text-fg-1",
            // 名字和说明并排：各项功能在默认窗口里不用滚动
            description && !stacked ? "w-28 shrink-0 me-2.5" : "flex-1",
          )}
        >
          {children}
        </span>
        {description && (
          <span className="min-w-0 flex-1 pt-px text-caption leading-normal text-fg-2">
            {description}
            {warning && (
              <span className="block text-warning-text">{warning}</span>
            )}
          </span>
        )}
      </span>
    </label>
  );
}

interface InitialSetupChoicesProps {
  draft: InitialSetupDraft;
}

const PANEL_CLASS = "rounded-panel border border-border py-1";
const LINK_CLASS =
  "text-action-text hover:underline disabled:text-fg-3 disabled:no-underline focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring";

/**
 * 教程「应用」一步的勾选：管哪些应用。
 * 没检测到的应用收在折叠里，展开后可以手动勾。
 */
export function InitialAppChoices({ draft }: InitialSetupChoicesProps) {
  const { t } = useTranslation();
  const [showOthers, setShowOthers] = useState(false);
  const detected = draft.allApps.filter((app) => draft.installed[app] === true);
  // 检测到的之外，勾上的也一直显示，免得勾完一收起就看不见
  const others = draft.allApps.filter((app) => !detected.includes(app));
  const shownOthers = showOthers
    ? others
    : others.filter((app) => draft.apps.includes(app));
  const hiddenCount = others.length - shownOthers.length;

  const appRow = (app: AppId, tag?: string) => (
    <ChoiceRow
      key={app}
      checked={draft.apps.includes(app)}
      onChange={(checked) => draft.setAppChecked(app, checked)}
    >
      <AppGlyph app={app} size={14} badgeClassName="bg-surface" />
      <span className="truncate">{APP_DISPLAY_NAME[app]}</span>
      {tag && (
        <span className="ms-auto shrink-0 text-caption text-fg-3">{tag}</span>
      )}
    </ChoiceRow>
  );

  return (
    <div className={cn(PANEL_CLASS, "max-h-64 overflow-y-auto")}>
      {detected.map((app) => appRow(app, t("tutorial.setup.installed")))}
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
          onClick={() => setShowOthers(true)}
          className={cn(
            LINK_CLASS,
            "flex w-full items-center gap-1 px-3 py-1.5 text-start text-caption",
          )}
        >
          <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
          {t("tutorial.setup.showOthers", { count: hiddenCount })}
        </button>
      )}
    </div>
  );
}

/** 关掉路由或聚合会退回直连的应用，写成一串名字；没有就是 null */
function useLeavingApps() {
  const { t } = useTranslation();
  const modes = useAppModes();
  return (feature: FeatureId) => {
    const leaving = appsLeavingMode(modes, feature);
    return leaving.length > 0
      ? leaving
          .map((app) => APP_DISPLAY_NAME[app])
          .join(t("mcpPage.listSeparator"))
      : null;
  };
}

/** 教程「共用功能」一步的勾选：开哪些功能。路由和聚合在「连接模式」一步选。 */
export function InitialFeatureChoices({ draft }: InitialSetupChoicesProps) {
  const { t } = useTranslation();
  const leavingApps = useLeavingApps()("routing");
  const allOn = draft.disabledFeatures.length === 0;
  const providersOnly =
    draft.disabledFeatures.join() === PROVIDERS_ONLY_DISABLED.join();

  return (
    <div>
      <div className="mb-1 flex justify-end gap-3 text-caption">
        <button
          type="button"
          disabled={allOn}
          onClick={draft.enableAllFeatures}
          className={LINK_CLASS}
        >
          {t("tutorial.setup.allFeatures")}
        </button>
        <button
          type="button"
          disabled={providersOnly}
          onClick={draft.keepProvidersOnly}
          className={LINK_CLASS}
        >
          {t("tutorial.setup.providersOnly")}
        </button>
      </div>
      <div className={PANEL_CLASS}>
        {PAGE_FEATURES.map((feature) => (
          <ChoiceRow
            key={feature}
            checked={!draft.disabledFeatures.includes(feature)}
            onChange={(checked) => draft.setFeatureChecked(feature, checked)}
            description={t(`tutorial.setup.featureDesc.${feature}`)}
          >
            {featureLabel(t, feature)}
          </ChoiceRow>
        ))}
      </div>
      {/* 路由的勾选不在这一步，但「只切换供应商」会一起关掉它。
          一直写着：点了才多出一行的话，卡片会在鼠标底下挪动 */}
      {leavingApps && (
        <p className="m-0 mt-1.5 text-caption leading-normal text-warning-text">
          {t("tutorial.setup.providersOnlyLeaves", {
            action: t("tutorial.setup.providersOnly"),
            apps: leavingApps,
          })}
        </p>
      )}
    </div>
  );
}

/** 教程「连接模式」一步的勾选：用不用路由和聚合。直连一直都在。 */
export function InitialModeChoices({ draft }: InitialSetupChoicesProps) {
  const { t } = useTranslation();
  const leavingApps = useLeavingApps();
  const isOff = (feature: FeatureId) =>
    draft.disabledFeatures.includes(feature);
  // 聚合离不开路由：路由没勾时它跟着关，自己的勾选留着，路由勾回来就恢复
  const lockedOff = (feature: FeatureId) =>
    feature === "stack" && isOff("routing");

  return (
    <div className={PANEL_CLASS}>
      <div className="flex items-start gap-2.5 px-3 py-1.5">
        <span
          aria-hidden="true"
          className="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center"
        >
          <span className="h-2 w-2 rounded-full bg-direct" />
        </span>
        <span className="min-w-0 flex-1">
          <span className="block text-body text-fg-1">
            {t("mode.names.direct")}
          </span>
          <span className="block pt-px text-caption leading-normal text-fg-2">
            {t("tutorial.modes.directDesc")}
          </span>
        </span>
      </div>
      {MODE_FEATURE_IDS.map((feature) => {
        // 不管勾没勾都写着，理由同上
        const apps = leavingApps(feature);
        return (
          <ChoiceRow
            key={feature}
            stacked
            checked={!isOff(feature) && !lockedOff(feature)}
            disabled={lockedOff(feature)}
            onChange={(checked) => draft.setFeatureChecked(feature, checked)}
            description={t(`tutorial.setup.featureDesc.${feature}`)}
            warning={
              apps ? t("settings.features.willLeaveRoute", { apps }) : undefined
            }
          >
            {featureLabel(t, feature)}
          </ChoiceRow>
        );
      })}
    </div>
  );
}
