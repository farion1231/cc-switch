import { useTranslation } from "react-i18next";
import { Eye, Pencil, Plus } from "lucide-react";
import type { CapturedSystemPrompt } from "@/lib/api/settings";
import { Button } from "@/components/ui/button";
import { appLabel, formatCharCount, formatTime } from "./rules";
import { promptSnippet } from "./promptText";

export function CapturedPromptRow({
  item,
  language,
  onPreview,
  onEditRefusal,
  onUseAsRule,
}: {
  item: CapturedSystemPrompt;
  language: string;
  onPreview: () => void;
  onEditRefusal?: () => void;
  onUseAsRule: () => void;
}) {
  const { t } = useTranslation();
  return (
    <div
      className="col-span-4 grid items-center gap-x-2 border-t border-border px-4 py-3"
      style={{ gridTemplateColumns: "subgrid" }}
    >
      <div className="min-w-0">
        <div className="flex min-w-0 items-baseline gap-2">
          <span className="min-w-0 flex-1 truncate font-mono text-caption text-fg-1">
            {promptSnippet(item.text)}
          </span>
          <span className="shrink-0 text-caption text-fg-2">
            {formatCharCount(t, language, item.text.length)}
          </span>
        </div>
        <div className="mt-1 flex flex-wrap items-baseline gap-x-3 gap-y-0.5 text-caption text-fg-2">
          <span>{item.apps.map((app) => appLabel(app, t)).join(" / ")}</span>
          {item.models.length > 0 && (
            <span className="truncate font-mono text-[11px]">
              {item.models.join(", ")}
            </span>
          )}
          <span>{t("systemPrompt.seenCount", { count: item.count })}</span>
          <span>
            {t("systemPrompt.lastSeen", {
              time: formatTime(item.lastSeen, language),
            })}
          </span>
        </div>
      </div>
      {onEditRefusal && (
        <Button
          variant="quiet"
          size="icon-compact"
          className="col-start-2"
          aria-label={t("systemPrompt.editRefusalSection")}
          title={t("systemPrompt.editRefusalSection")}
          onClick={onEditRefusal}
        >
          <Pencil className="h-3.5 w-3.5" />
        </Button>
      )}
      <Button
        variant="quiet"
        size="compact"
        className="col-start-3 w-full justify-start"
        onClick={onPreview}
      >
        <Eye className="h-3.5 w-3.5" />
        {t("systemPrompt.preview")}
      </Button>
      <Button
        variant="quiet"
        size="compact"
        className="col-start-4 w-full justify-start"
        onClick={onUseAsRule}
      >
        <Plus className="h-3.5 w-3.5" />
        {t("systemPrompt.useAsRule")}
      </Button>
    </div>
  );
}
