import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { open } from "@tauri-apps/plugin-dialog";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { Button } from "@/components/ui/button";
import { Notice } from "@/components/ui/notice";
import {
  SettingsCard,
  SettingsRow,
  SettingsSwitchRow,
} from "@/components/settings/SettingsLayout";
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
  type CloudMessage,
  type CloudSession,
  type CloudSessionList,
  type LocalSession,
  type SessionCloudBackend,
  type SessionCloudOptions,
} from "@/lib/api/sessionCloud";
import type { SessionMeta } from "@/types";
import { extractErrorMessage } from "@/utils/errorUtils";
import { SessionMarkdown } from "./reader/SessionMarkdown";
import { formatMessageTime, formatSessionTitle, getSessionKey } from "./utils";

type Action = () => Promise<string | void>;
const cloudKey = ["sessionCloud"] as const;

export function SessionCloudDialog({
  sessions,
  onClose,
}: {
  sessions: SessionMeta[];
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useQuery({
    queryKey: cloudKey,
    queryFn: sessionCloudApi.options,
    networkMode: "always",
    staleTime: Infinity,
    gcTime: 0,
    retry: false,
  });

  const operation = useMutation({
    mutationKey: cloudKey,
    mutationFn: (action: Action) => action(),
    networkMode: "always",
    gcTime: 0,
  });
  const options = settings.data;
  const pending = operation.isPending;
  const error = settings.error ?? operation.error;
  const status = settings.isPending
    ? t("common.loading")
    : pending
      ? t("sessionCloud.working")
      : operation.data;

  function run(action: Action) {
    if (queryClient.isMutating({ mutationKey: cloudKey })) return;
    operation.mutate(action);
  }

  function save(next: SessionCloudOptions) {
    run(async () => {
      await sessionCloudApi.save(next);
      queryClient.setQueryData(cloudKey, next);
    });
  }

  return (
    <Dialog open onOpenChange={(open) => !open && !pending && onClose()}>
      <DialogContent className="max-w-[680px]">
        <DialogHeader>
          <DialogTitle>{t("sessionCloud.title")}</DialogTitle>
          <DialogDescription className="text-body">
            {t("sessionCloud.description")}
          </DialogDescription>
        </DialogHeader>
        <div className="min-h-0 flex-auto space-y-4 overflow-y-auto overscroll-contain px-6">
          <p className="m-0 text-body text-fg-2">{t("sessionCloud.setup")}</p>
          {options && (
            <SettingsCard>
              <SettingsSwitchRow
                label={t("sessionCloud.enable")}
                checked={options.enabled}
                disabled={pending}
                onCheckedChange={(enabled) =>
                  save({ ...options, enabled, autoUpload: false })
                }
              />
              {options.enabled && (
                <>
                  <SettingsRow
                    label={t("sessionCloud.storage")}
                    control={
                      <Select
                        value={options.backend}
                        disabled={pending}
                        onValueChange={(backend: SessionCloudBackend) => {
                          if (backend === options.backend) return;
                          save({ ...options, backend, autoUpload: false });
                        }}
                      >
                        <SelectTrigger
                          aria-label={t("sessionCloud.storage")}
                          className="w-60 max-w-[45vw]"
                        >
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value="webdav">
                            {t("settings.syncType.webdav")}
                          </SelectItem>
                          <SelectItem value="s3">
                            {t("settings.syncType.s3")}
                          </SelectItem>
                        </SelectContent>
                      </Select>
                    }
                  />
                  <SettingsSwitchRow
                    label={t("sessionCloud.autoUpload")}
                    description={
                      <span className="break-normal [overflow-wrap:anywhere]">
                        {t("sessionCloud.autoHelp")}
                      </span>
                    }
                    checked={options.autoUpload}
                    disabled={pending}
                    onCheckedChange={(autoUpload) =>
                      save({ ...options, autoUpload })
                    }
                  />
                </>
              )}
            </SettingsCard>
          )}
          {options?.enabled && (
            <SessionTransfers
              key={options.backend}
              backend={options.backend}
              sessions={sessions}
              pending={pending}
              run={run}
            />
          )}
        </div>
        <DialogFooter>
          <div className="min-w-0 flex-1 text-body text-fg-2 [overflow-wrap:anywhere]">
            <div role="status">{status || ""}</div>
            {error && (
              <div
                role="alert"
                className="max-h-24 overflow-y-auto text-danger-text"
              >
                {extractErrorMessage(error) || t("common.error")}
              </div>
            )}
          </div>
          <Button variant="neutral" disabled={pending} onClick={onClose}>
            {t("common.close")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

const showResults = (node: HTMLDivElement | null) =>
  node?.scrollIntoView({ block: "start" });

function SessionDetails({ entry }: { entry: CloudSession }) {
  return (
    <div className="min-w-0 flex-1 max-sm:basis-full">
      <p
        className="m-0 truncate text-body font-medium"
        title={entry.title || entry.sessionId}
      >
        {entry.title || entry.sessionId}
      </p>
      <p className="m-0 text-caption text-fg-2">
        {APP_DISPLAY_NAME[entry.providerId]} ·{" "}
        {formatMessageTime(entry.createdAt)} · {entry.deviceId.slice(0, 8)}
        {entry.conflict && " · " + entry.revision.slice(0, 8)}
      </p>
      <p
        className="m-0 truncate text-caption text-fg-3"
        title={entry.projectDir}
      >
        {entry.projectDir}
      </p>
    </div>
  );
}

const focusPreview = (node: HTMLDivElement | null) => {
  node?.focus({ preventScroll: true });
  showResults(node);
};

function SessionTransfers({
  backend,
  sessions,
  pending,
  run,
}: {
  backend: SessionCloudBackend;
  sessions: SessionMeta[];
  pending: boolean;
  run: (action: Action) => void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const returnTo = useRef<CloudSession | null>(null);
  const [list, setList] = useState<CloudSessionList>();
  const [selectedKey, setSelectedKey] = useState("");
  const [preview, setPreview] = useState<{
    entry: CloudSession;
    messages: CloudMessage[];
  }>();

  const eligible = sessions.filter(
    (s): s is SessionMeta & LocalSession =>
      (s.providerId === "claude" || s.providerId === "codex") && !!s.sourcePath,
  );
  const selected = eligible.find((s) => getSessionKey(s) === selectedKey);
  const localLabel = t("sessionCloud.localSession");
  const previewTitle = preview?.entry.title || preview?.entry.sessionId;

  function speaker(role: string) {
    if (role === "user") return t("sessionManager.you");
    if (role === "assistant" && preview)
      return APP_DISPLAY_NAME[preview.entry.providerId];
    if (role === "tool") return t("sessionManager.reader.verb.output");
    return t("sessionManager.reader.note");
  }

  async function upload() {
    if (!selected) return;
    const { providerId, sessionId, sourcePath } = selected;
    await sessionCloudApi.upload(backend, {
      providerId,
      sessionId,
      sourcePath,
    });
    setList(undefined);
    setPreview(undefined);
    return t("sessionCloud.uploaded");
  }

  async function restore(entry: CloudSession) {
    const dir = await open({
      directory: true,
      multiple: false,
      title: t("sessionCloud.chooseProject"),
    });
    if (typeof dir !== "string") return;
    await sessionCloudApi.restore(backend, entry, dir);
    await queryClient.invalidateQueries({ queryKey: ["sessions"] });
    return t("sessionCloud.restored");
  }

  async function refresh() {
    setList(undefined);
    setPreview(undefined);
    setList(await sessionCloudApi.list(backend));
  }

  async function view(entry: CloudSession) {
    setPreview(undefined);
    const messages = await sessionCloudApi.preview(backend, entry);
    setPreview({ entry, messages });
  }

  return (
    <>
      <div className="flex items-center gap-2">
        <Select
          value={selected ? selectedKey : ""}
          disabled={pending || !eligible.length}
          onValueChange={setSelectedKey}
        >
          <SelectTrigger aria-label={localLabel} className="min-w-0 flex-1">
            <SelectValue
              placeholder={
                eligible.length ? localLabel : t("sessionCloud.noLocal")
              }
            />
          </SelectTrigger>
          <SelectContent className="w-[var(--radix-select-trigger-width)]">
            {eligible.map((s) => (
              <SelectItem
                key={getSessionKey(s)}
                value={getSessionKey(s)}
                className="[&>span:last-child]:truncate"
              >
                {APP_DISPLAY_NAME[s.providerId]} · {formatSessionTitle(s)}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <Button
          variant="neutral"
          size="compact"
          disabled={pending || !selected}
          onClick={() => run(upload)}
        >
          {t("sessionCloud.upload")}
        </Button>
      </div>
      <Button
        variant="neutral"
        size="compact"
        disabled={pending}
        onClick={() => run(refresh)}
      >
        {t("sessionCloud.refresh")}
      </Button>
      {list && !preview && (
        <div ref={showResults} className="space-y-3">
          {list.skippedDevices > 0 && (
            <div role="alert">
              <Notice
                tone="warning"
                title={t("sessionCloud.partialList", {
                  devices: list.skippedDevices,
                })}
              />
            </div>
          )}
          {!list.sessions.length && !list.skippedDevices && (
            <p className="m-0 text-body text-fg-2">{t("sessionCloud.empty")}</p>
          )}
          {list.sessions.length > 0 && (
            <div className="max-h-72 overflow-y-auto rounded-panel border border-border">
              {list.sessions.map((entry) => (
                <div
                  key={`${entry.providerId}:${entry.sessionId}:${entry.revision}`}
                  className="flex flex-wrap items-center justify-end gap-2 border-b border-border p-3 last:border-0"
                >
                  <div className="min-w-0 flex-1 max-sm:basis-full">
                    <SessionDetails entry={entry} />
                    {entry.conflict && (
                      <p className="m-0 mt-1 w-fit rounded-control bg-warning-soft px-1.5 text-caption text-warning-text">
                        {t("sessionCloud.conflict")}
                      </p>
                    )}
                  </div>
                  <Button
                    variant="quiet"
                    size="compact"
                    disabled={pending}
                    ref={(button) => {
                      if (button && returnTo.current === entry) {
                        returnTo.current = null;
                        button.focus({ preventScroll: true });
                        button.scrollIntoView({ block: "nearest" });
                      }
                    }}
                    onClick={() => run(() => view(entry))}
                  >
                    {t("common.view")}
                  </Button>
                  <Button
                    variant="neutral"
                    size="compact"
                    disabled={pending}
                    onClick={() => run(() => restore(entry))}
                  >
                    {t("sessionCloud.restore")}
                  </Button>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
      {preview && (
        <div
          ref={focusPreview}
          tabIndex={-1}
          role="region"
          aria-label={previewTitle}
          className="rounded-panel border border-border"
        >
          <div className="flex flex-wrap items-center justify-end gap-2 border-b border-border p-3">
            <SessionDetails entry={preview.entry} />
            <Button
              variant="quiet"
              size="compact"
              disabled={pending}
              onClick={() => {
                returnTo.current = preview.entry;
                setPreview(undefined);
              }}
            >
              {t("common.back")}
            </Button>
            <Button
              variant="neutral"
              size="compact"
              disabled={pending}
              onClick={() => run(() => restore(preview.entry))}
            >
              {t("sessionCloud.restore")}
            </Button>
          </div>
          <div className="max-h-72 space-y-4 overflow-auto p-3">
            {!preview.messages.length && (
              <p className="m-0 text-body text-fg-2">
                {t("sessionManager.emptySession")}
              </p>
            )}
            {preview.messages.map(({ role, content }, index) => (
              <div key={index}>
                <p className="m-0 mb-1 text-caption text-fg-2">
                  {speaker(role)}
                </p>
                <SessionMarkdown content={content} />
              </div>
            ))}
          </div>
        </div>
      )}
    </>
  );
}
