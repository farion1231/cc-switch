import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { getVersion } from "@tauri-apps/api/app";
import { ChevronRight, ExternalLink, Sparkles, X } from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { useNewLayoutNoticePending } from "@/components/shell/NewLayoutDialog";
import { AnnualReportEntryButton } from "@/components/usage/annual-report/AnnualReportEntryButton";
import { AnnualReportModal } from "@/components/usage/annual-report/AnnualReportModal";
import {
  hideAnnualReportShortcut,
  isAnnualReportShortcutHidden,
} from "@/components/usage/annual-report/annualReportShortcut";
import { isFeatureEnabled } from "@/config/features";
import { settingsApi } from "@/lib/api";
import { useSettingsQuery } from "@/lib/query";
import { isTourPending, tourReplacesWhatsNew } from "@/lib/onboardingTour";
import {
  WHATS_NEW_ENTRIES,
  changelogUrl,
  entriesSince,
  isNewerThanSeen,
  markSeen,
  resolveWhatsNewLanguage,
  type WhatsNewEntry,
} from "@/lib/whatsNew";

/** 默认展开的版本数，更早的折叠起来，跳了很多版本也不会撑满弹窗 */
const EXPANDED_VERSIONS = 3;

/**
 * 这个时间之前，升级后弹出的摘要顶部都放一个年度报告入口，不管列了哪几版，只放一个；
 * 看过报告或点了旁边的叉就不再放。
 * 2 月起年度报告默认打开新的一年（resolveDefaultYear），只有一个月的数据，所以到 1 月底为止。
 * 限时功能，删年度报告时连同这里一起删。
 */
const ANNUAL_REPORT_UNTIL = new Date(2027, 1, 1).getTime();

interface WhatsNewDialogProps {
  open: boolean;
  onClose: () => void;
  /** 新到旧 */
  entries: WhatsNewEntry[];
  /** 启动弹出时传当前版本，标题写「已更新到 vX」；不传是关于页的「近期更新」 */
  updatedTo?: string;
  /** 上次看过的版本，副标题写「自 vX 以来的更新」 */
  since?: string;
}

export function WhatsNewDialog({
  open,
  onClose,
  entries,
  updatedTo,
  since,
}: WhatsNewDialogProps) {
  const { t, i18n } = useTranslation();
  const language = resolveWhatsNewLanguage(i18n.language);
  const [showAll, setShowAll] = useState(false);
  const { data: settings } = useSettingsQuery();
  const [annualReportOpen, setAnnualReportOpen] = useState(false);
  const [shortcutHidden, setShortcutHidden] = useState(
    isAnnualReportShortcutHidden,
  );
  // 只在升级后弹出的摘要里放；关于页的「近期更新」旁边本来就有入口
  const annualReportEntry =
    !!updatedTo &&
    !shortcutHidden &&
    isFeatureEnabled(settings, "usage") &&
    Date.now() < ANNUAL_REPORT_UNTIL;

  const visible = showAll ? entries : entries.slice(0, EXPANDED_VERSIONS);
  const hiddenCount = entries.length - visible.length;

  const openExternal = (url: string) => {
    settingsApi.openExternal(url).catch((error) => {
      console.error("Failed to open changelog:", error);
    });
  };

  const handleViewFull = () => {
    // 只有一个版本就直接打开这一版，多个版本打开更新日志列表
    openExternal(
      changelogUrl(
        language,
        entries.length === 1 ? entries[0].version : undefined,
      ),
    );
    onClose();
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
    >
      <DialogContent
        className="max-w-md"
        zIndex="top"
        {...(since ? {} : { "aria-describedby": undefined })}
      >
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <Sparkles className="h-5 w-5 text-fg-1" />
            {updatedTo
              ? t("whatsNew.updatedTo", { version: updatedTo })
              : t("whatsNew.recentTitle")}
          </DialogTitle>
          {since && (
            <DialogDescription>
              {t("whatsNew.since", { version: since })}
            </DialogDescription>
          )}
        </DialogHeader>
        {/* flex-auto 而不是 flex-1：DialogContent 是 h-fit，WebKit（macOS / Linux）算高度时把
            flex-basis: 0% 的正文按 0 计，弹窗只剩标题和按钮那么高，日志被截成一行 */}
        <div className="min-h-0 flex-auto space-y-5 overflow-y-auto px-6 py-4">
          {annualReportEntry && (
            // 叉放在正文右侧的留白（px-6）里，入口才能和下面的内容一样宽
            <div className="relative">
              <AnnualReportEntryButton
                className="w-full"
                onClick={() => {
                  onClose();
                  setAnnualReportOpen(true);
                }}
              />
              <Button
                type="button"
                variant="quiet"
                size="icon-compact"
                className="absolute left-full top-1/2 h-6 w-6 -translate-y-1/2"
                onClick={() => {
                  setShortcutHidden(true);
                  hideAnnualReportShortcut();
                }}
                aria-label={t("common.close")}
                title={t("common.close")}
              >
                <X className="h-3.5 w-3.5" />
              </Button>
            </div>
          )}
          {visible.map((entry) => (
            <section key={entry.version}>
              <div className="flex items-center justify-between gap-3">
                <h3 className="text-strong tabular-nums text-fg-1">
                  v{entry.version}
                </h3>
                <button
                  type="button"
                  className="inline-flex items-center gap-1 text-caption text-fg-2 hover:text-fg-1"
                  onClick={() =>
                    openExternal(changelogUrl(language, entry.version))
                  }
                >
                  {t("whatsNew.versionDetails")}
                  <ExternalLink className="h-3 w-3" />
                </button>
              </div>
              <ul className="mt-2 space-y-1.5">
                {entry.items.map((item, index) => (
                  <li
                    key={index}
                    className="flex items-start gap-2 text-body text-fg-1"
                  >
                    <span className="mt-0.5 shrink-0 rounded-control bg-subtle px-1.5 text-badge text-fg-2">
                      {t(`whatsNew.types.${item.type}`)}
                    </span>
                    <span className="min-w-0">{item[language]}</span>
                  </li>
                ))}
              </ul>
            </section>
          ))}
          {hiddenCount > 0 && (
            <button
              type="button"
              className="inline-flex items-center gap-1 text-caption text-fg-2 hover:text-fg-1"
              onClick={() => setShowAll(true)}
            >
              <ChevronRight className="h-3.5 w-3.5" />
              {t("whatsNew.showEarlier", { count: hiddenCount })}
            </button>
          )}
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={handleViewFull}>
            {t("whatsNew.viewFull")}
          </Button>
          <Button onClick={onClose}>{t("whatsNew.confirm")}</Button>
        </DialogFooter>
      </DialogContent>
      {/* 放在 DialogContent 外面：摘要关掉后年度报告还要留着 */}
      {annualReportOpen && (
        <AnnualReportModal open onOpenChange={setAnnualReportOpen} />
      )}
    </Dialog>
  );
}

