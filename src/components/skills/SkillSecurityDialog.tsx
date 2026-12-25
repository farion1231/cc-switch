import { useTranslation } from "react-i18next";
import {
  AlertTriangle,
  ExternalLink,
  FolderOpen,
  ShieldAlert,
  ShieldCheck,
  Trash2,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { V7Dialog } from "@/components/mcp/formBits";
import type {
  SecuritySeverity,
  SecurityVerdict,
  SkillSecurityAuditResult,
  SkillSecurityFinding,
} from "@/lib/api/skills";
import { cn } from "@/lib/utils";

interface SkillSecurityDialogProps {
  open: boolean;
  mode: "confirm" | "report";
  skillName: string;
  audit: SkillSecurityAuditResult | null;
  pending?: boolean;
  /** report 模式下展示来源（仓库 owner/name 或本地） */
  sourceLabel?: string;
  /** report 模式下展示本地目录名 */
  directory?: string;
  /** report 模式下展示当前已启用该 Skill 的应用名称列表 */
  enabledApps?: string[];
  /** report 模式下点击查看来源仓库/文档 */
  onOpenSource?: () => void;
  /** report 模式下点击在文件管理器打开目录 */
  onOpenDir?: () => void;
  /** report 模式下点击卸载此 Skill（衔接原生备份卸载确认） */
  onUninstall?: () => void;
  onConfirm?: () => void;
  onClose: () => void;
}

const SEVERITY_BADGE_CLASS: Record<SecuritySeverity, string> = {
  critical: "bg-danger-soft text-danger-text",
  high: "bg-danger-soft text-danger-text",
  medium: "bg-warning-soft text-warning-text",
  low: "bg-subtle text-fg-2",
  info: "bg-subtle text-fg-2",
};

const VERDICT_BADGE_CLASS: Record<SecurityVerdict, string> = {
  block: "bg-danger-soft text-danger-text",
  warn: "bg-warning-soft text-warning-text",
  pass: "bg-success-soft text-success-text",
};

function formatLocation(finding: SkillSecurityFinding): string {
  return finding.line > 0 ? `${finding.file}:${finding.line}` : finding.file;
}

/**
 * Skill 静态安全体检详情 / 安装前高危确认对话框
 *
 * - `confirm` 模式：安装（仓库 / ZIP）被高危拦截时弹出，默认聚焦「取消」，需用户明确点击强装
 * - `report` 模式：已安装 Skills 一键安全体检后点击风险徽章查看明细
 */
export function SkillSecurityDialog({
  open,
  mode,
  skillName,
  audit,
  pending = false,
  sourceLabel,
  directory,
  enabledApps,
  onOpenSource,
  onOpenDir,
  onUninstall,
  onConfirm,
  onClose,
}: SkillSecurityDialogProps) {
  const { t } = useTranslation();

  if (!audit) return null;

  const isConfirm = mode === "confirm";
  const VerdictIcon =
    audit.verdict === "block"
      ? ShieldAlert
      : audit.verdict === "warn"
        ? AlertTriangle
        : ShieldCheck;
  const verdictIconClass =
    audit.verdict === "block"
      ? "text-danger-text"
      : audit.verdict === "warn"
        ? "text-warning-text"
        : "text-success-text";

  return (
    <V7Dialog
      open={open}
      width={560}
      onOpenChange={(next) => {
        if (!next && !pending) onClose();
      }}
    >
      <div className="flex items-start gap-2.5">
        <VerdictIcon
          className={cn("mt-0.5 h-5 w-5 shrink-0", verdictIconClass)}
          strokeWidth={2}
        />
        <div className="flex min-w-0 flex-1 flex-col gap-1">
          <DialogTitle className="text-section [overflow-wrap:anywhere]">
            {isConfirm
              ? t("skills.security.confirmTitle", { name: skillName })
              : t("skills.security.reportTitle", { name: skillName })}
          </DialogTitle>
          <DialogDescription className="text-body text-fg-2">
            {isConfirm
              ? t("skills.security.confirmDescription")
              : t("skills.security.reportDescription")}
          </DialogDescription>
        </div>
      </div>

      {/* 体检摘要条 */}
      <div className="flex flex-wrap items-center gap-2 rounded-control border border-border bg-subtle px-3 py-2 text-caption text-fg-2">
        <span
          className={cn(
            "inline-flex items-center rounded-full px-2 py-0.5 text-badge font-semibold",
            VERDICT_BADGE_CLASS[audit.verdict],
          )}
        >
          {t(`skills.security.verdict.${audit.verdict}`)}
        </span>
        <span className="tabular-nums">
          {t("skills.security.score", { score: audit.score })}
        </span>
        <span aria-hidden="true">·</span>
        <span className="tabular-nums">
          {t("skills.security.scannedFiles", { count: audit.scannedFiles })}
        </span>
        {audit.scriptCount > 0 && (
          <>
            <span aria-hidden="true">·</span>
            <span className="tabular-nums">
              {t("skills.security.scriptCount", { count: audit.scriptCount })}
            </span>
          </>
        )}
      </div>

      {/* report 模式下展示来源、本地目录与当前启用的应用，方便溯源与判断影响面 */}
      {!isConfirm && (sourceLabel || directory || enabledApps) && (
        <div className="flex flex-col gap-1.5 rounded-control border border-border bg-surface px-3 py-2 text-caption text-fg-2">
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
            {sourceLabel && (
              <div className="flex min-w-0 items-center gap-1.5">
                <span className="shrink-0 text-fg-3">
                  {t("skills.security.sourceLabel")}
                </span>
                {onOpenSource ? (
                  <button
                    type="button"
                    onClick={onOpenSource}
                    className="inline-flex min-w-0 items-center gap-1 truncate font-mono text-fg-1 underline decoration-border-strong underline-offset-[3px] hover:text-action-text focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <span className="truncate">{sourceLabel}</span>
                    <ExternalLink
                      className="h-3 w-3 shrink-0"
                      strokeWidth={1.75}
                    />
                  </button>
                ) : (
                  <span className="truncate font-medium text-fg-1">
                    {sourceLabel}
                  </span>
                )}
              </div>
            )}
            {directory && (
              <div className="flex min-w-0 items-center gap-1.5">
                <span className="shrink-0 text-fg-3">
                  {t("skills.security.folderLabel")}
                </span>
                <code className="truncate rounded bg-subtle px-1.5 py-0.5 font-mono text-fg-1">
                  {directory}
                </code>
              </div>
            )}
            {onOpenDir && (
              <Button
                type="button"
                variant="quiet"
                size="compact"
                className="ms-auto h-6 shrink-0 px-2 text-caption"
                onClick={onOpenDir}
              >
                <FolderOpen className="h-3.5 w-3.5" strokeWidth={1.75} />
                {t("skillsPage.openDir")}
              </Button>
            )}
          </div>
          {enabledApps && (
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="shrink-0 text-fg-3">
                {t("skills.security.enabledAppsLabel")}
              </span>
              {enabledApps.length > 0 ? (
                enabledApps.map((appName) => (
                  <span
                    key={appName}
                    className="rounded bg-subtle px-1.5 py-0.5 text-fg-1"
                  >
                    {appName}
                  </span>
                ))
              ) : (
                <span className="text-fg-3">{t("mcpPage.notEnabled")}</span>
              )}
            </div>
          )}
        </div>
      )}

      {/* 命中项列表 */}
      {audit.findings.length === 0 ? (
        <div className="rounded-control border border-border bg-subtle px-3.5 py-4 text-center text-body text-fg-2">
          {t("skills.security.noFindings")}
        </div>
      ) : (
        <ul
          aria-label={t("skills.security.findingsListAria")}
          className="max-h-[42vh] space-y-2 overflow-y-auto pe-1 [scrollbar-width:thin]"
        >
          {audit.findings.map((finding, index) => {
            const ruleReason = t(`skills.security.rules.${finding.ruleId}`, {
              defaultValue: finding.message,
            });
            return (
              <li
                key={`${finding.ruleId}:${finding.file}:${finding.line}:${index}`}
                className="flex flex-col gap-1.5 rounded-control border border-border bg-surface p-3"
              >
                <div className="flex flex-wrap items-center gap-2">
                  <span
                    className={cn(
                      "inline-flex shrink-0 items-center rounded-full px-2 py-0.5 text-badge font-semibold uppercase",
                      SEVERITY_BADGE_CLASS[finding.severity],
                    )}
                  >
                    {t(`skills.security.severity.${finding.severity}`)}
                  </span>
                  <span className="font-mono text-caption text-fg-3 break-all">
                    {formatLocation(finding)}
                  </span>
                </div>
                <p className="m-0 text-body text-fg-1">{ruleReason}</p>
                {finding.snippet && (
                  <code className="block rounded-[6px] bg-subtle px-2.5 py-1.5 font-mono text-caption text-fg-2 break-all">
                    {finding.snippet}
                  </code>
                )}
              </li>
            );
          })}
        </ul>
      )}

      {/* 外链域名清单（仅当存在时展示） */}
      {audit.externalDomains.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5 text-caption text-fg-3">
          <span className="shrink-0">
            {t("skills.security.externalDomains")}
          </span>
          {audit.externalDomains.slice(0, 6).map((domain) => (
            <span
              key={domain}
              className="rounded bg-subtle px-1.5 py-0.5 font-mono text-fg-2"
            >
              {domain}
            </span>
          ))}
          {audit.externalDomains.length > 6 && (
            <span>+{audit.externalDomains.length - 6}</span>
          )}
        </div>
      )}

      <div className="flex flex-wrap justify-end gap-2 pt-1">
        {isConfirm ? (
          <>
            <Button
              type="button"
              variant="neutral"
              size="regular"
              autoFocus
              disabled={pending}
              onClick={onClose}
            >
              {t("common.cancel")}
            </Button>
            <Button
              type="button"
              variant="destructive"
              size="regular"
              disabled={pending}
              onClick={onConfirm}
            >
              {t("skills.security.installAnyway")}
            </Button>
          </>
        ) : (
          <>
            <Button
              type="button"
              variant="neutral"
              size="regular"
              autoFocus
              onClick={onClose}
            >
              {t("common.close")}
            </Button>
            {onUninstall && (
              <Button
                type="button"
                variant="destructive"
                size="regular"
                disabled={pending}
                onClick={onUninstall}
              >
                <Trash2 className="h-4 w-4" strokeWidth={2} />
                {t("skills.uninstall")}
              </Button>
            )}
          </>
        )}
      </div>
    </V7Dialog>
  );
}
