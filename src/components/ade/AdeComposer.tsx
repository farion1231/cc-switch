import { useEffect, useMemo, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { ArrowUp, AtSign, Slash, Square, X, Zap } from "lucide-react";
import type { AdeAvailableApp, AdeTeamMember } from "@/types/ade";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import { AdeInputMenu, type AdeMenuState } from "./AdeInputMenu";
import { AdeMemberAvatar } from "./AdeMemberAvatar";
import {
  buildAgentCandidates,
  computeMultiProviderApps,
  createMemberFromCandidate,
  extractInlineTempMembers,
  SLASH_COMMANDS,
  type AdeSlashCommand,
  type AgentCandidate,
} from "./adeUtils";

interface AdeComposerProps {
  value: string;
  onChange: (value: string) => void;
  members: AdeTeamMember[];
  tempMembers: AdeTeamMember[];
  availableApps: AdeAvailableApp[];
  onAddTempMember: (member: AdeTeamMember) => void;
  onAddTempMembers?: (members: AdeTeamMember[]) => void;
  onRemoveTempMember: (id: string) => void;
  onQuickAddMember: (member: AdeTeamMember) => void;
  onExecuteSlash: (input: string) => void;
  isRunning: boolean;
  disabled?: boolean;
  textareaRef?: RefObject<HTMLTextAreaElement>;
  onSend: () => void;
  onCancel: () => void;
}

function detectAtToken(
  value: string,
  cursor: number,
): { start: number; end: number; query: string } | null {
  const before = value.slice(0, cursor);
  const atIdx = before.lastIndexOf("@");
  if (atIdx < 0) return null;
  // Require start of text or whitespace before '@'.
  if (atIdx > 0 && !/\s/.test(before[atIdx - 1])) return null;
  const query = before.slice(atIdx + 1);
  if (query.includes("\n")) return null;
  // Close menu once the user explicitly types whitespace past a complete query (unless it's a single space while searching).
  if (/\s/.test(query)) return null;
  return { start: atIdx, end: cursor, query };
}

export function AdeComposer({
  value,
  onChange,
  members,
  tempMembers,
  availableApps,
  onAddTempMember,
  onAddTempMembers,
  onRemoveTempMember,
  onQuickAddMember,
  onExecuteSlash,
  isRunning,
  disabled = false,
  textareaRef: externalRef,
  onSend,
  onCancel,
}: AdeComposerProps) {
  const { t } = useTranslation();
  const internalRef = useRef<HTMLTextAreaElement>(null);
  const textareaRef = externalRef ?? internalRef;
  const pastedRef = useRef(false);
  const [cursor, setCursor] = useState(value.length);
  const [menuDismissed, setMenuDismissed] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);

  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 180)}px`;
  }, [value, textareaRef]);

  const activeLabel = t("ade.activeProvider");
  const allCandidates = useMemo(
    () => buildAgentCandidates(availableApps, activeLabel),
    [availableApps, activeLabel],
  );

  const menu: AdeMenuState = useMemo(() => {
    if (menuDismissed || disabled) return { kind: "closed" };

    // Slash command mode when input starts with `/` on the first line without spaces.
    const trimmedStart = value.trimStart();
    if (trimmedStart.startsWith("/") && !trimmedStart.includes("\n")) {
      const firstSpace = trimmedStart.search(/\s/);
      if (firstSpace < 0) {
        const query = trimmedStart.slice(1).toLowerCase();
        const items = SLASH_COMMANDS.filter((c) =>
          c.name.toLowerCase().startsWith(query),
        );
        return { kind: "slash", query, items };
      }
    }

    const token = detectAtToken(value, cursor);
    if (!token) return { kind: "closed" };

    const q = token.query.toLowerCase();
    const matchedMembers = [...members, ...tempMembers]
      .filter(
        (m) =>
          !q ||
          m.name.toLowerCase().includes(q) ||
          m.appId.toLowerCase().includes(q) ||
          m.providerName.toLowerCase().includes(q),
      )
      .sort((a, b) => Number(Boolean(b.isLead)) - Number(Boolean(a.isLead)));
    const matchedCandidates = allCandidates.filter((c) => {
      if (!q) return true;
      return (
        c.app.displayName.toLowerCase().includes(q) ||
        c.app.appId.toLowerCase().includes(q) ||
        c.app.cliTool.toLowerCase().includes(q) ||
        c.providerLabel.toLowerCase().includes(q) ||
        `${c.app.appId}:${c.providerLabel}`.toLowerCase().includes(q)
      );
    });

    return {
      kind: "at",
      query: token.query,
      start: token.start,
      end: token.end,
      members: matchedMembers,
      candidates: matchedCandidates,
    };
  }, [
    value,
    cursor,
    members,
    tempMembers,
    allCandidates,
    menuDismissed,
    disabled,
  ]);

  const totalMenuItems =
    menu.kind === "slash"
      ? menu.items.length
      : menu.kind === "at"
        ? menu.members.length + menu.candidates.length
        : 0;

  useEffect(() => {
    setActiveIndex(0);
  }, [menu.kind, totalMenuItems]);

  const focusWithCursor = (nextValue: string, nextCursor: number) => {
    onChange(nextValue);
    setCursor(nextCursor);
    setMenuDismissed(false);
    requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(nextCursor, nextCursor);
      }
    });
  };

  const replaceAtToken = (start: number, end: number, inserted: string) => {
    const nextValue = `${value.slice(0, start)}${inserted}${value.slice(end)}`;
    focusWithCursor(nextValue, start + inserted.length);
  };

  const tempMultiProviderApps = useMemo(
    () => computeMultiProviderApps([...members, ...tempMembers]),
    [members, tempMembers],
  );

  const handleSelectSlash = (cmd: AdeSlashCommand) => {
    if (!cmd.needsArg) {
      onChange("");
      setCursor(0);
      setMenuDismissed(true);
      onExecuteSlash(`/${cmd.name}`);
      return;
    }
    const nextValue = `/${cmd.name} `;
    focusWithCursor(nextValue, nextValue.length);
  };

  const handleSelectMember = (member: AdeTeamMember) => {
    if (menu.kind === "at") {
      replaceAtToken(menu.start, menu.end, `@${member.name} `);
    }
  };

  const handleSelectTempCandidate = (candidate: AgentCandidate) => {
    const existing = [...members, ...tempMembers];
    const already = existing.find(
      (m) =>
        m.appId === candidate.app.appId &&
        m.providerId === candidate.provider.id,
    );
    const chosen =
      already ??
      createMemberFromCandidate(
        candidate.app,
        candidate.provider,
        existing,
        activeLabel,
        { isTemp: true },
      );
    if (!already) {
      onAddTempMember(chosen);
    }
    if (menu.kind === "at") {
      replaceAtToken(menu.start, menu.end, `@${chosen.name} `);
    }
  };

  const handleQuickAddCandidate = (candidate: AgentCandidate) => {
    const existing = members;
    const member = createMemberFromCandidate(
      candidate.app,
      candidate.provider,
      existing,
      activeLabel,
      { isTemp: false },
    );
    onQuickAddMember(member);
    if (menu.kind === "at") {
      replaceAtToken(menu.start, menu.end, `@${member.name} `);
    }
  };

  const triggerChar = (ch: "@" | "/") => {
    const nextValue =
      ch === "/"
        ? "/"
        : value && !/\s$/.test(value)
          ? `${value} @`
          : `${value}@`;
    focusWithCursor(nextValue, nextValue.length);
  };

  const trimmed = value.trim();
  const isSlashInput = trimmed.startsWith("/");
  const hasInlineAt = /(?:^|\s)@\S+/.test(trimmed);
  const canSend =
    !disabled &&
    trimmed.length > 0 &&
    (isSlashInput ||
      (!isRunning &&
        (members.length > 0 || tempMembers.length > 0 || hasInlineAt)));

  return (
    <div className="shrink-0 border-t border-border bg-app px-6 py-3">
      <div className="relative mx-auto flex w-full max-w-[820px] flex-col gap-2 rounded-panel border border-border-strong bg-surface p-2.5 focus-within:border-ring focus-within:ring-2 focus-within:ring-ring/20">
        <AdeInputMenu
          menu={menu}
          activeIndex={activeIndex}
          onActiveIndexChange={setActiveIndex}
          onSelectSlash={handleSelectSlash}
          onSelectMember={handleSelectMember}
          onSelectTempCandidate={handleSelectTempCandidate}
          onQuickAddCandidate={handleQuickAddCandidate}
        />

        <textarea
          ref={textareaRef}
          rows={1}
          value={value}
          disabled={disabled}
          onChange={(e) => {
            if (pastedRef.current) {
              pastedRef.current = false;
              setMenuDismissed(true);
            } else {
              setMenuDismissed(false);
            }
            onChange(e.target.value);
            setCursor(e.target.selectionStart ?? e.target.value.length);
          }}
          onPaste={(e) => {
            const pasted = e.clipboardData.getData("text");
            if (!pasted) return;
            pastedRef.current = true;
            setMenuDismissed(true);
            if (!pasted.includes("@")) return;
            const el = e.currentTarget;
            const selStart = el.selectionStart ?? value.length;
            const selEnd = el.selectionEnd ?? value.length;
            const nextValue = `${value.slice(0, selStart)}${pasted}${value.slice(selEnd)}`;
            const extracted = extractInlineTempMembers(
              nextValue,
              [...members, ...tempMembers],
              availableApps,
              activeLabel,
            );
            if (extracted.length > 0) {
              if (onAddTempMembers) {
                onAddTempMembers(extracted);
              } else {
                for (const member of extracted) {
                  onAddTempMember(member);
                }
              }
            }
          }}
          onClick={(e) => {
            const target = e.currentTarget;
            setCursor(target.selectionStart ?? target.value.length);
          }}
          onKeyUp={(e) => {
            if (
              e.key === "ArrowLeft" ||
              e.key === "ArrowRight" ||
              e.key === "Home" ||
              e.key === "End"
            ) {
              setCursor(
                e.currentTarget.selectionStart ?? e.currentTarget.value.length,
              );
            }
          }}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return;

            if (menu.kind !== "closed" && totalMenuItems > 0) {
              if (e.key === "Escape") {
                e.preventDefault();
                setMenuDismissed(true);
                return;
              }
              if (e.key === "ArrowDown") {
                e.preventDefault();
                setActiveIndex((prev) => (prev + 1) % totalMenuItems);
                return;
              }
              if (e.key === "ArrowUp") {
                e.preventDefault();
                setActiveIndex(
                  (prev) => (prev - 1 + totalMenuItems) % totalMenuItems,
                );
                return;
              }
              if (e.key === "Tab" || e.key === "Enter") {
                e.preventDefault();
                if (menu.kind === "slash") {
                  const cmd = menu.items[activeIndex];
                  if (cmd) {
                    if (e.key === "Tab" && !cmd.needsArg) {
                      const next = `/${cmd.name} `;
                      focusWithCursor(next, next.length);
                    } else {
                      handleSelectSlash(cmd);
                    }
                  }
                  return;
                }
                if (activeIndex < menu.members.length) {
                  const member = menu.members[activeIndex];
                  if (member) handleSelectMember(member);
                } else {
                  const candidate =
                    menu.candidates[activeIndex - menu.members.length];
                  if (candidate) {
                    if (e.shiftKey) {
                      handleQuickAddCandidate(candidate);
                    } else {
                      handleSelectTempCandidate(candidate);
                    }
                  }
                }
                return;
              }
            }

            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              if (canSend) onSend();
            }
          }}
          placeholder={
            members.length === 0 && tempMembers.length === 0
              ? t("ade.placeholderNoMembers")
              : members.length >= 2
                ? t("ade.placeholderLeadDispatch")
                : t("ade.placeholderSingleMember")
          }
          className="max-h-[180px] min-h-[40px] w-full resize-none bg-transparent px-1 py-1 text-body text-fg-1 placeholder:text-fg-3 focus:outline-none disabled:opacity-50"
        />

        <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
          <HoverTip content={t("ade.atTrigger")}>
            <button
              type="button"
              disabled={disabled}
              aria-label={t("ade.atTrigger")}
              onClick={() => triggerChar("@")}
              className="inline-flex h-7 w-7 items-center justify-center rounded-control border border-border bg-app text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 disabled:opacity-45"
            >
              <AtSign className="h-3.5 w-3.5" />
            </button>
          </HoverTip>

          <HoverTip content={t("ade.slashTrigger")}>
            <button
              type="button"
              disabled={disabled}
              aria-label={t("ade.slashTrigger")}
              onClick={() => triggerChar("/")}
              className="inline-flex h-7 w-7 items-center justify-center rounded-control border border-border bg-app text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 disabled:opacity-45"
            >
              <Slash className="h-3.5 w-3.5" />
            </button>
          </HoverTip>

          {tempMembers.map((member) => (
            <span
              key={member.id}
              className="inline-flex h-6 items-center gap-1 rounded-full border border-dashed border-border-strong bg-subtle px-2 text-caption text-fg-1"
            >
              <Zap className="h-2.5 w-2.5 text-fg-2" />
              <AdeMemberAvatar
                appId={member.appId}
                providerId={member.providerId}
                providerName={member.providerName}
                providerIcon={member.providerIcon}
                showProviderBadge={tempMultiProviderApps.has(member.appId)}
                size={16}
                className="border-0 bg-transparent"
              />
              <span className="max-w-[120px] truncate">{member.name}</span>
              <span className="text-[10px] text-fg-3">
                {t("ade.tempBadge")}
              </span>
              <button
                type="button"
                aria-label={t("ade.removeMember")}
                onClick={() => onRemoveTempMember(member.id)}
                className="flex h-3.5 w-3.5 items-center justify-center rounded-full text-fg-3 hover:bg-surface hover:text-fg-1"
              >
                <X className="h-2.5 w-2.5" />
              </button>
            </span>
          ))}

          <div className="ms-auto flex items-center">
            {isRunning && !isSlashInput ? (
              <Button
                variant="neutral"
                size="compact"
                onClick={onCancel}
                aria-label={t("ade.stop")}
                className="gap-1.5"
              >
                <Square className="h-3 w-3 fill-current" />
                <span>{t("ade.stop")}</span>
              </Button>
            ) : (
              <Button
                variant="solid"
                size="compact"
                disabled={!canSend}
                onClick={onSend}
                aria-label={t("ade.send")}
                className="gap-1"
              >
                <ArrowUp className="h-3.5 w-3.5" strokeWidth={2.25} />
                <span>{t("ade.send")}</span>
              </Button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
