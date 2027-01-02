import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Crown,
  ExternalLink,
  FileText,
  Folder,
  Plus,
  Trash2,
  Users,
  X,
} from "lucide-react";
import { settingsApi, type AppId } from "@/lib/api";
import {
  ACTIVE_PROVIDER_SENTINEL,
  type AdeAvailableApp,
  type AdePersona,
  type AdeTeamMember,
} from "@/types/ade";
import { AppGlyph } from "@/components/shell/AppGlyph";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { HoverTip } from "@/components/ui/hover-tip";
import { Input } from "@/components/ui/input";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { cn } from "@/lib/utils";
import { AdeMemberAvatar } from "./AdeMemberAvatar";
import { AdePersonaDialog } from "./AdePersonaDialog";
import {
  buildMemberName,
  computeMultiProviderApps,
  createMemberFromCandidate,
  ensureSingleLead,
  pathBaseName,
} from "./adeUtils";

interface AdeTeamPopoverProps {
  members: AdeTeamMember[];
  availableApps: AdeAvailableApp[];
  personas: AdePersona[];
  disabled?: boolean;
  onChange: (members: AdeTeamMember[]) => void;
  onSavePersona: (params: {
    id?: string | null;
    name: string;
    content: string;
  }) => Promise<AdePersona | null>;
  onDeletePersona: (id: string) => Promise<void>;
  onOpenApps: () => void;
  onOpenApp: (app: AppId) => void;
}

