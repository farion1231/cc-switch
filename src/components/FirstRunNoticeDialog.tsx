import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient } from "@tanstack/react-query";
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
import type { FeatureId } from "@/config/features";
import { markSeen } from "@/lib/whatsNew";
import {
  tourReplacesWhatsNew,
  useOnboardingTourRequest,
} from "@/lib/onboardingTour";

/** 初始设置还没保存时勾选的结果，给侧栏预览 */
export interface SetupPreview {
  apps: AppId[];
  disabledFeatures: FeatureId[];
}

const SETUP_PENDING_KEY = "initial-setup-pending";

interface FirstRunNoticeDialogProps {
  /** 手动重看前把界面切到供应商页：要圈的侧栏、按钮、卡片都在这一页上 */
  onBeforeOpen?: () => void;
  /** 教程走到应用 / 用量 / 授权中心步骤时自动切过去，离开或结束时切回供应商页 */
  onNavigatePage?: (page: TourPage) => void;
  /** 初始设置时勾选变了：侧栏只显示勾上的；保存完或不用选时给 null。要传稳定的函数 */
  onSetupPreview?: (preview: SetupPreview | null) => void;
}

/**
 * 使用教程的宿主：settings.json 里 onboardingTourSeen 不是 true 时自动打开，
 * 跳过或看完都写成 true，以后不再自动打开；关于页可以用 startOnboardingTour() 手动重看。
 * 不沿用 firstRunNoticeConfirmed：关过旧欢迎弹窗的老用户也要看一次教程。
 *
 * 全新安装时（后端判定，`get_initial_setup_pending`）教程的「应用」和「共用功能」两步带上
 * 勾选：选管哪些应用、开哪些功能，两步都选完后端才从各应用导入。选应用时就跳过教程＝全部
 * 启用，和以前一样导入；选完应用、在功能那一步跳过＝保留选好的应用，功能全开。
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
  const [setupDone, setSetupDone] = useState(false);
  const [applyingSetup, setApplyingSetup] = useState(false);
  const [confirmedApps, setConfirmedApps] = useState<AppId[] | null>(null);

  const firstRunPending =
    !closed && settings != null && settings.onboardingTourSeen !== true;
  const isOpen = firstRunPending || replaying;

  const { data: setupPending } = useQuery({
    queryKey: [SETUP_PENDING_KEY],
    queryFn: () => settingsApi.getInitialSetupPending(),
    enabled: firstRunPending,
    staleTime: Infinity,
  });
  const needsSetup = firstRunPending && setupPending === true && !setupDone;
  const draft = useInitialSetupDraft(settings, needsSetup);

  const previewing = needsSetup && draft.ready;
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

  // 后端导入完各应用的供应商、MCP、提示词，界面上的数据都要重读。读回来之后才算选完：
  // 早一步撤掉预览，侧栏会先闪回全部应用
  const finishSetup = async (
    apps: string[] | null,
    disabledFeatures: string[],
  ) => {
    await settingsApi.completeInitialSetup(apps, disabledFeatures);
    await queryClient.invalidateQueries({
      predicate: (query) => query.queryKey[0] !== SETUP_PENDING_KEY,
    });
    setSetupDone(true);
  };

  const applySetup = async () => {
    setApplyingSetup(true);
    try {
      await finishSetup(confirmedApps, draft.disabledFeatures);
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
    if (needsSetup) {
      void finishSetup(confirmedApps, []).catch((error) => {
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
        needsSetup
          ? {
              appsContent: <InitialAppChoices draft={draft} />,
              featuresContent: (
                <InitialFeatureChoices draft={draft} disabled={applyingSetup} />
              ),
              canConfirmApps: draft.apps.length > 0,
              appsConfirmed: confirmedApps !== null,
              onConfirmApps: () => setConfirmedApps(draft.apps),
              onApply: applySetup,
            }
          : undefined
      }
    />
  );
}
