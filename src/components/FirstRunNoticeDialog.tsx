import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { getVersion } from "@tauri-apps/api/app";
import { toast } from "sonner";
import { OnboardingTour, type TourPage } from "@/components/OnboardingTour";
import {
  InitialAppChoices,
  InitialFeatureChoices,
  useInitialSetupDraft,
} from "@/components/InitialSetupChoices";
import { extractErrorMessage } from "@/utils/errorUtils";
import { useSettingsQuery } from "@/lib/query";
import { settingsApi, type AppId } from "@/lib/api";
import { APP_IDS } from "@/config/appSpecs";
import {
  currentChoices,
  sameChoices,
  saveSetupChoices,
  type SetupChoices,
} from "@/lib/initialSetup";
import { markSeen } from "@/lib/whatsNew";
import {
  isTourPending,
  tourReplacesWhatsNew,
  useOnboardingTourRequest,
} from "@/lib/onboardingTour";

interface FirstRunNoticeDialogProps {
  /** 手动重看前把界面切到供应商页：要圈的侧栏、按钮、卡片都在这一页上 */
  onBeforeOpen?: () => void;
  /** 教程走到应用 / 用量 / 授权中心步骤时自动切过去，离开或结束时切回供应商页 */
  onNavigatePage?: (page: TourPage) => void;
  /** 教程里的勾选变了：侧栏只显示勾上的；不在选的时候给 null。要传稳定的函数 */
  onSetupPreview?: (preview: SetupChoices | null) => void;
}

/**
 * 使用教程的宿主：没看过（见 `isTourPending`）时自动打开，跳过或看完都记下来，以后不再自动打开；关于页可以用 startOnboardingTour() 手动重看。
 * 不沿用 firstRunNoticeConfirmed：关过旧欢迎弹窗的老用户也要看一次教程。
 *
 * 自动打开时，教程的「应用」和「共用功能」两步带上勾选：选管哪些应用、开哪些功能。选应用时就
 * 跳过教程＝全部启用；选完应用、在功能那一步跳过＝保留选好的应用，功能全开。老用户也一样选，
 * 区别只在保存（`saveSetupChoices`）：全新安装要等选完才从各应用导入。
 * 保存之后勾选一直留到教程结束，可以退回来再改；这时跳过＝保留已经保存的。
 */
export function FirstRunNoticeDialog({
  onBeforeOpen,
  onNavigatePage,
  onSetupPreview,
}: FirstRunNoticeDialogProps = {}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { data: settings } = useSettingsQuery();
  // 点了就先关，不等保存回来
  const [closed, setClosed] = useState(false);
  const [replaying, setReplaying] = useState(false);
  const [applyingSetup, setApplyingSetup] = useState(false);
  const [confirmedApps, setConfirmedApps] = useState<AppId[] | null>(null);

  const firstRunPending =
    !closed && settings != null && isTourPending(settings);
  const isOpen = firstRunPending || replaying;

  // 最近一次保存的选择。打开时就有名单＝上次保存过，没看完教程就退出了
  const [savedChoices, setSavedChoices] = useState<SetupChoices | null>(null);
  const [checkedLists, setCheckedLists] = useState(false);
  if (!checkedLists && settings != null) {
    setCheckedLists(true);
    if (settings.managedApps ?? settings.disabledFeatures) {
      setSavedChoices(currentChoices(settings));
    }
  }
  const draft = useInitialSetupDraft(settings, firstRunPending);

  const previewing = firstRunPending && draft.ready;
  const previewKey = previewing
    ? `${draft.apps.join()}|${draft.disabledFeatures.join()}`
    : null;
  useEffect(() => {
    onSetupPreview?.(
      previewing
        ? { apps: draft.apps, disabledFeatures: draft.disabledFeatures }
        : null,
    );
    // draft 每次渲染都是新对象，内容变没变看 previewKey
  }, [onSetupPreview, previewKey]);

  const saveChoices = async (choices: SetupChoices) => {
    if (!settings) return;
    try {
      await saveSetupChoices(settings, choices);
    } finally {
      // 后端导入、同步过各应用的供应商、MCP、提示词，界面上的数据都要重读；中途失败时
      // 前面几项也已经生效，重读之后再试只会改剩下的
      await queryClient.invalidateQueries();
    }
  };

  const applySetup = async () => {
    setApplyingSetup(true);
    try {
      await saveChoices(draft);
      setSavedChoices({
        apps: draft.apps,
        disabledFeatures: draft.disabledFeatures,
      });
    } catch (error) {
      toast.error(t("tutorial.setup.failed"), {
        description: extractErrorMessage(error) || undefined,
      });
      throw error;
    } finally {
      setApplyingSetup(false);
    }
  };

  // 手动重看（从设置 → 关于）时先回到供应商页；首次启动本来就停在供应商页，
  // 而且设置是异步读到的，那时再切页面会把用户刚点开的页面拽回去
  useOnboardingTourRequest(() => {
    onBeforeOpen?.();
    setReplaying(true);
  });

  const acknowledgeFirstRun = async () => {
    setClosed(true);
    if (!settings) return;
    try {
      const { webdavSync: _, ...rest } = settings;
      // 教程讲的就是当前界面，「界面改版了」弹窗一并记成已看过；更新摘要只替新装和
      // 3.x 升上来的用户记掉，4.x 老用户看完教程接着看摘要。
      // firstRunNoticeConfirmed 一起写，降级回旧版也不再弹欢迎框。
      const whatsNew = tourReplacesWhatsNew(settings)
        ? {
            whatsNewSeenVersion: markSeen(
              settings.whatsNewSeenVersion,
              await getVersion().catch(() => undefined),
            ),
          }
        : {};
      await settingsApi.save({
        ...rest,
        onboardingTourSeen: true,
        setupTourSeen: true,
        firstRunNoticeConfirmed: true,
        newLayoutNoticeConfirmed: true,
        ...whatsNew,
      });
      await queryClient.invalidateQueries({ queryKey: ["settings"] });
    } catch (error) {
      console.error("Failed to save onboardingTourSeen:", error);
    }
  };

  const handleClose = () => {
    setReplaying(false);
    // 没选就跳过：全部启用，和没有这两步时一样导入；选好了应用再跳过，只有功能按全开算
    if (firstRunPending && !savedChoices) {
      void saveChoices({
        apps: confirmedApps ?? [...APP_IDS],
        disabledFeatures: [],
      }).catch((error) => {
        console.error("Failed to complete initial setup:", error);
      });
    }
    if (firstRunPending) void acknowledgeFirstRun();
  };

  return (
    <OnboardingTour
      open={isOpen}
      onClose={handleClose}
      onNavigatePage={onNavigatePage}
      disabledFeatures={settings?.disabledFeatures}
      setup={
        firstRunPending
          ? {
              saved: savedChoices !== null,
              needsSave: !savedChoices || !sameChoices(draft, savedChoices),
              appsContent: <InitialAppChoices draft={draft} />,
              featuresContent: (
                <InitialFeatureChoices draft={draft} disabled={applyingSetup} />
              ),
              // 老用户可能从侧栏隐藏过应用：至少要有一个会显示的，否则侧栏是空的
              canConfirmApps: draft.apps.some(
                (app) => settings?.visibleApps?.[app] !== false,
              ),
              appsConfirmed: savedChoices !== null || confirmedApps !== null,
              onConfirmApps: () => {
                draft.confirmApps();
                setConfirmedApps(draft.apps);
              },
              onApply: applySetup,
            }
          : undefined
      }
    />
  );
}
