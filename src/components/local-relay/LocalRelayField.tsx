import { useTranslation } from "react-i18next";
import { useEffect, useId, useRef, useState } from "react";
import { ChevronDown, Copy, Loader2, Play } from "lucide-react";
import type { LocalRelayConfig } from "@/types";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { Label } from "@/components/ui/label";
import { Checkbox } from "@/components/ui/checkbox";
import { proxyApi } from "@/lib/api/proxy";
import { generateLocalRelayKey, localRelayUrl } from "@/lib/api/localRelay";
import { LocalRelayModels, type RelayAction } from "./LocalRelayModels";
import { LocalRelayIdentity, LocalRelayUpstream } from "./LocalRelayConnection";

type Props = {
  appId: string;
  providerId?: string;
  value: LocalRelayConfig;
  onChange: (value: LocalRelayConfig) => void;
  onBeforeStart?: () => Promise<void>;
  onBusyChange?: (busy: boolean) => void;
};
export function LocalRelayField({
  appId,
  providerId,
  value,
  onChange,
  onBeforeStart,
  onBusyChange,
}: Props) {
  const { t } = useTranslation();
  const id = useId();
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [failed, setFailed] = useState(false);
  const [server, setServer] = useState<{
    port: number;
    address: string;
  } | null>(null);
  const alive = useRef(true);
  const [open, setOpen] = useState(true);
  useEffect(() => {
    onBusyChange?.(busy);
    return () => onBusyChange?.(false);
  }, [busy, onBusyChange]);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  useEffect(() => {
    let current = true;
    setServer(null);
    void proxyApi
      .getProxyStatus()
      .then((status) => {
        if (current && status.running) setServer(status);
      })
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [appId, providerId]);
  const report = (text: string, error = false) => {
    if (alive.current) {
      setFailed(error);
      setMessage(text);
    }
  };
  const run: RelayAction = async (action) => {
    setBusy(true);
    report("");
    try {
      await action();
    } catch (e) {
      report(String(e), true);
    } finally {
      if (alive.current) setBusy(false);
    }
  };
  const url =
    providerId && server
      ? localRelayUrl(appId, providerId, server.port, server.address)
      : "";
  const start = () =>
    run(async () => {
      // Persist this draft before exposing a listener that reads the database.
      await onBeforeStart?.();
      const status = await proxyApi.getProxyStatus();
      const info = status.running ? status : await proxyApi.startProxyServer();
      if (
        !["127.0.0.1", "localhost", "0.0.0.0", "::", "::1"].includes(
          info.address,
        )
      ) {
        throw new Error(t("localRelay.loopbackError"));
      }
      if (alive.current) {
        setServer(info);
        report(t("localRelay.started"));
      }
    });
  return (
    <section
      className="rounded-lg border border-border"
      aria-label={t("localRelay.settings")}
    >
      <div className="flex items-center justify-between gap-3 p-4">
        <button
          type="button"
          className="flex min-w-0 flex-1 items-center gap-2 text-left text-sm font-medium"
          onClick={() => setOpen(!open)}
          aria-expanded={open}
          aria-controls={`${id}-body`}
        >
          <ChevronDown size={16} className={open ? "" : "-rotate-90"} />
          {t("localRelay.title")}
        </button>
        <label className="flex items-center gap-2 text-sm">
          <Checkbox
            aria-label={t("localRelay.enableLabel")}
            checked={value.enabled}
            disabled={busy}
            onCheckedChange={(enabled) => {
              onChange({
                ...value,
                enabled,
                localKey:
                  enabled && !value.localKey
                    ? generateLocalRelayKey()
                    : value.localKey,
              });
              if (enabled) setOpen(true);
            }}
          />
          {t("localRelay.enabled")}
        </label>
      </div>
      {open && (
        <div id={`${id}-body`} className="space-y-4 border-t border-border p-4">
          <p className="text-xs text-muted-foreground">
            {t("localRelay.scope")}
          </p>
          <fieldset
            disabled={busy}
            className="min-w-0 space-y-4 disabled:opacity-70"
          >
            <LocalRelayUpstream id={id} value={value} onChange={onChange} />
            <LocalRelayModels
              value={value}
              onChange={(next) => {
                if (alive.current) onChange(next);
              }}
              run={run}
              report={report}
            />
            <LocalRelayIdentity
              id={id}
              value={value}
              onChange={onChange}
              run={run}
              report={report}
            />
            <div className="space-y-2">
              <div className="flex items-center justify-between">
                <Label htmlFor={`${id}-prompt`}>{t("localRelay.prompt")}</Label>
                <span className="rounded bg-muted px-2 py-0.5 text-xs text-muted-foreground">
                  {t("localRelay.append")}
                </span>
              </div>
              <Textarea
                id={`${id}-prompt`}
                rows={5}
                value={value.systemPromptAppend}
                onChange={(e) =>
                  onChange({ ...value, systemPromptAppend: e.target.value })
                }
                placeholder={t("localRelay.promptPlaceholder")}
              />
              <p className="text-xs text-muted-foreground">
                {t("localRelay.promptHelp")}
              </p>
            </div>
            <div className="space-y-2 border-t border-border pt-3">
              <div className="flex items-center justify-between gap-2">
                <span className="text-sm font-medium">
                  {t("localRelay.address")}
                </span>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={
                    !providerId ||
                    !value.enabled ||
                    value.localKey.length < 16 ||
                    !value.models.length
                  }
                  onClick={start}
                >
                  <Play className="mr-1 size-3" />
                  {t("localRelay.start")}
                </Button>
              </div>
              {url ? (
                <div className="flex items-center gap-2">
                  <code className="min-w-0 flex-1 break-all rounded bg-muted p-2 text-xs">
                    {url}
                  </code>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    aria-label={t("localRelay.copyAddress")}
                    onClick={() =>
                      run(async () => {
                        await navigator.clipboard.writeText(url);
                        report(t("localRelay.copied"));
                      })
                    }
                  >
                    <Copy size={14} />
                  </Button>
                </div>
              ) : (
                <p className="text-xs text-muted-foreground">
                  {providerId
                    ? t("localRelay.startHelp")
                    : t("localRelay.selectSavedProvider")}
                </p>
              )}
              {url && (
                <p className="text-xs text-muted-foreground">
                  {t("localRelay.clientHelp")}
                </p>
              )}
            </div>
          </fieldset>
          {busy && (
            <div className="flex items-center gap-2 text-xs text-muted-foreground">
              <Loader2 className="size-3 animate-spin" />
              {t("localRelay.processing")}
            </div>
          )}
          {message && (
            <p
              role={failed ? "alert" : "status"}
              className={`whitespace-pre-wrap break-words text-xs ${failed ? "text-destructive" : "text-muted-foreground"}`}
            >
              {message}
            </p>
          )}
        </div>
      )}
    </section>
  );
}
