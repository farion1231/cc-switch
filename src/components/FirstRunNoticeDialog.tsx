import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { getVersion } from "@tauri-apps/api/app";
import { OnboardingTour, type TourPage } from "@/components/OnboardingTour";
import { useSettingsQuery } from "@/lib/query";
import { settingsApi } from "@/lib/api";
import { markSeen } from "@/lib/whatsNew";
import {
  tourReplacesWhatsNew,
  useOnboardingTourRequest,
  type TourDemoStage,
} from "@/lib/onboardingTour";

interface FirstRunNoticeDialogProps {
  /** 手动重看前把界面切到供应商页：要圈的侧栏、按钮、卡片都在这一页上 */
  onBeforeOpen?: () => void;
  /** 教程走到应用 / 用量 / 授权中心步骤时自动切过去，离开或结束时切回供应商页 */
  onNavigatePage?: (page: TourPage) => void;
  /** 演示创建供应商 / 临时示例卡片的纯内存演示态切换 */
  onDemoStageChange?: (stage: TourDemoStage) => void;
}

/**
 * 使用教程的宿主：settings.json 里 onboardingTourSeen 不是 true 时自动打开，
 * 跳过或看完都写成 true，以后不再自动打开；关于页可以用 startOnboardingTour() 手动重看。
 * 不沿用 firstRunNoticeConfirmed：关过旧欢迎弹窗的老用户也要看一次教程。
 */
export function FirstRunNoticeDialog({
  onBeforeOpen,
  onNavigatePage,
  onDemoStageChange,
}: FirstRunNoticeDialogProps = {}) {
  const queryClient = useQueryClient();
  const { data: settings } = useSettingsQuery();
  // 点了就先关，不等保存回来
  const [closed, setClosed] = useState(false);
  const [replaying, setReplaying] = useState(false);

  const firstRunPending =
    !closed && settings != null && settings.onboardingTourSeen !== true;
  const isOpen = firstRunPending || replaying;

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
    if (firstRunPending) void acknowledgeFirstRun();
  };

  return (
    <OnboardingTour
      open={isOpen}
      onClose={handleClose}
      onNavigatePage={onNavigatePage}
      onDemoStageChange={onDemoStageChange}
    />
  );
}