export function AdeTeamPopover({
  members,
  availableApps,
  personas,
  disabled = false,
  onChange,
  onSavePersona,
  onDeletePersona,
  onOpenApps,
  onOpenApp,
}: AdeTeamPopoverProps) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [editingMemberId, setEditingMemberId] = useState<string | null>(null);

  const installedApps = availableApps.filter((a) => a.installed);
  const appMap = new Map(availableApps.map((a) => [a.appId, a]));
  const multiProviderApps = useMemo(
    () => computeMultiProviderApps(members),
    [members],
  );
  const editingMember = members.find((m) => m.id === editingMemberId) ?? null;

  const providerLabel = (providerId: string, rawName: string) =>
    providerId === ACTIVE_PROVIDER_SENTINEL || !rawName
      ? t("ade.activeProvider")
      : rawName;

  const handleAddMember = (app: AdeAvailableApp) => {
    const usedProviderIds = new Set(
      members.filter((m) => m.appId === app.appId).map((m) => m.providerId),
    );
    // Pick the first runnable provider not yet used by this client, enabling 1-click multi-provider.
    const nextProvider =
      app.providers.find(
        (p) => p.isolatedSupported && !usedProviderIds.has(p.id),
      ) ??
      app.providers.find((p) => p.isolatedSupported) ??
      app.providers[0];
    if (!nextProvider) return;
    const next = createMemberFromCandidate(
      app,
      nextProvider,
      members,
      t("ade.activeProvider"),
    );
    onChange(ensureSingleLead([...members, next]));
  };

  const handleSetLead = (memberId: string) => {
    onChange(members.map((m) => ({ ...m, isLead: m.id === memberId })));
  };

  const handleUpdate = (memberId: string, patch: Partial<AdeTeamMember>) => {
    onChange(members.map((m) => (m.id === memberId ? { ...m, ...patch } : m)));
  };

  const handleRemove = (memberId: string) => {
    onChange(ensureSingleLead(members.filter((m) => m.id !== memberId)));
  };

  const leadMember = members.find((m) => m.isLead) ?? members[0] ?? null;
  const previewApps = [
    ...(leadMember ? [leadMember] : []),
    ...members.filter((m) => m.id !== leadMember?.id),
  ].slice(0, 3);

  return (
    <>
      <Popover open={open} onOpenChange={setOpen}>
        <PopoverTrigger asChild>
          <Button
            variant="neutral"
            size="compact"
            disabled={disabled}
            className="gap-1.5 pe-2.5 ps-2"
          >
            {previewApps.length > 0 ? (
              <span className="flex items-center -space-x-1">
                {previewApps.map((m) => (
                  <AdeMemberAvatar
                    key={m.id}
                    appId={m.appId}
                    providerId={m.providerId}
                    providerName={m.providerName}
                    providerIcon={m.providerIcon}
                    showProviderBadge={multiProviderApps.has(m.appId)}
                    size={18}
                    className={
                      m.id === leadMember?.id
                        ? "z-10 ring-1 ring-action"
                        : undefined
                    }
                  />
                ))}
              </span>
            ) : (
              <Users className="h-3.5 w-3.5 text-fg-2" strokeWidth={1.75} />
            )}
            <span className="tabular-nums">
              {t("ade.teamButton", { count: members.length })}
            </span>
            {leadMember && (
              <span
                data-team-lead={leadMember.id}
                className="inline-flex max-w-[116px] items-center gap-1 rounded-full bg-action/10 px-1.5 py-0.5 text-[11px] font-medium text-action"
              >
                <Crown className="h-2.5 w-2.5 shrink-0" />
                <span className="truncate">{leadMember.name}</span>
              </span>
            )}
          </Button>
        </PopoverTrigger>

        <PopoverContent align="end" className="w-[440px] p-0">
          <div className="flex items-center justify-between border-b border-border px-4 py-3">
            <div>
              <h3 className="text-strong font-semibold text-fg-1">
                {t("ade.teamTitle")}
              </h3>
              <p className="text-caption text-fg-3">{t("ade.teamSubtitle")}</p>
            </div>
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button variant="neutral" size="compact" className="gap-1">
                  <Plus className="h-3.5 w-3.5" />
                  {t("ade.addMember")}
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end" className="w-56">
                {installedApps.length === 0 ? (
                  <DropdownMenuItem disabled>
                    {t("ade.noInstalledApps")}
                  </DropdownMenuItem>
                ) : (
                  installedApps.map((app) => (
                    <DropdownMenuItem
                      key={app.appId}
                      onSelect={() => handleAddMember(app)}
                      className="gap-2"
                    >
                      <AppGlyph
                        app={app.appId as AppId}
                        size={16}
                        badgeClassName="bg-popover"
                      />
                      <span className="min-w-0 flex-1 truncate">
                        {app.displayName}
                      </span>
                      <span className="text-caption text-fg-3">
                        {Math.max(app.providers.length - 1, 0) > 0
                          ? t("ade.providerCount", {
                              count: app.providers.length - 1,
                            })
                          : t("ade.activeModeShort")}
                      </span>
                    </DropdownMenuItem>
                  ))
                )}
              </DropdownMenuContent>
            </DropdownMenu>
          </div>

          <div className="max-h-[320px] space-y-2 overflow-y-auto p-3">
            {members.length === 0 ? (
              <div className="py-6 text-center text-caption text-fg-3">
                {t("ade.emptyTeamHint")}
              </div>
            ) : (
              members.map((member) => {
                const appInfo = appMap.get(member.appId);
                const providers = appInfo?.providers ?? [
                  {
                    id: ACTIVE_PROVIDER_SENTINEL,
                    name: "",
                    isCurrent: true,
                    isolatedSupported: true,
                  },
                ];

                return (
                  <div
                    key={member.id}
                    className="flex flex-col gap-2 rounded-panel border border-border bg-app p-2.5"
                  >
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        onClick={() => {
                          setOpen(false);
                          onOpenApp(member.appId as AppId);
                        }}
                        className="flex shrink-0 items-center justify-center rounded-full transition-opacity hover:opacity-80"
                        title={t("ade.openAppConfig", {
                          app: appInfo?.displayName ?? member.appId,
                        })}
                      >
                        <AdeMemberAvatar
                          appId={member.appId}
                          providerId={member.providerId}
                          providerName={member.providerName}
                          providerIcon={member.providerIcon}
                          showProviderBadge={multiProviderApps.has(
                            member.appId,
                          )}
                          size={24}
                        />
                      </button>
                      <Input
                        value={member.name}
                        onChange={(e) =>
                          handleUpdate(member.id, { name: e.target.value })
                        }
                        aria-label={t("ade.memberNameLabel")}
                        className="h-7 min-w-0 flex-1 text-caption font-medium"
                      />
                      {member.isLead ? (
                        <span className="inline-flex h-7 shrink-0 items-center gap-1 rounded-control border border-action/30 bg-action/10 px-2 text-caption font-medium text-action">
                          <Crown className="h-3 w-3 shrink-0" />
                          <span>{t("ade.leadBadge")}</span>
                        </span>
                      ) : (
                        <button
                          type="button"
                          aria-label={t("ade.setAsLead")}
                          onClick={() => handleSetLead(member.id)}
                          className="inline-flex h-7 shrink-0 items-center gap-1 rounded-control border border-border bg-surface px-2 text-caption text-fg-3 transition-colors hover:bg-subtle hover:text-fg-1"
                        >
                          <Crown className="h-3 w-3 shrink-0" />
                          <span>{t("ade.setAsLead")}</span>
                        </button>
                      )}
                      <HoverTip
                        content={
                          member.agentMd?.trim()
                            ? t("ade.persona.buttonActive")
                            : t("ade.persona.button")
                        }
                      >
                        <button
                          type="button"
                          aria-label={t("ade.persona.button")}
                          onClick={() => {
                            setOpen(false);
                            setEditingMemberId(member.id);
                          }}
                          className={cn(
                            "relative flex h-7 w-7 shrink-0 items-center justify-center rounded-control transition-colors hover:bg-subtle hover:text-fg-1",
                            member.agentMd?.trim() ? "text-fg-1" : "text-fg-3",
                          )}
                        >
                          <FileText className="h-3.5 w-3.5" strokeWidth={1.6} />
                          {member.agentMd?.trim() && (
                            <span className="absolute right-1 top-1 h-1.5 w-1.5 rounded-full bg-action" />
                          )}
                        </button>
                      </HoverTip>
                      <HoverTip content={t("ade.removeMember")}>
                        <button
                          type="button"
                          aria-label={t("ade.removeMember")}
                          onClick={() => handleRemove(member.id)}
                          className="flex h-7 w-7 shrink-0 items-center justify-center rounded-control text-fg-3 transition-colors hover:bg-subtle hover:text-danger"
                        >
                          <Trash2 className="h-3.5 w-3.5" strokeWidth={1.5} />
                        </button>
                      </HoverTip>
                    </div>

                    <div className="flex items-center gap-2">
                      <span className="w-11 shrink-0 text-caption text-fg-3">
                        {t("ade.providerLabel")}
                      </span>
                      <Select
                        value={member.providerId}
                        onValueChange={(value) => {
                          const found = providers.find((p) => p.id === value);
                          const nextProviderName = providerLabel(
                            value,
                            found?.name ?? "",
                          );
                          const displayName =
                            appInfo?.displayName ?? member.appId;
                          const prevDefault = buildMemberName(
                            displayName,
                            member.providerId,
                            member.providerName,
                            members.filter((m) => m.id !== member.id),
                          );
                          const isAutoNamed =
                            member.name === prevDefault ||
                            member.name === displayName ||
                            member.name.startsWith(`${displayName} (`);
                          const nextName = isAutoNamed
                            ? buildMemberName(
                                displayName,
                                value,
                                nextProviderName,
                                members.filter((m) => m.id !== member.id),
                              )
                            : member.name;
                          handleUpdate(member.id, {
                            name: nextName,
                            providerId: value,
                            providerName: nextProviderName,
                            providerIcon: found?.icon ?? null,
                          });
                        }}
                      >
                        <SelectTrigger
                          aria-label={t("ade.providerLabel")}
                          className="h-7 min-w-0 flex-1 text-caption"
                        >
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          {providers.map((p) => {
                            const label = providerLabel(p.id, p.name);
                            return (
                              <SelectItem
                                key={p.id}
                                value={p.id}
                                disabled={!p.isolatedSupported}
                                className={cn(
                                  !p.isolatedSupported && "opacity-50",
                                )}
                              >
                                <div className="flex min-w-0 flex-col">
                                  <span className="truncate">
                                    {label}
                                    {p.id !== ACTIVE_PROVIDER_SENTINEL &&
                                      p.isCurrent &&
                                      ` · ${t("ade.currentBadge")}`}
                                  </span>
                                  {!p.isolatedSupported &&
                                    p.unavailableReason && (
                                      <span className="truncate text-[11px] text-fg-3">
                                        {p.unavailableReason}
                                      </span>
                                    )}
                                </div>
                              </SelectItem>
                            );
                          })}
                        </SelectContent>
                      </Select>
                    </div>

                    <div className="flex items-center gap-2">
                      <span className="w-11 shrink-0 text-caption text-fg-3">
                        {t("ade.memberProjectLabel")}
                      </span>
                      <button
                        type="button"
                        onClick={() => {
                          void settingsApi.pickDirectory().then((picked) => {
                            if (picked) {
                              handleUpdate(member.id, { workspaceDir: picked });
                            }
                          });
                        }}
                        title={member.workspaceDir ?? undefined}
                        className="inline-flex h-7 min-w-0 flex-1 items-center gap-1.5 rounded-control border border-border bg-surface px-2 text-start text-caption transition-colors hover:bg-subtle"
                      >
                        <Folder
                          className="h-3 w-3 shrink-0 text-fg-3"
                          strokeWidth={1.6}
                        />
                        <span
                          className={cn(
                            "truncate",
                            member.workspaceDir ? "text-fg-1" : "text-fg-3",
                          )}
                        >
                          {member.workspaceDir
                            ? pathBaseName(member.workspaceDir)
                            : t("ade.followThreadProject")}
                        </span>
                      </button>
                      {member.workspaceDir && (
                        <HoverTip content={t("ade.clearMemberProject")}>
                          <button
                            type="button"
                            aria-label={t("ade.clearMemberProject")}
                            onClick={() =>
                              handleUpdate(member.id, { workspaceDir: null })
                            }
                            className="flex h-7 w-7 shrink-0 items-center justify-center rounded-control text-fg-3 transition-colors hover:bg-subtle hover:text-fg-1"
                          >
                            <X className="h-3.5 w-3.5" strokeWidth={1.5} />
                          </button>
                        </HoverTip>
                      )}
                    </div>
                  </div>
                );
              })
            )}
          </div>

          <div className="flex items-center justify-between border-t border-border bg-sidebar/40 px-4 py-2.5 text-caption text-fg-3">
            <span>
              {t("ade.installedSummary", {
                installed: installedApps.length,
                total: availableApps.length,
              })}
            </span>
            <button
              type="button"
              onClick={() => {
                setOpen(false);
                onOpenApps();
              }}
              className="inline-flex items-center gap-1 font-medium text-fg-2 hover:text-fg-1"
            >
              <span>{t("ade.manageApps")}</span>
              <ExternalLink className="h-3 w-3" />
            </button>
          </div>
        </PopoverContent>
      </Popover>

      <AdePersonaDialog
        open={Boolean(editingMember)}
        member={editingMember}
        personas={personas}
        showProviderBadge={Boolean(
          editingMember && multiProviderApps.has(editingMember.appId),
        )}
        onOpenChange={(nextOpen) => {
          if (!nextOpen) setEditingMemberId(null);
        }}
        onApply={(memberId, agentMd, personaId) => {
          handleUpdate(memberId, { agentMd, personaId });
        }}
        onSavePersona={onSavePersona}
        onDeletePersona={onDeletePersona}
      />
    </>
  );
}
