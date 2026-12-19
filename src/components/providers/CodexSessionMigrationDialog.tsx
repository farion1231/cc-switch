import { AlertTriangle, CheckCircle2, Loader2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { useTauriEvent } from "@/hooks/useTauriEvent";
import { settingsApi, type CodexSessionPreview } from "@/lib/api/settings";
import type { CodexHistorySplitHint } from "@/lib/api/providers";
import { toast } from "@/lib/toast";
import { CODEX_HISTORY_SPLIT_EVENT } from "@/utils/codexHistorySplitHint";

type Request = { hint: CodexHistorySplitHint | null };
type Phase =
  | "previewing"
  | "checking"
  | "running"
  | "ready"
  | "checkFailed"
  | "moving"
  | "failed";
const prefix = "notifications.codexHistorySplit.";

export function CodexSessionMigrationDialog() {
  const { t } = useTranslation();
  const [request, setRequest] = useState<Request | null>(null);
  const [preview, setPreview] = useState<CodexSessionPreview | null>(null);
  const [phase, setPhase] = useState<Phase>("previewing");
  const [detail, setDetail] = useState("");
  const busy = useRef(false);
  const stopPolling = useRef<() => void>(() => {});

  function open(hint: CodexHistorySplitHint | null) {
    if (busy.current) return;
    stopPolling.current();
    setPreview(null);
    setDetail("");
    setPhase("previewing");
    setRequest({ hint });
  }

  useTauriEvent<CodexHistorySplitHint>(CODEX_HISTORY_SPLIT_EVENT, open);
  useEffect(() => {
    const listener = (event: Event) =>
      open((event as CustomEvent<CodexHistorySplitHint | null>).detail);
    window.addEventListener(CODEX_HISTORY_SPLIT_EVENT, listener);
    return () =>
      window.removeEventListener(CODEX_HISTORY_SPLIT_EVENT, listener);
  }, []);

  useEffect(() => {
    if (!request || busy.current) return;
    let active = true;
    let timer: number | undefined;
    let wasRunning = false;
    // The normal fast path stays silent when there is nothing to move.
    const slowPreview = window.setTimeout(() => {
      if (active && request.hint) toast.info(t(prefix + "previewing"));
    }, 800);
    const poll = async () => {
      if (!active || busy.current) return;
      try {
        const running = await settingsApi.isCodexProcessRunning();
        if (!active || busy.current) return;
        if (wasRunning && !running) {
          // Exiting Codex may flush new sessions or change file timestamps.
          // Recount them before enabling confirmation.
          setPhase("previewing");
          wasRunning = false;
          await loadPreview();
          return;
        }
        wasRunning = running;
        setPhase(running ? "running" : "ready");
        // Schedule after completion. Background checks never replace a stable state.
        timer = window.setTimeout(poll, 1500);
      } catch {
        if (active && !busy.current) setPhase("checkFailed");
      }
    };
    stopPolling.current = () => {
      active = false;
      window.clearTimeout(timer);
      window.clearTimeout(slowPreview);
    };
    const loadPreview = () =>
      settingsApi
        .previewCodexSessionBucket()
        .then((result) => {
          window.clearTimeout(slowPreview);
          if (!active) return;
          if (
            request.hint &&
            request.hint.currentBucket !== result.currentBucket
          ) {
            setRequest(null);
            return;
          }
          if (!result.count) {
            setRequest(null);
            if (request.hint)
              toast.success(t("notifications.codexRestartRequired"));
            else toast.info(t(prefix + "migrationNothing"));
            return;
          }
          setPreview(result);
          setPhase("checking");
          void poll();
        })
        .catch((error: unknown) => {
          window.clearTimeout(slowPreview);
          if (!active) return;
          setDetail(String(error));
          setPhase("failed");
        });
    void loadPreview();
    return stopPolling.current;
  }, [request, t]);

  const cancel = () => {
    if (busy.current) return;
    stopPolling.current();
    setRequest(null);
    if (request?.hint && phase !== "failed")
      toast.success(t("notifications.codexRestartRequired"));
  };

  const confirm = async () => {
    if (!preview || phase !== "ready" || busy.current) return;
    stopPolling.current();
    busy.current = true;
    setPhase("moving");
    try {
      const count = await settingsApi.migrateCodexSessionBucket(
        preview.previewId,
      );
      setRequest(null);
      toast.success(t(prefix + "migrationFinished", { count }), {
        duration: 10000,
        closeButton: true,
      });
    } catch (error) {
      if (String(error) === "codex_running") {
        busy.current = false;
        open(null);
        return;
      }
      setDetail(String(error));
      setPhase("failed");
    } finally {
      busy.current = false;
    }
  };

  if (!request || (request.hint && phase === "previewing" && !preview))
    return null;
  const rollbackFailed =
    phase === "failed" && detail.startsWith("rollback_failed:");
  const retry = phase === "failed" || phase === "checkFailed";
  const pending =
    phase === "previewing" || phase === "checking" || phase === "moving";
  const label = (bucket: string) =>
    t(prefix + (bucket === "openai" ? "officialBucket" : "thirdPartyBucket"));
  const status = () => {
    if (phase !== "failed") return t(prefix + phase);
    if (
      detail === "history_changed" ||
      detail === "unsupported_bucket" ||
      detail === "unsupported_index"
    )
      return t(prefix + "changed");
    if (detail === "process_check_failed") return t(prefix + "checkFailed");
    if (detail.startsWith("rollback_failed:"))
      return t(prefix + "rollback", {
        path: detail.slice("rollback_failed:".length),
      });
    return t(prefix + "failed", { error: detail });
  };

  return (
    <Dialog
      open
      onOpenChange={(value) => {
        if (!value) cancel();
      }}
    >
      <DialogContent
        className="max-w-lg overflow-y-auto [overflow-wrap:anywhere]"
        zIndex="top"
        onEscapeKeyDown={(event) => {
          if (busy.current) event.preventDefault();
        }}
      >
        <DialogHeader>
          <DialogTitle>{t(prefix + "migrationDialogTitle")}</DialogTitle>
          <DialogDescription className="leading-relaxed">
            {preview
              ? t(prefix + "migrationDialogMessage", {
                  count: preview.count,
                  archived: preview.archived,
                  previous: label(preview.previousBucket),
                  current: preview.providerName
                    ? `${label(preview.currentBucket)} (${preview.providerName})`
                    : label(preview.currentBucket),
                })
              : t(prefix + "manual")}
          </DialogDescription>
        </DialogHeader>
        <div className="space-y-3 px-6 text-sm leading-relaxed text-fg-2">
          {preview && (
            <>
              <p>{t(prefix + "local")}</p>
              <p>{t(prefix + "skip")}</p>
            </>
          )}
          <div
            role="status"
            aria-live="polite"
            aria-atomic="true"
            className="flex items-start gap-2 rounded-control bg-subtle px-3 py-2.5 text-fg-1"
          >
            {pending ? (
              <Loader2
                aria-hidden
                className="mt-0.5 size-4 shrink-0 animate-spin motion-reduce:animate-none"
              />
            ) : phase === "ready" ? (
              <CheckCircle2
                aria-hidden
                className="mt-0.5 size-4 shrink-0 text-success"
              />
            ) : (
              <AlertTriangle
                aria-hidden
                className="mt-0.5 size-4 shrink-0 text-warning"
              />
            )}
            <span>{status()}</span>
          </div>
        </div>
        <DialogFooter className="flex-wrap">
          <Button
            variant="neutral"
            disabled={phase === "moving"}
            onClick={cancel}
            className="h-auto min-h-[var(--h-control)] whitespace-normal"
          >
            {t(
              preview && !retry
                ? prefix + "migrationDialogCancel"
                : "common.close",
            )}
          </Button>
          {!rollbackFailed && (
            <Button
              disabled={!retry && phase !== "ready"}
              onClick={() => (retry ? open(null) : void confirm())}
              className="h-auto min-h-[var(--h-control)] whitespace-normal bg-inverse text-inverse-fg hover:bg-inverse-hover"
            >
              {t(retry ? "common.retry" : prefix + "migrationDialogConfirm")}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
