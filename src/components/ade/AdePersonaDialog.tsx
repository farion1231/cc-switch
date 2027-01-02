import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { BookmarkPlus, FileText, X } from "lucide-react";
import type { AdePersona, AdeTeamMember } from "@/types/ade";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";
import { AdeMemberAvatar } from "./AdeMemberAvatar";

interface AdePersonaDialogProps {
  open: boolean;
  member: AdeTeamMember | null;
  personas: AdePersona[];
  showProviderBadge?: boolean;
  onOpenChange: (open: boolean) => void;
  onApply: (
    memberId: string,
    agentMd: string | null,
    personaId: string | null,
  ) => void;
  onSavePersona: (params: {
    id?: string | null;
    name: string;
    content: string;
  }) => Promise<AdePersona | null>;
  onDeletePersona: (id: string) => Promise<void>;
}

export function AdePersonaDialog({
  open,
  member,
  personas,
  showProviderBadge = false,
  onOpenChange,
  onApply,
  onSavePersona,
  onDeletePersona,
}: AdePersonaDialogProps) {
  const { t } = useTranslation();
  const [content, setContent] = useState("");
  const [selectedPersonaId, setSelectedPersonaId] = useState<string | null>(
    null,
  );
  const [savingPresetMode, setSavingPresetMode] = useState(false);
  const [presetName, setPresetName] = useState("");
  const [savingPreset, setSavingPreset] = useState(false);

  useEffect(() => {
    if (open && member) {
      setContent(member.agentMd ?? "");
      setSelectedPersonaId(member.personaId ?? null);
      setSavingPresetMode(false);
      setPresetName("");
    }
  }, [open, member]);

  if (!member) return null;

  const trimmedContent = content.trim();

  const handleLoadPreset = (persona: AdePersona) => {
    setContent(persona.content);
    setSelectedPersonaId(persona.id);
  };

  const handleSavePreset = async () => {
    const trimmedName = presetName.trim();
    if (!trimmedName || !trimmedContent) return;
    setSavingPreset(true);
    try {
      const saved = await onSavePersona({
        name: trimmedName,
        content: trimmedContent,
      });
      if (saved) {
        setSelectedPersonaId(saved.id);
        setSavingPresetMode(false);
        setPresetName("");
      }
    } finally {
      setSavingPreset(false);
    }
  };

  const handleApply = () => {
    onApply(
      member.id,
      trimmedContent || null,
      trimmedContent ? selectedPersonaId : null,
    );
    onOpenChange(false);
  };

  const handleClear = () => {
    onApply(member.id, null, null);
    onOpenChange(false);
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent zIndex="nested" className="max-w-[540px] gap-4 p-5">
        <DialogHeader className="space-y-1.5 text-start">
          <div className="flex items-center gap-2.5">
            <AdeMemberAvatar
              appId={member.appId}
              providerId={member.providerId}
              providerName={member.providerName}
              providerIcon={member.providerIcon}
              showProviderBadge={showProviderBadge}
              size={28}
            />
            <DialogTitle className="flex items-center gap-1.5 text-section font-semibold text-fg-1">
              <FileText className="h-4 w-4 text-fg-2" strokeWidth={1.75} />
              <span>{t("ade.persona.title", { name: member.name })}</span>
            </DialogTitle>
          </div>
          <DialogDescription className="text-caption leading-relaxed text-fg-2">
            {t("ade.persona.desc")}
          </DialogDescription>
        </DialogHeader>

        <div className="space-y-2">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-caption font-medium text-fg-2">
              {t("ade.persona.presetsLabel")}
            </span>
            {!savingPresetMode ? (
              <Button
                type="button"
                variant="neutral"
                size="compact"
                disabled={!trimmedContent}
                onClick={() => setSavingPresetMode(true)}
                className="gap-1"
              >
                <BookmarkPlus className="h-3.5 w-3.5" />
                <span>{t("ade.persona.saveAsPreset")}</span>
              </Button>
            ) : (
              <div className="flex items-center gap-1.5">
                <Input
                  value={presetName}
                  onChange={(e) => setPresetName(e.target.value)}
                  placeholder={t("ade.persona.presetNamePlaceholder")}
                  className="h-7 w-[180px] text-caption"
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      e.preventDefault();
                      void handleSavePreset();
                    }
                  }}
                />
                <Button
                  type="button"
                  variant="solid"
                  size="compact"
                  disabled={
                    savingPreset || !presetName.trim() || !trimmedContent
                  }
                  onClick={() => void handleSavePreset()}
                >
                  {t("ade.persona.savePreset")}
                </Button>
                <button
                  type="button"
                  aria-label={t("ade.persona.cancel")}
                  onClick={() => {
                    setSavingPresetMode(false);
                    setPresetName("");
                  }}
                  className="flex h-6 w-6 items-center justify-center rounded-control text-fg-3 hover:bg-subtle hover:text-fg-1"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
            )}
          </div>

          {personas.length > 0 && (
            <div className="flex flex-wrap gap-1.5">
              {personas.map((persona) => {
                const active = selectedPersonaId === persona.id;
                return (
                  <span
                    key={persona.id}
                    className={cn(
                      "inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-caption transition-colors",
                      active
                        ? "border-border-strong bg-selected text-fg-1"
                        : "border-border bg-app text-fg-2 hover:bg-subtle hover:text-fg-1",
                    )}
                  >
                    <button
                      type="button"
                      onClick={() => handleLoadPreset(persona)}
                      className="max-w-[160px] truncate"
                    >
                      {persona.name}
                    </button>
                    <button
                      type="button"
                      aria-label={t("ade.persona.deletePreset")}
                      onClick={() => {
                        if (selectedPersonaId === persona.id) {
                          setSelectedPersonaId(null);
                        }
                        void onDeletePersona(persona.id);
                      }}
                      className="flex h-3.5 w-3.5 items-center justify-center rounded-full text-fg-3 hover:bg-surface hover:text-danger"
                    >
                      <X className="h-2.5 w-2.5" />
                    </button>
                  </span>
                );
              })}
            </div>
          )}
        </div>

        <textarea
          aria-label={t("ade.persona.title", { name: member.name })}
          value={content}
          onChange={(e) => setContent(e.target.value)}
          placeholder={t("ade.persona.placeholder")}
          rows={10}
          className="min-h-[220px] w-full resize-y rounded-panel border border-border-strong bg-app p-3 font-mono text-caption leading-relaxed text-fg-1 placeholder:text-fg-3 focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/20"
        />

        <DialogFooter className="flex items-center justify-between gap-2 sm:justify-between">
          <div>
            {(content.length > 0 || member.agentMd) && (
              <Button
                type="button"
                variant="quiet"
                size="compact"
                onClick={handleClear}
                className="text-danger-text hover:text-danger-text"
              >
                {t("ade.persona.clear")}
              </Button>
            )}
          </div>
          <div className="flex items-center gap-2">
            <Button
              type="button"
              variant="neutral"
              size="compact"
              onClick={() => onOpenChange(false)}
            >
              {t("ade.persona.cancel")}
            </Button>
            <Button
              type="button"
              variant="solid"
              size="compact"
              onClick={handleApply}
            >
              {t("ade.persona.apply")}
            </Button>
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
