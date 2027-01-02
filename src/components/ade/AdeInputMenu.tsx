import { useTranslation } from "react-i18next";
import { Crown, Plus, Zap } from "lucide-react";
import { ACTIVE_PROVIDER_SENTINEL, type AdeTeamMember } from "@/types/ade";
import { cn } from "@/lib/utils";
import { AdeMemberAvatar } from "./AdeMemberAvatar";
import {
  computeMultiProviderApps,
  type AdeSlashCommand,
  type AgentCandidate,
} from "./adeUtils";

export type AdeMenuState =
  | { kind: "closed" }
  | { kind: "slash"; query: string; items: AdeSlashCommand[] }
  | {
      kind: "at";
      query: string;
      start: number;
      end: number;
      members: AdeTeamMember[];
      candidates: AgentCandidate[];
    };

interface AdeInputMenuProps {
  menu: AdeMenuState;
  activeIndex: number;
  onActiveIndexChange: (index: number) => void;
  onSelectSlash: (cmd: AdeSlashCommand) => void;
  onSelectMember: (member: AdeTeamMember) => void;
  onSelectTempCandidate: (candidate: AgentCandidate) => void;
  onQuickAddCandidate: (candidate: AgentCandidate) => void;
}

export function AdeInputMenu({
  menu,
  activeIndex,
  onActiveIndexChange,
  onSelectSlash,
  onSelectMember,
  onSelectTempCandidate,
  onQuickAddCandidate,
}: AdeInputMenuProps) {
  const { t } = useTranslation();

  if (menu.kind === "closed") return null;

  if (menu.kind === "slash") {
    if (menu.items.length === 0) return null;
    return (
      <div
        role="listbox"
        aria-label={t("ade.slashMenuLabel")}
        className="absolute inset-x-0 bottom-full z-30 mb-2 max-h-[280px] overflow-y-auto rounded-panel border border-border bg-popover p-1.5 shadow-v7-md"
      >
        {menu.items.map((cmd, index) => {
          const selected = index === activeIndex;
          return (
            <button
              key={cmd.name}
              type="button"
              role="option"
              aria-selected={selected}
              onMouseEnter={() => onActiveIndexChange(index)}
              onMouseDown={(e) => {
                e.preventDefault();
                onSelectSlash(cmd);
              }}
              className={cn(
                "flex w-full items-center gap-2.5 rounded-control px-2.5 py-1.5 text-start text-caption transition-colors",
                selected
                  ? "bg-selected text-fg-1"
                  : "text-fg-2 hover:bg-subtle hover:text-fg-1",
              )}
            >
              <span className="shrink-0 font-mono font-medium text-fg-1">
                /{cmd.name}
              </span>
              {cmd.argsHintKey && (
                <span className="shrink-0 font-mono text-[11px] text-fg-3">
                  {t(cmd.argsHintKey)}
                </span>
              )}
              <span className="ms-auto min-w-0 truncate text-fg-3">
                {t(cmd.descKey)}
              </span>
            </button>
          );
        })}
      </div>
    );
  }

  const totalItems = menu.members.length + menu.candidates.length;
  if (totalItems === 0) {
    return (
      <div className="absolute inset-x-0 bottom-full z-30 mb-2 rounded-panel border border-border bg-popover px-3 py-2.5 text-caption text-fg-3 shadow-v7-md">
        {t("ade.atNoMatches")}
      </div>
    );
  }

  const multiProviderApps = computeMultiProviderApps([
    ...menu.members,
    ...menu.candidates.map((c) => ({
      appId: c.app.appId,
      providerId: c.provider.id,
      providerName: c.providerLabel,
    })),
  ]);

  return (
    <div
      role="listbox"
      aria-label={t("ade.atMenuLabel")}
      className="absolute inset-x-0 bottom-full z-30 mb-2 overflow-hidden rounded-panel border border-border bg-popover shadow-v7-md"
    >
      <div className="max-h-[260px] overflow-y-auto p-1.5">
        {menu.members.length > 0 && (
          <div className="mb-1">
            <div className="px-2 py-1 text-badge text-fg-3">
              {t("ade.atSectionTeam")}
            </div>
            {menu.members.map((member, idx) => {
              const selected = idx === activeIndex;
              return (
                <button
                  key={member.id}
                  type="button"
                  role="option"
                  aria-selected={selected}
                  onMouseEnter={() => onActiveIndexChange(idx)}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    onSelectMember(member);
                  }}
                  className={cn(
                    "flex w-full items-center gap-2 rounded-control px-2.5 py-1.5 text-start text-caption transition-colors",
                    selected
                      ? "bg-selected text-fg-1"
                      : "text-fg-2 hover:bg-subtle hover:text-fg-1",
                  )}
                >
                  <AdeMemberAvatar
                    appId={member.appId}
                    providerId={member.providerId}
                    providerName={member.providerName}
                    providerIcon={member.providerIcon}
                    showProviderBadge={multiProviderApps.has(member.appId)}
                    size={18}
                  />
                  <span className="truncate font-medium text-fg-1">
                    {member.name}
                  </span>
                  {member.isLead && (
                    <span className="inline-flex shrink-0 items-center gap-0.5 rounded-full bg-action/10 px-1.5 py-0.5 text-badge font-medium text-action">
                      <Crown className="h-2.5 w-2.5" />
                      {t("ade.leadBadge")}
                    </span>
                  )}
                  {member.providerName && (
                    <span className="ms-auto max-w-[160px] truncate font-mono text-[11px] text-fg-3">
                      {member.providerName}
                    </span>
                  )}
                </button>
              );
            })}
          </div>
        )}

        {menu.candidates.length > 0 && (
          <div>
            <div className="px-2 py-1 text-badge text-fg-3">
              {t("ade.atSectionApps")}
            </div>
            {menu.candidates.map((candidate, cIdx) => {
              const idx = menu.members.length + cIdx;
              const selected = idx === activeIndex;
              const isActiveDefault =
                candidate.provider.id === ACTIVE_PROVIDER_SENTINEL;
              return (
                <div
                  key={candidate.key}
                  role="option"
                  aria-selected={selected}
                  onMouseEnter={() => onActiveIndexChange(idx)}
                  className={cn(
                    "flex w-full items-center gap-2 rounded-control px-2 py-1 text-caption transition-colors",
                    selected
                      ? "bg-selected text-fg-1"
                      : "text-fg-2 hover:bg-subtle hover:text-fg-1",
                  )}
                >
                  <button
                    type="button"
                    onMouseDown={(e) => {
                      e.preventDefault();
                      onSelectTempCandidate(candidate);
                    }}
                    className="flex min-w-0 flex-1 items-center gap-2 py-0.5 text-start"
                  >
                    <AdeMemberAvatar
                      appId={candidate.app.appId}
                      providerId={candidate.provider.id}
                      providerName={candidate.providerLabel}
                      providerIcon={candidate.provider.icon}
                      showProviderBadge={multiProviderApps.has(
                        candidate.app.appId,
                      )}
                      size={18}
                    />
                    <span className="shrink-0 font-medium text-fg-1">
                      {candidate.app.displayName}
                    </span>
                    <span
                      className={cn(
                        "min-w-0 truncate font-mono text-[11px]",
                        isActiveDefault ? "text-fg-3" : "text-fg-2",
                      )}
                    >
                      {candidate.providerLabel}
                    </span>
                    <span className="ms-auto inline-flex shrink-0 items-center gap-0.5 rounded-full bg-subtle px-1.5 py-0.5 text-badge text-fg-3">
                      <Zap className="h-2.5 w-2.5" />
                      {t("ade.tempCallShort")}
                    </span>
                  </button>

                  <button
                    type="button"
                    onMouseDown={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      onQuickAddCandidate(candidate);
                    }}
                    className="inline-flex h-5 shrink-0 items-center gap-0.5 rounded-full border border-border-strong bg-surface px-2 text-badge text-fg-1 transition-colors hover:bg-subtle"
                  >
                    <Plus className="h-2.5 w-2.5" />
                    <span>{t("ade.addToTeamShort")}</span>
                  </button>
                </div>
              );
            })}
          </div>
        )}
      </div>
      <div className="border-t border-border bg-sidebar/50 px-3 py-1.5 text-[11px] text-fg-3">
        {t("ade.atMenuHint")}
      </div>
    </div>
  );
}
