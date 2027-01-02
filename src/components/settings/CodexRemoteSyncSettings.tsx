import { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  CheckCircle2,
  Loader2,
  Plus,
  RefreshCw,
  Server,
  Trash2,
  Wifi,
  XCircle,
} from "lucide-react";
import type { SettingsFormState } from "@/hooks/useSettings";
import type {
  CodexRemoteHost,
  CodexRemoteRestartPolicy,
  CodexRemoteSyncSettings as CodexRemoteSyncConfig,
} from "@/types";
import {
  codexRemoteApi,
  type CodexRemoteProbeReport,
  type SshConfigAlias,
} from "@/lib/api/codexRemote";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { Badge } from "@/components/ui/badge";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { SettingsRow } from "./SettingsLayout";

export const DEFAULT_CODEX_REMOTE_SYNC: CodexRemoteSyncConfig = {
  enabled: false,
  restartPolicy: "ask",
  hosts: [],
  sshOnly: false,
  remoteProviderId: null,
};

export function CodexRemoteSyncSettings({
  settings,
  onChange,
}: {
  settings: SettingsFormState;
  onChange: (
    updates: Partial<SettingsFormState>,
  ) => void | boolean | Promise<void | boolean>;
}) {
  const { t } = useTranslation();
  const config = settings.codexRemoteSync ?? DEFAULT_CODEX_REMOTE_SYNC;

  const [saving, setSaving] = useState(false);
  const [addingOpen, setAddingOpen] = useState(false);
  const [sshAliases, setSshAliases] = useState<SshConfigAlias[]>([]);
  const [loadingAliases, setLoadingAliases] = useState(false);

  const [newTarget, setNewTarget] = useState("");
  const [newLabel, setNewLabel] = useState("");
  const [newCodexHome, setNewCodexHome] = useState("~/.codex");

  const [busyHostId, setBusyHostId] = useState<string | null>(null);
  const [probeByHostId, setProbeByHostId] = useState<
    Record<string, CodexRemoteProbeReport>
  >({});

  const saveConfig = async (next: CodexRemoteSyncConfig) => {
    setSaving(true);
    try {
      await onChange({ codexRemoteSync: next });
    } catch (error) {
      toast.error(
        extractErrorMessage(error) || t("notifications.saveFailedGeneric"),
      );
    } finally {
      setSaving(false);
    }
  };

  const openAddPanel = async () => {
    const nextOpen = !addingOpen;
    setAddingOpen(nextOpen);
    if (!nextOpen) return;
    setLoadingAliases(true);
    try {
      const list = await codexRemoteApi.listSshConfigHosts();
      setSshAliases(list);
    } catch {
      setSshAliases([]);
    } finally {
      setLoadingAliases(false);
    }
  };

  const addHost = async (
    sshTarget: string,
    label?: string,
    codexHome?: string,
  ) => {
    const cleanTarget = sshTarget.trim();
    if (!cleanTarget) return;
    if (
      config.hosts.some(
        (h) => h.sshTarget.toLowerCase() === cleanTarget.toLowerCase(),
      )
    ) {
      toast.info(t("settings.codexRemoteSync.duplicateHost"));
      return;
    }
    const id =
      typeof crypto !== "undefined" && "randomUUID" in crypto
        ? crypto.randomUUID()
        : `ssh-${Date.now()}`;
    const host: CodexRemoteHost = {
      id,
      label: (label ?? "").trim(),
      sshTarget: cleanTarget,
      codexHome: (codexHome ?? "~/.codex").trim() || "~/.codex",
      enabled: true,
    };
    await saveConfig({
      ...config,
      hosts: [...config.hosts, host],
    });
    setNewTarget("");
    setNewLabel("");
    setNewCodexHome("~/.codex");
    setAddingOpen(false);
  };

  const toggleHost = async (hostId: string, enabled: boolean) => {
    await saveConfig({
      ...config,
      hosts: config.hosts.map((h) => (h.id === hostId ? { ...h, enabled } : h)),
    });
  };

  const removeHost = async (hostId: string) => {
    await saveConfig({
      ...config,
      hosts: config.hosts.filter((h) => h.id !== hostId),
    });
  };

  const handleProbe = async (host: CodexRemoteHost) => {
    setBusyHostId(host.id);
    try {
      const report = await codexRemoteApi.probeHost(host);
      setProbeByHostId((prev) => ({ ...prev, [host.id]: report }));
      if (report.ok) {
        toast.success(
          t("settings.codexRemoteSync.probeSuccess", {
            host: host.label || host.sshTarget,
          }),
        );
      } else {
        toast.error(report.error || t("settings.codexRemoteSync.probeFailed"));
      }
    } catch (error) {
      toast.error(
        extractErrorMessage(error) || t("settings.codexRemoteSync.probeFailed"),
      );
    } finally {
      setBusyHostId(null);
    }
  };

  const handleSyncNow = async (host: CodexRemoteHost) => {
    setBusyHostId(host.id);
    try {
      const res = await codexRemoteApi.syncHost(host, config.restartPolicy);
      if (!res.ok) {
        toast.error(res.error || t("settings.codexRemoteSync.syncFailed"));
        return;
      }
      if (res.restartedRemote) {
        toast.success(
          t("settings.codexRemoteSync.syncedAndRestarted", {
            host: res.label,
          }),
        );
      } else {
        toast.success(
          t("settings.codexRemoteSync.syncedOnly", {
            host: res.label,
          }),
        );
      }
      const report = await codexRemoteApi.probeHost(host);
      setProbeByHostId((prev) => ({ ...prev, [host.id]: report }));
    } catch (error) {
      toast.error(
        extractErrorMessage(error) || t("settings.codexRemoteSync.syncFailed"),
      );
    } finally {
      setBusyHostId(null);
    }
  };

  const availableSuggestions = sshAliases.filter(
    (alias) =>
      !config.hosts.some(
        (h) => h.sshTarget.toLowerCase() === alias.alias.toLowerCase(),
      ),
  );

  return (
    <SettingsRow
      label={t("settings.codexRemoteSync.title")}
      help={{
        title: t("settings.codexRemoteSync.title"),
        body: t("settings.codexRemoteSync.description"),
      }}
      control={
        <Switch
          checked={config.enabled}
          disabled={saving}
          aria-label={t("settings.codexRemoteSync.title")}
          onCheckedChange={(enabled) => void saveConfig({ ...config, enabled })}
        />
      }
    >
      {config.enabled && (
        <div className="divide-y divide-border overflow-hidden rounded-lg border border-border bg-bg/40">
          <SettingsRow
            className="px-3 py-2.5"
            label={t("settings.codexRemoteSync.restartPolicyLabel")}
            help={{
              title: t("settings.codexRemoteSync.restartPolicyLabel"),
              body: t("settings.codexRemoteSync.restartPolicyHelp"),
            }}
            control={
              <SegmentedControl<CodexRemoteRestartPolicy>
                size="sm"
                aria-label={t("settings.codexRemoteSync.restartPolicyLabel")}
                value={config.restartPolicy}
                onValueChange={(restartPolicy) =>
                  void saveConfig({ ...config, restartPolicy })
                }
                items={[
                  {
                    value: "ask",
                    label: t("settings.codexRemoteSync.policyAsk"),
                  },
                  {
                    value: "auto",
                    label: t("settings.codexRemoteSync.policyAuto"),
                  },
                  {
                    value: "never",
                    label: t("settings.codexRemoteSync.policyNever"),
                  },
                ]}
              />
            }
          />

          <SettingsRow
            className="px-3 py-2.5"
            label={t("settings.codexRemoteSync.sshOnlyLabel")}
            help={{
              title: t("settings.codexRemoteSync.sshOnlyLabel"),
              body: t("settings.codexRemoteSync.sshOnlyHelp"),
            }}
            control={
              <Switch
                checked={config.sshOnly ?? false}
                disabled={saving}
                aria-label={t("settings.codexRemoteSync.sshOnlyLabel")}
                onCheckedChange={(sshOnly) =>
                  void saveConfig({ ...config, sshOnly })
                }
              />
            }
          />

          <SettingsRow
            className="px-3 py-2.5"
            label={t("settings.codexRemoteSync.hostsLabel")}
            description={
              config.hosts.length === 0
                ? t("settings.codexRemoteSync.hostsEmpty")
                : undefined
            }
            control={
              <Button
                type="button"
                variant="outline"
                size="compact"
                disabled={saving}
                onClick={() => void openAddPanel()}
              >
                <Plus className="mr-1 h-3.5 w-3.5" />
                {t("settings.codexRemoteSync.addHost")}
              </Button>
            }
          >
            {config.hosts.length > 0 && (
              <div className="space-y-2">
                {config.hosts.map((host) => {
                  const probe = probeByHostId[host.id];
                  const isBusy = busyHostId === host.id;
                  return (
                    <div
                      key={host.id}
                      className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-surface px-3 py-2"
                    >
                      <div className="flex min-w-0 items-center gap-2.5">
                        <Switch
                          checked={host.enabled}
                          disabled={saving}
                          aria-label={host.label || host.sshTarget}
                          onCheckedChange={(checked) =>
                            void toggleHost(host.id, checked)
                          }
                        />
                        <div className="min-w-0">
                          <div className="flex flex-wrap items-center gap-1.5 text-body font-medium text-fg-1">
                            <Server className="h-3.5 w-3.5 shrink-0 text-fg-2" />
                            <span className="truncate">
                              {host.label || host.sshTarget}
                            </span>
                            {host.label && host.label !== host.sshTarget && (
                              <span className="text-caption text-fg-2">
                                ({host.sshTarget})
                              </span>
                            )}
                            {probe && (
                              <Badge
                                variant={probe.ok ? "secondary" : "destructive"}
                                className="gap-1 text-[11px]"
                              >
                                {probe.ok ? (
                                  <CheckCircle2 className="h-3 w-3" />
                                ) : (
                                  <XCircle className="h-3 w-3" />
                                )}
                                {probe.ok
                                  ? probe.remoteEmail ||
                                    t("settings.codexRemoteSync.connected")
                                  : t("settings.codexRemoteSync.unavailable")}
                              </Badge>
                            )}
                            {probe?.ok && probe.appServerRunning && (
                              <Badge variant="outline" className="text-[11px]">
                                app-server
                              </Badge>
                            )}
                          </div>
                          <div className="text-caption text-fg-2">
                            {host.codexHome}
                          </div>
                        </div>
                      </div>

                      <div className="flex shrink-0 items-center gap-1.5">
                        <Button
                          type="button"
                          variant="ghost"
                          size="compact"
                          disabled={isBusy}
                          onClick={() => void handleProbe(host)}
                        >
                          {isBusy ? (
                            <Loader2 className="mr-1 h-3.5 w-3.5 animate-spin" />
                          ) : (
                            <Wifi className="mr-1 h-3.5 w-3.5" />
                          )}
                          {t("settings.codexRemoteSync.testHost")}
                        </Button>
                        <Button
                          type="button"
                          variant="outline"
                          size="compact"
                          disabled={isBusy}
                          onClick={() => void handleSyncNow(host)}
                        >
                          <RefreshCw className="mr-1 h-3.5 w-3.5" />
                          {t("settings.codexRemoteSync.syncNow")}
                        </Button>
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon"
                          disabled={saving || isBusy}
                          aria-label={t("common.delete")}
                          onClick={() => void removeHost(host.id)}
                        >
                          <Trash2 className="h-3.5 w-3.5 text-fg-2" />
                        </Button>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}

            {addingOpen && (
              <div className="mt-3 space-y-2.5 rounded-md border border-border bg-surface p-3">
                {loadingAliases ? (
                  <div className="flex items-center gap-1.5 text-caption text-fg-2">
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                    {t("settings.codexRemoteSync.loadingSshConfig")}
                  </div>
                ) : (
                  availableSuggestions.length > 0 && (
                    <div className="space-y-1">
                      <div className="text-caption text-fg-2">
                        {t("settings.codexRemoteSync.sshConfigSuggestions")}
                      </div>
                      <div className="flex flex-wrap gap-1.5">
                        {availableSuggestions.map((item) => (
                          <Button
                            key={item.alias}
                            type="button"
                            variant="outline"
                            size="compact"
                            disabled={saving}
                            onClick={() =>
                              void addHost(item.alias, item.alias, "~/.codex")
                            }
                          >
                            <Plus className="mr-1 h-3 w-3" />
                            <span>{item.alias}</span>
                            {item.hostName && (
                              <span className="ml-1 text-fg-2">
                                ({item.hostName})
                              </span>
                            )}
                          </Button>
                        ))}
                      </div>
                    </div>
                  )
                )}

                <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
                  <Input
                    value={newTarget}
                    placeholder={t(
                      "settings.codexRemoteSync.targetPlaceholder",
                    )}
                    onChange={(e) => setNewTarget(e.target.value)}
                  />
                  <Input
                    value={newLabel}
                    placeholder={t("settings.codexRemoteSync.labelPlaceholder")}
                    onChange={(e) => setNewLabel(e.target.value)}
                  />
                  <Input
                    value={newCodexHome}
                    placeholder="~/.codex"
                    onChange={(e) => setNewCodexHome(e.target.value)}
                  />
                </div>
                <div className="flex justify-end gap-2">
                  <Button
                    type="button"
                    variant="ghost"
                    size="compact"
                    onClick={() => setAddingOpen(false)}
                  >
                    {t("common.cancel")}
                  </Button>
                  <Button
                    type="button"
                    variant="solid"
                    size="compact"
                    disabled={saving || !newTarget.trim()}
                    onClick={() =>
                      void addHost(newTarget, newLabel, newCodexHome)
                    }
                  >
                    {t("settings.codexRemoteSync.saveHost")}
                  </Button>
                </div>
              </div>
            )}
          </SettingsRow>
        </div>
      )}
    </SettingsRow>
  );
}
