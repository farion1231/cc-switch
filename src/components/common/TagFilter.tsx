import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, Tags, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils";

export function useTagFilter(tagCounts: ReadonlyMap<string, number>) {
  const [tagFilter, setTagFilter] = useState<string | null>(null);
  // 编辑或删除最后一个带此标签的条目后，不留下无法清除的筛选。
  useEffect(() => {
    if (tagFilter !== null && !tagCounts.has(tagFilter)) setTagFilter(null);
  }, [tagCounts, tagFilter]);
  return { tagFilter, setTagFilter };
}

interface TagFilterProps {
  tagCounts: ReadonlyMap<string, number>;
  value: string | null;
  onChange: (tag: string | null) => void;
}

export function TagFilter({ tagCounts, value, onChange }: TagFilterProps) {
  const { t } = useTranslation();
  if (!tagCounts.size) return null;
  return (
    <div
      className={cn(
        "inline-flex shrink-0 items-center rounded-control",
        value && "bg-subtle",
      )}
    >
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            type="button"
            variant="quiet"
            size="compact"
            className="max-w-40 px-2.5"
          >
            <Tags className="h-3.5 w-3.5 shrink-0" />
            <span className="truncate" title={value ?? undefined}>
              {value ?? t("personalMetadata.filter")}
            </span>
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent
          align="start"
          className="max-h-72 min-w-[180px] max-w-[280px] overflow-y-auto"
        >
          {[...tagCounts].map(([tag, count]) => (
            <DropdownMenuItem
              key={tag}
              onSelect={() => onChange(value === tag ? null : tag)}
            >
              <Check
                className={cn(
                  "h-3.5 w-3.5 shrink-0",
                  value !== tag && "invisible",
                )}
              />
              <span className="truncate" title={tag}>
                {tag}
              </span>
              <span aria-hidden className="ms-auto ps-3 tabular-nums text-fg-3">
                {count}
              </span>
            </DropdownMenuItem>
          ))}
        </DropdownMenuContent>
      </DropdownMenu>
      {value && (
        <Button
          type="button"
          variant="quiet"
          size="icon-compact"
          aria-label={t("personalMetadata.clearFilter")}
          onClick={() => onChange(null)}
        >
          <X className="h-3.5 w-3.5" />
        </Button>
      )}
    </div>
  );
}
