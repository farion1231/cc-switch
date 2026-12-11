import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { getVersion } from "@tauri-apps/api/app";
import { toast } from "sonner";
import { OnboardingTour, type TourPage } from "@/components/OnboardingTour";
import {
  InitialSetupChoices,
  useInitialSetupDraft,
} from "@/components/InitialSetupChoices";
import { extractErrorMessage } from "@/utils/errorUtils";
import { useSettingsQuery } from "@/lib/query";
import { settingsApi } from "@/lib/api";
import { markSeen } from "@/lib/whatsNew";
import {
  tourReplacesWhatsNew,
  useOnboardingTourRequest,
} from "@/lib/onboardingTour";

interface FirstRunNoticeDialogProps {
  /** 手动重看前把界面切到供应商页：要圈的侧栏、按钮、卡片都在这一页上 */
  onBeforeOpen?: () => void;
  /** 教程走到应用 / 用量 / 授权中心步骤时自动切过去，离开或结束时切回供应商页 */
  onNavigatePage?: (page: TourPage) => void;
}

/**
 * 使用教程的宿主：settings.json 里 onboardingTourSeen 不是 true 时自动打开，
 * 跳过或看完都写成 true，以后不再自动打开；关于页可以用 startOnboardingTour() 手动重看。
 * 不沿用 firstRunNoticeConfirmed：关过旧欢迎弹窗的老用户也要看一次教程。
 *
 * 全新安装时（后端判定，`get_initial_setup_pending`）教程第二步是「初始设置」：选管哪些
 * 应用、开哪些功能，选完后端才从各应用导入。没选就跳过教程＝全部启用，和以前一样导入。
 */
export function FirstRunNoticeDialog({
  onBeforeOpen,
  onNavigatePage,
}: FirstRunNoticeDialogProps = {}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { data: settings } = useSettingsQuery();
  // 点了就先关，不等保存回来
  const [closed, setClosed] = useState(false);
  const [replaying, setReplaying] = useState(false);
  const [setupDone, setSetupDone] = useState(false);
  const [applyingSetup, setApplyingSetup] = useState(false);

  const firstRunPending =
    !closed && settings != null && settings.onboardingTourSeen !== true;
  const isOpen = firstRunPending || replaying;

  const { data: setupPending } = useQuery({
    queryKey: ["initial-setup-pending"],
    queryFn: () => settingsApi.getInitialSetupPending(),
    enabled: firstRunPending,
    staleTime: Infinity,
  });
  const needsSetup = firstRunPending && setupPending === true && !setupDone;
  const draft = useInitialSetupDraft(settings, needsSetup);

  // 后端导入完各应用的供应商、MCP、提示词，界面上的数据都要重读
  const finishSetup = async (
    apps: string[] | null,
    disabledFeatures: string[],
  ) => {
    await settingsApi.completeInitialSetup(apps, disabledFeatures);
    setSetupDone(true);
    await queryClient.invalidateQueries();
  };

  const applySetup = async () => {
    setApplyingSetup(true);
    try {
      await finishSetup(draft.apps, draft.disabledFeatures);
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
    // 没选就跳过：全部启用，和没有这一步时一样导入
    if (needsSetup) {
      void finishSetup(null, []).catch((error) => {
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
              content: (
                <InitialSetupChoices draft={draft} disabled={applyingSetup} />
              ),
              canApply: draft.apps.length > 0,
              onApply: applySetup,
            }
          : undefined
      }
    />
  );
}
