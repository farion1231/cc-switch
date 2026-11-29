import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import type { GatewayImportCandidate } from "@/types/gateway";
import { extractErrorMessage } from "@/utils/errorUtils";

interface Props {
  open: boolean;
  candidates: GatewayImportCandidate[];
  loading: boolean;
  busy: boolean;
  onClose: () => void;
  onApply: (candidates: GatewayImportCandidate[]) => Promise<void>;
}

/**
 * 导入预览：逐条显示来源、协议、地址和模型，用户勾选后才写入网关目录。
 * API Key 不会复制，导入后需要在网关页补填一次。
 */
export function GatewayImportDialog({
  open,
  candidates,
  loading,
  busy,
  onClose,
  onApply,
}: Props) {
  const { t } = useTranslation();
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [error, setError] = useState<string | null>(null);
  // 每次重新打开都清空上一轮的勾选和错误，避免旧状态误导。
  useEffect(() => {
    if (open) setError(null);
  }, [open]);
  if (!open) return null;

  const toggle = (ref: string) =>
    setSelected((current) => {
      const next = new Set(current);
      if (next.has(ref)) next.delete(ref);
      else next.add(ref);
      return next;
    });
  const keyOf = (candidate: GatewayImportCandidate) =>
    `${candidate.sourceKind}:${candidate.sourceRef}`;
  const selectable = candidates.filter(
    (candidate) => !candidate.alreadyImported,
  );
  const chosen = selectable.filter((candidate) =>
    selected.has(keyOf(candidate)),
  );

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/40 p-6">
      <div className="max-h-[80vh] w-full max-w-3xl overflow-hidden rounded-dialog border border-border bg-surface shadow-v7-lg">
        <div className="border-b border-border px-5 py-4">
          <h2 className="text-title">
            {t("gatewayImport.title", { defaultValue: "导入现有供应商" })}
          </h2>
          <p className="mt-1 text-caption text-fg-2">
            {t("gatewayImport.description", {
              defaultValue:
                "只导入来源、协议、模型和账号引用。API Key 不会复制，导入后请到「账号」页补填；订阅账号由授权中心管理。",
            })}
          </p>
        </div>
        <div className="max-h-[52vh] overflow-y-auto px-5 py-3">
          {error && (
            <div
              role="alert"
              className="mb-3 rounded-control border border-danger/40 bg-danger/5 px-3 py-2 text-caption text-danger"
            >
              {error}
            </div>
          )}
          {loading ? (
            <div className="text-body text-fg-2">{t("common.loading")}</div>
          ) : candidates.length === 0 ? (
            <div className="rounded-card border border-dashed border-border px-4 py-8 text-center text-body text-fg-2">
              {t("gatewayImport.empty", {
                defaultValue: "没有可导入的现有供应商。",
              })}
            </div>
          ) : (
            <div className="space-y-2">
              {candidates.map((candidate) => {
                const key = keyOf(candidate);
                const disabled =
                  candidate.alreadyImported && !candidate.changed;
                return (
                  <label
                    key={key}
                    className="flex items-start gap-3 rounded-card border border-border bg-app px-3 py-2"
                  >
                    <input
                      type="checkbox"
                      className="mt-1"
                      disabled={disabled || busy}
                      checked={selected.has(key) || disabled}
                      onChange={() => toggle(key)}
                    />
                    <span className="min-w-0 flex-1">
                      <span className="flex flex-wrap items-center gap-2">
                        <span className="text-body font-medium text-fg-1">
                          {candidate.displayName}
                        </span>
                        <span className="text-caption text-fg-3">
                          {candidate.sourceKind} · {candidate.protocol}
                        </span>
                        {candidate.alreadyImported && (
                          <span className="rounded-control bg-subtle px-1.5 py-0.5 text-badge text-fg-2">
                            {t("gatewayImport.imported", {
                              defaultValue: "已导入",
                            })}
                          </span>
                        )}
                        {candidate.changed && (
                          <span className="rounded-control bg-warning-soft px-1.5 py-0.5 text-badge text-warning-text">
                            {t("gatewayImport.changed", {
                              defaultValue: "来源已变化",
                            })}
                          </span>
                        )}
                        {candidate.needsApiKey && !disabled && (
                          <span className="rounded-control bg-action-soft px-1.5 py-0.5 text-badge text-action-text">
                            {t("gatewayImport.needsKey", {
                              defaultValue: "导入后补填密钥",
                            })}
                          </span>
                        )}
                      </span>
                      <span className="mt-1 block truncate font-mono text-caption text-fg-3">
                        {candidate.baseUrl}
                      </span>
                      {candidate.models.length > 0 && (
                        <span className="mt-1 block truncate text-caption text-fg-2">
                          {candidate.models.join("、")}
                        </span>
                      )}
                    </span>
                  </label>
                );
              })}
            </div>
          )}
        </div>
        <div className="flex items-center justify-between gap-2 border-t border-border px-5 py-3">
          <span className="text-caption text-fg-3">
            {t("gatewayImport.selected", {
              defaultValue: "已选 {{count}} 项",
              count: chosen.length,
            })}
          </span>
          <div className="flex gap-2">
            <Button size="compact" variant="quiet" onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button
              size="compact"
              variant="solid"
              disabled={chosen.length === 0 || busy}
              onClick={() => {
                setError(null);
                void onApply(chosen).catch((reason) =>
                  setError(extractErrorMessage(reason) || String(reason)),
                );
              }}
            >
              {t("gatewayImport.apply", { defaultValue: "导入所选" })}
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
}
