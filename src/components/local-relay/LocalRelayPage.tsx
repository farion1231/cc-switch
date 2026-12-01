import { useEffect, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Loader2, Route, Save } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { LocalRelayConfig, Provider } from "@/types";
import type { AppId } from "@/lib/api";
import { providersApi } from "@/lib/api/providers";
import { localRelayApi, localRelayDefaults } from "@/lib/api/localRelay";
import { APP_IDS } from "@/config/appSpecs";
import { orderAppIds } from "@/config/appConfig";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import { AppPageHeader } from "@/components/shell/AppPageHeader";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { useUnsavedChangesFlag } from "@/lib/unsavedChanges";
import { LocalRelayField } from "./LocalRelayField";
import { relaySelectClass } from "./LocalRelayModels";

interface Props {
  initialApp?: AppId;
  onNavigationBlockedChange?: (blocked: boolean) => void;
}
const queryKey = (app: AppId) => ["localRelay", "providers", app] as const;

/** Relay configuration is edited here; API editors never own these fields. */
export function LocalRelayPage({
  initialApp = "claude",
  onNavigationBlockedChange,
}: Props) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [app, setApp] = useState<AppId>(initialApp);
  const [selection, setSelection] = useState<Partial<Record<AppId, string>>>(
    {},
  );
  // Switching suppliers keeps each unsaved draft, without persisting credentials in browser storage.
  const [drafts, setDrafts] = useState<Record<string, LocalRelayConfig>>({});
  const [saving, setSaving] = useState(false);
  const [relayBusy, setRelayBusy] = useState(false);
  const [feedback, setFeedback] = useState<{ text: string; failed: boolean }>();
  const providers = useQuery({
    queryKey: queryKey(app),
    queryFn: () => providersApi.getAll(app),
  });
  const entries = Object.values(providers.data ?? {}).sort(
    (a, b) =>
      (a.sortIndex ?? Infinity) - (b.sortIndex ?? Infinity) ||
      a.name.localeCompare(b.name),
  );
  const selected = entries.find((p) => p.id === selection[app]) ?? entries[0];
  const target = selected ? `${app}:${selected.id}` : "";
  const stored = localRelayDefaults(selected?.meta?.localRelay);
  const value = drafts[target] ?? stored;
  const dirty = !!selected && JSON.stringify(value) !== JSON.stringify(stored);
  const busy = saving || relayBusy;
  useUnsavedChangesFlag(Object.keys(drafts).length > 0);
  useEffect(() => {
    onNavigationBlockedChange?.(busy);
    return () => onNavigationBlockedChange?.(false);
  }, [busy, onNavigationBlockedChange]);

  const change = (next: LocalRelayConfig) => {
    setFeedback(undefined);
    setDrafts((prev) => {
      const updated = { ...prev };
      if (JSON.stringify(next) === JSON.stringify(stored))
        delete updated[target];
      else updated[target] = next;
      return updated;
    });
  };
  const save = async () => {
    if (!selected) throw new Error(t("localRelay.selectProvider"));
    setSaving(true);
    setFeedback(undefined);
    try {
      // A dedicated metadata patch avoids rewriting API settings or client live files.
      const saved = await localRelayApi.save(app, selected.id, value);
      queryClient.setQueryData<Record<string, Provider>>(
        queryKey(app),
        (current) => {
          const provider = current?.[selected.id];
          return provider
            ? {
                ...current,
                [selected.id]: {
                  ...provider,
                  meta: { ...provider.meta, localRelay: saved },
                },
              }
            : current;
        },
      );
      setDrafts((prev) => {
        const next = { ...prev };
        delete next[target];
        return next;
      });
      void queryClient.invalidateQueries({ queryKey: ["providers", app] });
      setFeedback({
        text: t("localRelay.saved", { name: selected.name }),
        failed: false,
      });
    } catch (error) {
      setFeedback({
        text: t("localRelay.saveFailed", { error: String(error) }),
        failed: true,
      });
      throw error;
    } finally {
      setSaving(false);
    }
  };
  return (
    <>
      <AppPageHeader
        icon={<Route className="h-5 w-5" strokeWidth={1.5} />}
        title={t("nav.localRelay")}
        actions={
          <Button
            type="button"
            disabled={!dirty || busy}
            onClick={() => void save().catch(() => {})}
          >
            {saving ? (
              <Loader2 className="mr-2 size-4 animate-spin" />
            ) : (
              <Save className="mr-2 size-4" />
            )}
            {t("localRelay.save")}
          </Button>
        }
      />
      <div
        id="main-content"
        className="min-h-0 flex-1 overflow-y-auto scroll-stable"
      >
        <div className="mx-auto w-full max-w-4xl space-y-5 px-6 pb-10 pt-5">
          <p className="text-sm text-muted-foreground">
            {t("localRelay.description")}
          </p>
          <fieldset
            disabled={busy}
            className="grid min-w-0 gap-4 rounded-lg border border-border p-4 sm:grid-cols-2 disabled:opacity-70"
          >
            <div className="min-w-0 space-y-2">
              <Label htmlFor="local-relay-app">{t("localRelay.app")}</Label>
              <select
                id="local-relay-app"
                className={relaySelectClass}
                value={app}
                onChange={(e) => {
                  setApp(e.target.value as AppId);
                  setFeedback(undefined);
                }}
              >
                {orderAppIds(APP_IDS).map((id) => (
                  <option key={id} value={id}>
                    {APP_DISPLAY_NAME[id]}
                  </option>
                ))}
              </select>
            </div>
            <div className="min-w-0 space-y-2">
              <Label htmlFor="local-relay-provider">
                {t("localRelay.provider")}
              </Label>
              <select
                id="local-relay-provider"
                className={relaySelectClass}
                value={selected?.id ?? ""}
                disabled={!entries.length || providers.isPending}
                onChange={(e) => {
                  setSelection((prev) => ({ ...prev, [app]: e.target.value }));
                  setFeedback(undefined);
                }}
              >
                {!entries.length && (
                  <option value="">
                    {providers.isPending
                      ? t("localRelay.loadingProviders")
                      : t("localRelay.noProviders")}
                  </option>
                )}
                {entries.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                    {drafts[`${app}:${p.id}`] ? t("localRelay.unsaved") : ""}
                  </option>
                ))}
              </select>
            </div>
          </fieldset>
          {providers.isError ? (
            <div
              role="alert"
              className="space-y-3 rounded-lg border border-border p-4 text-sm"
            >
              <p className="text-destructive">
                {t("localRelay.loadFailed", { error: String(providers.error) })}
              </p>
              <Button
                variant="outline"
                onClick={() => void providers.refetch()}
              >
                {t("localRelay.retry")}
              </Button>
            </div>
          ) : providers.isPending ? (
            <p
              role="status"
              className="flex items-center gap-2 text-sm text-muted-foreground"
            >
              <Loader2 className="size-4 animate-spin" />
              {t("localRelay.loadingConfig")}
            </p>
          ) : selected ? (
            <fieldset disabled={saving} className="min-w-0 space-y-3">
              <p className="text-xs text-muted-foreground">
                {selected.name} ·{" "}
                {dirty ? t("localRelay.dirty") : t("localRelay.synced")}
              </p>
              <LocalRelayField
                key={target}
                appId={app}
                providerId={selected.id}
                value={value}
                onChange={change}
                onBeforeStart={save}
                onBusyChange={setRelayBusy}
              />
            </fieldset>
          ) : (
            <div className="rounded-lg border border-dashed border-border p-6 text-sm text-muted-foreground">
              {t("localRelay.empty")}
            </div>
          )}
          {feedback && (
            <p
              role={feedback.failed ? "alert" : "status"}
              className={`break-words text-sm ${feedback.failed ? "text-destructive" : "text-muted-foreground"}`}
            >
              {feedback.text}
            </p>
          )}
        </div>
      </div>
    </>
  );
}
