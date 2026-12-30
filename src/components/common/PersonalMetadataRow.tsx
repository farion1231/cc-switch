import { StickyNote } from "lucide-react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";

interface PersonalMetadataRowProps {
  item: { notes?: string; tags?: string[] };
  tagFilter: string | null;
  onFilter: (tag: string | null) => void;
}

export function PersonalMetadataRow({
  item: { notes, tags = [] },
  tagFilter,
  onFilter,
}: PersonalMetadataRowProps) {
  const { t } = useTranslation();
  if (!notes && !tags.length) return null;
  return (
    <div className="mt-0.5 flex min-w-0 items-center gap-1 text-caption">
      {tags.slice(0, 2).map((tag) => (
        <button
          type="button"
          key={tag}
          title={tag}
          aria-pressed={tagFilter === tag}
          className={cn(
            "max-w-[25%] shrink-0 truncate rounded-full px-1.5 text-badge font-medium hover:underline",
            tagFilter === tag
              ? "bg-action text-action-fg"
              : "bg-action-soft text-action-text",
          )}
          onClick={(event) => {
            event.stopPropagation();
            onFilter(tagFilter === tag ? null : tag);
          }}
        >
          {tag}
        </button>
      ))}
      {tags.length > 2 && (
        <span title={tags.slice(2).join(", ")} className="shrink-0 text-fg-2">
          +{tags.length - 2}
        </span>
      )}
      {notes && (
        <span
          className="flex min-w-0 items-center gap-1 text-fg-1"
          title={notes}
        >
          <StickyNote
            aria-label={t("personalMetadata.notes")}
            className="h-3 w-3 shrink-0 text-fg-3"
          />
          <span className="truncate">{notes}</span>
        </span>
      )}
    </div>
  );
}
