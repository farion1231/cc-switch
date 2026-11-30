import { useState } from "react";
import { useTranslation } from "react-i18next";
import { open } from "@tauri-apps/plugin-dialog";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import { sessionsApi, type RemoteSessionRevision } from "@/lib/api/sessions";
import type { SessionMeta } from "@/types";
import { extractErrorMessage } from "@/utils/errorUtils";
import { formatSessionTitle } from "./utils";

interface SessionSyncDialogProps {
  sessions: SessionMeta[];
  onClose: () => void;
}

/** Mounted only while open, so closing discards the in-memory passphrase. */
export function SessionSyncDialog({
  sessions,
  onClose,
}: SessionSyncDialogProps) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [passphrase, setPassphrase] = useState("");
  const [revisions, setRevisions] = useState<RemoteSessionRevision[] | null>(
    null,
  );
  const [pending, setPending] = useState(false);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  const [selection, setSelection] = useState("");
  const eligible = sessions.filter(
    (session) =>
      ["claude", "codex"].includes(session.providerId) && session.sourcePath,
  );
  const validPassphrase = Array.from(passphrase).length >= 12;

  const run = async (operation: () => Promise<void>) => {
    if (pending) return;
    setPending(true);
    setError("");
    setMessage("");
    try {
      await operation();
    } catch (error) {
      setError(extractErrorMessage(error));
    } finally {
      setPending(false);
    }
  };

  const upload = () =>
    run(async () => {
      const session = eligible.find((item) => item.sourcePath === selection);
      if (!session?.sourcePath) return;
      await sessionsApi.uploadRevision(
        {
          providerId: session.providerId,
          sessionId: session.sessionId,
          sourcePath: session.sourcePath,
        },
        passphrase,
      );
      // Do not turn a completed upload into an apparent failure if listing fails.
      setRevisions(null);
      setMessage(t("sessionSync.uploaded"));
    });

  const restore = (revision: RemoteSessionRevision) =>
    run(async () => {
      const directory = await open({
        directory: true,
        multiple: false,
        title: t("sessionSync.chooseProject"),
      });
      if (typeof directory !== "string") return;
      await sessionsApi.restoreRevision(
        revision.revision,
        directory,
        passphrase,
      );
      await queryClient.invalidateQueries({ queryKey: ["sessions"] });
      setMessage(t("sessionSync.restored"));
    });

  return (
    <Dialog open onOpenChange={(open) => !open && !pending && onClose()}>
      <DialogContent className="max-w-[640px] gap-4 overflow-y-auto p-6">
        <div className="flex flex-col gap-1.5">
          <DialogTitle>{t("sessionSync.title")}</DialogTitle>
          <DialogDescription>{t("sessionSync.description")}</DialogDescription>
        </div>
        <p className="m-0 text-caption text-fg-2">
          {t("sessionSync.boundaries")}
        </p>
        <label className="flex flex-col gap-1.5 text-body">
          {t("sessionSync.passphrase")}
          <Input
            type="password"
            value={passphrase}
            disabled={pending}
            autoComplete="new-password"
            onChange={(event) => {
              setPassphrase(event.target.value);
              setRevisions(null);
              setError("");
              setMessage("");
            }}
          />
        </label>
        <label className="flex flex-col gap-1.5 text-body">
          {t("sessionSync.localSession")}
          <select
            className="h-control w-full rounded-control border border-border-strong bg-surface px-2.5 text-body text-fg-1"
            value={selection}
            disabled={pending}
            onChange={(event) => setSelection(event.target.value)}
          >
            <option value="">{t("sessionSync.selectSession")}</option>
            {eligible.map((session) => (
              <option key={session.sourcePath} value={session.sourcePath!}>
                {session.providerId === "codex" ? "Codex" : "Claude Code"}
                {" · "}
                {formatSessionTitle(session)}
              </option>
            ))}
          </select>
        </label>
        <div className="flex flex-wrap gap-2">
          <Button
            variant="neutral"
            size="regular"
            disabled={pending || !validPassphrase || !selection}
            onClick={() => void upload()}
          >
            {t("sessionSync.upload")}
          </Button>
          <Button
            variant="neutral"
            size="regular"
            disabled={pending || !validPassphrase}
            onClick={() =>
              void run(async () => {
                setRevisions(await sessionsApi.listRevisions(passphrase));
              })
            }
          >
            {t("sessionSync.loadRemote")}
          </Button>
        </div>
        {revisions !== null && (
          <div className="max-h-64 overflow-y-auto rounded-panel border border-border">
            {revisions.length === 0 ? (
              <p className="m-0 p-3 text-body text-fg-2">
                {t("sessionSync.empty")}
              </p>
            ) : (
              revisions.map((revision) => (
                <div
                  key={revision.revision}
                  className="flex items-center gap-3 border-b border-border p-3 last:border-0"
                >
                  <div className="min-w-0 flex-1 text-body">
                    <p className="m-0 truncate font-medium">
                      {revision.title || revision.sessionId}
                    </p>
                    <p className="m-0 truncate text-caption text-fg-2">
                      {revision.providerId === "codex"
                        ? "Codex"
                        : "Claude Code"}
                      {" · "}
                      {new Date(revision.createdAt).toLocaleString()}
                    </p>
                    <p className="m-0 truncate text-caption text-fg-3">
                      {revision.projectDir}
                    </p>
                  </div>
                  <Button
                    variant="neutral"
                    size="compact"
                    disabled={pending}
                    onClick={() => void restore(revision)}
                  >
                    {t("sessionSync.restore")}
                  </Button>
                </div>
              ))
            )}
          </div>
        )}
        {pending && (
          <p role="status" className="m-0 text-body text-fg-2">
            {t("sessionSync.working")}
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
        <div className="flex justify-end">
          <Button
            variant="neutral"
            size="regular"
            disabled={pending}
            onClick={onClose}
          >
            {t("common.close")}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
