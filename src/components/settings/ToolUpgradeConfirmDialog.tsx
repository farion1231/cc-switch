import { useEffect, useRef } from "react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { AlertTriangle } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { ToolInstallationReport } from "@/lib/api/settings";
import { ToolInstallRow } from "./ToolInstallRow";

export type ToolUpgradePreview = Pick<
  ToolInstallationReport,
  | "tool"
  | "installs"
  | "command"
  | "anchored"
  | "update_plan"
  | "confirmation_token"
> & { target_version?: string | null };

interface ToolUpgradeConfirmDialogProps {
  isOpen: boolean;
  plans: ToolUpgradePreview[];
  displayName: (tool: string) => string;
  onConfirm: () => void;
  onCancel: () => void;
}

export function ToolUpgradeConfirmDialog({
  isOpen,
  plans,
  displayName,
  onConfirm,
  onCancel,
}: ToolUpgradeConfirmDialogProps) {
  const { t } = useTranslation();
  const titleRef = useRef<HTMLHeadingElement>(null);

  // 队首切换后移开操作按钮的焦点，按住 Enter/Space 不能继续处理下一项。
  useEffect(() => {
    if (isOpen) titleRef.current?.focus();
  }, [isOpen, plans]);

  return (
    <Dialog
      open={isOpen}
      onOpenChange={(open) => {
        if (!open) onCancel();
      }}
    >
      <DialogContent
        className="max-w-2xl"
        zIndex="alert"
        onOpenAutoFocus={(event) => {
          event.preventDefault();
          titleRef.current?.focus();
        }}
      >
        <DialogHeader>
          <DialogTitle ref={titleRef} tabIndex={-1}>
            {t("settings.toolUpgradeConfirmTitle")}
          </DialogTitle>
          <DialogDescription>
            {t("settings.toolUpgradeConfirmHint")}
          </DialogDescription>
        </DialogHeader>

        <div className="min-h-0 space-y-2 overflow-y-auto px-6">
          {plans.map((plan) => (
            <div
              key={`${plan.tool}:${plan.update_plan?.path ?? ""}`}
              className="space-y-2 rounded-control border border-border p-3"
            >
              <div className="text-body font-medium">
                {displayName(plan.tool)}
              </div>
              {!plan.anchored && (
                <div className="flex items-start gap-2 rounded-control bg-warning-soft px-3 py-2 text-caption text-warning-text">
                  <AlertTriangle
                    aria-hidden="true"
                    strokeWidth={1.5}
                    className="mt-px h-4 w-4 shrink-0"
                  />
                  <span className="min-w-0">
                    {t("settings.toolUpgradeUnanchoredHint")}
                  </span>
                </div>
              )}
              <ul className="space-y-1">
                {plan.installs.map((inst) => (
                  <li key={inst.path}>
                    <ToolInstallRow
                      inst={inst}
                      badgeClassName="bg-subtle"
                      updateTarget={
                        plan.update_plan
                          ? plan.update_plan.path === inst.path
                          : plan.anchored && inst.is_path_default
                      }
                    />
                  </li>
                ))}
              </ul>
              {plan.command && (
                <div className="space-y-1">
                  <div className="text-caption text-fg-2">
                    {t("settings.toolUpgradeWillRun")}
                  </div>
                  <pre className="whitespace-pre-wrap rounded-control bg-subtle px-3 py-2 font-mono text-caption text-fg-1 [overflow-wrap:anywhere]">
                    <code>{plan.command}</code>
                  </pre>
                </div>
              )}
            </div>
          ))}
        </div>

        <DialogFooter>
          <Button
            variant="neutral"
            onClick={(event) => {
              if (event.detail <= 1) onCancel();
            }}
          >
            {t("common.cancel")}
          </Button>
          <Button
            onClick={(event) => {
              // 第二次 click 可能已经面对下一项计划，不能把双击视作两次授权。
              if (event.detail <= 1) onConfirm();
            }}
          >
            {t("settings.toolUpgradeConfirmBtn")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
