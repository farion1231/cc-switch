import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";
import { toast } from "@/lib/toast";
import { usageApi } from "@/lib/api/usage";
import { extractErrorMessage } from "@/utils/errorUtils";
import { resolveUsageRange } from "@/lib/usageRange";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import type {
  LogFilters,
  UsageExportFormat,
  UsageExportScope,
  UsageRangeSelection,
} from "@/types/usage";

interface UsageExportDialogProps {
  isOpen: boolean;
  onClose: () => void;
  /** 当前筛选（"all" 已在调用方归一成 undefined） */
  appType?: string;
  providerName?: string;
  model?: string;
  statusCode?: number;
  range: UsageRangeSelection;
  /** 已本地化的筛选摘要，展示在弹窗里 */
  filterSummary: string;
}

const optionCardClass = (selected: boolean) =>
  cn(
    "flex cursor-pointer items-start gap-2.5 rounded-control border p-2.5 transition-colors",
    selected
      ? "border-border-strong bg-subtle"
      : "border-border hover:bg-subtle/60",
  );

/** 用量页「导出数据」弹窗：选择格式与导出范围，保存对话框与写入由后端完成。 */
export function UsageExportDialog({
  isOpen,
  onClose,
  appType,
  providerName,
  model,
  statusCode,
  range,
  filterSummary,
}: UsageExportDialogProps) {
  const { t } = useTranslation();
  const [format, setFormat] = useState<UsageExportFormat>("xlsx");
  const [scope, setScope] = useState<UsageExportScope>("filtered");
  const [exporting, setExporting] = useState(false);

  const runExport = async () => {
    setExporting(true);
    try {
      // 开始导出时固定时间范围（含「结束于现在」），避免文件生成期间新请求造成不一致。
      const filters: LogFilters | undefined =
        scope === "filtered"
          ? {
              appType,
              providerName,
              model,
              statusCode,
              ...resolveUsageRange(range),
            }
          : undefined;
      const result = await usageApi.exportUsageData(format, scope, filters);
      if (result) {
        toast.success(
          t("usage.export.success", {
            count: result.recordCount,
            path: result.filePath,
          }),
        );
        onClose();
      }
    } catch (error) {
      toast.error(
        t("usage.export.failed", {
          error: extractErrorMessage(error),
        }),
      );
    } finally {
      setExporting(false);
    }
  };

  return (
    <Dialog
      open={isOpen}
      onOpenChange={(open) => {
        if (!open && !exporting) onClose();
      }}
    >
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>{t("usage.export.title")}</DialogTitle>
          <DialogDescription>{t("usage.export.description")}</DialogDescription>
        </DialogHeader>

        <div className="flex min-h-0 flex-col gap-4 overflow-y-auto px-6 pb-1">
          <fieldset className="flex flex-col gap-1.5">
            <legend className="mb-1.5 text-caption font-medium text-fg-2">
              {t("usage.export.formatLabel")}
            </legend>
            <label className={optionCardClass(format === "xlsx")}>
              <input
                type="radio"
                name="usage-export-format"
                value="xlsx"
                aria-label={t("usage.export.formatExcel")}
                checked={format === "xlsx"}
                disabled={exporting}
                onChange={() => setFormat("xlsx")}
                className="mt-0.5"
              />
              <span className="flex min-w-0 flex-col gap-0.5">
                <span className="text-body font-medium text-fg-1">
                  {t("usage.export.formatExcel")}
                </span>
                <span className="text-caption text-fg-3">
                  {t("usage.export.formatExcelHint")}
                </span>
              </span>
            </label>
            <label className={optionCardClass(format === "csv")}>
              <input
                type="radio"
                name="usage-export-format"
                value="csv"
                aria-label={t("usage.export.formatCsv")}
                checked={format === "csv"}
                disabled={exporting}
                onChange={() => setFormat("csv")}
                className="mt-0.5"
              />
              <span className="flex min-w-0 flex-col gap-0.5">
                <span className="text-body font-medium text-fg-1">
                  {t("usage.export.formatCsv")}
                </span>
                <span className="text-caption text-fg-3">
                  {t("usage.export.formatCsvHint")}
                </span>
              </span>
            </label>
          </fieldset>

          <fieldset className="flex flex-col gap-1.5">
            <legend className="mb-1.5 text-caption font-medium text-fg-2">
              {t("usage.export.scopeLabel")}
            </legend>
            <label className={optionCardClass(scope === "filtered")}>
              <input
                type="radio"
                name="usage-export-scope"
                value="filtered"
                aria-label={t("usage.export.scopeFiltered")}
                checked={scope === "filtered"}
                disabled={exporting}
                onChange={() => setScope("filtered")}
                className="mt-0.5"
              />
              <span className="flex min-w-0 flex-col gap-0.5">
                <span className="text-body font-medium text-fg-1">
                  {t("usage.export.scopeFiltered")}
                </span>
                <span className="text-caption text-fg-3">
                  {t("usage.export.currentFilters")}: {filterSummary}
                </span>
              </span>
            </label>
            <label className={optionCardClass(scope === "all")}>
              <input
                type="radio"
                name="usage-export-scope"
                value="all"
                aria-label={t("usage.export.scopeAll")}
                checked={scope === "all"}
                disabled={exporting}
                onChange={() => setScope("all")}
                className="mt-0.5"
              />
              <span className="flex min-w-0 flex-col gap-0.5">
                <span className="text-body font-medium text-fg-1">
                  {t("usage.export.scopeAll")}
                </span>
                <span className="text-caption text-fg-3">
                  {t("usage.export.scopeAllHint")}
                </span>
              </span>
            </label>
          </fieldset>

          <p className="m-0 text-caption leading-relaxed text-fg-3">
            {t("usage.export.privacyNote")}
          </p>
        </div>

        <DialogFooter>
          <Button
            type="button"
            variant="outline"
            size="regular"
            disabled={exporting}
            onClick={onClose}
          >
            {t("common.cancel")}
          </Button>
          <Button
            type="button"
            variant="default"
            size="regular"
            disabled={exporting}
            onClick={() => void runExport()}
          >
            {exporting && (
              <Loader2
                aria-hidden="true"
                className="h-3.5 w-3.5 motion-safe:animate-spin"
              />
            )}
            {exporting ? t("usage.export.exporting") : t("usage.export.action")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
