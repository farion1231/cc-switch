import { useEffect, useMemo, useRef } from "react";
import { useTranslation } from "react-i18next";
import { MessagesSquare } from "lucide-react";
import type { AdeAvailableApp, AdeMessage, AdeTeamMember } from "@/types/ade";
import { Button } from "@/components/ui/button";
import { AdeMessageCard } from "./AdeMessageCard";
import { computeMultiProviderApps } from "./adeUtils";

interface AdeMessageListProps {
  messages: AdeMessage[];
  members: AdeTeamMember[];
  availableApps: AdeAvailableApp[];
  workspaceDir?: string | null;
  hasInstalledApps: boolean;
  mergingMessageId: string | null;
  onMergeWorktree: (messageId: string) => void;
  onCancelProcess: (processId: string) => void;
  onOpenApps: () => void;
}

export function AdeMessageList({
  messages,
  members,
  availableApps,
  workspaceDir,
  hasInstalledApps,
  mergingMessageId,
  onMergeWorktree,
  onCancelProcess,
  onOpenApps,
}: AdeMessageListProps) {
  const { t } = useTranslation();
  const scrollerRef = useRef<HTMLDivElement>(null);
  const stickBottomRef = useRef(true);

  const multiProviderApps = useMemo(
    () =>
      computeMultiProviderApps([
        ...members,
        ...messages.filter((m) => m.role === "agent"),
      ]),
    [members, messages],
  );

  const providerIconLookup = useMemo(() => {
    const map = new Map<string, string>();
    for (const app of availableApps) {
      for (const p of app.providers) {
        if (!p.icon) continue;
        map.set(`${app.appId}:${p.id}`, p.icon);
        if (p.name) {
          map.set(`${app.appId}:name:${p.name.toLowerCase()}`, p.icon);
        }
      }
    }
    return map;
  }, [availableApps]);

  const handleScroll = () => {
    const el = scrollerRef.current;
    if (!el) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    stickBottomRef.current = distance < 96;
  };

  useEffect(() => {
    const el = scrollerRef.current;
    if (!el || !stickBottomRef.current) return;
    el.scrollTop = el.scrollHeight;
  }, [messages]);

  if (messages.length === 0) {
    return (
      <div className="flex min-h-0 flex-1 flex-col items-center justify-center overflow-y-auto px-6 py-10">
        <div className="flex w-full max-w-[440px] flex-col items-center gap-3 text-center">
          <div className="flex h-10 w-10 items-center justify-center rounded-panel border border-border bg-subtle text-fg-2">
            <MessagesSquare className="h-5 w-5" strokeWidth={1.5} />
          </div>
          <div className="space-y-1">
            <h2 className="text-section font-semibold text-fg-1">
              {t("ade.emptyTitle")}
            </h2>
            <p className="text-caption leading-relaxed text-fg-3">
              {!hasInstalledApps
                ? t("ade.emptyNoAppsDesc")
                : t("ade.emptyMinimalHint")}
            </p>
          </div>

          {!hasInstalledApps && (
            <Button variant="solid" size="compact" onClick={onOpenApps}>
              {t("ade.goToApps")}
            </Button>
          )}
        </div>
      </div>
    );
  }

  return (
    <div
      ref={scrollerRef}
      onScroll={handleScroll}
      className="min-h-0 flex-1 overflow-y-auto px-6 py-5"
    >
      <div className="mx-auto flex w-full max-w-[820px] flex-col gap-5">
        {messages.map((message) => {
          const fallbackProviderIcon = message.appId
            ? ((message.providerId
                ? providerIconLookup.get(
                    `${message.appId}:${message.providerId}`,
                  )
                : undefined) ??
              (message.providerName
                ? providerIconLookup.get(
                    `${message.appId}:name:${message.providerName.toLowerCase()}`,
                  )
                : undefined))
            : undefined;
          return (
            <AdeMessageCard
              key={message.id}
              message={message}
              workspaceDir={workspaceDir}
              showProviderBadge={Boolean(
                message.appId && multiProviderApps.has(message.appId),
              )}
              fallbackProviderIcon={fallbackProviderIcon}
              merging={mergingMessageId === message.id}
              onMergeWorktree={onMergeWorktree}
              onCancelProcess={onCancelProcess}
            />
          );
        })}
      </div>
    </div>
  );
}
