import { useState } from "react";
import { Loader2, Play, RotateCw, type LucideIcon } from "lucide-react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { Button } from "@/components/ui/button";
import { DropdownMenuItem } from "@/components/ui/dropdown-menu";
import { HoverTip } from "@/components/ui/hover-tip";
import {
  useDesktopAppAction,
  useDesktopAppStatus,
} from "@/hooks/useDesktopAppStatus";
import type { AppId } from "@/lib/api";
import { readLocalCache, writeLocalCache } from "@/lib/localCache";
import { extractErrorMessage } from "@/utils/errorUtils";

interface DesktopAppControlsProps {
  app: AppId;
}

const restartPreferenceKey = (app: AppId) =>
  `skip-desktop-restart-confirm:${app}`;

function skipsRestartConfirmation(app: AppId) {
  return readLocalCache<boolean>(restartPreferenceKey(app)) === true;
}

export function DesktopAppMenuItems({ app }: DesktopAppControlsProps) {
  const { t } = useTranslation();
  const { supported, pendingAction, run } = useDesktopAppAction(app);
  if (!supported) return null;

  return (
    <>
      <DropdownMenuItem
        disabled={pendingAction !== undefined}
        onSelect={() => run("refresh")}
      >
        {t("appPage.desktopApp.refresh")}
      </DropdownMenuItem>
      {skipsRestartConfirmation(app) && (
        <DropdownMenuItem
          onSelect={() => writeLocalCache(restartPreferenceKey(app), false)}
        >
          {t("appPage.desktopApp.restoreRestartPrompt")}
        </DropdownMenuItem>
      )}
    </>
  );
}

interface ControlButtonProps {
  tip: string;
  label: string;
  icon: LucideIcon;
  busy: boolean;
  disabled: boolean;
  onClick: () => void;
}

function ControlButton({
  tip,
  label,
  icon: Icon,
  busy,
  disabled,
  onClick,
}: ControlButtonProps) {
  const button = (
    <Button
      variant="neutral"
      size="compact"
      className="px-2 xl:px-3"
      aria-label={label}
      aria-description={disabled ? tip : undefined}
      disabled={disabled}
      onClick={onClick}
    >
      {busy ? (
        <Loader2 className="h-3.5 w-3.5 animate-spin" />
      ) : (
        <Icon className="h-3.5 w-3.5" />
      )}
      <span className="hidden xl:inline">{label}</span>
    </Button>
  );

  return (
    <HoverTip content={tip}>
      {disabled ? <span className="inline-flex">{button}</span> : button}
    </HoverTip>
  );
}

export function DesktopAppControls({ app }: DesktopAppControlsProps) {
  const { t } = useTranslation();
  const [confirmingRestart, setConfirmingRestart] = useState(false);
  const {
    supported,
    checking,
    checkError,
    installed,
    running,
    launch,
    restart,
    launching,
    restarting,
  } = useDesktopAppStatus(app);

  if (!supported) return null;

  const name = APP_DISPLAY_NAME[app];
  const busy = checking || launching || restarting;
  const startLabel = t("appPage.desktopApp.startApp");
  const restartLabel = t("appPage.desktopApp.restartApp");
  let statusTip: string | undefined;
  if (checking) {
    statusTip = t("appPage.desktopApp.checking", { name });
  } else if (checkError) {
    statusTip = t("appPage.desktopApp.checkFailed", {
      name,
      error: extractErrorMessage(checkError) || t("common.unknown"),
    });
  } else if (!installed) {
    statusTip = t("appPage.desktopApp.notInstalled", { name });
  }

  return (
    <>
      <ControlButton
        tip={
          statusTip ??
          (running
            ? t("appPage.desktopApp.alreadyRunning", { name })
            : startLabel)
        }
        label={startLabel}
        icon={Play}
        busy={launching}
        disabled={busy || !installed || running}
        onClick={launch}
      />
      <ControlButton
        tip={statusTip ?? restartLabel}
        label={restartLabel}
        icon={RotateCw}
        busy={restarting}
        disabled={busy || !installed}
        onClick={() => {
          // 运行状态有短时缓存，不能据此跳过重启确认。
          if (skipsRestartConfirmation(app)) restart();
          else setConfirmingRestart(true);
        }}
      />
      {confirmingRestart && (
        <ConfirmDialog
          isOpen
          title={t("appPage.desktopApp.restartTitle", { name })}
          message={t("appPage.desktopApp.restartWarning")}
          checkboxLabel={t("appPage.desktopApp.skipRestartPrompt", { name })}
          confirmText={t("appPage.desktopApp.confirmRestart")}
          onCancel={() => setConfirmingRestart(false)}
          onConfirm={(skipPrompt) => {
            setConfirmingRestart(false);
            if (!installed || launching || restarting) return;
            if (skipPrompt) writeLocalCache(restartPreferenceKey(app), true);
            restart();
          }}
        />
      )}
    </>
  );
}