/**
 * 启动时的更新摘要：当前版本比 settings.json 里记的 whatsNewSeenVersion 新，
 * 就把这之间有内容的版本弹给用户看，关掉后记下当前版本。
 * 排在首次运行教程和「界面改版了」后面，那两个确认时会顺手记下当前版本，不会接着弹；
 * 这次启动弹过首次运行教程的话，整个会话都不弹。
 */
export function WhatsNewNotice() {
  const queryClient = useQueryClient();
  const { data: settings } = useSettingsQuery();
  const newLayoutPending = useNewLayoutNoticePending(settings);
  const { data: currentVersion } = useQuery({
    queryKey: ["app-version"],
    queryFn: () => getVersion(),
    staleTime: Infinity,
  });
  const [closed, setClosed] = useState(false);
  const stampedRef = useRef(false);
  // 这次启动弹的教程代替了更新摘要（新装、从 3.x 升上来）：整个会话都不弹摘要，
  // 教程确认后只静默记下当前版本。教程确认时本来就会记下版本，这里兜住它读不到版本、
  // 没记上的情况。4.x 老用户不在此列，教程结束后照常弹摘要。
  const [firstRunSession, setFirstRunSession] = useState(false);
  if (
    !firstRunSession &&
    settings != null &&
    isTourPending(settings) &&
    tourReplacesWhatsNew(settings)
  ) {
    setFirstRunSession(true);
  }

  const seen = settings?.whatsNewSeenVersion;
  const due =
    settings != null &&
    !isTourPending(settings) &&
    newLayoutPending === false &&
    !!currentVersion &&
    isNewerThanSeen(currentVersion, seen);

  const entries = useMemo(
    () =>
      due && currentVersion
        ? entriesSince(WHATS_NEW_ENTRIES, seen, currentVersion)
        : [],
    [due, seen, currentVersion],
  );

  // 打开时把内容定格：确认后设置刷新、区间变空，关闭动画里内容不会被清掉
  const [shown, setShown] = useState<{
    entries: WhatsNewEntry[];
    since?: string;
  } | null>(null);
  if (shown === null && entries.length > 0 && !firstRunSession) {
    setShown({ entries, since: seen });
  }

  const acknowledge = useCallback(async () => {
    setClosed(true);
    if (!settings || !currentVersion) return;
    try {
      const { webdavSync: _, ...rest } = settings;
      await settingsApi.save({
        ...rest,
        whatsNewSeenVersion: markSeen(
          settings.whatsNewSeenVersion,
          currentVersion,
        ),
      });
      await queryClient.invalidateQueries({ queryKey: ["settings"] });
    } catch (error) {
      console.error("Failed to save whatsNewSeenVersion:", error);
    }
  }, [settings, currentVersion, queryClient]);

  // 区间里没有可显示的内容、或者是首次运行：静默记下当前版本，下次升级才有准确的起点
  const silent = entries.length === 0 || firstRunSession;
  useEffect(() => {
    if (!due || !silent || stampedRef.current) return;
    stampedRef.current = true;
    void acknowledge();
  }, [due, silent, acknowledge]);

  if (!shown) return null;

  return (
    <WhatsNewDialog
      open={!closed}
      onClose={() => void acknowledge()}
      entries={shown.entries}
      updatedTo={currentVersion}
      since={shown.since}
    />
  );
}
