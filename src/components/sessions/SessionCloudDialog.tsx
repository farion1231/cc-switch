import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { open } from "@tauri-apps/plugin-dialog";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  sessionCloudApi,
  type CloudSession,
  type SessionCloudOptions,
} from "@/lib/api/sessionCloud";
import { extractErrorMessage } from "@/utils/errorUtils";
import { SessionMarkdown } from "./reader/SessionMarkdown";

import type { SessionMeta } from "@/types";
import { formatSessionTitle } from "./utils";

export function SessionCloudDialog({
  sessions,
  onClose,
}: {
  sessions: SessionMeta[];
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const query = useQueryClient();
  const [options, setOptions] = useState<SessionCloudOptions>();
  const [entries, setEntries] = useState<CloudSession[]>([]);
  const [skippedDevices, setSkippedDevices] = useState(0);
  const [selected, setSelected] = useState("");
  const [previewClient, setPreviewClient] = useState("Codex");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const [preview, setPreview] = useState<
    { role: string; content: string }[] | null
  >(null);
  useEffect(() => {
    let active = true;
    sessionCloudApi
      .options()
      .then((value) => {
        if (active) setOptions(value);
      })
      .catch((e) => {
        if (active) setError(extractErrorMessage(e));
      });
    return () => {
      active = false;
    };
  }, []);
  const eligible = sessions.filter(
    (s) => ["claude", "codex"].includes(s.providerId) && s.sourcePath,
  );
  async function run(operation: () => Promise<void>) {
    if (pending) return;
    setPending(true);
    setError("");
    setMessage("");
    try {
      await operation();
    } catch (e) {
      setError(extractErrorMessage(e));
    } finally {
      setPending(false);
    }
  }
  async function save(next: SessionCloudOptions) {
    await sessionCloudApi.save(next);
    setOptions(next);
    setEntries([]);
    setSkippedDevices(0);
    setPreview(null);
  }
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !pending) onClose();
      }}
    >
      <DialogContent className="max-w-[680px] gap-0">
        <DialogHeader>
          <DialogTitle>{t("sessionCloud.title")}</DialogTitle>
          <DialogDescription>{t("sessionCloud.description")}</DialogDescription>
        </DialogHeader>
        <div className="min-h-0 flex-auto space-y-4 overflow-y-auto px-6">
          <p className="m-0 text-body text-fg-2">{t("sessionCloud.setup")}</p>
          <div className="flex items-center justify-between gap-4">
            <Label htmlFor={`${id}-enabled`}>{t("sessionCloud.enable")}</Label>
            <Switch
              id={`${id}-enabled`}
              checked={options?.enabled ?? false}
              disabled={pending || !options}
              onCheckedChange={(enabled) =>
                void run(() => save({ ...options!, enabled }))
              }
            />
          </div>
          {options?.enabled && (
            <>
              <div className="flex items-center justify-between gap-4">
                <Label htmlFor={`${id}-backend`}>
                  {t("sessionCloud.storage")}
                </Label>
                <Select
                  value={options.backend}
                  disabled={pending}
                  onValueChange={(backend) =>
                    void run(() =>
                      save({
                        ...options,
                        backend: backend as SessionCloudOptions["backend"],
                      }),
                    )
                  }
                >
                  <SelectTrigger id={`${id}-backend`} className="w-44">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="webdav">WebDAV</SelectItem>
                    <SelectItem value="s3">S3 / OSS / COS</SelectItem>
                  </SelectContent>
                </Select>
              </div>
              <div className="flex items-center justify-between gap-4">
                <div>
                  <Label htmlFor={`${id}-auto`}>
                    {t("sessionCloud.autoUpload")}
                  </Label>
                  <p className="m-0 mt-1 text-caption text-fg-2">
                    {t("sessionCloud.autoHelp")}
                  </p>
                </div>
                <Switch
                  id={`${id}-auto`}
                  checked={options.autoUpload}
                  disabled={pending}
                  onCheckedChange={(autoUpload) =>
                    void run(() => save({ ...options, autoUpload }))
                  }
                />
              </div>
              <div className="flex items-center gap-2">
                <Select
                  value={selected}
                  disabled={pending}
                  onValueChange={setSelected}
                >
                  <SelectTrigger
                    aria-label={t("sessionCloud.localSession")}
                    className="min-w-0 flex-1"
                  >
                    <SelectValue placeholder={t("sessionCloud.localSession")} />
                  </SelectTrigger>
                  <SelectContent>
                    {eligible.map((s) => (
                      <SelectItem key={s.sourcePath} value={s.sourcePath!}>
                        {s.providerId === "codex" ? "Codex" : "Claude Code"} ·{" "}
                        {formatSessionTitle(s)}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
                <Button
                  variant="solid"
                  size="compact"
                  disabled={pending || !selected}
                  onClick={() =>
                    void run(async () => {
                      const s = eligible.find((s) => s.sourcePath === selected);
                      if (!s?.sourcePath) return;
                      await sessionCloudApi.upload(options.backend, {
                        providerId: s.providerId,
                        sessionId: s.sessionId,
                        sourcePath: s.sourcePath,
                      });
                      setMessage(t("sessionCloud.uploaded"));
                    })
                  }
                >
                  {t("sessionCloud.upload")}
                </Button>
              </div>
              <Button
                variant="neutral"
                size="compact"
                disabled={pending}
                onClick={() =>
                  void run(async () => {
                    const result = await sessionCloudApi.list(options.backend);
                    setEntries(result.sessions);
                    setSkippedDevices(result.skippedDevices);
                    setPreview(null);
                  })
                }
              >
                {t("sessionCloud.refresh")}
              </Button>
              {skippedDevices > 0 && (
                <p role="alert" className="m-0 text-caption text-warning-text">
                  {t("sessionCloud.partialList", { devices: skippedDevices })}
                </p>
              )}
              <div className="max-h-72 overflow-y-auto rounded-panel border border-border">
                {entries.length === 0 ? (
                  <p className="m-0 p-3 text-body text-fg-2">
                    {t("sessionCloud.empty")}
                  </p>
                ) : (
                  entries.map((entry) => (
                    <div
                      key={`${entry.providerId}:${entry.sessionId}:${entry.revision}`}
                      className="flex items-center gap-3 border-b border-border p-3 last:border-0"
                    >
                      <div className="min-w-0 flex-1">
                        <p className="m-0 truncate text-body font-medium">
                          {entry.title || entry.sessionId}
                        </p>
                        <p className="m-0 truncate text-caption text-fg-2">
                          {entry.providerId === "codex"
                            ? "Codex"
                            : "Claude Code"}{" "}
                          · {new Date(entry.createdAt).toLocaleString()} ·{" "}
                          {entry.deviceId.slice(0, 8)}
                        </p>
                        <p className="m-0 truncate text-caption text-fg-3">
                          {entry.projectDir}
                        </p>
                        {entry.conflict && (
                          <p className="m-0 text-caption text-fg-2">
                            {t("sessionCloud.conflict")}
                          </p>
                        )}
                      </div>
                      <Button
                        variant="quiet"
                        size="compact"
                        disabled={pending}
                        onClick={() =>
                          void run(async () => {
                            setPreviewClient(
                              entry.providerId === "codex"
                                ? "Codex"
                                : "Claude Code",
                            );
                            setPreview(
                              await sessionCloudApi.preview(
                                options.backend,
                                entry,
                              ),
                            );
                          })
                        }
                      >
                        {t("sessionCloud.view")}
                      </Button>
                      <Button
                        variant="neutral"
                        size="compact"
                        disabled={pending}
                        onClick={() =>
                          void run(async () => {
                            const dir = await open({
                              directory: true,
                              multiple: false,
                              title: t("sessionCloud.chooseProject"),
                            });
                            if (typeof dir !== "string") return;
                            await sessionCloudApi.restore(
                              options.backend,
                              entry,
                              dir,
                            );
                            await query.invalidateQueries({
                              queryKey: ["sessions"],
                            });
                            setMessage(t("sessionCloud.restored"));
                          })
                        }
                      >
                        {t("sessionCloud.restore")}
                      </Button>
                    </div>
                  ))
                )}
              </div>
              {preview && (
                <div className="max-h-80 overflow-auto rounded-panel border border-border p-3 space-y-4">
                  {preview.map((message, index) => (
                    <div key={index}>
                      <p className="m-0 mb-1 text-caption text-fg-3">
                        {message.role === "user"
                          ? t("sessionManager.you")
                          : previewClient}
                      </p>
                      <SessionMarkdown content={message.content ?? ""} />
                    </div>
                  ))}
                </div>
              )}
            </>
          )}
          {pending && (
            <p role="status" className="m-0 text-body text-fg-2">
              {t("sessionCloud.working")}
            </p>
          )}
          {message && (
            <p role="status" className="m-0 text-body text-fg-2">
              {message}
            </p>
          )}
          {error && (
            <p role="alert" className="m-0 text-body text-danger">
              {error}
            </p>
          )}
        </div>
        <DialogFooter>
          <Button variant="neutral" disabled={pending} onClick={onClose}>
            {t("common.close")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
