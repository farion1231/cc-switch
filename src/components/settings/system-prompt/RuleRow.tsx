import { useTranslation } from "react-i18next";
import { Pencil, Trash2 } from "lucide-react";
import type { SystemPromptRule } from "@/lib/api/settings";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/utils";
import { MODE_LABEL_KEY } from "./constants";
import { appLabel, normalizeApps } from "./rules";
import { normalizeSectionTag } from "./promptText";

export function RuleRow({
  rule,
  saving,
  onToggle,
  onEdit,
  onDelete,
}: {
  rule: SystemPromptRule;
  saving: boolean;
  onToggle: (enabled: boolean) => void;
  onEdit: () => void;
  onDelete: () => void;
}) {
  const { t } = useTranslation();
  const matchSummary = t("systemPrompt.matchSummaryContains", {
    text: rule.matchText,
  });
  const promptSummary = rule.prompt.trim()
    ? rule.mode === "replaceSection"
      ? t("systemPrompt.promptPreviewSection", {
          count: rule.prompt.length,
          tag: normalizeSectionTag(rule.sectionTag),
        })
      : t("systemPrompt.promptPreview", {
          count: rule.prompt.length,
        })
    : t("systemPrompt.promptEmpty");
  return (
    <div className="flex items-start gap-3 px-4 py-3">
      <Switch
        className="mt-0.5"
        disabled={saving}
        checked={rule.enabled}
        onCheckedChange={onToggle}
        aria-label={t("systemPrompt.ruleEnabled")}
      />
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-2">
          <span
            className={cn(
              "text-body font-medium",
              rule.enabled ? "text-fg-1" : "text-fg-3",
            )}
          >
            {rule.name.trim() || t("systemPrompt.ruleNameFallback")}
          </span>
          <Badge
            variant="outline"
            className="border-border bg-subtle font-normal text-fg-2"
          >
            {t(MODE_LABEL_KEY[rule.mode])}
          </Badge>
          <Badge
            variant="outline"
            className="border-border bg-subtle font-normal text-fg-2"
          >
            {matchSummary}
          </Badge>
        </div>
        <div className="mt-1 truncate text-caption text-fg-2">
          {normalizeApps(rule.apps)
            .map((app) => appLabel(app, t))
            .join(" / ")}
          {" · "}
          {promptSummary}
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-1">
        <Button variant="quiet" size="compact" onClick={onEdit}>
          <Pencil className="h-3.5 w-3.5" />
          {t("systemPrompt.edit")}
        </Button>
        <Button
          variant="quiet"
          size="compact"
          disabled={saving}
          onClick={onDelete}
          className="text-danger-text hover:text-danger-text"
        >
          <Trash2 className="h-3.5 w-3.5" />
          {t("systemPrompt.delete")}
        </Button>
      </div>
    </div>
  );
}
